//! Loopback-only management HTTP/UI for the Linux P2 login control plane.
//!
//! Security contract mirrors the Windows management listener: exact Host,
//! same-origin Origin, same-site fetch metadata rejection, Bearer credential
//! for every `/v1/*` request, bounded single-request HTTP/1.1 parsing, same CSP
//! (`img-src data:` only for the QR), no-store and no CORS. Non-loopback binds
//! are rejected; container browser access uses the audited reverse proxy.

use crate::config::valid_account;
use crate::control::ControlPlane;
use crate::http::{
    equal_token, failure_body, is_json_content_type, read_request, reason_phrase, write_response,
    Head, HttpResult, CSP,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_WORKERS: usize = 8;
const IO_SLICE: Duration = Duration::from_millis(100);

pub struct ManagementConfig {
    pub bind: SocketAddr,
    pub bearer_token: String,
}

struct Context {
    control: Arc<ControlPlane>,
    stop: Arc<AtomicBool>,
    token: String,
    authority: String,
    origin: String,
    port: u16,
    started: Instant,
}

pub struct ManagementHttpServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    runner: Option<JoinHandle<io::Result<()>>>,
}

impl ManagementHttpServer {
    pub fn start(config: ManagementConfig, control: Arc<ControlPlane>) -> io::Result<Self> {
        if !config.bind.ip().is_loopback()
            || config.bearer_token.len() != 64
            || !config.bearer_token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "management requires loopback and a 64-hex private credential",
            ));
        }
        let listener = TcpListener::bind(config.bind)?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let context = Arc::new(Context {
            control,
            stop: Arc::clone(&stop),
            token: config.bearer_token,
            authority: address.to_string(),
            origin: format!("http://{address}"),
            port: address.port(),
            started: Instant::now(),
        });
        let runner = thread::Builder::new()
            .name("caligo-linux-management".into())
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
                .map_err(|_| io::Error::other("management listener panicked"))??;
        }
        Ok(())
    }
}

impl Drop for ManagementHttpServer {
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
            Ok((mut stream, peer)) => {
                if !peer.ip().is_loopback() {
                    continue;
                }
                let _ = stream.set_write_timeout(Some(IO_SLICE));
                if workers.len() >= MAX_WORKERS {
                    let _ = stream.set_nonblocking(true);
                    let _ = write_response(
                        &mut stream,
                        503,
                        "application/json; charset=utf-8",
                        &failure_body("management busy"),
                        "",
                    );
                    continue;
                }
                let worker_context = Arc::clone(&context);
                match thread::Builder::new()
                    .name("caligo-linux-management-request".into())
                    .spawn(move || {
                        let response = handle(&mut stream, &worker_context)
                            .unwrap_or_else(|(code, message)| failure(code, message));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        let _ = reply(&mut stream, response);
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

fn handle(stream: &mut TcpStream, context: &Context) -> HttpResult<Response> {
    let (head, body) = read_request(stream, &context.stop)?;
    if head.headers.get("host") != Some(&context.authority) {
        return Err((403, "unexpected management host"));
    }
    if head
        .headers
        .get("origin")
        .is_some_and(|origin| origin != &context.origin)
        || head
            .headers
            .get("sec-fetch-site")
            .is_some_and(|site| !matches!(site.as_str(), "same-origin" | "none"))
    {
        return Err((403, "cross-origin management request rejected"));
    }
    let homepage = head.method == "GET" && head.path == "/";
    let asset = if head.method == "GET" {
        crate::ui::asset(&head.path)
    } else {
        None
    };
    if !homepage && asset.is_none() {
        let supplied = head
            .headers
            .get("authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or("");
        if !equal_token(supplied, &context.token) {
            return Err((401, "manager credential required"));
        }
    }
    let writing = matches!(head.method.as_str(), "PUT" | "POST");
    if writing {
        if !head.headers.contains_key("content-length") {
            return Err((411, "content length required"));
        }
        if !is_json_content_type(&head) {
            return Err((415, "application/json required"));
        }
    } else if head.length != 0 {
        return Err((400, "read request must have no body"));
    }
    if homepage {
        return Ok(Response {
            code: 200,
            mime: "text/html; charset=utf-8",
            body: crate::ui::index().to_string(),
        });
    }
    if let Some(asset) = asset {
        return Ok(Response {
            code: 200,
            mime: asset.mime,
            body: asset.body.to_string(),
        });
    }
    route(&head, &body, context)
}

fn route(head: &Head, body: &[u8], context: &Context) -> HttpResult<Response> {
    let control = &context.control;
    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/v1/overview") => {
            if head.length != 0 {
                return Err((400, "read request must have no body"));
            }
            let mut value = control.overview_value();
            if let Some(server) = value.get_mut("server").and_then(Value::as_object_mut) {
                server.insert("management_uptime_ms".into(), json!(context.started.elapsed().as_millis() as u64));
                server.insert("management_port".into(), json!(context.port));
            }
            return Ok(success(value));
        }
        ("GET", "/v1/accounts") => {
            return Ok(success(json!({"accounts": [control.account_view_value()]})));
        }
        ("POST", "/v1/shutdown") => {
            empty_body(body)?;
            control.shutdown();
            context.stop.store(true, Ordering::Release);
            return Ok(success(json!({"status": "stopping"})));
        }
        _ => {}
    }
    let Some(rest) = head.path.strip_prefix("/v1/accounts/") else {
        return Err((404, "management route not found"));
    };
    let mut parts = rest.split('/');
    let account_segment = parts.next().unwrap_or("");
    if account_segment.is_empty() {
        return Err((404, "management route not found"));
    }
    if !valid_account(account_segment) {
        return Err((400, "invalid account id"));
    }
    if account_segment != control.account() {
        return Err((404, "account not configured"));
    }
    let account = control.account().to_string();
    let operations: Vec<&str> = parts.collect();
    match (head.method.as_str(), operations.as_slice()) {
        ("GET", []) => Ok(success(json!({
            "account": control.account_view_value(),
            "spec": {"account": account, "linux_p2": true, "message_bridge": false},
        }))),
        ("GET", ["login"]) => {
            if head.length != 0 {
                return Err((400, "read request must have no body"));
            }
            Ok(success(control.login_full_value()))
        }
        ("POST", ["login-refresh"]) => {
            empty_body(body)?;
            let login = control.refresh_qr().map_err(|error| (409, error))?;
            Ok(success(json!({
                "account": account,
                "status": "refresh_requested",
                "login": login,
            })))
        }
        ("POST", ["verify-login"]) => {
            empty_body(body)?;
            let result = control.verify_login().map_err(|error| (409, error))?;
            let full = control.login_full_value();
            Ok(success(json!({
                "account": account,
                "connection_id": full["connection_id"],
                "verified": true,
                "nickname": result["nickname"],
                "verification_detail": "verified",
            })))
        }
        ("POST", ["rebind"]) => {
            empty_body(body)?;
            let login = control.rebind().map_err(|error| (409, error))?;
            Ok(success(json!({
                "account": account,
                "status": "rebind_requested",
                "login": login,
            })))
        }
        _ => Err((405, "method not allowed for management resource")),
    }
}

fn empty_body(body: &[u8]) -> HttpResult<()> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    let _: Empty = serde_json::from_slice(body)
        .map_err(|_| (400, "lifecycle body must be an empty JSON object"))?;
    Ok(())
}

struct Response {
    code: u16,
    mime: &'static str,
    body: String,
}

fn success(value: Value) -> Response {
    Response {
        code: 200,
        mime: "application/json; charset=utf-8",
        body: value.to_string(),
    }
}

fn failure(code: u16, message: &str) -> Response {
    Response {
        code,
        mime: "application/json; charset=utf-8",
        body: failure_body(message),
    }
}

fn reply(stream: &mut TcpStream, response: Response) -> io::Result<()> {
    let challenge = if response.code == 401 {
        "WWW-Authenticate: Bearer\r\n"
    } else {
        ""
    };
    let bytes = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Resource-Policy: same-origin\r\nContent-Security-Policy: {}\r\n{}\r\n{}",
        response.code,
        reason_phrase(response.code),
        response.mime,
        response.body.len(),
        CSP,
        challenge,
        response.body
    );
    crate::http::write_all_deadline(stream, bytes.as_bytes(), Duration::from_secs(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{prepare_root, LinuxConfig};
    use crate::control::{AgentControl, AgentHello, VerifyReply, VerifyStatus};
    use caligo_model::login::{LoginDetail, LoginPhase, LoginStateSnapshot};
    use std::io::{Read, Write};
    use std::path::PathBuf;

    const QR: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==";
    const TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    struct Fake {
        refresh_ok: bool,
        verify_status: VerifyStatus,
    }
    impl AgentControl for Fake {
        fn refresh(&self) -> Result<bool, &'static str> { Ok(self.refresh_ok) }
        fn verify(&self) -> Result<VerifyReply, &'static str> {
            Ok(VerifyReply {
                status: self.verify_status,
                nickname: Some("测试".into()),
                reason: None,
            })
        }
        fn rebind(&self) -> Result<u64, &'static str> { Ok(2) }
        fn stop(&self) -> Result<(), &'static str> { Ok(()) }
        fn close(&self) {}
    }

    struct Lab {
        root: PathBuf,
        control: Arc<ControlPlane>,
        server: ManagementHttpServer,
        address: String,
        origin: String,
        token: String,
    }

    impl Lab {
        fn new(name: &str, fake: Fake) -> Self {
            let root = std::env::temp_dir().join(format!(
                "caligo-linux-mgmt-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&root);
            prepare_root(&root).unwrap();
            let control = ControlPlane::new(
                &root,
                LinuxConfig { version: 1, account: "1694717255".into() },
                TOKEN.into(),
                "b".repeat(64),
            )
            .unwrap();
            control.register_agent(AgentHello { pid: 42, qq_version: Some("3.2.36-55723".into()), admission: None }, Arc::new(fake));
            let server = ManagementHttpServer::start(
                ManagementConfig { bind: "127.0.0.1:0".parse().unwrap(), bearer_token: TOKEN.into() },
                Arc::clone(&control),
            )
            .unwrap();
            let address = server.local_addr().to_string();
            let origin = format!("http://{address}");
            Self { root, control, server, address, origin, token: TOKEN.into() }
        }

        fn raw(&self, request: &str) -> (u16, String, String) {
            let mut stream = TcpStream::connect(self.server.local_addr()).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            stream.write_all(request.as_bytes()).unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            let status = response
                .split_whitespace()
                .nth(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let (headers, body) = response
                .split_once("\r\n\r\n")
                .map(|(head, body)| (head.to_string(), body.to_string()))
                .unwrap_or((response.clone(), String::new()));
            (status, headers, body)
        }

        fn api(&self, method: &str, path: &str, body: Option<&str>) -> (u16, String, String) {
            let payload = body.unwrap_or("");
            let mut extra = String::new();
            if body.is_some() {
                extra.push_str(&format!(
                    "Content-Type: application/json\r\nContent-Length: {}\r\n",
                    payload.len()
                ));
            }
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n{extra}\r\n{payload}",
                self.address, self.token
            );
            self.raw(&request)
        }

        fn snapshot_state(&self, revision: u64, phase: LoginPhase, detail: Option<LoginDetail>, qr: Option<&str>) {
            let generation = 1;
            self.control
                .apply_agent_state(
                    generation,
                    1,
                    LoginStateSnapshot {
                        revision,
                        phase,
                        detail,
                        qr_png_base64: qr.map(str::to_owned),
                    },
                )
                .unwrap();
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn management_contract_enforces_auth_host_origin_csp_and_static_whitelist() {
        let lab = Lab::new("contract", Fake { refresh_ok: true, verify_status: VerifyStatus::Verified });
        // Static page and assets need no bearer.
        let (status, headers, html) = lab.raw(&format!(
            "GET / HTTP/1.1\r\nHost: {}\r\n\r\n",
            lab.address
        ));
        assert_eq!(status, 200);
        assert!(headers.contains("Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src data:; connect-src 'self'"));
        assert!(headers.contains("Cache-Control: no-store"));
        assert!(headers.contains("X-Frame-Options: DENY"));
        assert!(html.contains("/assets/app.js"));
        assert!(!html.contains("http://") && !html.contains("https://"));
        let (status, _, js) = lab.raw(&format!(
            "GET /assets/app.js HTTP/1.1\r\nHost: {}\r\n\r\n",
            lab.address
        ));
        assert_eq!(status, 200);
        assert!(!js.contains("localStorage"));
        assert!(!js.contains("sessionStorage"));
        assert!(!js.contains("innerHTML"));
        assert!(!js.contains("eval("));
        let (status, _, css) = lab.raw(&format!(
            "GET /assets/app.css HTTP/1.1\r\nHost: {}\r\n\r\n",
            lab.address
        ));
        assert_eq!(status, 200);
        assert!(!css.contains("@import") && !css.contains("url("));
        assert!(css.contains("[hidden] { display: none !important; }"));

        // Auth, Host, Origin, same-site and body boundaries.
        assert_eq!(lab.raw(&format!("GET /v1/overview HTTP/1.1\r\nHost: {}\r\n\r\n", lab.address)).0, 401);
        let (status, headers, _) = lab.raw(&format!("GET /v1/overview HTTP/1.1\r\nHost: {}\r\n\r\n", lab.address));
        assert_eq!(status, 401);
        assert!(headers.contains("WWW-Authenticate: Bearer"));
        assert_eq!(lab.api("GET", "/v1/overview", None).0, 200);
        assert_eq!(lab.raw(&format!("GET /v1/overview HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer {}\r\n\r\n", lab.token)).0, 403);
        assert_eq!(lab.raw(&format!("GET /v1/overview HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nOrigin: https://evil.example\r\n\r\n", lab.address, lab.token)).0, 403);
        assert_eq!(lab.raw(&format!("GET /v1/overview HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nOrigin: {}\r\n\r\n", lab.address, lab.token, lab.origin)).0, 200);
        assert_eq!(lab.raw(&format!("GET /v1/overview HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nSec-Fetch-Site: cross-site\r\n\r\n", lab.address, lab.token)).0, 403);
        assert_eq!(lab.raw(&format!("POST /v1/shutdown HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{{}}", lab.address, lab.token)).0, 415);
        assert_eq!(lab.raw(&format!("PUT /v1/config HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\n\r\n", lab.address, lab.token)).0, 411);
        assert_eq!(lab.raw(&format!("GET /v1/overview HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n", lab.address, lab.token)).0, 400);
        assert_eq!(lab.raw(&format!("GET /v1/overview HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nTransfer-Encoding: chunked\r\n\r\n", lab.address, lab.token)).0, 400);
        assert_eq!(lab.raw(&format!("GET /assets/js/missing.js HTTP/1.1\r\nHost: {}\r\n\r\n", lab.address)).0, 401);
        assert_eq!(lab.api("GET", "/v1/unknown", None).0, 404);
        assert_eq!(lab.api("GET", "/v1/accounts/999999/login", None).0, 404);
        assert_eq!(lab.api("GET", "/v1/accounts/not-a-uin/login", None).0, 400);
        assert_eq!(lab.api("GET", "/v1/accounts/1694717255/login", None).0, 200);
        // No QR or bearer token leaks in the overview response.
        let (_, _, overview) = lab.api("GET", "/v1/overview", None);
        assert!(!overview.contains(TOKEN));
        assert!(!overview.contains("qr_png_base64"));
        assert!(overview.contains("\"message_bridge\":false"));
    }

    #[test]
    fn login_endpoint_returns_qr_only_while_pending_and_clears_it_on_terminal_phases() {
        let lab = Lab::new("qr", Fake { refresh_ok: true, verify_status: VerifyStatus::Verified });
        lab.snapshot_state(2, LoginPhase::WaitingQr, None, Some(QR));
        let (status, headers, body) = lab.api("GET", "/v1/accounts/1694717255/login", None);
        assert_eq!(status, 200);
        assert!(headers.contains("Cache-Control: no-store"));
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["login"]["phase"], "waiting_qr");
        assert_eq!(value["login"]["qr_png_base64"], QR);
        let (_, _, summary) = lab.api("GET", "/v1/overview", None);
        let (_, _, accounts) = lab.api("GET", "/v1/accounts", None);
        let (_, _, detail) = lab.api("GET", "/v1/accounts/1694717255", None);
        for text in [summary, accounts, detail] {
            assert!(!text.contains(QR));
            assert!(!text.contains("qr_png_base64"));
        }
        // Refresh is explicit and once per cooldown.
        assert_eq!(lab.api("POST", "/v1/accounts/1694717255/login-refresh", Some("{}")).0, 200);
        assert_eq!(lab.api("POST", "/v1/accounts/1694717255/login-refresh", Some("{}")).0, 409);
        assert_eq!(lab.api("POST", "/v1/accounts/1694717255/login-refresh", Some("{\"extra\":1}")).0, 400);
        lab.snapshot_state(3, LoginPhase::Scanned, None, Some(QR));
        let (_, _, body) = lab.api("GET", "/v1/accounts/1694717255/login", None);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["login"]["phase"], "scanned");
        assert_eq!(value["login"]["qr_png_base64"], QR);
        lab.snapshot_state(4, LoginPhase::Expired, Some(LoginDetail::QrExpired), None);
        let (_, _, body) = lab.api("GET", "/v1/accounts/1694717255/login", None);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["login"]["phase"], "expired");
        assert_eq!(value["login"]["need_relogin"], true);
        assert!(value["login"]["qr_png_base64"].is_null());
        let journal = std::fs::read_to_string(lab.root.join("journal").join("login-events.jsonl")).unwrap();
        assert!(!journal.contains(QR));
    }

    #[test]
    fn binding_verify_rebind_and_mismatch_boundaries_are_explicit() {
        let lab = Lab::new("bind", Fake { refresh_ok: true, verify_status: VerifyStatus::Verified });
        // Mismatch before login must not bind or verify.
        lab.snapshot_state(2, LoginPhase::Failed, Some(LoginDetail::AccountMismatch), None);
        let (_, _, body) = lab.api("GET", "/v1/accounts/1694717255/login", None);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["login"]["bound"], false);
        assert_eq!(value["login"]["verified"], false);
        assert_eq!(value["login"]["detail"], "account_mismatch");
        assert_eq!(lab.api("POST", "/v1/accounts/1694717255/verify-login", Some("{}")).0, 409);

        // Confirmed binds; verify-login records the LoginInfo result.
        lab.snapshot_state(3, LoginPhase::Confirmed, None, None);
        let (_, _, body) = lab.api("GET", "/v1/accounts/1694717255/login", None);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["login"]["bound"], true);
        assert_eq!(value["login"]["verified"], false);
        let (status, _, body) = lab.api("POST", "/v1/accounts/1694717255/verify-login", Some("{}"));
        assert_eq!(status, 200);
        let verified: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(verified["verified"], true);
        assert_eq!(verified["nickname"], "测试");
        let (_, _, body) = lab.api("GET", "/v1/accounts/1694717255/login", None);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["login"]["verified"], true);
        assert_eq!(value["login"]["verified_nickname"], "测试");
        assert!(!body.contains(QR));

        // Rebind revokes the binding and resets to connecting; epoch 2 accepted.
        let (status, _, body) = lab.api("POST", "/v1/accounts/1694717255/rebind", Some("{}"));
        assert_eq!(status, 200);
        let rebind: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(rebind["status"], "rebind_requested");
        let (_, _, body) = lab.api("GET", "/v1/accounts/1694717255/login", None);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["login"]["phase"], "connecting");
        assert_eq!(value["login"]["bound"], false);
        assert_eq!(value["login"]["verified"], false);
        assert_eq!(lab.control.apply_agent_state(
            1,
            2,
            LoginStateSnapshot { revision: 1, phase: LoginPhase::Connecting, detail: None, qr_png_base64: None },
        ), Ok(()));

        // Disconnect revokes and clears any QR.
        lab.snapshot_state(2, LoginPhase::WaitingQr, None, Some(QR));
        lab.control.agent_disconnected(1);
        let (_, _, body) = lab.api("GET", "/v1/accounts/1694717255/login", None);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["login"]["phase"], "offline");
        assert_eq!(value["login"]["bound"], false);
        assert_eq!(value["login"]["verified"], false);
        assert_eq!(value["login"]["need_relogin"], true);
        assert!(value["login"]["qr_png_base64"].is_null());
    }

    #[test]
    fn shutdown_stops_server_and_leaves_no_qr_in_journal_or_config() {
        let lab = Lab::new("shutdown", Fake { refresh_ok: true, verify_status: VerifyStatus::Verified });
        lab.snapshot_state(2, LoginPhase::WaitingQr, None, Some(QR));
        let (status, _, body) = lab.api("POST", "/v1/shutdown", Some("{}"));
        assert_eq!(status, 200);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["status"], "stopping");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !lab.server.stop_flag().load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let journal = std::fs::read_to_string(lab.root.join("journal").join("login-events.jsonl")).unwrap();
        assert!(journal.contains("\"event\":\"manager_stop\""));
        assert!(!journal.contains(QR));
        let _ = &lab.control;
    }
}
