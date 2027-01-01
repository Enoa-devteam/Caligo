//! Cross-platform local IPC transport for core sessions.
//!
//! On Windows this is the original named-pipe implementation (DACL current
//! user, PIPE_REJECT_REMOTE_CLIENTS, overlapped I/O). On Unix it is a
//! loopback-only Unix-domain stream socket with 0600 permissions and
//! SO_PEERCRED client PID lookup. The semantic contract is shared:
//! - core is the server; bridge and control each use a distinct endpoint;
//! - endpoints are authenticated by a 32-byte OS-random token delivered via a
//!   private file (never command-line/logs);
//! - reads are cancellable and preserve partially delivered bytes;
//! - a disconnected client never authorizes reuse of an old generation.

#[derive(Debug)]
pub enum TransportError {
    Win32 { op: &'static str, code: u32 },
    Io { op: &'static str, code: i32 },
    TimedOut,
    BrokenPipe,
    Unsupported,
    NameTooLong,
}

impl core::fmt::Display for TransportError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            TransportError::Win32 { op, code } => write!(f, "{op} failed: Win32 error {code}"),
            TransportError::Io { op, code } => write!(f, "{op} failed: OS error {code}"),
            TransportError::TimedOut => write!(f, "io timed out (cancelled)"),
            TransportError::BrokenPipe => write!(f, "pipe broken"),
            TransportError::Unsupported => write!(f, "not supported on this platform"),
            TransportError::NameTooLong => write!(f, "pipe name too long"),
        }
    }
}

impl std::error::Error for TransportError {}

/// Hex encoding of a 32-byte OS-random token.
pub fn token_hex(tok: &[u8; 32]) -> String {
    tok.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{connect_client, generate_token, PipeConnection, PipeServer};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{connect_client, generate_token, PipeConnection, PipeServer};

#[cfg(not(any(windows, unix)))]
mod unsupported;
#[cfg(not(any(windows, unix)))]
pub use unsupported::{connect_client, generate_token, PipeConnection, PipeServer};
