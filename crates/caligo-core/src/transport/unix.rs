//! Unix-domain socket transport for core bridge/control sessions.
//!
//! The public API intentionally mirrors the Windows named-pipe transport so
//! daemon/session code is shared verbatim across platforms. Each accepted
//! connection owns its `UnixStream`; the server listener remains bound and
//! accepts the next reconnect after the session ends. The endpoint file is
//! mode 0600 and the client PID is queried from SO_PEERCRED.

use super::TransportError;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const READ_POLL: Duration = Duration::from_millis(50);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// Linux sun_path is 108 bytes including the trailing NUL.
const MAX_SOCKET_PATH: usize = 107;

fn io_err(op: &'static str, error: std::io::Error) -> TransportError {
    match error.kind() {
        std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::UnexpectedEof => TransportError::BrokenPipe,
        _ => TransportError::Io {
            op,
            code: error.raw_os_error().unwrap_or(-1),
        },
    }
}

/// Read 32 bytes from the kernel RNG.
pub fn generate_token() -> Result<[u8; 32], TransportError> {
    let mut buf = [0u8; 32];
    let fd = unsafe { libc::open(b"/dev/urandom\0".as_ptr().cast(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(TransportError::Io {
            op: "open(/dev/urandom)",
            code: std::io::Error::last_os_error().raw_os_error().unwrap_or(-1),
        });
    }
    let mut offset = 0usize;
    let mut failed = None;
    while offset < buf.len() {
        let n = unsafe { libc::read(fd, buf[offset..].as_mut_ptr().cast(), buf.len() - offset) };
        if n > 0 {
            offset += n as usize;
        } else if n == 0 {
            failed = Some(TransportError::Io { op: "read(/dev/urandom)", code: 0 });
            break;
        } else {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            failed = Some(io_err("read(/dev/urandom)", error));
            break;
        }
    }
    unsafe { libc::close(fd) };
    if let Some(error) = failed {
        return Err(error);
    }
    Ok(buf)
}

/// Duplex Unix-domain connection (server and client share this type).
pub struct PipeConnection {
    stream: UnixStream,
}

impl PipeConnection {
    fn configure(stream: UnixStream) -> Result<Self, TransportError> {
        stream
            .set_read_timeout(Some(READ_POLL))
            .map_err(|e| io_err("set_read_timeout", e))?;
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .map_err(|e| io_err("set_write_timeout", e))?;
        Ok(Self { stream })
    }

    pub fn read_exact(
        &self,
        buf: &mut [u8],
        cancel: Option<&AtomicBool>,
    ) -> Result<(), TransportError> {
        let mut offset = 0usize;
        while offset < buf.len() {
            let n = self.read_some(&mut buf[offset..], cancel)?;
            if n == 0 {
                return Err(TransportError::BrokenPipe);
            }
            offset += n;
        }
        Ok(())
    }

    /// Read one chunk, polling with a 50 ms timeout so `cancel` can interrupt.
    pub fn read_some(
        &self,
        buf: &mut [u8],
        cancel: Option<&AtomicBool>,
    ) -> Result<usize, TransportError> {
        loop {
            match (&self.stream).read(buf) {
                Ok(0) => return Ok(0),
                Ok(n) => return Ok(n),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                        return Err(TransportError::TimedOut);
                    }
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(io_err("read", error)),
            }
        }
    }

    pub fn write_all(&self, bytes: &[u8]) -> Result<(), TransportError> {
        let mut stream = &self.stream;
        stream.write_all(bytes).map_err(|e| io_err("write", e))
    }

    /// Authenticated peer PID (bridge designated-process check).
    pub fn client_pid(&self) -> Result<u32, TransportError> {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                self.stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        if result != 0 || cred.pid < 0 {
            return Err(TransportError::Io {
                op: "getsockopt(SO_PEERCRED)",
                code: std::io::Error::last_os_error().raw_os_error().unwrap_or(-1),
            });
        }
        Ok(cred.pid as u32)
    }
}

/// Core-side Unix-domain listener. A reconnect simply accepts a new stream.
pub struct PipeServer {
    listener: UnixListener,
    name: String,
}

impl PipeServer {
    pub fn create(name: &str) -> Result<Self, TransportError> {
        if name.is_empty() || name.len() > MAX_SOCKET_PATH {
            return Err(TransportError::NameTooLong);
        }
        let path = std::path::Path::new(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io_err("create_dir_all", e))?;
        }
        if std::fs::symlink_metadata(path).is_ok() {
            // Only remove a stale socket. Never delete a regular file or
            // symlink; a live socket is left in place so bind reports in use.
            let is_socket = std::fs::symlink_metadata(path)
                .map(|m| {
                    use std::os::unix::fs::FileTypeExt;
                    m.file_type().is_socket()
                })
                .unwrap_or(false);
            if !is_socket {
                return Err(TransportError::Io {
                    op: "bind(unix socket path not a socket)",
                    code: libc::EADDRINUSE,
                });
            }
            match UnixStream::connect(path) {
                Ok(_) => {
                    return Err(TransportError::Io {
                        op: "bind(unix socket already in use)",
                        code: libc::EADDRINUSE,
                    });
                }
                Err(_) => {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        let listener = UnixListener::bind(path).map_err(|e| io_err("bind", e))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| io_err("chmod(socket)", e))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| io_err("set_nonblocking", e))?;
        Ok(Self {
            listener,
            name: name.to_string(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn accept(&self, cancel: &AtomicBool) -> Result<PipeConnection, TransportError> {
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => return PipeConnection::configure(stream),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(TransportError::TimedOut);
                    }
                    std::thread::sleep(ACCEPT_POLL);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(io_err("accept", error)),
            }
        }
    }

    /// Accepted connections own their stream; the listener remains reusable.
    pub fn disconnect(&self) {}
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.name);
    }
}

/// Connect to a Unix-domain core endpoint.
pub fn connect_client(name: &str) -> Result<PipeConnection, TransportError> {
    let stream = UnixStream::connect(name).map_err(|e| io_err("connect", e))?;
    PipeConnection::configure(stream)
}
