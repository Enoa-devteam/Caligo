//! Audited in-container reverse proxy for published browser access.
//!
//! Management HTTP stays loopback-only. Docker maps a host loopback port to
//! this proxy's container port. The proxy only accepts requests addressed to
//! an explicit loopback public authority, rejects cross-origin/same-site
//! metadata and cross-origin Origin values, then rewrites Host/Origin to the
//! loopback management listener. It never accepts a non-loopback upstream and
//! never logs request headers, credentials or query data.

use crate::http::{
    failure_body, is_json_content_type, read_request, write_response, Head, HttpResult, MAX_BODY,
};
use std::io::{self, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_WORKERS: usize = 8;

pub struct ProxyConfig {
    pub listen: SocketAddr,
    pub upstream: SocketAddr,
    pub public_authority: String,
}

pub struct ProxyServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    runner: Option<JoinHandle<io::Result<()>>>,
}

struct Context {
    upstream: SocketAddr,
    public_authority: String,
    public_origin: String,
    upstream_authority: String,
    upstream_origin: String,
    stop: Arc<AtomicBool>,
}

impl ProxyServer {
    pub fn start(config: ProxyConfig) -> io::Result<Self> {
        if !config.upstream.ip().is_loopback() || config.upstream.port() == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "proxy upstream must be a loopback listener",
            ));
        }
        let authority: SocketAddr = config.public_authority.parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "public authority must be loopback ip:port",
            )
        })?;
        if !authority.ip().is_loopback() || authority.to_string() != config.public_authority {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "public authority must be canonical loopback ip:port",
            ));
        }
        let listener = TcpListener::bind(config.listen)?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let context = Arc::new(Context {
            upstream: config.upstream,
            public_authority: config.public_authority.clone(),
            public_origin: format!("http://{}", config.public_authority),
            upstream_authority: config.upstream.to_string(),
            upstream_origin: format!("http://{}", config.upstream),
            stop: Arc::clone(&stop),
        });
        let runner = thread::Builder::new()
            .name("caligo-linux-proxy".into())
            .spawn(move || serve(listener, context))?;
        Ok(Self {
            address,
            stop,
            runner: Some(runner),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }

    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    pub fn shutdown(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::Release);
        if let Some(runner) = self.runner.take() {
            runner
                .join()
                .map_err(|_| io::Error::other("proxy listener panicked"))??;
        }
        Ok(())
    }
}

impl Drop for ProxyServer {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn serve(listener: TcpListener, context: Arc<Context>) -> io::Result<()> {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    let mut result = Ok(());
    while !context.stop.load(Ordering::Acquire) {
        let mut index = 0;
        while index < workers.len() {
            if workers[index].is_finished() {
                let _ = workers.swap_remove(index).join();
            } else {
                index += 1;
            }
        }
        match listener.accept() {
            Ok((mut stream, _peer)) => {
                let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
                if workers.len() >= MAX_WORKERS {
                    let _ = stream.set_nonblocking(true);
                    let _ = write_response(
                        &mut stream,
                        503,
                        "application/json; charset=utf-8",
                        &failure_body("proxy busy"),
                        "",
                    );
                    continue;
                }
                let worker_context = Arc::clone(&context);
                match thread::Builder::new()
                    .name("caligo-linux-proxy-request".into())
                    .spawn(move || {
                        let _ = handle(&mut stream, &worker_context);
                    }) {
                    Ok(worker) => workers.push(worker),
                    Err(error) => {
                        result = Err(error);
                        break;
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }
    context.stop.store(true, Ordering::Release);
    for worker in workers {
        let _ = worker.join();
    }
    result
}

fn handle(stream: &mut TcpStream, context: &Context) -> io::Result<()> {
    let (head, body) = match read_request(stream, &context.stop) {
        Ok(request) => request,
        Err((code, message)) => {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let _ = write_response(
                stream,
                code,
                "application/json; charset=utf-8",
                &failure_body(message),
                "",
            );
            return Ok(());
        }
    };
    if let Err((code, message)) = validate(&head, context) {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let _ = write_response(
            stream,
            code,
            "application/json; charset=utf-8",
            &failure_body(message),
            "",
        );
        return Ok(());
    }
    if forward(stream, &head, &body, context).is_err() {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let _ = write_response(
            stream,
            502,
            "application/json; charset=utf-8",
            &failure_body("upstream unavailable"),
            "",
        );
    }
    Ok(())
}

fn validate(head: &Head, context: &Context) -> HttpResult<()> {
    if head.headers.get("host").map(String::as_str) != Some(context.public_authority.as_str()) {
        return Err((403, "unexpected proxy host"));
    }
    if head
        .headers
        .get("origin")
        .is_some_and(|origin| origin != &context.public_origin)
        || head
            .headers
            .get("sec-fetch-site")
            .is_some_and(|site| !matches!(site.as_str(), "same-origin" | "none"))
    {
        return Err((403, "cross-origin proxy request rejected"));
    }
    let writing = matches!(head.method.as_str(), "PUT" | "POST");
    if writing {
        if !head.headers.contains_key("content-length") {
            return Err((411, "content length required"));
        }
        if !is_json_content_type(head) {
            return Err((415, "application/json required"));
        }
    } else if head.length != 0 {
        return Err((400, "read request must have no body"));
    }
    if head.length > MAX_BODY {
        return Err((413, "body too large"));
    }
    Ok(())
}

fn forward(stream: &mut TcpStream, head: &Head, body: &[u8], context: &Context) -> io::Result<()> {
    let mut target = TcpStream::connect_timeout(&context.upstream, Duration::from_secs(2))?;
    target.set_read_timeout(Some(Duration::from_millis(250)))?;
    target.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut request = String::new();
    request.push_str(&format!("{} {} HTTP/1.1\r\n", head.method, head.path));
    for (name, value) in &head.headers {
        if matches!(
            name.as_str(),
            "host"
                | "origin"
                | "connection"
                | "keep-alive"
                | "proxy-connection"
                | "transfer-encoding"
                | "te"
                | "trailer"
                | "upgrade"
        ) {
            continue;
        }
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str(&format!("Host: {}\r\n", context.upstream_authority));
    if head.headers.contains_key("origin") {
        request.push_str(&format!("Origin: {}\r\n", context.upstream_origin));
    }
    request.push_str("Connection: close\r\n\r\n");
    if crate::http::write_all_deadline(&mut target, request.as_bytes(), Duration::from_secs(2)).is_err()
        || (!body.is_empty()
            && crate::http::write_all_deadline(&mut target, body, Duration::from_secs(2)).is_err())
    {
        return Err(io::Error::other("upstream write failed"));
    }
    let mut response = Vec::new();
    let mut block = [0u8; 4096];
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "upstream response deadline",
            ));
        }
        match target.read(&mut block) {
            Ok(0) => break,
            Ok(count) => {
                if response.len() + count > crate::http::MAX_RESPONSE {
                    return Err(io::Error::other("upstream response too large"));
                }
                response.extend_from_slice(&block[..count]);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    // Relay the bounded upstream response verbatim (upstream already sets
    // no-store/CSP headers).
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    crate::http::write_all_deadline(stream, &response, Duration::from_secs(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LinuxConfig, prepare_root};
    use crate::control::{AgentControl, ControlPlane, VerifyReply, VerifyStatus};
    use crate::management::{ManagementConfig, ManagementHttpServer};
    use std::path::PathBuf;

    struct Fake;
    impl AgentControl for Fake {
        fn refresh(&self) -> Result<bool, &'static str> { Ok(true) }
        fn verify(&self) -> Result<VerifyReply, &'static str> {
            Ok(VerifyReply { status: VerifyStatus::Verified, nickname: Some("n".into()), reason: None })
        }
        fn rebind(&self) -> Result<u64, &'static str> { Ok(2) }
        fn stop(&self) -> Result<(), &'static str> { Ok(()) }
        fn close(&self) {}
    }

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caligo-linux-proxy-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        prepare_root(&dir).unwrap();
        dir
    }

    fn raw(stream: &mut TcpStream, request: &str) -> String {
        use std::io::Write;
        stream.write_all(request.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn proxy_rejects_non_loopback_upstream_and_public_authority() {
        let err = ProxyServer::start(ProxyConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            upstream: "192.0.2.1:57601".parse().unwrap(),
            public_authority: "127.0.0.1:57600".into(),
        });
        assert!(err.is_err());
        let err = ProxyServer::start(ProxyConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            upstream: "127.0.0.1:57601".parse().unwrap(),
            public_authority: "0.0.0.0:57600".into(),
        });
        assert!(err.is_err());
    }

    #[test]
    fn proxy_rewrites_allowed_host_and_blocks_cross_origin_and_missing_auth() {
        let root = temp_root("forward");
        let token = "a".repeat(64);
        let control = ControlPlane::new(
            &root,
            LinuxConfig { version: 1, account: "1694717255".into() },
            token.clone(),
            "b".repeat(64),
        )
        .unwrap();
        control.register_agent(crate::control::AgentHello { pid: 1, qq_version: None, admission: None }, Arc::new(Fake));
        let mut management = ManagementHttpServer::start(
            ManagementConfig { bind: "127.0.0.1:0".parse().unwrap(), bearer_token: token.clone() },
            Arc::clone(&control),
        )
        .unwrap();
        let proxy_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        drop(proxy_listener);
        let mut proxy = ProxyServer::start(ProxyConfig {
            listen: proxy_addr,
            upstream: management.local_addr(),
            public_authority: proxy_addr.to_string(),
        })
        .unwrap();
        let authority = proxy_addr.to_string();
        let origin = format!("http://{authority}");
        let connect = || TcpStream::connect(proxy_addr).unwrap();

        // GET / is static HTML and carried through the rewritten Host.
        let response = raw(
            &mut connect(),
            &format!("GET / HTTP/1.1\r\nHost: {authority}\r\n\r\n"),
        );
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");

        // Management bearer is still enforced upstream.
        let response = raw(
            &mut connect(),
            &format!("GET /v1/overview HTTP/1.1\r\nHost: {authority}\r\n\r\n"),
        );
        assert!(response.starts_with("HTTP/1.1 401 Unauthorized"), "{response}");

        let response = raw(
            &mut connect(),
            &format!(
                "GET /v1/overview HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\nOrigin: {origin}\r\nSec-Fetch-Site: same-origin\r\n\r\n"
            ),
        );
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.contains("\"loopback_only\":true"), "{response}");
        assert!(response.contains("Content-Security-Policy:"), "{response}");
        assert!(response.contains("Cache-Control: no-store"), "{response}");
        assert!(!response.contains(&token));

        // Host/Origin/Sec-Fetch-Site/Content-Type/body boundaries stay closed.
        for request in [
            format!("GET /v1/overview HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer {token}\r\n\r\n"),
            format!("GET /v1/overview HTTP/1.1\r\nHost: {authority}\r\nOrigin: https://evil.example\r\nAuthorization: Bearer {token}\r\n\r\n"),
            format!("GET /v1/overview HTTP/1.1\r\nHost: {authority}\r\nSec-Fetch-Site: cross-site\r\nAuthorization: Bearer {token}\r\n\r\n"),
            format!("POST /v1/accounts/1694717255/login-refresh HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{{}}"),
            format!("GET /v1/overview HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\nContent-Length: 1\r\n\r\nx"),
        ] {
            let response = raw(&mut connect(), &request);
            assert!(response.starts_with("HTTP/1.1 403") || response.starts_with("HTTP/1.1 415") || response.starts_with("HTTP/1.1 400"), "{request} -> {response}");
        }

        // Valid POST forwards JSON body.
        let response = raw(
            &mut connect(),
            &format!(
                "POST /v1/accounts/1694717255/login-refresh HTTP/1.1\r\nHost: {authority}\r\nOrigin: {origin}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
        );
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.contains("refresh_requested"), "{response}");
        assert!(!response.contains("qr_png_base64"));

        proxy.shutdown().unwrap();
        management.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn proxy_rejects_oversized_request_headers_and_body() {
        let root = temp_root("bounds");
        let token = "a".repeat(64);
        let control = ControlPlane::new(
            &root,
            LinuxConfig { version: 1, account: "1694717255".into() },
            token.clone(),
            "b".repeat(64),
        )
        .unwrap();
        let mut management = ManagementHttpServer::start(
            ManagementConfig { bind: "127.0.0.1:0".parse().unwrap(), bearer_token: token },
            Arc::clone(&control),
        )
        .unwrap();
        let proxy_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        drop(proxy_listener);
        let mut proxy = ProxyServer::start(ProxyConfig {
            listen: proxy_addr,
            upstream: management.local_addr(),
            public_authority: proxy_addr.to_string(),
        })
        .unwrap();
        let authority = proxy_addr.to_string();
        let response = raw(
            &mut TcpStream::connect(proxy_addr).unwrap(),
            &format!("POST /v1/accounts/1694717255/login-refresh HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", MAX_BODY + 1),
        );
        assert!(response.starts_with("HTTP/1.1 413"), "{response}");
        proxy.shutdown().unwrap();
        management.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
