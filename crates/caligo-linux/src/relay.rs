//! Bounded raw TCP relay for container-published OneBot listeners.
//!
//! The OneBot components themselves bind loopback only. Docker publishes the
//! container side on host 127.0.0.1; this relay forwards an explicit container
//! public bind (normally 0.0.0.0 inside the isolated container) to that
//! loopback listener. Authentication remains in the OneBot component (Bearer
//! token); the relay does not parse or modify protocol bytes.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_ACTIVE: usize = 32;

pub struct RelayServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    runner: Option<JoinHandle<()>>,
}

impl RelayServer {
    pub fn start(listen: SocketAddr, upstream: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind(listen)?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_runner = Arc::clone(&stop);
        let active = Arc::new(AtomicUsize::new(0));
        let runner = thread::Builder::new()
            .name("caligo-linux-onebot-relay".into())
            .spawn(move || {
                let mut workers: Vec<JoinHandle<()>> = Vec::new();
                while !stop_runner.load(Ordering::Acquire) {
                    let mut retained = Vec::with_capacity(workers.len());
                    for worker in workers.drain(..) {
                        if worker.is_finished() {
                            let _ = worker.join();
                        } else {
                            retained.push(worker);
                        }
                    }
                    workers = retained;
                    match listener.accept() {
                        Ok((client, _)) => {
                            if active.fetch_add(1, Ordering::AcqRel) >= MAX_ACTIVE {
                                active.fetch_sub(1, Ordering::AcqRel);
                                drop(client);
                                continue;
                            }
                            let guard = ActiveGuard(Arc::clone(&active));
                            match thread::Builder::new()
                                .name("caligo-linux-onebot-relay-conn".into())
                                .spawn(move || {
                                    let _guard = guard;
                                    relay_connection(client, upstream);
                                }) {
                                Ok(worker) => workers.push(worker),
                                Err(_) => {
                                    // guard drops, restoring the active count.
                                }
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self {
            address,
            stop,
            runner: Some(runner),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(runner) = self.runner.take() {
            let _ = runner.join();
        }
    }
}

impl Drop for RelayServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct ActiveGuard(Arc<AtomicUsize>);
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn relay_connection(mut client: TcpStream, upstream: SocketAddr) {
    let _ = client.set_nodelay(true);
    let Ok(mut server) = TcpStream::connect_timeout(&upstream, Duration::from_secs(2)) else {
        return;
    };
    let _ = server.set_nodelay(true);
    let (Ok(client_read), Ok(client_write)) = (client.try_clone(), client.try_clone()) else {
        return;
    };
    let (Ok(server_read), Ok(server_write)) = (server.try_clone(), server.try_clone()) else {
        return;
    };
    let client_read_guard = client_read.try_clone().ok();
    let server_write_guard = server_write.try_clone().ok();
    let up = thread::spawn(move || {
        copy_bidirectional(client_read, server_write);
        if let Some(guard) = server_write_guard {
            let _ = guard.shutdown(Shutdown::Both);
        }
    });
    let down = thread::spawn(move || {
        copy_bidirectional(server_read, client_write);
        if let Some(guard) = client_read_guard {
            let _ = guard.shutdown(Shutdown::Both);
        }
    });
    let _ = up.join();
    let _ = down.join();
    let _ = client.shutdown(Shutdown::Both);
    let _ = server.shutdown(Shutdown::Both);
}

fn copy_bidirectional(mut from: TcpStream, mut to: TcpStream) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if to.write_all(&buf[..n]).is_err() {
            break;
        }
    }
    let _ = to.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn relay_forwards_bytes_and_shuts_down() {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_addr = upstream.local_addr().unwrap();
        let upstream_runner = thread::spawn(move || {
            let (mut stream, _) = upstream.accept().unwrap();
            let mut buf = [0u8; 64];
            let n = stream.read(&mut buf).unwrap();
            stream.write_all(b"reply:").unwrap();
            stream.write_all(&buf[..n]).unwrap();
        });
        let mut relay = RelayServer::start("127.0.0.1:0".parse().unwrap(), upstream_addr).unwrap();
        let mut client = TcpStream::connect(relay.local_addr()).unwrap();
        client.write_all(b"ping").unwrap();
        let mut response = [0u8; 10];
        client.read_exact(&mut response).unwrap();
        assert_eq!(&response, b"reply:ping");
        drop(client);
        upstream_runner.join().unwrap();
        relay.shutdown();
    }
}
