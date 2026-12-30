//! Local management HTTP/UI over the real AccountManager. No QQ attachment.
//! The caller provisions the private manager credential; it is never config data.

use crate::account_console::{
    connection_id, parse_account, query_messages, recent_messages, runtime_snapshot, verify_login,
    MessageQuery, MESSAGE_KINDS, MESSAGE_QUERY_LIMIT,
};
use crate::account_manager::{AccountManager, ManagerConfig};
use crate::onebot::{resolve_action, ActionPermission, ACTION_REGISTRY};
use caligo_model::login::LoginStateSnapshot;
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_HEADER: usize = 16 * 1024;
const MAX_BODY: usize = 256 * 1024;
const MAX_WORKERS: usize = 8;
const READ_DEADLINE: Duration = Duration::from_secs(5);
const IO_SLICE: Duration = Duration::from_millis(100);
const OVERVIEW_RECENT_MESSAGES: usize = 12;
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Supply a 64-hex credential from a separately provisioned private token file.
/// Debug is deliberately not derived: it must not print credentials.
pub struct ManagementHttpConfig {
    pub bind: SocketAddr,
    pub bearer_token: String,
}

#[derive(Clone)]
struct VerifiedLogin {
    connection_id: String,
    nickname: String,
}

struct Context {
    manager: Arc<Mutex<AccountManager>>,
    stop: Arc<AtomicBool>,
    token: String,
    authority: String,
    origin: String,
    port: u16,
    started: Instant,
    started_unix_ms: u64,
    verifications: Mutex<BTreeMap<u64, VerifiedLogin>>,
}

/// Owns only HTTP workers. Stopping this listener does not stop managed accounts.
pub struct ManagementHttpServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    runner: Option<JoinHandle<io::Result<()>>>,
}
impl ManagementHttpServer {
    pub fn start(
        config: ManagementHttpConfig,
        manager: Arc<Mutex<AccountManager>>,
    ) -> io::Result<Self> {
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
            manager,
            stop: Arc::clone(&stop),
            token: config.bearer_token,
            authority: address.to_string(),
            origin: format!("http://{address}"),
            port: address.port(),
            started: Instant::now(),
            started_unix_ms: unix_ms_now(),
            verifications: Mutex::new(BTreeMap::new()),
        });
        let runner = thread::Builder::new()
            .name("caligo-management-http".into())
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

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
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
                    // Overload never blocks the accept loop on a stalled client.
                    let _ = stream.set_nonblocking(true);
                    let _ = reply(&mut stream, &context, failure(503, "management busy"));
                    continue;
                }
                let worker_context = Arc::clone(&context);
                match thread::Builder::new()
                    .name("caligo-management-request".into())
                    .spawn(move || {
                        let response = handle(&mut stream, &worker_context)
                            .unwrap_or_else(|(code, message)| failure(code, message));
                        let _ = stream.set_write_timeout(Some(IO_SLICE));
                        let _ = reply(&mut stream, &worker_context, response);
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

type HttpResult<T> = Result<T, (u16, &'static str)>;
struct Head {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    length: usize,
}
fn parse_head(bytes: &[u8]) -> HttpResult<Head> {
    let text = std::str::from_utf8(bytes).map_err(|_| (400, "invalid HTTP headers"))?;
    let mut lines = text.split("\r\n");
    let line = lines.next().ok_or((400, "missing request line"))?;
    let parts: Vec<_> = line.split(' ').collect();
    if parts.len() != 3
        || parts[2] != "HTTP/1.1"
        || !parts[1].starts_with('/')
        || parts[1].bytes().any(|b| b <= 32 || b >= 127)
        || parts[1].contains(['?', '#', '%', '\\'])
        || !parts[0].bytes().all(|b| b.is_ascii_uppercase())
    {
        return Err((400, "expected an unencoded HTTP/1.1 path without query"));
    }
    let mut headers = BTreeMap::new();
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or((400, "invalid header"))?;
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.bytes().any(|b| b < 32 && b != b'\t' || b == 127)
            || headers
                .insert(name.to_ascii_lowercase(), value.trim().to_string())
                .is_some()
        {
            return Err((400, "invalid or duplicate header"));
        }
    }
    if headers.contains_key("transfer-encoding") || headers.contains_key("expect") {
        return Err((400, "transfer encoding and expect are unsupported"));
    }
    let length = match headers.get("content-length") {
        None => 0,
        Some(value) => {
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err((400, "invalid content length"));
            }
            value
                .parse::<usize>()
                .map_err(|_| (413, "body too large"))?
        }
    };
    if length > MAX_BODY {
        return Err((413, "body too large"));
    }
    Ok(Head {
        method: parts[0].to_string(),
        path: parts[1].to_string(),
        headers,
        length,
    })
}
fn read_more(
    stream: &mut TcpStream,
    bytes: &mut Vec<u8>,
    max: usize,
    context: &Context,
    deadline: Instant,
) -> HttpResult<()> {
    loop {
        if context.stop.load(Ordering::Acquire) {
            return Err((503, "management stopping"));
        }
        if Instant::now() >= deadline {
            return Err((408, "request deadline exceeded"));
        }
        let mut block = [0u8; 4096];
        let remaining = max.saturating_sub(bytes.len()).min(block.len());
        if remaining == 0 {
            return Err((413, "request too large"));
        }
        match stream.read(&mut block[..remaining]) {
            Ok(0) => return Err((400, "incomplete request")),
            Ok(count) => {
                bytes.extend_from_slice(&block[..count]);
                return Ok(());
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err((400, "request read failed")),
        }
    }
}
fn equal_token(actual: &str, expected: &str) -> bool {
    let mut mismatch = actual.len() ^ expected.len();
    for (index, byte) in expected.bytes().enumerate() {
        mismatch |= usize::from(byte ^ actual.as_bytes().get(index).copied().unwrap_or(0));
    }
    mismatch == 0
}
fn handle(stream: &mut TcpStream, context: &Context) -> HttpResult<Response> {
    stream
        .set_read_timeout(Some(IO_SLICE))
        .map_err(|_| (500, "request setup failed"))?;
    let deadline = Instant::now() + READ_DEADLINE;
    let mut bytes = Vec::new();
    let head_end = loop {
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
        if bytes.len() >= MAX_HEADER {
            return Err((431, "headers too large"));
        }
        read_more(stream, &mut bytes, MAX_HEADER, context, deadline)?;
    };
    let head = parse_head(&bytes[..head_end])?;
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
        crate::management_ui::asset(&head.path)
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
        let content_type = head.headers.get("content-type").map(String::as_str);
        if !content_type.is_some_and(|value| {
            value.eq_ignore_ascii_case("application/json")
                || value.eq_ignore_ascii_case("application/json; charset=utf-8")
        }) {
            return Err((415, "application/json required"));
        }
    } else if head.length != 0 {
        return Err((400, "read request must have no body"));
    }
    let expected = head_end + head.length;
    if bytes.len() > expected {
        return Err((400, "pipelining and excess body bytes are unsupported"));
    }
    while bytes.len() < expected {
        read_more(stream, &mut bytes, expected, context, deadline)?;
    }
    if homepage {
        return Ok(Response {
            code: 200,
            mime: "text/html; charset=utf-8",
            body: Cow::Borrowed(crate::management_ui::index()),
        });
    }
    if let Some(asset) = asset {
        return Ok(Response {
            code: 200,
            mime: asset.mime,
            body: Cow::Borrowed(asset.body),
        });
    }
    let manager = loop {
        if context.stop.load(Ordering::Acquire) {
            return Err((503, "management stopping"));
        }
        match context.manager.try_lock() {
            Ok(manager) => {
                if context.stop.load(Ordering::Acquire) {
                    return Err((503, "management stopping"));
                }
                break manager;
            }
            Err(TryLockError::Poisoned(_)) => return Err((500, "manager unavailable")),
            Err(TryLockError::WouldBlock) => {
                if context.stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return Err((503, "manager busy"));
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    };
    route(&head, &bytes[head_end..], manager, context)
}

fn login_summary(snapshot: &LoginStateSnapshot, observed_unix_ms: u64) -> Value {
    json!({
        "phase": snapshot.phase,
        "detail": snapshot.detail,
        "revision": snapshot.revision,
        "observed_unix_ms": observed_unix_ms,
    })
}

fn login_full(snapshot: &LoginStateSnapshot, observed_unix_ms: u64) -> Value {
    json!({
        "phase": snapshot.phase,
        "detail": snapshot.detail,
        "revision": snapshot.revision,
        "qr_png_base64": snapshot.qr_png_base64.clone(),
        "observed_unix_ms": observed_unix_ms,
    })
}

fn verified_for(context: &Context, account: u64, connection: Option<&str>) -> Option<VerifiedLogin> {
    let connection = connection?;
    let verifications = context.verifications.lock().ok()?;
    verifications
        .get(&account)
        .filter(|entry| entry.connection_id == connection)
        .cloned()
}

fn clear_verification(context: &Context, account: u64) {
    if let Ok(mut verifications) = context.verifications.lock() {
        verifications.remove(&account);
    }
}

fn account_view(manager: &AccountManager, account: u64, context: &Context) -> Value {
    let daemon = manager.daemon(account).ok();
    let running = daemon.is_some();
    let runtime = daemon.as_deref().and_then(runtime_snapshot);
    let connection = runtime.as_ref().and_then(|snapshot| snapshot.connection_id.clone());
    let login = daemon
        .as_deref()
        .and_then(|daemon| daemon.login_state())
        .map(|(snapshot, observed)| login_summary(&snapshot, observed));
    let cached_login = daemon
        .as_deref()
        .and_then(|daemon| daemon.cached_login_info())
        .map(|info| {
            json!({
                "user_id": info.user_id,
                "nickname": info.nickname,
                "online": info.online,
                "source": "last_confirmed_cache",
            })
        });
    let verified = verified_for(context, account, connection.as_deref());
    json!({
        "account": account.to_string(),
        "running": running,
        "session_active": connection.is_some(),
        "connection_id": connection,
        "online": null,
        "online_reason": "QQ login not observed",
        "status": if running { "running" } else { "stopped" },
        "phase": runtime.as_ref().map(|snapshot| snapshot.phase.clone()),
        "degraded_reason": runtime.as_ref().and_then(|snapshot| snapshot.degraded_reason.clone()),
        "pending_queries": runtime.as_ref().map(|snapshot| snapshot.pending_queries).unwrap_or(0),
        "pending_events": runtime.as_ref().map(|snapshot| snapshot.pending_events).unwrap_or(0),
        "request_ledger": runtime.as_ref().map(|snapshot| snapshot.request_ledger).unwrap_or(0),
        "login": login,
        "cached_login": cached_login,
        "verified": verified.is_some(),
        "verified_nickname": verified.as_ref().map(|entry| entry.nickname.clone()),
    })
}

fn overview_value(manager: &AccountManager, context: &Context) -> Value {
    let config = manager.config();
    let mut accounts = Vec::with_capacity(config.accounts.len());
    let mut recent = Vec::new();
    let mut running_count = 0usize;
    let mut connected_count = 0usize;
    let mut verified_count = 0usize;
    for spec in &config.accounts {
        let view = account_view(manager, spec.account, context);
        if view["running"].as_bool() == Some(true) {
            running_count += 1;
        }
        if view["session_active"].as_bool() == Some(true) {
            connected_count += 1;
        }
        if view["verified"].as_bool() == Some(true) {
            verified_count += 1;
        }
        accounts.push(view);
        if let Ok(daemon) = manager.daemon(spec.account) {
            if let Ok(rows) = recent_messages(&daemon) {
                for row in rows.into_iter().take(20) {
                    let mut value = serde_json::to_value(row).unwrap_or(Value::Null);
                    if let Some(object) = value.as_object_mut() {
                        object.insert("account".into(), Value::String(spec.account.to_string()));
                    }
                    recent.push(value);
                }
            }
        }
    }
    recent.sort_by(|left, right| {
        let time = right["time"].as_i64().unwrap_or(0).cmp(&left["time"].as_i64().unwrap_or(0));
        time.then_with(|| {
            right["message_id"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&left["message_id"].as_i64().unwrap_or(0))
        })
        .then_with(|| {
            right["account"]
                .as_str()
                .unwrap_or_default()
                .cmp(left["account"].as_str().unwrap_or_default())
        })
    });
    recent.truncate(OVERVIEW_RECENT_MESSAGES);
    json!({
        "server": {
            "name": "Caligo",
            "version": env!("CARGO_PKG_VERSION"),
            "core_build": crate::CORE_BUILD,
            "api_version": 1,
            "started_unix_ms": context.started_unix_ms,
            "uptime_ms": context.started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            "loopback_only": true,
            "account_limit": 128,
        },
        "summary": {
            "accounts": config.accounts.len(),
            "running": running_count,
            "connected": connected_count,
            "verified": verified_count,
        },
        "accounts": accounts,
        "recent_messages": recent,
    })
}

fn normalize_optional(value: Option<String>, max_chars: usize) -> Result<Option<String>, ()> {
    let Some(value) = value else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars || trimmed.len() > max_chars * 4 {
        return Err(());
    }
    Ok(Some(trimmed.to_string()))
}

fn parse_message_query(body: &[u8]) -> HttpResult<MessageQuery> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        limit: Option<usize>,
        before_id: Option<i32>,
        chat_type: Option<String>,
        kind: Option<String>,
        query: Option<String>,
        peer: Option<String>,
    }
    let raw: Request = serde_json::from_slice(body).map_err(|_| (400, "消息查询参数无效"))?;
    let limit = raw.limit.unwrap_or(50);
    if !(1..=MESSAGE_QUERY_LIMIT).contains(&limit) {
        return Err((400, "limit 必须在 1 到 100 之间"));
    }
    if raw.before_id.is_some_and(|id| id <= 0) {
        return Err((400, "before_id 必须为正整数"));
    }
    let chat_type = match raw.chat_type.as_deref() {
        None => None,
        Some("group") => Some("group".to_string()),
        Some("private") => Some("private".to_string()),
        Some(_) => return Err((400, "chat_type 仅支持 group 或 private")),
    };
    let kind = match raw.kind.as_deref() {
        None => None,
        Some(value) if MESSAGE_KINDS.contains(&value) => Some(value.to_string()),
        Some(_) => return Err((400, "不支持的 message kind")),
    };
    let query = normalize_optional(raw.query, 128).map_err(|_| (400, "搜索内容过长"))?;
    let peer = normalize_optional(raw.peer, 96).map_err(|_| (400, "peer 过长"))?;
    Ok(MessageQuery {
        limit,
        before_id: raw.before_id,
        chat_type,
        kind,
        query,
        peer,
    })
}

fn route(
    head: &Head,
    body: &[u8],
    mut manager: MutexGuard<'_, AccountManager>,
    context: &Context,
) -> HttpResult<Response> {
    match (head.method.as_str(), head.path.as_str()) {
        ("POST", "/v1/shutdown") => {
            empty_body(body)?;
            let stopped = manager.shutdown();
            context.stop.store(true, Ordering::Release);
            stopped.map_err(|_| (500, "manager shutdown completed with account errors"))?;
            return Ok(success(json!({"status":"stopped"})));
        }
        ("GET", "/v1/overview") => {
            return Ok(success(overview_value(&manager, context)));
        }
        ("GET", "/v1/accounts") => {
            let accounts: Vec<_> = manager
                .config()
                .accounts
                .iter()
                .map(|spec| account_view(&manager, spec.account, context))
                .collect();
            return Ok(success(json!({"accounts": accounts})));
        }
        ("POST", "/v1/accounts") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Register {
                account: String,
            }
            let form: Register = serde_json::from_slice(body)
                .map_err(|_| (400, "请输入有效的 QQ 账号"))?;
            let account = parse_account(&form.account).ok_or((400, "请输入有效的 QQ 账号"))?;
            if !manager.running_accounts().is_empty() {
                return Err((409, "请先停止正在运行的账号"));
            }
            if manager.config().accounts.iter().any(|spec| spec.account == account) {
                return Err((409, "此 QQ 账号已添加"));
            }
            if manager.config().accounts.len() >= 128 {
                return Err((409, "账号列表已满"));
            }
            manager.register_account(account).map_err(|_| (500, "无法保存账号配置"))?;
            return Ok(success(account_view(&manager, account, context)));
        }
        ("GET", "/v1/config") => return Ok(success(json!(manager.config()))),
        ("PUT", "/v1/config") => {
            if !manager.running_accounts().is_empty() {
                return Err((
                    409,
                    "stop all running accounts before editing configuration",
                ));
            }
            // Deserializing the struct directly rejects unknown and duplicate fields.
            let config: ManagerConfig = serde_json::from_slice(body)
                .map_err(|_| (400, "invalid or unknown account configuration fields"))?;
            config
                .validate()
                .map_err(|_| (400, "invalid account configuration"))?;
            if config.accounts.iter().any(|account| {
                [
                    account.ports.http,
                    account.ports.websocket,
                    account.ports.sse,
                    account.ports.mcp,
                ]
                .into_iter()
                .flatten()
                .any(|port| port == context.port)
            }) {
                return Err((409, "account port conflicts with management listener"));
            }
            let root = manager.root().to_path_buf();
            let replacement = AccountManager::new(&root, config.clone())
                .map_err(|_| (422, "account paths rejected"))?;
            let readback = config
                .save_atomic(&root)
                .map_err(|_| (500, "configuration persistence or readback failed"))?;
            if let Ok(mut verifications) = context.verifications.lock() {
                verifications.clear();
            }
            *manager = replacement;
            return Ok(success(json!(readback)));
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
    let account = parse_account(account_segment).ok_or((400, "invalid account id"))?;
    let operations: Vec<&str> = parts.collect();
    if !manager
        .config()
        .accounts
        .iter()
        .any(|spec| spec.account == account)
    {
        return Err((404, "account not configured"));
    }
    if operations.is_empty() {
        return match head.method.as_str() {
            "GET" => {
                let spec = manager
                    .config()
                    .accounts
                    .iter()
                    .find(|spec| spec.account == account)
                    .cloned()
                    .ok_or((404, "account not configured"))?;
                Ok(success(json!({
                    "account": account_view(&manager, account, context),
                    "spec": spec,
                })))
            }
            "DELETE" => {
                if manager.running_accounts().contains(&account) {
                    return Err((409, "请先停止此账号"));
                }
                if manager.config().accounts.len() <= 1 {
                    return Err((409, "至少保留一个账号配置"));
                }
                manager
                    .remove_account(account)
                    .map_err(|_| (500, "无法保存账号配置"))?;
                clear_verification(context, account);
                Ok(success(json!({"account": account.to_string(), "removed": true})))
            }
            _ => Err((405, "method not allowed for management resource")),
        };
    }
    match (head.method.as_str(), operations.as_slice()) {
        #[cfg(feature = "research")]
        ("POST", ["quiesce-sends"]) => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct QuiesceSends {
                connection_id: String,
            }
            let request: QuiesceSends = serde_json::from_slice(body)
                .map_err(|_| (400, "send quiesce requires the current connection_id"))?;
            let daemon = manager.daemon(account).map_err(|_| (409, "account is not running"))?;
            drop(manager);
            crate::account_console::quiesce_sends(&daemon, &request.connection_id)
                .map_err(|error| (409, error))?;
            Ok(success(json!({
                "account": account.to_string(),
                "connection_id": request.connection_id,
                "status": "send_admission_closed",
            })))
        }
        ("GET", ["login"]) => {
            let daemon = manager.daemon(account).map_err(|_| (409, "请先启动此账号"))?;
            drop(manager);
            let connection = connection_id(&daemon);
            let login = daemon.login_state().map(|(snapshot, observed_unix_ms)| {
                login_full(&snapshot, observed_unix_ms)
            });
            Ok(success(json!({
                "account": account.to_string(),
                "connection_id": connection,
                "login": login,
            })))
        }
        ("POST", ["login-refresh"]) => {
            empty_body(body)?;
            let daemon = manager.daemon(account).map_err(|_| (409, "请先启动此账号"))?;
            drop(manager);
            daemon
                .request_login_refresh()
                .map_err(|error| (409, error))?;
            Ok(success(json!({
                "account": account.to_string(),
                "status": "refresh_requested",
            })))
        }
        ("GET", ["messages"]) => {
            let daemon = manager.daemon(account).map_err(|_| (409, "请先启动此账号"))?;
            drop(manager);
            let messages = recent_messages(&daemon).map_err(|error| (500, error))?;
            Ok(success(json!({"account":account.to_string(), "messages":messages})))
        }
        ("POST", ["messages", "query"]) => {
            let query = parse_message_query(body)?;
            let daemon = manager.daemon(account).map_err(|_| (409, "请先启动此账号"))?;
            drop(manager);
            let page = query_messages(&daemon, &query).map_err(|error| (500, error))?;
            Ok(success(json!({
                "account": account.to_string(),
                "messages": page.messages,
                "total": page.total,
                "matched": page.matched,
                "has_more": page.has_more,
                "next_before_id": page.next_before_id,
            })))
        }
        ("POST", ["verify-login"]) => {
            empty_body(body)?;
            let daemon = manager.daemon(account).map_err(|_| (409, "请先启动此账号"))?;
            drop(manager);
            let (connection, nickname) = verify_login(&daemon, &context.stop)
                .map_err(|error| (409, error))?;
            if let Ok(mut verifications) = context.verifications.lock() {
                verifications.insert(
                    account,
                    VerifiedLogin {
                        connection_id: connection.clone(),
                        nickname: nickname.clone(),
                    },
                );
            }
            Ok(success(json!({
                "account":account.to_string(), "connection_id":connection,
                "nickname":nickname, "verified": true
            })))
        }
        ("GET", ["capabilities"]) => Ok(success(json!({
            "account": account.to_string(), "declared": ACTION_REGISTRY,
            "backend_state": "unknown", "advertised": null,
            "reason": "daemon does not expose an advertised capability snapshot"
        }))),
        ("POST", ["actions", action]) => {
            let definition = resolve_action(action).ok_or((404, "unknown OneBot action"))?;
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct ActionRequest {
                #[serde(default = "empty_action_params")]
                params: Value,
                #[serde(default)]
                confirm: bool,
            }
            fn empty_action_params() -> Value {
                json!({})
            }
            let request: ActionRequest = serde_json::from_slice(body)
                .map_err(|_| (400, "动作请求需要 params 对象与 confirm 布尔值"))?;
            if !request.params.is_object() {
                return Err((400, "action params must be a JSON object"));
            }
            if definition.permission == ActionPermission::Write && !request.confirm {
                return Err((400, "write actions require confirm=true"));
            }
            let handler = manager.action_handler(account).map_err(|_| (409, "请先启动此账号"))?;
            drop(manager);
            let response = handler(action, &request.params, Value::Null);
            Ok(success(json!({
                "account": account.to_string(),
                "action": action,
                "permission": match definition.permission {
                    ActionPermission::Read => "read",
                    ActionPermission::Write => "write",
                },
                "response": response,
            })))
        }
        ("POST", ["start"]) => {
            empty_body(body)?;
            if manager.running_accounts().contains(&account) {
                return Err((409, "account already running"));
            }
            manager
                .start(account)
                .map_err(|_| (500, "account startup failed"))?;
            clear_verification(context, account);
            Ok(success(account_view(&manager, account, context)))
        }
        ("POST", ["stop"]) => {
            empty_body(body)?;
            manager
                .stop(account)
                .map_err(|_| (500, "account stop or join failed"))?;
            clear_verification(context, account);
            Ok(success(account_view(&manager, account, context)))
        }
        _ => Err((405, "method not allowed for management resource")),
    }
}
fn empty_body(body: &[u8]) -> HttpResult<()> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    let _: Empty = serde_json::from_slice(body)
        .map_err(|_| (400, "lifecycle body must be an empty JSON object"))?;
    Ok(())
}
struct Response {
    code: u16,
    mime: &'static str,
    body: Cow<'static, str>,
}
fn success(value: Value) -> Response {
    Response {
        code: 200,
        mime: "application/json; charset=utf-8",
        body: Cow::Owned(value.to_string()),
    }
}
fn failure(code: u16, message: &str) -> Response {
    Response {
        code,
        mime: "application/json; charset=utf-8",
        body: Cow::Owned(json!({"error": message}).to_string()),
    }
}
fn reply(stream: &mut TcpStream, _context: &Context, response: Response) -> io::Result<()> {
    let reason = match response.code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let challenge = if response.code == 401 {
        "WWW-Authenticate: Bearer\r\n"
    } else {
        ""
    };
    let bytes = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Resource-Policy: same-origin\r\nContent-Security-Policy: {}\r\n{}\r\n{}",
        response.code,
        reason,
        response.mime,
        response.body.len(),
        CSP,
        challenge,
        response.body
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut remaining = bytes.as_bytes();
    while !remaining.is_empty() {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "response deadline exceeded",
            ));
        }
        match stream.write(remaining) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "response closed")),
            Ok(count) => remaining = &remaining[count..],
            // Nonblocking overload sockets fail here immediately; normal workers
            // also stop on timeout, so a stalled reader never retains a worker.
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
