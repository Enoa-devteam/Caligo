//! K4-D5 常驻 core 会话层:管道 server、双角色会话与账号 actor 的接线
//! (计划 §7-D5:`host harness → resident → pipe → runtime actor → journal
//! → test client`)。
//!
//! 线程模型:daemon 持有 `Mutex<AccountActor>`(单 owner 语义由互斥串行化);
//! bridge 与 control 各一条连接一个线程,请求/应答式 + 出站泵。
//! 停止:任一入口 Stop → 停止标志 → accept 取消 → actor.stop/close(Closed
//! 前在途项显式 unknown)。core 非正常退出由断连恢复(测试在 recovery_contract)。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::capability_broker::CapabilityBroker;
use crate::media_tool::MediaTool;
use crate::ipc::{
    encode_frame, validate_auth, validate_bridge_hello_v3, validate_hello_v3, BridgeMsg,
    ControlMsg, CoreToBridgeMsg, CoreToControlMsg, EventPayload, FrameDecoder, OutcomePayload,
    Role, BUSINESS_PROTOCOL_REVISION, PROTOCOL_VERSION_V3,
};
use crate::message_store::MessageStore;
use crate::onebot::{StoreReader, StoredMessageView};
use crate::onebot_events::EventBus;
use crate::runtime::{host_identity, AccountActor, NativeResult, RuntimeConfig};
use crate::transport::{
    connect_client, generate_token, token_hex, PipeConnection, PipeServer, TransportError,
};
use caligo_model::capability::{positive_decimal, HostQuery, LoginInfo, QueryOutcome, QueryScope};
use caligo_model::login::{LoginDetail, LoginPhase, LoginStateSnapshot};
use caligo_model::onebot_traits::{SendSegment, MAX_RICH_TEXT_BYTES, MAX_SEND_SEGMENTS};
use caligo_model::{
    Direction, EventSource, MsgEvent, NativeMessageId, SendTextRequest, SessionIdentity,
};

/// 会话帧读取错误。
#[derive(Debug)]
pub enum SessionError {
    Transport(TransportError),
    Frame(String),
    Io(std::io::Error),
    Serde(serde_json::Error),
    /// Final account state could not be durably recorded during shutdown.
    Shutdown(caligo_model::RejectReason),
    Closed,
}

impl core::fmt::Display for SessionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            SessionError::Transport(e) => write!(f, "transport: {e}"),
            SessionError::Frame(e) => write!(f, "frame: {e}"),
            SessionError::Io(e) => write!(f, "io: {e}"),
            SessionError::Serde(e) => write!(f, "json: {e}"),
            SessionError::Shutdown(reason) => write!(f, "actor shutdown failed: {reason:?}"),
            SessionError::Closed => write!(f, "session closed"),
        }
    }
}

/// 每连接长寿命帧流:增量 decoder + 完整帧 FIFO(C2/C3 修复)。
///
/// 合同:
/// - 唤醒/取消(`TimedOut`)不丢失已消费字节 —— 半帧前缀留在 decoder,
///   完整帧留在 FIFO,下一轮调用从原点继续(反例 T02);
/// - 单次读合并的多帧按序全交付一次,不丢不重(反例 T01);
/// - 新连接必须新建实例,不得复用旧连接前缀;
/// - 魔数/超长为致命错误:解码器状态不可信,调用方结束该连接。
struct FrameStream {
    dec: FrameDecoder,
    queue: VecDeque<Vec<u8>>,
}

impl FrameStream {
    fn new() -> Self {
        Self {
            dec: FrameDecoder::new(),
            queue: VecDeque::new(),
        }
    }

    fn recv_raw(
        &mut self,
        conn: &PipeConnection,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>, SessionError> {
        loop {
            if let Some(payload) = self.queue.pop_front() {
                return Ok(payload);
            }
            let mut buf = [0u8; 4096];
            match conn.read_some(&mut buf, Some(cancel)) {
                Ok(0) => return Err(SessionError::Transport(TransportError::BrokenPipe)),
                Ok(n) => {
                    let mut out = Vec::new();
                    self.dec
                        .push(&buf[..n], &mut out)
                        .map_err(|e| SessionError::Frame(e.to_string()))?;
                    self.queue.extend(out);
                }
                Err(TransportError::TimedOut) => {
                    return Err(SessionError::Transport(TransportError::TimedOut))
                }
                Err(e) => return Err(SessionError::Transport(e)),
            }
        }
    }

    fn recv_json<T: for<'de> Deserialize<'de>>(
        &mut self,
        conn: &PipeConnection,
        cancel: &AtomicBool,
    ) -> Result<T, SessionError> {
        let payload = self.recv_raw(conn, cancel)?;
        serde_json::from_slice(&payload).map_err(SessionError::Serde)
    }
}

fn send_json<T: Serialize>(conn: &PipeConnection, msg: &T) -> Result<(), SessionError> {
    let payload = serde_json::to_vec(msg).map_err(SessionError::Serde)?;
    let frame = encode_frame(&payload).map_err(|e| SessionError::Frame(e.to_string()))?;
    conn.write_all(&frame).map_err(SessionError::Transport)
}

/// daemon 配置。`expect_client_pid` 为指定进程校验(0 = 不校验)。
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub pipe_prefix: String,
    pub journal_path: PathBuf,
    pub module_baseline: String,
    pub account: String,
    pub core_build: String,
    pub expect_client_pid: u32,
    pub runtime: RuntimeConfig,
    /// LAB 故障注入(research):bridge Hello 受理后不读在途入站字节、
    /// 不发 Stopped 直接断开 —— 模拟"worker 已写入但 core 未消费即崩溃"
    /// 的窗口(T07 反例的确定性构造点)。仅触发一次;生产路径恒 false。
    pub test_fault_break_bridge_after_hello: bool,
    /// LAB 故障注入(research):SendResult 已由 actor/journal 接受但 ACK
    /// 尚未写回时断开;用于验证持久结果可重放且不会重新调用 native。
    pub test_fault_break_bridge_after_result: bool,
}

/// Durable default-login cache.
///
/// `get_login_info` without `no_cache` must not depend on a live native query:
/// a locked QQ can leave that query unanswered while the bridge and event chain
/// stay healthy. The last successful LoginInfo/SelfProfile answer is persisted
/// in the account directory and returned by default after a core restart.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct LoginCacheFile {
    v: u32,
    account: String,
    user_id: String,
    nickname: String,
    updated_unix_ms: u64,
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn valid_login_cache(account: &str, cache: &LoginCacheFile) -> bool {
    cache.v == 1
        && cache.account == account
        && cache.user_id.parse::<u64>().is_ok_and(|id| id > 0)
        && !cache.nickname.trim().is_empty()
        && cache.nickname.len() <= 4096
}

fn load_login_cache(account: &str, path: &Path) -> Option<LoginCacheFile> {
    let bytes = std::fs::read(path).ok()?;
    let cache: LoginCacheFile = serde_json::from_slice(&bytes).ok()?;
    valid_login_cache(account, &cache).then_some(cache)
}

/// Ephemeral bridge login snapshot. Memory only: never journaled or written
/// to configuration/logs. QR base64 is cleared whenever the state leaves a
/// pending phase or the owning bridge connection ends.
#[derive(Default)]
struct LoginRuntime {
    scope: Option<QueryScope>,
    snapshot: Option<LoginStateSnapshot>,
    confirmed_seen: bool,
    revoked: bool,
    received_unix_ms: Option<u64>,
}

/// Clear the login snapshot when its bridge connection ends.
struct BridgeLoginSession<'a> {
    daemon: &'a Daemon,
    epoch: u64,
}

impl Drop for BridgeLoginSession<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.daemon.login_state.lock() {
            if state.scope.as_ref().is_some_and(|scope| scope.connection_epoch == self.epoch) {
                *state = LoginRuntime::default();
            }
        }
    }
}

/// 常驻 core(LAB 形态;计划 §7-D5)。
pub struct Daemon {
    pub(crate) voice_media: Option<MediaTool>,
    pub(crate) video_media: Option<MediaTool>,
    pub config: DaemonConfig,
    auth_hex: std::sync::Mutex<String>,
    core_nonce: u64,
    pub(crate) actor: Mutex<AccountActor>,
    onebot_events: Mutex<EventBus>,
    onebot_http_post_events: Mutex<EventBus>,
    onebot_http_post_ordered: AtomicBool,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) epoch: AtomicU64,
    /// 待派发队列(control 受理后经此转 bridge)。
    pub(crate) dispatch_out: Mutex<Vec<CoreToBridgeMsg>>,
    pub(crate) bridge_hello_seen: AtomicBool,
    /// LAB 故障注入的一次性触发闸(与 config.test_fault_break_bridge_after_hello 配合)。
    test_fault_armed: AtomicBool,
    test_result_fault_armed: AtomicBool,
    /// bridge 会话读唤醒:control 推入派发后置位,使其阻塞读立即返回
    /// (read 以 100ms 粒度轮询该标志)。
    pub(crate) bridge_wake: Arc<AtomicBool>,
    api_request_seq: AtomicU64,
    query_broker: CapabilityBroker,
    login_cache: Mutex<Option<LoginCacheFile>>,
    login_cache_path: PathBuf,
    login_state: Mutex<LoginRuntime>,
    image_uploads: Mutex<crate::image_upload::ImageUploadStore>,
    video_uploads: Mutex<crate::video_upload::VideoUploadStore>,
    file_uploads: Mutex<crate::file_upload::FileUploadStore>,
}

/// Every return path (including wire errors) releases ephemeral query waiters.
struct BridgeQuerySession<'a> {
    daemon: &'a Daemon,
    epoch: u64,
    open: Arc<AtomicBool>,
}

impl Drop for BridgeQuerySession<'_> {
    fn drop(&mut self) {
        self.open.store(false, Ordering::Relaxed);
        self.daemon.query_broker.disconnect(self.epoch);
    }
}

impl Daemon {
    pub fn start(config: DaemonConfig) -> Result<Arc<Self>, crate::runtime::OpenError> {
        Self::start_with_media(config, None, None)
    }

    pub fn start_with_voice_media(
        config: DaemonConfig,
        voice_media: Option<MediaTool>,
    ) -> Result<Arc<Self>, crate::runtime::OpenError> {
        Self::start_with_media(config, voice_media, None)
    }

    pub fn start_with_media(
        config: DaemonConfig,
        voice_media: Option<MediaTool>,
        video_media: Option<MediaTool>,
    ) -> Result<Arc<Self>, crate::runtime::OpenError> {
        let message_store = match config.account.parse::<u64>() {
            Ok(account_id) if account_id > 0 => {
                let mut path = config.journal_path.clone();
                path.set_extension("messages.jsonl");
                Some(
                    MessageStore::open(path, account_id, None)
                        .map_err(|e| crate::runtime::OpenError::MessageStore(e.to_string()))?,
                )
            }
            _ => None,
        };
        let login_cache_path = config.journal_path.with_file_name("login.private.json");
        let login_cache = load_login_cache(&config.account, &login_cache_path);
        let (actor, _report) = match message_store {
            Some(store) => AccountActor::open_with_message_store(
                config.journal_path.clone(),
                config.runtime.clone(),
                store,
            )?,
            None => AccountActor::open(&config.journal_path, config.runtime.clone())?,
        };
        let token = generate_token().map_err(|_| {
            crate::runtime::OpenError::Journal(crate::journal::JournalError::Io(
                std::io::Error::new(std::io::ErrorKind::Other, "no os rng"),
            ))
        })?;
        Ok(Arc::new(Self {
            voice_media,
            video_media,
            auth_hex: std::sync::Mutex::new(token_hex(&token)),
            core_nonce: u64::from_le_bytes(token[0..8].try_into().unwrap()),
            actor: Mutex::new(actor),
            onebot_events: Mutex::new(EventBus::new()),
            onebot_http_post_events: Mutex::new(EventBus::new()),
            onebot_http_post_ordered: AtomicBool::new(false),
            stop: Arc::new(AtomicBool::new(false)),
            epoch: AtomicU64::new(1),
            dispatch_out: Mutex::new(Vec::new()),
            bridge_hello_seen: AtomicBool::new(false),
            test_fault_armed: AtomicBool::new(false),
            test_result_fault_armed: AtomicBool::new(false),
            bridge_wake: Arc::new(AtomicBool::new(false)),
            api_request_seq: AtomicU64::new(1),
            query_broker: CapabilityBroker::default(),
            login_cache: Mutex::new(login_cache),
            login_cache_path,
            login_state: Mutex::new(LoginRuntime::default()),
            image_uploads: Mutex::new(crate::image_upload::ImageUploadStore::default()),
            video_uploads: Mutex::new(crate::video_upload::VideoUploadStore::default()),
            file_uploads: Mutex::new(crate::file_upload::FileUploadStore::default()),
            config,
        }))
    }

    /// Last confirmed account identity, persisted across core restarts.
    pub fn cached_login_info(&self) -> Option<LoginInfo> {
        let guard = self.login_cache.lock().ok()?;
        let cache = guard.as_ref()?;
        Some(LoginInfo {
            user_id: cache.user_id.clone(),
            nickname: cache.nickname.clone(),
            online: true,
        })
    }

    /// Cache a successful LoginInfo/SelfProfile answer for default
    /// `get_login_info`. Persistence is best-effort; a failed write keeps the
    /// in-memory value and is never reported as a successful native query.
    pub fn remember_login_info(&self, user_id: &str, nickname: &str) {
        let Ok(id) = user_id.parse::<u64>() else {
            return;
        };
        if id == 0 {
            return;
        }
        if nickname.trim().is_empty() || nickname.len() > 4096 {
            return;
        }
        let cache = LoginCacheFile {
            v: 1,
            account: self.config.account.clone(),
            user_id: user_id.to_string(),
            nickname: nickname.to_string(),
            updated_unix_ms: unix_ms_now(),
        };
        if !valid_login_cache(&self.config.account, &cache) {
            return;
        }
        if let Ok(mut guard) = self.login_cache.lock() {
            *guard = Some(cache.clone());
        }
        if let Ok(bytes) = serde_json::to_vec(&cache) {
            if std::fs::write(&self.login_cache_path, bytes).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(
                        &self.login_cache_path,
                        std::fs::Permissions::from_mode(0o600),
                    );
                }
            }
        }
    }

    /// Latest ephemeral login snapshot for authenticated management/terminal
    /// display. Absent after bridge disconnect, core stop, or before observer state.
    pub fn login_state(&self) -> Option<(LoginStateSnapshot, u64)> {
        if self.stop.load(Ordering::Relaxed) {
            return None;
        }
        let state = self.login_state.lock().ok()?;
        let snapshot = state.snapshot.clone()?;
        snapshot.validate().ok()?;
        Some((snapshot, state.received_unix_ms.unwrap_or(0)))
    }

    /// Apply one validated bridge login snapshot. Returns false for wrong-scope,
    /// stale-revision or malformed messages (never adopted). A transition out of
    /// a previously confirmed login feeds the existing revocation boundary:
    /// account mismatch -> IdentityChanged; disconnect/logout/login failure ->
    /// NetworkChanged. Pre-login states never revoke the active observation bind.
    fn apply_bridge_login_state(
        &self,
        epoch: u64,
        scope: QueryScope,
        state: LoginStateSnapshot,
    ) -> bool {
        if scope.connection_epoch != epoch
            || scope.account != self.config.account
            || scope.validate().is_err()
            || state.validate().is_err()
        {
            return false;
        }
        let reason = {
            let Ok(mut runtime) = self.login_state.lock() else { return false; };
            if runtime.scope.as_ref() != Some(&scope) {
                *runtime = LoginRuntime {
                    scope: Some(scope),
                    snapshot: None,
                    confirmed_seen: false,
                    revoked: false,
                    received_unix_ms: None,
                };
            }
            if runtime
                .snapshot
                .as_ref()
                .is_some_and(|previous| state.revision <= previous.revision)
            {
                return false;
            }
            let previous_phase = runtime.snapshot.as_ref().map(|previous| previous.phase);
            if state.phase == LoginPhase::Confirmed {
                runtime.confirmed_seen = true;
                runtime.revoked = false;
            }
            let transitioned = previous_phase == Some(LoginPhase::Confirmed)
                && state.phase != LoginPhase::Confirmed;
            let reason = if !runtime.revoked
                && runtime.confirmed_seen
                && (transitioned
                    || (state.phase == LoginPhase::Failed
                        && matches!(
                            state.detail,
                            Some(LoginDetail::AccountMismatch | LoginDetail::InvalidIdentity)
                        )))
            {
                match state.detail {
                    Some(LoginDetail::AccountMismatch | LoginDetail::InvalidIdentity) => {
                        Some(crate::runtime::RevokeReason::IdentityChanged)
                    }
                    Some(LoginDetail::Disconnected | LoginDetail::Logout | LoginDetail::LoginFailed)
                        if transitioned =>
                    {
                        Some(crate::runtime::RevokeReason::NetworkChanged)
                    }
                    _ => None,
                }
            } else {
                None
            };
            if reason.is_some() {
                runtime.revoked = true;
            }
            runtime.snapshot = Some(state);
            runtime.received_unix_ms = Some(unix_ms_now());
            reason
        };
        if let Some(reason) = reason {
            if let Ok(mut actor) = self.actor.lock() {
                let _ = actor.revoke_session(reason);
            }
        }
        true
    }

    /// Request one explicit native QR refresh (`getQRCodePicture`) through the
    /// connected bridge. Only the observed pre-login states are eligible; the
    /// new image still arrives via `onQRCodeGetPicture`. Field-verified safe on
    /// the fixed build (issue #40, 2026-12-26).
    pub fn request_login_refresh(&self) -> Result<(), &'static str> {
        if self.stop.load(Ordering::Relaxed) {
            return Err("账号服务已停止");
        }
        let scope = {
            let runtime = self.login_state.lock().map_err(|_| "登录状态不可用")?;
            let snapshot = runtime.snapshot.as_ref().ok_or("登录状态尚未就绪")?;
            if snapshot.phase == LoginPhase::Confirmed {
                return Err("登录已确认，无需刷新二维码");
            }
            runtime.scope.clone().ok_or("登录状态尚未就绪")?
        };
        {
            let actor = self.actor.lock().map_err(|_| "账号状态不可用")?;
            let connection = actor.connection().ok_or("QQ 桥接尚未就绪")?;
            if actor.phase() != caligo_model::Phase::Active
                || connection.connection_epoch != scope.connection_epoch
            {
                return Err("QQ 桥接尚未就绪");
            }
        }
        self.dispatch_out
            .lock()
            .map_err(|_| "派发队列不可用")?
            .push(CoreToBridgeMsg::LoginRefresh { scope });
        self.bridge_wake.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// (bridge, control) 管道名。前缀可以是短名(自动补 `\.\pipe\`)
    /// 或完整路径 —— 规避跨 shell 传参的反斜杠转换问题。
    pub fn pipe_names(&self) -> (String, String) {
        let raw = self.config.pipe_prefix.as_str();
        #[cfg(windows)]
        let prefix = {
            // 前缀可以是短名(自动补 Win32 命名管道根)或完整路径;
            // 规避跨 shell 传参的反斜杠转换问题。
            const ROOT: &str = "\\\\.\\pipe\\";
            if raw.starts_with(ROOT) {
                raw.to_string()
            } else {
                format!("{ROOT}{}", raw.trim_start_matches('\\'))
            }
        };
        #[cfg(unix)]
        let prefix = {
            // Unix-domain socket path. Absolute prefixes are used verbatim
            // (e.g. /run/caligo/core); short names map under /tmp.
            let name = raw
                .strip_prefix("\\\\.\\pipe\\")
                .unwrap_or(raw)
                .trim_start_matches('\\');
            if name.starts_with('/') {
                name.to_string()
            } else {
                format!("/tmp/caligo-{name}")
            }
        };
        #[cfg(not(any(windows, unix)))]
        let prefix = raw.to_string();
        (format!("{prefix}-bridge"), format!("{prefix}-control"))
    }

    /// 认证凭据(启动时随机;token-file 模式下以文件内容为准)。
    pub fn auth_token(&self) -> String {
        self.auth_hex.lock().unwrap().clone()
    }

    /// token-file 模式:以文件内容为准(caligod 重启连续性;§6.4 私有通道)。
    pub fn set_auth_token(&self, token: &str) {
        *self.auth_hex.lock().unwrap() = token.to_string();
    }

    /// 停止标志(Ctrl+C 与 control Stop 汇合)。
    pub fn stop_flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.stop.clone()
    }

    /// 当前连接代次(观测/LAB;每条新 bridge 连接递增)。
    pub fn connection_epoch(&self) -> u64 {
        self.epoch.load(Ordering::Relaxed)
    }

    /// Execute one fixed read-only query. This does not persist or retry it.
    pub fn query_host(&self, query: HostQuery, timeout: std::time::Duration) -> QueryOutcome {
        self.query_host_cancellable(query, timeout, &AtomicBool::new(false))
    }

    pub fn query_host_cancellable(
        &self,
        query: HostQuery,
        timeout: std::time::Duration,
        cancel: &AtomicBool,
    ) -> QueryOutcome {
        if self.stop.load(Ordering::Relaxed) {
            return QueryOutcome::Disconnected;
        }
        if cancel.load(Ordering::Relaxed) {
            return QueryOutcome::Rejected {
                code: -2,
                reason: "query cancelled".into(),
            };
        }
        if query.validate().is_err() {
            return QueryOutcome::Rejected {
                code: -1,
                reason: "invalid read-only query".into(),
            };
        }
        let Ok(sequence) =
            self.api_request_seq
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                    next.checked_add(1)
                })
        else {
            return QueryOutcome::NotReady;
        };
        let request_id = format!("query-{:016x}-{sequence}", self.core_nonce);
        let ticket = {
            let actor = self.actor.lock().unwrap();
            if actor.phase() != caligo_model::Phase::Active {
                return QueryOutcome::NotReady;
            }
            let (Some(session), Some(connection)) = (actor.session(), actor.connection()) else {
                return QueryOutcome::NotReady;
            };
            let scope = QueryScope {
                account: session.account.0.clone(),
                host_nonce: session.host.host_nonce,
                session_generation: session.session_generation,
                connection_epoch: connection.connection_epoch,
            };
            if let HostQuery::ImageInfo {
                chat_type,
                sender_uin,
                format,
                ..
            }
            | HostQuery::ImageDownload {
                chat_type,
                sender_uin,
                format,
                ..
            } = &query
            {
                let self_sent = sender_uin == &scope.account;
                let allowed = if self_sent {
                    self.query_broker
                        .supports_outbound_image(&scope, *chat_type, *format)
                } else {
                    self.query_broker
                        .supports_inbound_image(&scope, *chat_type, *format)
                };
                if !allowed {
                    return QueryOutcome::Unsupported;
                }
            }
            self.query_broker
                .begin(request_id, scope, query, timeout, &self.dispatch_out)
        };
        let ticket = match ticket {
            Ok(ticket) => ticket,
            Err(outcome) => return outcome,
        };
        self.bridge_wake.store(true, Ordering::Relaxed);
        // No actor, broker or dispatch mutex is held during the wait.
        ticket.wait(&self.stop, cancel)
    }

    pub fn pending_query_count(&self) -> usize {
        self.query_broker.pending_count()
    }
    pub fn stale_query_result_count(&self) -> u64 {
        self.query_broker.stale_result_count()
    }

    /// Whether the currently active, exactly bound bridge advertised private text send.
    pub fn supports_private_text(&self) -> bool {
        self.current_send_scope().is_some_and(|scope| self.query_broker.supports_private_text(&scope))
    }

    pub fn supports_private_voice(&self) -> bool {
        self.current_send_scope().is_some_and(|scope| self.query_broker.supports_private_voice(&scope))
    }

    pub fn supports_group_voice(&self) -> bool {
        self.current_send_scope().is_some_and(|scope| self.query_broker.supports_group_voice(&scope))
    }

    pub fn supports_image(&self, chat_type: u32) -> bool {
        self.current_send_scope().is_some_and(|scope| self.query_broker.supports_image(&scope,chat_type))
    }

    pub fn supports_image_format(&self, chat_type: u32, format: caligo_model::image::ImageFormat) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_outbound_image(&scope, chat_type, format))
    }

    pub fn supports_reply(&self, chat_type: u32) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_reply(&scope, chat_type))
    }

    pub fn supports_mention(&self, chat_type: u32) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_mention(&scope, chat_type))
    }

    pub fn supports_face(&self, chat_type: u32) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_face(&scope, chat_type))
    }

    pub fn supports_json(&self, chat_type: u32) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_json(&scope, chat_type))
    }

    pub fn supports_markdown(&self, chat_type: u32) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_markdown(&scope, chat_type))
    }

    pub fn supports_forward(&self, chat_type: u32) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_forward(&scope, chat_type))
    }

    pub fn supports_video(&self, chat_type: u32) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_video(&scope, chat_type))
    }

    pub fn supports_file(&self, chat_type: u32) -> bool {
        self.current_send_scope()
            .is_some_and(|scope| self.query_broker.supports_file(&scope, chat_type))
    }

    fn current_send_scope(&self) -> Option<QueryScope> {
        let Ok(actor) = self.actor.lock() else {
            return None;
        };
        if actor.phase() != caligo_model::Phase::Active {
            return None;
        }
        let session = actor.session()?;
        let connection = actor.connection()?;
        Some(QueryScope {
            account: session.account.0.clone(),
            host_nonce: session.host.host_nonce,
            session_generation: session.session_generation,
            connection_epoch: connection.connection_epoch,
        })
    }

    /// Submit one OneBot action through the same durable actor→bridge path as
    /// control clients. The request ID is generated once and never reused.
    pub fn submit_onebot_text(
        &self,
        target: caligo_model::SessionKey,
        text: String,
        deadline_ms: u64,
    ) -> Result<String, String> {
        let sequence = self
            .api_request_seq
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .map_err(|_| "OneBot request ID sequence exhausted")?;
        let request_id = format!("onebot-{:016x}-{sequence}", self.core_nonce);
        let mut actor = self
            .actor
            .lock()
            .map_err(|_| "account actor lock poisoned")?;
        let session = actor
            .session()
            .cloned()
            .ok_or_else(|| "no active QQ session".to_string())?;
        let mut request = SendTextRequest {
            request_id: request_id.clone(),
            session_identity: session,
            target,
            text,
            payload_hash: 0,
            deadline_ms,
        };
        request.payload_hash = SendTextRequest::compute_payload_hash(
            request.session_identity.session_generation,
            &request.target,
            &request.text,
            deadline_ms,
        );
        actor
            .submit_send(request.clone())
            .map_err(|error| format!("send request rejected: {error:?}"))?;
        let wire_seq = actor
            .dispatch_begin(&request_id)
            .map_err(|error| format!("dispatch preparation failed: {error:?}"))?;
        let timeout_ms = actor.remaining_timeout_ms(&request_id).unwrap_or_default();
        self.dispatch_out
            .lock()
            .map_err(|_| "dispatch queue lock poisoned")?
            .push(CoreToBridgeMsg::Dispatch {
                request_id: request_id.clone(),
                wire_seq,
                timeout_ms,
                target: serde_json::json!({
                    "account": request.target.account.0,
                    "kind": request.target.kind.to_string(),
                    "peer": request.target.peer.0,
                }),
                text: request.text,
            });
        self.bridge_wake.store(true, Ordering::Relaxed);
        Ok(request_id)
    }

    pub fn submit_private_voice(
        &self,
        peer_uin: &str,
        silk: Vec<u8>,
        deadline_ms: u64,
    ) -> Result<String, String> {
        self.submit_voice(caligo_model::SessionKind::Private, peer_uin, silk, deadline_ms)
    }

    /// Submit an owned voice through the durable send ledger.
    /// The audio stays in the bounded dispatch queue and is never journaled.
    pub fn submit_voice(
        &self,
        kind: caligo_model::SessionKind,
        peer_uin: &str,
        silk: Vec<u8>,
        deadline_ms: u64,
    ) -> Result<String, String> {
        let group = kind == caligo_model::SessionKind::Group;
        if !positive_decimal(peer_uin) || (!group && peer_uin == self.config.account)
            || !(1..=30_000).contains(&deadline_ms)
            || !caligo_model::voice::validate_short_tencent_silk(&silk)
        {
            return Err("invalid voice request".into());
        }
        let mut actor = self.actor.lock().map_err(|_| "account actor lock poisoned")?;
        let (Some(session), Some(connection)) = (actor.session(), actor.connection()) else {
            return Err("no active QQ session".into());
        };
        let scope = QueryScope {
            account: session.account.0.clone(),
            host_nonce: session.host.host_nonce,
            session_generation: session.session_generation,
            connection_epoch: connection.connection_epoch,
        };
        let supported = if group {
            self.query_broker.supports_group_voice(&scope)
        } else {
            self.query_broker.supports_private_voice(&scope)
        };
        if !supported {
            return Err("current bridge did not advertise this voice send".into());
        }
        let sequence = self.api_request_seq
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| next.checked_add(1))
            .map_err(|_| "request ID sequence exhausted")?;
        let request_id = format!("voice-{:016x}-{sequence}", self.core_nonce);
        let target = caligo_model::SessionKey::new(&scope.account, kind, peer_uin);
        // Reuse the ledger's hashed submission envelope without retaining media bytes.
        use sha2::{Digest, Sha256};
        let digest = format!("voice:{}", caligo_model::hex::hex_lower(Sha256::digest(&silk)));
        let payload_hash = SendTextRequest::compute_payload_hash(
            scope.session_generation, &target, &digest, deadline_ms,
        );
        let request = SendTextRequest {
            request_id: request_id.clone(),
            session_identity: session.clone(),
            target,
            text: digest,
            payload_hash,
            deadline_ms,
        };
        actor.submit_send(request).map_err(|error| format!("voice request rejected: {error:?}"))?;
        let wire_seq = actor.dispatch_begin(&request_id)
            .map_err(|error| format!("voice dispatch preparation failed: {error:?}"))?;
        let timeout_ms = actor.remaining_timeout_ms(&request_id).unwrap_or_default();
        let dispatch = if group {
            CoreToBridgeMsg::DispatchGroupVoice {
                scope, request_id: request_id.clone(), wire_seq, timeout_ms, group_id: peer_uin.into(), silk,
            }
        } else {
            CoreToBridgeMsg::DispatchPrivateVoice {
                scope, request_id: request_id.clone(), wire_seq, timeout_ms,
                peer_uin: peer_uin.into(), silk,
            }
        };
        self.dispatch_out.lock().map_err(|_| "dispatch queue lock poisoned")?.push(dispatch);
        self.bridge_wake.store(true, Ordering::Relaxed);
        Ok(request_id)
    }

    /// Separate upload phase for the bounded ordinary image resource store.
    /// This does not claim a native QQ media id; the native upload remains
    /// inside send.
    pub fn upload_image(
        &self,
        bytes: Vec<u8>,
    ) -> Result<caligo_model::capability::ImageUpload, caligo_model::capability::ImageUploadError>
    {
        use caligo_model::capability::ImageUploadError as Error;
        let mut store = self.image_uploads.lock().map_err(|_| Error::Storage)?;
        store.insert(&self.config.account, bytes, unix_ms_now())
    }

    pub fn resolve_image_upload(&self, upload_id: &str) -> Result<Vec<u8>, String> {
        let mut store = self.image_uploads.lock().map_err(|_| "image upload lock poisoned")?;
        store
            .resolve(&self.config.account, upload_id, unix_ms_now())
            .ok_or_else(|| "上传资源不存在或已失效".into())
    }

    pub fn delete_image_upload(&self, upload_id: &str) -> Result<(), String> {
        let mut store = self.image_uploads.lock().map_err(|_| "image upload lock poisoned")?;
        if store.delete(&self.config.account, upload_id, unix_ms_now()) {
            Ok(())
        } else {
            Err("上传资源不存在或已失效".into())
        }
    }

    pub fn upload_video(
        &self,
        mp4: Vec<u8>,
    ) -> Result<
        caligo_model::capability::VideoUpload,
        caligo_model::capability::VideoUploadError,
    > {
        use caligo_model::capability::VideoUploadError as Error;
        if mp4.len() > caligo_model::video::MAX_SEND_BYTES {
            return Err(Error::TooLarge);
        }
        if !caligo_model::video::validate_mp4(&mp4) {
            return Err(Error::Invalid);
        }
        let tool = self.video_media.as_ref().ok_or(Error::Unsupported)?;
        let stop = crate::media_tool::StopToken::from_flag(self.stop_flag());
        let map_media = |error: crate::media_tool::MediaError| match error {
            crate::media_tool::MediaError::TimedOut | crate::media_tool::MediaError::Stopped => {
                Error::Timeout
            }
            crate::media_tool::MediaError::FileTooLarge { .. } => Error::TooLarge,
            crate::media_tool::MediaError::InvalidProbe(_)
            | crate::media_tool::MediaError::ProcessFailed { .. } => Error::Invalid,
            crate::media_tool::MediaError::ToolUnavailable(_) => Error::Unsupported,
            _ => Error::Tool,
        };
        let probe = tool.probe_bytes(&mp4, &stop).map_err(map_media)?;
        if !probe.duration_seconds.is_finite() || probe.duration_seconds <= 0.0 {
            return Err(Error::Invalid);
        }
        let duration = (probe.duration_seconds * 1000.0).round();
        if !duration.is_finite()
            || duration < 1.0
            || duration > caligo_model::video::MAX_DURATION_MS as f64
        {
            return Err(Error::Invalid);
        }
        let (Some(width), Some(height)) = (probe.width, probe.height) else {
            return Err(Error::Invalid);
        };
        let duration_ms = duration as u32;
        if !caligo_model::video::valid_metadata(width, height, duration_ms) {
            return Err(Error::Invalid);
        }
        let thumb = tool
            .thumbnail_bytes(&mp4, crate::media_tool::ThumbnailFormat::Png, &stop)
            .map_err(map_media)?;
        if thumb.bytes.len() > caligo_model::video::MAX_THUMBNAIL_BYTES
            || caligo_model::png::dimensions(&thumb.bytes).is_none()
        {
            return Err(Error::Invalid);
        }
        let work_root = tool.config().work_root.clone();
        let request = caligo_model::capability::VideoUploadRequest {
            mp4,
            thumb_png: thumb.bytes,
            width,
            height,
            duration_ms,
        };
        let mut store = self
            .video_uploads
            .lock()
            .map_err(|_| Error::Storage)?;
        store
            .insert(&self.config.account, request, &work_root, unix_ms_now())
            .map_err(|reason| {
                if reason.contains("capacity") {
                    Error::Capacity
                } else if reason.contains("invalid") || reason.contains("not a bounded") {
                    Error::Invalid
                } else {
                    Error::Storage
                }
            })
    }

    pub fn resolve_video_upload(
        &self,
        upload_id: &str,
    ) -> Result<caligo_model::capability::VideoSendResource, String> {
        let mut store = self
            .video_uploads
            .lock()
            .map_err(|_| "video upload lock poisoned".to_string())?;
        store
            .resolve(&self.config.account, upload_id, unix_ms_now())
            .ok_or_else(|| "上传资源不存在或已失效".into())
    }

    pub fn delete_video_upload(&self, upload_id: &str) -> Result<(), String> {
        let mut store = self
            .video_uploads
            .lock()
            .map_err(|_| "video upload lock poisoned".to_string())?;
        if store.delete(&self.config.account, upload_id, unix_ms_now()) {
            Ok(())
        } else {
            Err("上传资源不存在或已失效".into())
        }
    }

    pub fn upload_file(
        &self,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<caligo_model::capability::FileUpload, caligo_model::capability::FileUploadError> {
        use caligo_model::capability::FileUploadError as Error;
        if bytes.len() > caligo_model::file::MAX_SEND_BYTES {
            return Err(Error::TooLarge);
        }
        if !caligo_model::file::valid_name(&name)
            || !caligo_model::file::supported_format(&name)
            || bytes.is_empty()
        {
            return Err(Error::Invalid);
        }
        let work_root = self
            .config
            .journal_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let request = caligo_model::capability::FileUploadRequest { name, bytes };
        let mut store = self
            .file_uploads
            .lock()
            .map_err(|_| Error::Storage)?;
        store
            .insert(&self.config.account, request, &work_root, unix_ms_now())
            .map_err(|reason| {
                if reason.contains("capacity") {
                    Error::Capacity
                } else if reason.contains("invalid") || reason.contains("outside") {
                    Error::Invalid
                } else {
                    Error::Storage
                }
            })
    }

    pub fn resolve_file_upload(
        &self,
        upload_id: &str,
    ) -> Result<caligo_model::capability::FileSendResource, String> {
        let mut store = self
            .file_uploads
            .lock()
            .map_err(|_| "file upload lock poisoned".to_string())?;
        store
            .resolve(&self.config.account, upload_id, unix_ms_now())
            .ok_or_else(|| "上传资源不存在或已失效".into())
    }

    pub fn delete_file_upload(&self, upload_id: &str) -> Result<(), String> {
        let mut store = self
            .file_uploads
            .lock()
            .map_err(|_| "file upload lock poisoned".to_string())?;
        if store.delete(&self.config.account, upload_id, unix_ms_now()) {
            Ok(())
        } else {
            Err("上传资源不存在或已失效".into())
        }
    }

    /// Submit one already-uploaded file resource through the durable send
    /// ledger. The bridge re-validates the spool file and submits the wrapper
    /// file element; exact readback determines success or unknown.
    pub fn submit_file(
        &self,
        kind: caligo_model::SessionKind,
        peer_uin: &str,
        resource: caligo_model::capability::FileSendResource,
        deadline_ms: u64,
    ) -> Result<String, String> {
        let group = kind == caligo_model::SessionKind::Group;
        let info = &resource.info;
        let hex64 = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !positive_decimal(peer_uin)
            || (!group && peer_uin == self.config.account)
            || !(1..=30_000).contains(&deadline_ms)
            || !caligo_model::capability::file_upload_id(&info.upload_id)
            || resource.file_path.is_empty()
            || resource.file_path.len() > 1024
            || !caligo_model::file::valid_name(&info.name)
            || !caligo_model::file::supported_format(&info.name)
            || !(1..=caligo_model::file::MAX_SEND_BYTES as u32).contains(&info.size)
            || !hex64(&info.sha256)
        {
            return Err("invalid file request".into());
        }
        let mut actor = self
            .actor
            .lock()
            .map_err(|_| "account actor lock poisoned".to_string())?;
        let (Some(session), Some(connection)) = (actor.session(), actor.connection()) else {
            return Err("no active QQ session".into());
        };
        let scope = QueryScope {
            account: session.account.0.clone(),
            host_nonce: session.host.host_nonce,
            session_generation: session.session_generation,
            connection_epoch: connection.connection_epoch,
        };
        if !info
            .upload_id
            .starts_with(&format!("caligo-file-upload:{}:", scope.account))
        {
            return Err("file upload belongs to another account".into());
        }
        let chat_type = if group { 2 } else { 1 };
        if !self.query_broker.supports_file(&scope, chat_type) {
            return Err("current bridge did not advertise this file send".into());
        }
        let sequence = self
            .api_request_seq
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .map_err(|_| "request ID sequence exhausted")?;
        let request_id = format!("file-{:016x}-{sequence}", self.core_nonce);
        let target = caligo_model::SessionKey::new(&scope.account, kind, peer_uin);
        let digest = format!("file:{}:{}:{}", info.sha256, info.size, info.name);
        let payload_hash = SendTextRequest::compute_payload_hash(
            scope.session_generation,
            &target,
            &digest,
            deadline_ms,
        );
        let request = SendTextRequest {
            request_id: request_id.clone(),
            session_identity: session.clone(),
            target,
            text: digest,
            payload_hash,
            deadline_ms,
        };
        actor
            .submit_send(request)
            .map_err(|error| format!("file request rejected: {error:?}"))?;
        let wire_seq = actor
            .dispatch_begin(&request_id)
            .map_err(|error| format!("file dispatch preparation failed: {error:?}"))?;
        let timeout_ms = actor.remaining_timeout_ms(&request_id).unwrap_or_default();
        let dispatch = CoreToBridgeMsg::DispatchFile {
            scope,
            request_id: request_id.clone(),
            wire_seq,
            timeout_ms,
            chat_type,
            peer_uin: peer_uin.into(),
            file_path: resource.file_path.clone(),
            file_name: info.name.clone(),
            file_sha256: info.sha256.clone(),
            size: info.size,
        };
        self.dispatch_out
            .lock()
            .map_err(|_| "dispatch queue lock poisoned")?
            .push(dispatch);
        self.bridge_wake.store(true, Ordering::Relaxed);
        Ok(request_id)
    }

    /// Submit one already-uploaded video resource through the durable send
    /// ledger. The bridge re-validates both spool files and submits the wrapper
    /// video element; exact readback determines success or unknown.
    pub fn submit_video(
        &self,
        kind: caligo_model::SessionKind,
        peer_uin: &str,
        resource: caligo_model::capability::VideoSendResource,
        deadline_ms: u64,
    ) -> Result<String, String> {
        let group = kind == caligo_model::SessionKind::Group;
        let info = &resource.info;
        let hex64 = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !positive_decimal(peer_uin)
            || (!group && peer_uin == self.config.account)
            || !(1..=30_000).contains(&deadline_ms)
            || !caligo_model::capability::video_upload_id(&info.upload_id)
            || resource.video_path.is_empty()
            || resource.thumb_path.is_empty()
            || !caligo_model::video::valid_metadata(info.width, info.height, info.duration_ms)
            || !(1..=caligo_model::video::MAX_SEND_BYTES as u32).contains(&info.size)
            || !(1..=caligo_model::video::MAX_THUMBNAIL_BYTES as u32).contains(&resource.thumb_size)
            || !hex64(&info.sha256)
            || !hex64(&resource.thumb_sha256)
        {
            return Err("invalid video request".into());
        }
        let mut actor = self
            .actor
            .lock()
            .map_err(|_| "account actor lock poisoned".to_string())?;
        let (Some(session), Some(connection)) = (actor.session(), actor.connection()) else {
            return Err("no active QQ session".into());
        };
        let scope = QueryScope {
            account: session.account.0.clone(),
            host_nonce: session.host.host_nonce,
            session_generation: session.session_generation,
            connection_epoch: connection.connection_epoch,
        };
        if !info
            .upload_id
            .starts_with(&format!("caligo-video-upload:{}:", scope.account))
        {
            return Err("video upload belongs to another account".into());
        }
        let chat_type = if group { 2 } else { 1 };
        if !self.query_broker.supports_video(&scope, chat_type) {
            return Err("current bridge did not advertise this video send".into());
        }
        let sequence = self
            .api_request_seq
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .map_err(|_| "request ID sequence exhausted")?;
        let request_id = format!("video-{:016x}-{sequence}", self.core_nonce);
        let target = caligo_model::SessionKey::new(&scope.account, kind, peer_uin);
        let digest = format!(
            "video:{}:{}:{}x{}:{}",
            info.sha256, resource.thumb_sha256, info.width, info.height, info.duration_ms
        );
        let payload_hash = SendTextRequest::compute_payload_hash(
            scope.session_generation,
            &target,
            &digest,
            deadline_ms,
        );
        let request = SendTextRequest {
            request_id: request_id.clone(),
            session_identity: session.clone(),
            target,
            text: digest,
            payload_hash,
            deadline_ms,
        };
        actor
            .submit_send(request)
            .map_err(|error| format!("video request rejected: {error:?}"))?;
        let wire_seq = actor
            .dispatch_begin(&request_id)
            .map_err(|error| format!("video dispatch preparation failed: {error:?}"))?;
        let timeout_ms = actor.remaining_timeout_ms(&request_id).unwrap_or_default();
        let dispatch = CoreToBridgeMsg::DispatchVideo {
            scope,
            request_id: request_id.clone(),
            wire_seq,
            timeout_ms,
            chat_type,
            peer_uin: peer_uin.into(),
            video_path: resource.video_path.clone(),
            thumb_path: resource.thumb_path.clone(),
            video_sha256: info.sha256.clone(),
            thumb_sha256: resource.thumb_sha256.clone(),
            size: info.size,
            thumb_size: resource.thumb_size,
            width: info.width,
            height: info.height,
            duration_ms: info.duration_ms,
        };
        self.dispatch_out
            .lock()
            .map_err(|_| "dispatch queue lock poisoned")?
            .push(dispatch);
        self.bridge_wake.store(true, Ordering::Relaxed);
        Ok(request_id)
    }

    pub fn submit_image(
        &self,
        kind: caligo_model::SessionKind,
        peer_uin: &str,
        png: Vec<u8>,
        deadline_ms: u64,
    ) -> Result<String, String> {
        let group = kind == caligo_model::SessionKind::Group;
        let metadata = caligo_model::image::inspect(&png)
            .map_err(|_| "invalid image request".to_string())?;
        if !positive_decimal(peer_uin)
            || (!group && peer_uin == self.config.account)
            || !(1..=30_000).contains(&deadline_ms)
        {
            return Err("invalid image request".into());
        }
        let mut actor = self
            .actor
            .lock()
            .map_err(|_| "account actor lock poisoned")?;
        let (Some(session), Some(connection)) = (actor.session(), actor.connection()) else {
            return Err("no active QQ session".into());
        };
        let scope = QueryScope {
            account: session.account.0.clone(),
            host_nonce: session.host.host_nonce,
            session_generation: session.session_generation,
            connection_epoch: connection.connection_epoch,
        };
        let chat_type = if group { 2 } else { 1 };
        if !self
            .query_broker
            .supports_outbound_image(&scope, chat_type, metadata.format)
        {
            return Err("current bridge did not advertise this image format send".into());
        }
        let sequence = self
            .api_request_seq
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .map_err(|_| "request ID sequence exhausted")?;
        let request_id = format!("image-{:016x}-{sequence}", self.core_nonce);
        let target = caligo_model::SessionKey::new(&scope.account, kind, peer_uin);
        // Reuse the ledger's hashed submission envelope without retaining media bytes.
        use sha2::{Digest, Sha256};
        let digest = format!("image:{}", caligo_model::hex::hex_lower(Sha256::digest(&png)));
        let payload_hash = SendTextRequest::compute_payload_hash(
            scope.session_generation,
            &target,
            &digest,
            deadline_ms,
        );
        let request = SendTextRequest {
            request_id: request_id.clone(),
            session_identity: session.clone(),
            target,
            text: digest,
            payload_hash,
            deadline_ms,
        };
        actor
            .submit_send(request)
            .map_err(|error| format!("image request rejected: {error:?}"))?;
        let wire_seq = actor
            .dispatch_begin(&request_id)
            .map_err(|error| format!("image dispatch preparation failed: {error:?}"))?;
        let timeout_ms = actor.remaining_timeout_ms(&request_id).unwrap_or_default();
        let dispatch = CoreToBridgeMsg::DispatchImage {
            scope,
            request_id: request_id.clone(),
            wire_seq,
            timeout_ms,
            chat_type,
            peer_uin: peer_uin.into(),
            png,
        };
        self.dispatch_out
            .lock()
            .map_err(|_| "dispatch queue lock poisoned")?
            .push(dispatch);
        self.bridge_wake.store(true, Ordering::Relaxed);
        Ok(request_id)
    }

    /// Submit one ordered text/mention/reply message through the durable send
    /// ledger. Reply targets were resolved from MessageStore action-side.
    pub fn submit_rich(
        &self,
        kind: caligo_model::SessionKind,
        peer_uin: &str,
        segments: Vec<SendSegment>,
        deadline_ms: u64,
    ) -> Result<String, String> {
        let group = kind == caligo_model::SessionKind::Group;
        let chat_type = if group { 2 } else { 1 };
        if !positive_decimal(peer_uin)
            || (!group && peer_uin == self.config.account)
            || !(1..=30_000).contains(&deadline_ms)
            || segments.is_empty()
            || segments.len() > MAX_SEND_SEGMENTS
        {
            return Err("invalid rich request".into());
        }
        let decimal = |value: &str| {
            !value.is_empty() && value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit())
        };
        let mut text_bytes = 0usize;
        let mut has_reply = false;
        let mut has_mention = false;
        let mut has_face = false;
        let mut has_json = false;
        let mut has_markdown = false;
        let mut has_forward = false;
        for segment in &segments {
            match segment {
                SendSegment::Text { text } => text_bytes += text.len(),
                SendSegment::Mention { qq, uid, name } => {
                    let resolved = !name.is_empty()
                        && if qq == "all" {
                            uid == "all"
                        } else {
                            uid.len() > 2
                                && uid.starts_with("u_")
                                && uid[2..].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                        };
                    if !group || !resolved || (qq != "all" && !positive_decimal(qq)) {
                        return Err("invalid or unresolved mention request".into());
                    }
                    has_mention = true;
                }
                SendSegment::Reply { target } => {
                    if target.peer_chat_type != chat_type
                        || target.peer_uin != peer_uin
                        || !positive_decimal(&target.replay_msg_id)
                        || !positive_decimal(&target.replay_msg_seq)
                        || !positive_decimal(&target.sender_uin)
                        || target
                            .reply_msg_client_seq
                            .as_deref()
                            .is_some_and(|seq| !decimal(seq))
                        || (chat_type == 1 && target.reply_msg_client_seq.is_none())
                    {
                        return Err("invalid reply request".into());
                    }
                    has_reply = true;
                }
                SendSegment::Face { id } => {
                    if *id > caligo_model::onebot_traits::MAX_FACE_INDEX {
                        return Err("invalid face index".into());
                    }
                    has_face = true;
                }
                SendSegment::Json { data } => {
                    if data.is_empty()
                        || data.len() > MAX_RICH_TEXT_BYTES
                        || !matches!(
                            serde_json::from_str::<serde_json::Value>(data),
                            Ok(serde_json::Value::Object(_))
                        )
                    {
                        return Err("invalid json request".into());
                    }
                    text_bytes = text_bytes.saturating_add(data.len());
                    has_json = true;
                }
                SendSegment::Markdown { content } => {
                    if content.is_empty() || content.len() > MAX_RICH_TEXT_BYTES {
                        return Err("invalid markdown request".into());
                    }
                    text_bytes = text_bytes.saturating_add(content.len());
                    has_markdown = true;
                }
                SendSegment::Forward { nodes } => {
                    if !caligo_model::onebot_traits::validate_forward_nodes(nodes) {
                        return Err("invalid forward request".into());
                    }
                    has_forward = true;
                }
            }
        }
        if (has_json || has_markdown || has_forward) && segments.len() != 1 {
            return Err("json/markdown/forward must be sent alone".into());
        }
        if text_bytes > MAX_RICH_TEXT_BYTES {
            return Err("rich text exceeds limit".into());
        }
        let mut actor = self.actor.lock().map_err(|_| "account actor lock poisoned")?;
        let (Some(session), Some(connection)) = (actor.session(), actor.connection()) else {
            return Err("no active QQ session".into());
        };
        let scope = QueryScope {
            account: session.account.0.clone(),
            host_nonce: session.host.host_nonce,
            session_generation: session.session_generation,
            connection_epoch: connection.connection_epoch,
        };
        if (has_reply && !self.query_broker.supports_reply(&scope, chat_type))
            || (has_mention && !self.query_broker.supports_mention(&scope, chat_type))
            || (has_face && !self.query_broker.supports_face(&scope, chat_type))
            || (has_json && !self.query_broker.supports_json(&scope, chat_type))
            || (has_markdown && !self.query_broker.supports_markdown(&scope, chat_type))
            || (has_forward && !self.query_broker.supports_forward(&scope, chat_type))
        {
            return Err("current bridge did not advertise this rich send".into());
        }
        let sequence = self
            .api_request_seq
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| next.checked_add(1))
            .map_err(|_| "request ID sequence exhausted")?;
        let request_id = format!("rich-{:016x}-{sequence}", self.core_nonce);
        let target = caligo_model::SessionKey::new(&scope.account, kind, peer_uin);
        use sha2::{Digest, Sha256};
        let encoded = serde_json::to_vec(&segments).map_err(|_| "rich request encoding failed")?;
        let digest = format!("rich:{}", caligo_model::hex::hex_lower(Sha256::digest(&encoded)));
        let payload_hash = SendTextRequest::compute_payload_hash(
            scope.session_generation,
            &target,
            &digest,
            deadline_ms,
        );
        let request = SendTextRequest {
            request_id: request_id.clone(),
            session_identity: session.clone(),
            target,
            text: digest,
            payload_hash,
            deadline_ms,
        };
        actor
            .submit_send(request)
            .map_err(|error| format!("rich request rejected: {error:?}"))?;
        let wire_seq = actor
            .dispatch_begin(&request_id)
            .map_err(|error| format!("rich dispatch preparation failed: {error:?}"))?;
        let timeout_ms = actor.remaining_timeout_ms(&request_id).unwrap_or_default();
        let dispatch = CoreToBridgeMsg::DispatchRich {
            scope,
            request_id: request_id.clone(),
            wire_seq,
            timeout_ms,
            chat_type,
            peer_uin: peer_uin.into(),
            segments,
        };
        self.dispatch_out
            .lock()
            .map_err(|_| "dispatch queue lock poisoned")?
            .push(dispatch);
        self.bridge_wake.store(true, Ordering::Relaxed);
        Ok(request_id)
    }

    /// State for the same OneBot request, plus a durable public ID if its
    /// matching projected event has reached MessageStore.
    pub fn onebot_text_status(
        &self,
        request_id: &str,
        target: &caligo_model::SessionKey,
    ) -> Option<(caligo_model::ActionState, Option<i32>)> {
        let actor = self.actor.lock().ok()?;
        let state = actor.query_request(request_id)?;
        let message_id = match &state {
            caligo_model::ActionState::ConfirmedSuccess { native_id } => {
                actor.onebot_message_id(target, &native_id.0)
            }
            _ => None,
        };
        Some((state, message_id))
    }

    /// Subscribe one independent bounded transport queue to accepted OneBot
    /// message events. Transports never drain the actor's durable IPC cursor.
    pub fn subscribe_onebot_events(&self, name: &str) -> (u64, std::sync::mpsc::Receiver<String>) {
        self.onebot_events.lock().unwrap().subscribe(name)
    }

    /// Enable the OneBot V11 ordering rule: finish HTTP POST event handling
    /// before forwarding that event to WebSocket event subscribers.
    pub fn enable_onebot_http_post_ordering(&self) {
        self.onebot_http_post_ordered.store(true, Ordering::Relaxed);
    }

    pub fn subscribe_onebot_http_post_events(
        &self,
        name: &str,
    ) -> (u64, std::sync::mpsc::Receiver<String>) {
        self.onebot_http_post_events.lock().unwrap().subscribe(name)
    }

    pub fn unsubscribe_onebot_http_post_events(&self, id: u64) -> bool {
        self.onebot_http_post_events.lock().unwrap().unsubscribe(id)
    }

    pub fn unsubscribe_onebot_events(&self, id: u64) -> bool {
        self.onebot_events.lock().unwrap().unsubscribe(id)
    }

    /// Observe queue loss without consuming the transport's events.
    pub fn onebot_event_subscriber_dropped(&self, id: u64) -> Option<u64> {
        self.onebot_events.lock().unwrap().subscriber_dropped(id)
    }

    /// Same observation for the HTTP POST transport's independent queue.
    pub fn onebot_http_post_event_subscriber_dropped(&self, id: u64) -> Option<u64> {
        self.onebot_http_post_events
            .lock()
            .unwrap()
            .subscriber_dropped(id)
    }

    pub(crate) fn publish_onebot_event_json(&self, event_json: &str) {
        if self.onebot_http_post_ordered.load(Ordering::Relaxed) {
            let _ = self
                .onebot_http_post_events
                .lock()
                .unwrap()
                .publish(event_json);
        } else {
            self.publish_onebot_ws_event_json(event_json);
        }
    }

    pub(crate) fn publish_onebot_ws_event_json(&self, event_json: &str) {
        let _ = self.onebot_events.lock().unwrap().publish(event_json);
    }

    fn publish_onebot_message(&self, mut event: MsgEvent) {
        if event.direction != Direction::Incoming || event.source != EventSource::Recv {
            return;
        }
        let Some(self_id) = self.config.account.parse::<u64>().ok() else {
            return;
        };
        let Some(json) = ({
            let actor = self.actor.lock().unwrap();
            let message_id = if event.wrapper_message.is_some() {
                let Some(projection) = actor.wrapper_message_projection(&event) else {
                    return;
                };
                let message_id = projection.real_id;
                event.onebot_projection = Some(projection);
                message_id
            } else {
                let Some(message_id) = actor.onebot_message_id(&event.session, &event.native_id.0)
                else {
                    return;
                };
                message_id
            };
            crate::onebot_events::message_event_json(self_id, message_id, &event, actor.message_store())
        }) else {
            return;
        };
        self.publish_onebot_event_json(&json);
    }

    /// 阻塞运行:双 accept 循环;停止后收尾 actor(stop→close)。
    pub fn run(self: &Arc<Self>) -> Result<(), SessionError> {
        let (bridge_name, control_name) = self.pipe_names();
        eprintln!("[daemon] creating bridge pipe: {bridge_name}");
        let bridge_srv = PipeServer::create(&bridge_name).map_err(|e| {
            eprintln!("[daemon] create {bridge_name}: {e}");
            SessionError::Transport(e)
        })?;
        eprintln!("[daemon] bridge created ok; creating control pipe: {control_name}");
        let control_srv = PipeServer::create(&control_name).map_err(|e| {
            eprintln!("[daemon] create {control_name}: {e}");
            SessionError::Transport(e)
        })?;
        eprintln!("[daemon] both pipes created; spawning accept loops");
        let t_bridge = {
            let d = self.clone();
            std::thread::spawn(move || d.accept_loop(&bridge_srv, Role::Bridge))
        };
        let t_control = {
            let d = self.clone();
            std::thread::spawn(move || d.accept_loop(&control_srv, Role::Control))
        };
        let r1 = t_bridge.join().expect("bridge accept thread");
        let r2 = t_control.join().expect("control accept thread");
        // 收尾:取消未执行 → 在途显式 unknown → Closed。
        let mut actor = self.actor.lock().unwrap();
        // Preserve shutdown failures even when an earlier pipe owner also failed.
        actor.stop().and_then(|_| actor.close()).map_err(SessionError::Shutdown)?;
        r1.and(r2)
    }

    fn accept_loop(self: &Arc<Self>, srv: &PipeServer, role: Role) -> Result<(), SessionError> {
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let conn = match srv.accept(&self.stop) {
                Ok(c) => c,
                Err(TransportError::TimedOut) => continue,
                Err(e) => return Err(SessionError::Transport(e)),
            };
            // PID 校验:仅 bridge 连接(指定实例判据)。控制面客户端是
            // 本机的测试工具/执行者进程,凭 token 认证,不校验 PID。
            if role == Role::Bridge && self.config.expect_client_pid != 0 {
                match conn.client_pid() {
                    Ok(pid) if pid == self.config.expect_client_pid => {}
                    Ok(pid) => {
                        let err = SessionError::Frame(format!(
                            "bridge client pid {pid} != designated {}",
                            self.config.expect_client_pid
                        ));
                        eprintln!("[daemon] {err}");
                        // 仅拒此连接,不杀 accept 线程(否则控制面同被拖死)。
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        continue;
                    }
                    Err(e) => return Err(SessionError::Transport(e)),
                }
            }
            let serve_r = match role {
                Role::Bridge => self.serve_bridge(conn),
                Role::Control => self.serve_control(conn),
            };
            if let Err(e) = &serve_r {
                eprintln!("[daemon] {role:?} session error: {e}");
            }
            // A malformed/unknown request or a disconnected client only ends
            // this session; the listener must stay available for the next
            // reconnect and for the other role.
            // 排水窗:最终应答(Stopped/拒绝 ack)需要客户端先读走;
            // DisconnectNamedPipe 会丢弃未读数据,立即断开会吞掉收尾应答。
            std::thread::sleep(std::time::Duration::from_millis(200));
            srv.disconnect();
            if self.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
        }
    }

    fn hello_ack(
        accepted: bool,
        reject: Option<String>,
        build: &str,
        epoch: u64,
    ) -> serde_json::Value {
        serde_json::json!({
            "t": "hello_ack",
            "d": {
                "protocol_version": PROTOCOL_VERSION_V3,
                "core_build": build,
                "connection_epoch": epoch,
                "accepted": accepted,
                "reject_reason": reject,
            }
        })
    }

    fn serve_bridge(self: &Arc<Self>, conn: PipeConnection) -> Result<(), SessionError> {
        // 每连接独立帧流:半帧前缀不跨连接(见 FrameStream 合同)。
        let mut stream = FrameStream::new();
        // 连接代次:每条新 bridge 连接分配新 epoch(C1);旧连接不得以
        // 相同/更小 epoch 触发重连恢复。
        let epoch = self.epoch.fetch_add(1, Ordering::Relaxed) + 1;
        self.query_broker.reset(epoch);
        let session_open = Arc::new(AtomicBool::new(true));
        let _query_session = BridgeQuerySession {
            daemon: self,
            epoch,
            open: session_open.clone(),
        };
        let _login_session = BridgeLoginSession {
            daemon: self.as_ref(),
            epoch,
        };
        // 握手:版本 → 认证 → 角色 → 基线/账号/代次。
        let hello: BridgeMsg = stream.recv_json(&conn, &self.stop)?;
        let BridgeMsg::Hello {
            protocol_version,
            business_protocol_revision,
            bridge_build,
            auth_token,
            role,
            session_generation,
            account,
            module_baseline,
            host_nonce,
            host_process_created_utc,
        } = hello
        else {
            send_json(&conn, &Self::reject_val("first message must be hello"))?;
            return Ok(());
        };
        let reject = |reason: String| {
            let _ = send_json(
                &conn,
                &Self::hello_ack(false, Some(reason), &self.config.core_build, epoch),
            );
        };
        if let Err(e) = validate_bridge_hello_v3(
            protocol_version,
            business_protocol_revision,
            role,
            Role::Bridge,
            &self.config.core_build,
        ) {
            reject(e.to_string());
            return Ok(());
        }
        let expected = self.auth_hex.lock().unwrap().clone();
        if !validate_auth(&auth_token, &expected) {
            reject("auth failed".into());
            return Ok(());
        }
        if module_baseline != self.config.module_baseline {
            reject(format!("baseline mismatch: {module_baseline}"));
            return Ok(());
        }
        if account != self.config.account {
            reject(format!("account mismatch: {account}"));
            return Ok(());
        }
        // 会话绑定(首次 bridge 接入 = Bound→Active)。accepted 只在完整
        // 绑定/恢复成功后返回(C1:重连失败必须拒绝,不得吞错后照常受理)。
        {
            let mut actor = self.actor.lock().unwrap();
            // C9:宿主身份来自 bridge Hello(nonce + 创建时间 + OS PID),
            // 不再由 core 代填;daemon 只核对,不发明。
            let host = host_identity(
                conn.client_pid().unwrap_or(0),
                &host_process_created_utc,
                &module_baseline,
                &bridge_build,
                host_nonce,
            );
            let session = SessionIdentity {
                host,
                account: caligo_model::AccountId(account.clone()),
                session_generation,
            };
            if let Err(e) = actor.attach_session(session) {
                // 已绑定同代次且同宿主 → 幂等(重连场景);宿主实例不同
                // (QQ 重启/换宿主)必须显式拒绝,不得沿用旧绑定(T05)。
                let same = actor
                    .session()
                    .map(|s| {
                        s.session_generation == session_generation
                            && s.account.0 == account
                            && s.host.host_nonce == host_nonce
                            && s.host.pid == conn.client_pid().unwrap_or(0)
                            && s.host.process_created_utc == host_process_created_utc
                    })
                    .unwrap_or(false);
                if !same {
                    reject(format!("attach rejected: {e:?}"));
                    return Ok(());
                }
                if let Err(e) = actor.reconnect(self.conn_identity(epoch)) {
                    // 同代次重连但连接代次不前进(如旧连接重放)→ 拒绝。
                    reject(format!("reconnect rejected: {e:?}"));
                    return Ok(());
                }
            } else if let Err(e) = actor.mark_connection_ready(self.conn_identity(epoch)) {
                reject(format!("connection rejected: {e:?}"));
                return Ok(());
            }
        }
        self.query_broker.bind(QueryScope {
            account: account.clone(),
            host_nonce,
            session_generation,
            connection_epoch: epoch,
        });
        send_json(
            &conn,
            &Self::hello_ack(true, None, &self.config.core_build, epoch),
        )?;
        self.bridge_hello_seen.store(true, Ordering::Relaxed);

        // LAB 故障注入(T07):受理后不给 Stopped、不读在途入站字节直接断开。
        // worker 在 HelloAck 之后写入的事件停留在管道缓冲,随断开被丢弃 ——
        // worker 侧必须靠跨连接未确认窗口在新连接上重放对账。
        if self.config.test_fault_break_bridge_after_hello
            && !self.test_fault_armed.swap(true, Ordering::Relaxed)
        {
            std::thread::sleep(std::time::Duration::from_millis(300));
            {
                let mut actor = self.actor.lock().unwrap();
                actor.degrade("lab fault: break after hello");
            }
            return Ok(());
        }

        // 组合唤醒观察者:stop 或 dispatch 到达都会打断 bridge 会话的阻塞读
        // (read 以 50ms 粒度轮询 recv_wake)。观察者随会话结束退出。
        let recv_wake = Arc::new(AtomicBool::new(false));
        {
            let s_open = session_open.clone();
            let s_stop = self.stop.clone();
            let s_dispatch = self.bridge_wake.clone();
            let s_wake = recv_wake.clone();
            std::thread::spawn(move || loop {
                if !s_open.load(Ordering::Relaxed) {
                    return;
                }
                if s_stop.load(Ordering::Relaxed) || s_dispatch.load(Ordering::Relaxed) {
                    s_wake.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            });
        }

        // 会话循环:泵出站(Dispatch)→ 阻塞等入站;派发/停止经 recv_wake
        // 唤醒阻塞读,消除"泵永不到来"的互等。
        loop {
            if self.stop.load(Ordering::Relaxed) {
                let _ = send_json(&conn, &CoreToBridgeMsg::Stopped {});
                return Ok(());
            }
            // 先清除唤醒,再泵出站:control 之后推入的派发会重新置位
            // bridge_wake(观察者随之置位 recv_wake),阻塞读最多 50ms 内返回。
            recv_wake.store(false, Ordering::Relaxed);
            let pending: Vec<CoreToBridgeMsg> =
                std::mem::take(&mut *self.dispatch_out.lock().unwrap());
            for mut m in pending {
                let dispatched_image_format = match &m {
                    CoreToBridgeMsg::DispatchImage { png, .. } => {
                        caligo_model::image::inspect(png).ok().map(|metadata| metadata.format)
                    }
                    _ => None,
                };
                let media = match &mut m {
                    CoreToBridgeMsg::DispatchPrivateVoice { scope, request_id, timeout_ms, .. } =>
                        Some((scope, request_id, timeout_ms, 1u8, 0u32)),
                    CoreToBridgeMsg::DispatchGroupVoice { scope, request_id, timeout_ms, .. } =>
                        Some((scope, request_id, timeout_ms, 2u8, 0u32)),
                    CoreToBridgeMsg::DispatchImage {scope,request_id,timeout_ms,chat_type,..} =>
                        Some((scope, request_id, timeout_ms, 3u8, *chat_type)),
                    CoreToBridgeMsg::DispatchVideo {scope,request_id,timeout_ms,chat_type,..} =>
                        Some((scope, request_id, timeout_ms, 4u8, *chat_type)),
                    CoreToBridgeMsg::DispatchFile {scope,request_id,timeout_ms,chat_type,..} =>
                        Some((scope, request_id, timeout_ms, 5u8, *chat_type)),
                    _ => None,
                };
                if let Some((scope, request_id, timeout_ms, kind, chat_type)) = media {
                    if scope.connection_epoch != epoch {
                        continue;
                    }
                    let mut actor = self.actor.lock().unwrap();
                    let remaining = actor.remaining_timeout_ms(request_id).unwrap_or_default();
                    let supported = match kind {
                        1 => self.query_broker.supports_private_voice(scope),
                        2 => self.query_broker.supports_group_voice(scope),
                        3 => dispatched_image_format.is_some_and(|format| {
                            self.query_broker
                                .supports_outbound_image(scope, chat_type, format)
                        }),
                        4 => self.query_broker.supports_video(scope, chat_type),
                        5 => self.query_broker.supports_file(scope, chat_type),
                        _ => false,
                    };
                    if remaining == 0 || !supported {
                        let _ = actor.bridge_result(request_id, NativeResult::Failure {
                            reason: "media expired or capability revoked before dispatch".into(),
                        });
                        continue;
                    }
                    *timeout_ms = remaining;
                }
                if let CoreToBridgeMsg::DispatchRich {
                    scope,
                    request_id,
                    timeout_ms,
                    chat_type,
                    segments,
                    ..
                } = &mut m
                {
                    if scope.connection_epoch == epoch {
                        let mut actor = self.actor.lock().unwrap();
                        let remaining = actor.remaining_timeout_ms(request_id).unwrap_or_default();
                        let has_reply = segments
                            .iter()
                            .any(|segment| matches!(segment, SendSegment::Reply { .. }));
                        let has_mention = segments
                            .iter()
                            .any(|segment| matches!(segment, SendSegment::Mention { .. }));
                        let has_face = segments
                            .iter()
                            .any(|segment| matches!(segment, SendSegment::Face { .. }));
                        let has_json = segments
                            .iter()
                            .any(|segment| matches!(segment, SendSegment::Json { .. }));
                        let has_markdown = segments
                            .iter()
                            .any(|segment| matches!(segment, SendSegment::Markdown { .. }));
                        let has_forward = segments
                            .iter()
                            .any(|segment| matches!(segment, SendSegment::Forward { .. }));
                        let supported = (!has_reply
                            || self.query_broker.supports_reply(scope, *chat_type))
                            && (!has_mention
                                || self.query_broker.supports_mention(scope, *chat_type))
                            && (!has_face
                                || self.query_broker.supports_face(scope, *chat_type))
                            && (!has_json
                                || self.query_broker.supports_json(scope, *chat_type))
                            && (!has_markdown
                                || self.query_broker.supports_markdown(scope, *chat_type))
                            && (!has_forward
                                || self.query_broker.supports_forward(scope, *chat_type));
                        if remaining == 0 || !supported {
                            let _ = actor.bridge_result(request_id, NativeResult::Failure {
                                reason: "rich segment expired or capability revoked before dispatch"
                                    .into(),
                            });
                            continue;
                        }
                        *timeout_ms = remaining;
                    }
                }
                if let CoreToBridgeMsg::Query {
                    request_id,
                    scope,
                    timeout_ms,
                    ..
                } = &mut m
                {
                    let Some(remaining) =
                        self.query_broker.dispatch_timeout(epoch, request_id, scope)
                    else {
                        continue;
                    };
                    *timeout_ms = remaining;
                }
                if let CoreToBridgeMsg::LoginRefresh { scope } = &m {
                    if scope.connection_epoch != epoch {
                        continue;
                    }
                }
                send_json(&conn, &m)?;
            }
            match stream.recv_json::<BridgeMsg>(&conn, &recv_wake) {
                Ok(msg) => match msg {
                    BridgeMsg::QueryCapabilities {
                        revision,
                        scope,
                        capabilities,
                    } => {
                        if !self
                            .query_broker
                            .advertise(epoch, revision, &scope, capabilities)
                        {
                            send_json(
                                &conn,
                                &CoreToBridgeMsg::Reject {
                                    reason: "invalid query capability advertisement".into(),
                                },
                            )?;
                        }
                    }
                    BridgeMsg::SendCapabilities {
                        scope,
                        private_text,
                        group_text,
                        private_voice,
                        group_voice,
                        private_image,
                        group_image,
                        private_reply,
                        group_reply,
                        group_mention,
                        private_face,
                        group_face,
                        private_json,
                        group_json,
                        private_markdown,
                        group_markdown,
                        private_forward,
                        group_forward,
                        private_video,
                        group_video,
                        private_file,
                        group_file,
                    } => {
                        // A wrong-scope advertisement is ignored and cannot grant authority.
                        let _ = self.query_broker.advertise_send(
                            epoch,
                            &scope,
                            private_text,
                            group_text,
                            private_voice,
                            group_voice,
                            private_image,
                            group_image,
                            private_reply,
                            group_reply,
                            group_mention,
                            private_face,
                            group_face,
                            private_json,
                            group_json,
                            private_markdown,
                            group_markdown,
                            private_forward,
                            group_forward,
                            private_video,
                            group_video,
                            private_file,
                            group_file,
                        );
                    }
                    BridgeMsg::ImageCapabilities {
                        scope,
                        capabilities,
                    } => {
                        if !self
                            .query_broker
                            .advertise_image_capabilities(epoch, &scope, capabilities)
                        {
                            send_json(
                                &conn,
                                &CoreToBridgeMsg::Reject {
                                    reason: "invalid image capability advertisement".into(),
                                },
                            )?;
                        }
                    }
                    BridgeMsg::QueryResult {
                        request_id,
                        scope,
                        outcome,
                    } => {
                        self.query_broker
                            .complete(epoch, &request_id, &scope, outcome);
                    }
                    BridgeMsg::LoginState { scope, state } => {
                        if !self.apply_bridge_login_state(epoch, scope, state) {
                            send_json(
                                &conn,
                                &CoreToBridgeMsg::Reject {
                                    reason: "invalid or stale login state".into(),
                                },
                            )?;
                        }
                    }
                    BridgeMsg::NativeStarted { request_id } => {
                        let mut actor = self.actor.lock().unwrap();
                        let applied = actor.bridge_started(&request_id).is_ok();
                        let already_applied = actor
                            .query_request(&request_id)
                            .map(|state| {
                                matches!(
                                    state,
                                    caligo_model::ActionState::NativeStarted
                                        | caligo_model::ActionState::ConfirmedSuccess { .. }
                                        | caligo_model::ActionState::AcceptedUnconfirmed
                                        | caligo_model::ActionState::ConfirmedFailure { .. }
                                        | caligo_model::ActionState::DeliveryUnknown
                                )
                            })
                            .unwrap_or(false);
                        drop(actor);
                        if applied || already_applied {
                            send_json(&conn, &CoreToBridgeMsg::NativeStartedAck { request_id })?;
                        }
                    }
                    BridgeMsg::SendResult {
                        request_id,
                        notice_id,
                        outcome,
                    } => {
                        let terminal = !matches!(&outcome, OutcomePayload::AcceptedUnconfirmed);
                        let result = match outcome {
                            OutcomePayload::Success { native_id } if !native_id.is_empty() => {
                                NativeResult::Success {
                                    native_id: NativeMessageId(native_id),
                                }
                            }
                            OutcomePayload::Success { .. }
                            | OutcomePayload::AcceptedUnconfirmed => {
                                NativeResult::AcceptedUnconfirmed
                            }
                            OutcomePayload::Failure { reason } => NativeResult::Failure { reason },
                            OutcomePayload::Unknown { reason } => NativeResult::Unknown { reason },
                        };
                        let applied = {
                            let mut actor = self.actor.lock().unwrap();
                            actor.bridge_result(&request_id, result).is_ok()
                        };
                        if applied {
                            if self.config.test_fault_break_bridge_after_result
                                && !self.test_result_fault_armed.swap(true, Ordering::Relaxed)
                            {
                                self.actor
                                    .lock()
                                    .unwrap()
                                    .degrade("lab fault: break after durable result before ack");
                                session_open.store(false, Ordering::Relaxed);
                                return Ok(());
                            }
                            send_json(
                                &conn,
                                &CoreToBridgeMsg::SendResultAck {
                                    request_id,
                                    notice_id,
                                    terminal,
                                },
                            )?;
                        }
                    }
                    BridgeMsg::Event { event } => {
                        // wire seq = worker 本地序号(EventAck 的回显键;窗口
                        // 前移以此为准 —— 抑制回显 0 曾致重放风暴,D8 现场)。
                        let wire_seq = event.event_seq;
                        let accepted_event = self.to_event(event);
                        if let Some(image) = accepted_event
                            .wrapper_message
                            .as_ref()
                            .and_then(|record| record.image())
                        {
                            let scope = QueryScope {
                                account: account.clone(),
                                host_nonce,
                                session_generation,
                                connection_epoch: epoch,
                            };
                            let self_sent = image.sender_uin == account;
                            let allowed = if self_sent {
                                self.query_broker.supports_outbound_image(
                                    &scope,
                                    image.chat_type,
                                    image.format,
                                )
                            } else {
                                self.query_broker.supports_inbound_image(
                                    &scope,
                                    image.chat_type,
                                    image.format,
                                )
                            };
                            if !allowed {
                                send_json(
                                    &conn,
                                    &CoreToBridgeMsg::EventAck {
                                        event_seq: wire_seq,
                                        suppressed: true,
                                    },
                                )?;
                                continue;
                            }
                        }
                        let receipt = self.actor.lock().unwrap().on_event(accepted_event.clone());
                        if matches!(&receipt, Ok(crate::runtime::EventReceipt::Published { .. })) {
                            // The actor journal and MessageStore append have both
                            // succeeded before any network transport sees it.
                            self.publish_onebot_message(accepted_event);
                        }
                        let (seq, suppressed) = match receipt {
                            Ok(r) => match r {
                                crate::runtime::EventReceipt::Published { .. } => (wire_seq, false),
                                crate::runtime::EventReceipt::DuplicateSuppressed => {
                                    (wire_seq, true)
                                }
                                crate::runtime::EventReceipt::AuditedOldGeneration { .. } => {
                                    (wire_seq, false)
                                }
                            },
                            Err(reason) => {
                                eprintln!("[daemon] event not durably accepted; leave it unacked: {reason:?}");
                                // The resident retains this event until EventAck.
                                // End this connection without an ACK so the replay
                                // path can retry a failed MessageStore append.
                                session_open.store(false, Ordering::Relaxed);
                                return Ok(());
                            }
                        };
                        send_json(
                            &conn,
                            &CoreToBridgeMsg::EventAck {
                                event_seq: seq,
                                suppressed,
                            },
                        )?;
                    }
                    BridgeMsg::Health { .. } => {
                        send_json(&conn, &CoreToBridgeMsg::HealthAck {})?;
                    }
                    BridgeMsg::Stop {} => {
                        let _ = send_json(&conn, &CoreToBridgeMsg::Stopped {});
                        session_open.store(false, Ordering::Relaxed);
                        return Ok(());
                    }
                    BridgeMsg::Hello { .. } => {
                        send_json(
                            &conn,
                            &CoreToBridgeMsg::Reject {
                                reason: "duplicate hello".into(),
                            },
                        )?;
                    }
                },
                Err(SessionError::Transport(TransportError::TimedOut)) => {
                    if self.stop.load(Ordering::Relaxed) {
                        let _ = send_json(&conn, &CoreToBridgeMsg::Stopped {});
                        session_open.store(false, Ordering::Relaxed);
                        return Ok(());
                    }
                    continue;
                }
                Err(SessionError::Transport(TransportError::BrokenPipe)) => {
                    // bridge 断连:停止派发准入;允许重连(recovery 契约)。
                    let mut actor = self.actor.lock().unwrap();
                    actor.degrade("bridge disconnected");
                    session_open.store(false, Ordering::Relaxed);
                    return Ok(());
                }
                Err(e) => {
                    session_open.store(false, Ordering::Relaxed);
                    return Err(e);
                }
            }
        }
    }

    fn serve_control(self: &Arc<Self>, conn: PipeConnection) -> Result<(), SessionError> {
        let mut stream = FrameStream::new();
        let hello: ControlMsg = stream.recv_json(&conn, &self.stop)?;
        let ControlMsg::Hello {
            protocol_version,
            auth_token,
            role,
            ..
        } = hello
        else {
            let _ = send_json(
                &conn,
                &CoreToControlMsg::Reject {
                    reason: "first message must be hello".into(),
                },
            );
            return Ok(());
        };
        let epoch = self.epoch.load(Ordering::Relaxed);
        let ack = |accepted: bool,
                   reject: Option<String>,
                   conn: &PipeConnection|
         -> Result<(), SessionError> {
            send_json(
                conn,
                &CoreToControlMsg::HelloAck {
                    protocol_version: PROTOCOL_VERSION_V3,
                    core_build: self.config.core_build.clone(),
                    connection_epoch: epoch,
                    accepted,
                    reject_reason: reject,
                },
            )
        };
        if let Err(e) = validate_hello_v3(
            protocol_version,
            role,
            Role::Control,
            &self.config.core_build,
        ) {
            ack(false, Some(e.to_string()), &conn)?;
            return Ok(());
        }
        let expected = self.auth_hex.lock().unwrap().clone();
        if !validate_auth(&auth_token, &expected) {
            ack(false, Some("auth failed".into()), &conn)?;
            return Ok(());
        }
        ack(true, None, &conn)?;

        loop {
            if self.stop.load(Ordering::Relaxed) {
                let _ = send_json(&conn, &CoreToControlMsg::Stopped {});
                return Ok(());
            }
            match stream.recv_json::<ControlMsg>(&conn, &self.stop) {
                Ok(msg) => match msg {
                    ControlMsg::SendText {
                        request_id,
                        target,
                        text,
                        deadline_ms,
                    } => {
                        let mut actor = self.actor.lock().unwrap();
                        let Some(session) = actor.session().cloned() else {
                            send_json(
                                &conn,
                                &CoreToControlMsg::Reject {
                                    reason: "no active session".into(),
                                },
                            )?;
                            continue;
                        };
                        let req = SendTextRequest {
                            request_id: request_id.clone(),
                            session_identity: session,
                            target: caligo_target(&target),
                            text,
                            payload_hash: 0,
                            deadline_ms,
                        };
                        let req = SendTextRequest {
                            payload_hash: SendTextRequest::compute_payload_hash(
                                req.session_identity.session_generation,
                                &req.target,
                                &req.text,
                                deadline_ms,
                            ),
                            ..req
                        };
                        match actor.submit_send(req.clone()) {
                            Ok(state) => {
                                // 受理即派发(dispatch_intent 窗口显式化)。
                                if let Ok(wire_seq) = actor.dispatch_begin(&request_id) {
                                    let timeout_ms =
                                        actor.remaining_timeout_ms(&request_id).unwrap_or_default();
                                    self.dispatch_out.lock().unwrap().push(
                                        CoreToBridgeMsg::Dispatch {
                                            request_id: request_id.clone(),
                                            wire_seq,
                                            timeout_ms,
                                            target,
                                            text: req.text,
                                        },
                                    );
                                    self.bridge_wake.store(true, Ordering::Relaxed);
                                }
                                send_json(
                                    &conn,
                                    &CoreToControlMsg::SendAccepted {
                                        request_id,
                                        state: format!("{state:?}"),
                                    },
                                )?;
                            }
                            Err(e) => {
                                send_json(
                                    &conn,
                                    &CoreToControlMsg::Reject {
                                        reason: format!("{e:?}"),
                                    },
                                )?;
                            }
                        }
                    }
                    ControlMsg::QueryRequest { request_id } => {
                        let actor = self.actor.lock().unwrap();
                        let (state, native_id) = match actor.request_summary(&request_id) {
                            Some(s) => (
                                Some(format!("{:?}", s.state)),
                                native_of_summary(&actor, &request_id),
                            ),
                            None => (None, None),
                        };
                        send_json(
                            &conn,
                            &CoreToControlMsg::QueryResult {
                                request_id,
                                state,
                                native_id,
                            },
                        )?;
                    }
                    ControlMsg::CancelQueued { request_id } => {
                        let mut actor = self.actor.lock().unwrap();
                        let verdict = match actor.cancel_queued(&request_id) {
                            Ok(v) => match v {
                                crate::runtime::CancelOutcome::CancelledUnsent => {
                                    "cancelled_unsent"
                                }
                                crate::runtime::CancelOutcome::TooLate => "too_late",
                                crate::runtime::CancelOutcome::NotFound => "not_found",
                            },
                            Err(_) => "rejected",
                        };
                        send_json(
                            &conn,
                            &CoreToControlMsg::CancelResult {
                                request_id,
                                verdict: verdict.into(),
                            },
                        )?;
                    }
                    ControlMsg::RevokeSession { reason } => {
                        let reason = match reason.as_str() {
                            "network_changed" => Some(crate::runtime::RevokeReason::NetworkChanged),
                            "identity_changed" => Some(crate::runtime::RevokeReason::IdentityChanged),
                            _ => None,
                        };
                        let reply = match reason {
                            None => CoreToControlMsg::RevokeAck {
                                accepted: false,
                                cancelled_unsent: 0,
                                delivery_unknown: 0,
                                session_generation: 0,
                                reject_reason: Some("unknown revoke reason".into()),
                            },
                            Some(reason) => {
                                let mut actor = self.actor.lock().unwrap();
                                match actor.revoke_session(reason) {
                                    Ok(report) => CoreToControlMsg::RevokeAck {
                                        accepted: true,
                                        cancelled_unsent: report.cancelled_unsent,
                                        delivery_unknown: report.delivery_unknown,
                                        session_generation: report.session_generation,
                                        reject_reason: None,
                                    },
                                    Err(error) => CoreToControlMsg::RevokeAck {
                                        accepted: false,
                                        cancelled_unsent: 0,
                                        delivery_unknown: 0,
                                        session_generation: 0,
                                        reject_reason: Some(format!("{error:?}")),
                                    },
                                }
                            }
                        };
                        send_json(&conn, &reply)?;
                    }
                    ControlMsg::DrainEvents { max } => {
                        let mut actor = self.actor.lock().unwrap();
                        let events: Vec<EventPayload> = actor
                            .drain_deliverables(max)
                            .into_iter()
                            .map(daemon_event_payload)
                            .collect();
                        send_json(&conn, &CoreToControlMsg::EventsBatch { events })?;
                    }
                    ControlMsg::Health {} => {
                        send_json(&conn, &CoreToControlMsg::HealthAck {})?;
                    }
                    ControlMsg::Stop {} => {
                        self.stop.store(true, Ordering::Relaxed);
                        self.query_broker.disconnect(self.connection_epoch());
                        send_json(&conn, &CoreToControlMsg::Stopped {})?;
                        return Ok(());
                    }
                    ControlMsg::Hello { .. } => {
                        send_json(
                            &conn,
                            &CoreToControlMsg::Reject {
                                reason: "duplicate hello".into(),
                            },
                        )?;
                    }
                },
                Err(SessionError::Transport(TransportError::TimedOut)) => continue,
                Err(SessionError::Transport(TransportError::BrokenPipe)) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }

    fn conn_identity(&self, epoch: u64) -> caligo_model::ConnectionIdentity {
        caligo_model::ConnectionIdentity {
            core_instance_nonce: self.core_nonce,
            connection_epoch: epoch,
            protocol_version: PROTOCOL_VERSION_V3,
        }
    }

    fn to_event(&self, p: EventPayload) -> MsgEvent {
        let session = caligo_target(&p.session);
        MsgEvent {
            event_seq: 0,
            session_generation: p.session_generation,
            session,
            direction: match p.direction.as_str() {
                "self_sent" => Direction::SelfSent,
                _ => Direction::Incoming,
            },
            sender: p.sender,
            native_id: NativeMessageId(p.native_id),
            text: p.text,
            platform_time: p.platform_time,
            wrapper_message: p.wrapper_message,
            onebot_projection: p.onebot_projection,
            observed_at_unix_ms: p.observed_at_unix_ms,
            source: match p.source.as_str() {
                "update" => EventSource::Update,
                "history_backfill" => EventSource::HistoryBackfill,
                _ => EventSource::Recv,
            },
        }
    }

    fn reject_val(reason: &str) -> serde_json::Value {
        serde_json::json!({ "t": "reject", "d": { "reason": reason } })
    }
}

impl StoreReader for Daemon {
    fn image_info(&self, file: &str) -> Option<caligo_model::capability::ImageInfo> {
        self.actor.lock().ok()?.image_info(file)
    }

    fn voice_info(&self, file: &str) -> Option<caligo_model::capability::VoiceInfo> {
        self.actor.lock().ok()?.voice_info(file)
    }

    fn voice_record(&self, file: &str) -> Option<(caligo_model::capability::VoiceInfo, HostQuery)> {
        self.actor.lock().ok()?.voice_record(file)
    }

    fn get_msg(&self, message_id: i32) -> Option<StoredMessageView> {
        self.actor.lock().ok()?.get_msg(message_id)
    }

    fn login_info(&self) -> Option<(u64, String)> {
        if let Some(info) = self.cached_login_info() {
            if let Ok(user_id) = info.user_id.parse::<u64>() {
                return Some((user_id, info.nickname));
            }
        }
        self.actor.lock().ok()?.login_info()
    }

    fn online_status(&self) -> Option<bool> {
        self.actor.lock().ok()?.online_status()
    }

    fn group_peers(&self) -> Vec<String> {
        self.actor
            .lock()
            .map(|a| a.group_peers())
            .unwrap_or_default()
    }

    fn reply_reference(&self, message_id: i32) -> Option<caligo_model::onebot_traits::ReplyReference> {
        self.actor.lock().ok()?.reply_reference(message_id)
    }

    fn forward_reference(
        &self,
        message_id: i32,
    ) -> Option<caligo_model::onebot_traits::ForwardReference> {
        self.actor.lock().ok()?.forward_reference(message_id)
    }

    fn forward_reference_by_res_id(
        &self,
        res_id: &str,
    ) -> Option<caligo_model::onebot_traits::ForwardReference> {
        self.actor.lock().ok()?.forward_reference_by_res_id(res_id)
    }
}

fn native_of_summary(actor: &AccountActor, id: &str) -> Option<String> {
    match actor.query_request(id) {
        Some(caligo_model::ActionState::ConfirmedSuccess { native_id }) => Some(native_id.0),
        _ => None,
    }
}

fn daemon_event_payload(ev: MsgEvent) -> EventPayload {
    EventPayload {
        event_seq: ev.event_seq,
        session_generation: ev.session_generation,
        session: serde_json::json!({
            "account": ev.session.account.0,
            "kind": ev.session.kind.to_string(),
            "peer": ev.session.peer.0,
        }),
        direction: match ev.direction {
            Direction::Incoming => "incoming".into(),
            Direction::SelfSent => "self_sent".into(),
        },
        sender: ev.sender,
        native_id: ev.native_id.0,
        text: ev.text,
        platform_time: ev.platform_time,
        wrapper_message: ev.wrapper_message,
        onebot_projection: ev.onebot_projection,
        observed_at_unix_ms: ev.observed_at_unix_ms,
        source: match ev.source {
            EventSource::Recv => "recv".into(),
            EventSource::Update => "update".into(),
            EventSource::HistoryBackfill => "history_backfill".into(),
        },
    }
}

fn caligo_target(v: &serde_json::Value) -> caligo_model::SessionKey {
    let account = v
        .get("account")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let peer = v
        .get("peer")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let kind = match v.get("kind").and_then(|x| x.as_str()) {
        Some("group") => caligo_model::SessionKind::Group,
        _ => caligo_model::SessionKind::Private,
    };
    caligo_model::SessionKey::new(account, kind, peer)
}

/// 控制客户端(LAB 测试用):连接、握手与请求/应答。
pub struct ControlClient {
    pub conn: PipeConnection,
    stream: FrameStream,
}

impl ControlClient {
    pub fn connect(name: &str, auth_token: &str, client_build: &str) -> Result<Self, SessionError> {
        let conn = connect_client(name).map_err(SessionError::Transport)?;
        send_json(
            &conn,
            &ControlMsg::Hello {
                protocol_version: PROTOCOL_VERSION_V3,
                client_build: client_build.to_string(),
                auth_token: auth_token.to_string(),
                role: Role::Control,
            },
        )?;
        // 消费并核对 HelloAck(否则它会被当作第一条请求的应答)。
        let mut stream = FrameStream::new();
        match stream.recv_json::<CoreToControlMsg>(&conn, &AtomicBool::new(false))? {
            CoreToControlMsg::HelloAck {
                accepted,
                reject_reason,
                ..
            } => {
                if !accepted {
                    return Err(SessionError::Frame(format!(
                        "hello rejected: {}",
                        reject_reason.unwrap_or_default()
                    )));
                }
            }
            other => {
                return Err(SessionError::Frame(format!(
                    "expected hello_ack, got {other:?}"
                )));
            }
        }
        Ok(Self { conn, stream })
    }

    pub fn request(&mut self, msg: ControlMsg) -> Result<CoreToControlMsg, SessionError> {
        send_json(&self.conn, &msg)?;
        self.stream.recv_json(&self.conn, &AtomicBool::new(false))
    }
}

/// bridge 侧 LAB 客户端(真机由 resident+worker 驱动;测试用同一管道语义)。
pub struct BridgeClient {
    pub conn: PipeConnection,
    stream: FrameStream,
}

impl BridgeClient {
    /// `host_nonce`/`host_created_utc`:宿主实例身份(v3;LAB 显式提供)。
    pub fn connect(
        name: &str,
        auth_token: &str,
        bridge_build: &str,
        session_generation: u64,
        account: &str,
        module_baseline: &str,
        host_nonce: u64,
        host_created_utc: &str,
    ) -> Result<Self, SessionError> {
        let conn = connect_client(name).map_err(SessionError::Transport)?;
        send_json(
            &conn,
            &BridgeMsg::Hello {
                protocol_version: PROTOCOL_VERSION_V3,
                business_protocol_revision: BUSINESS_PROTOCOL_REVISION,
                bridge_build: bridge_build.to_string(),
                auth_token: auth_token.to_string(),
                role: Role::Bridge,
                session_generation,
                account: account.to_string(),
                module_baseline: module_baseline.to_string(),
                host_nonce,
                host_process_created_utc: host_created_utc.to_string(),
            },
        )?;
        // 消费并核对 HelloAck。
        let mut stream = FrameStream::new();
        match stream.recv_json::<CoreToBridgeMsg>(&conn, &AtomicBool::new(false))? {
            CoreToBridgeMsg::HelloAck {
                accepted,
                reject_reason,
                ..
            } => {
                if !accepted {
                    return Err(SessionError::Frame(format!(
                        "hello rejected: {}",
                        reject_reason.unwrap_or_default()
                    )));
                }
            }
            other => {
                return Err(SessionError::Frame(format!(
                    "expected hello_ack, got {other:?}"
                )));
            }
        }
        Ok(Self { conn, stream })
    }

    pub fn send(&self, msg: &BridgeMsg) -> Result<(), SessionError> {
        send_json(&self.conn, msg)
    }

    pub fn recv(&mut self) -> Result<CoreToBridgeMsg, SessionError> {
        self.stream.recv_json(&self.conn, &AtomicBool::new(false))
    }
}

#[cfg(test)]
mod login_cache_tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caligo-{tag}-{}-{}",
            std::process::id(),
            unix_ms_now()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn config(dir: &Path) -> DaemonConfig {
        DaemonConfig {
            pipe_prefix: format!("caligo-login-test-{}", unix_ms_now()),
            journal_path: dir.join("journal.jsonl"),
            module_baseline: "test".into(),
            account: "1694717255".into(),
            core_build: "test".into(),
            expect_client_pid: 0,
            runtime: RuntimeConfig::default(),
            test_fault_break_bridge_after_hello: false,
            test_fault_break_bridge_after_result: false,
        }
    }

    #[test]
    fn login_cache_is_default_and_survives_restart() {
        let dir = temp_dir("login-cache");
        let daemon = Daemon::start(config(&dir)).expect("first daemon");
        assert!(daemon.cached_login_info().is_none());
        daemon.remember_login_info("1694717255", "nick");
        let cached = daemon.cached_login_info().expect("cached");
        assert_eq!(cached.user_id, "1694717255");
        assert_eq!(cached.nickname, "nick");
        drop(daemon);

        let daemon = Daemon::start(config(&dir)).expect("second daemon");
        let cached = daemon.cached_login_info().expect("reloaded cache");
        assert_eq!(cached.user_id, "1694717255");
        assert_eq!(cached.nickname, "nick");
        assert_eq!(
            StoreReader::login_info(daemon.as_ref()),
            Some((1694717255, "nick".to_string()))
        );
        drop(daemon);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn login_cache_rejects_invalid_identity_and_account_drift() {
        let dir = temp_dir("login-cache-invalid");
        let daemon = Daemon::start(config(&dir)).expect("daemon");
        daemon.remember_login_info("0", "nick");
        assert!(daemon.cached_login_info().is_none());
        daemon.remember_login_info("1694717255", "");
        assert!(daemon.cached_login_info().is_none());

        let mut other = config(&dir);
        other.account = "10001".into();
        daemon.remember_login_info("1694717255", "nick");
        assert!(dir.join("login.private.json").exists());
        drop(daemon);
        let drifted = Daemon::start(other).expect("drifted daemon");
        assert!(drifted.cached_login_info().is_none());
        drop(drifted);
        std::fs::remove_dir_all(&dir).ok();
    }
}
