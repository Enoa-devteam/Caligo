//! Real TCP and AccountManager/Windows daemon tests. No QQ process is accessed.
#![cfg(windows)]

use caligo_core::account_manager::{AccountManager, AccountSpec, ManagerConfig, PortConfig};
use caligo_core::daemon::BridgeClient;
use caligo_core::ipc::{BridgeMsg, CoreToBridgeMsg, EventPayload};
use caligo_core::management_http::{ManagementHttpConfig, ManagementHttpServer};
use caligo_model::capability::{HostQuery, LoginInfo, QueryCapability, QueryData, QueryOutcome, QueryScope};
use caligo_model::ipc_v3::CAPABILITY_QUERY_REVISION;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(feature = "research")]
#[allow(dead_code)]
#[path = "../../caligo-bridge/tests/support/owner_fixture.rs"]
mod owner_fixture;

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
struct Lab {
    server: ManagementHttpServer,
    manager: Arc<Mutex<AccountManager>>,
    root: PathBuf,
}
impl Lab {
    fn new() -> Self {
        let unique = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(format!("caligo-management-http-{unique}"));
        let config = ManagerConfig {
            version: 1,
            accounts: [10001, 10002]
                .into_iter()
                .map(|account| AccountSpec {
                    account,
                    data_dir: format!("account-{account}"),
                    pipe_prefix: format!("caligo-ui-{unique}-{account}"),
                    module_baseline: "offline-http-lab".into(),
                    expect_client_pid: std::process::id(),
                    ports: PortConfig::default(),
                })
                .collect(),
        };
        config.save_atomic(&root).unwrap();
        let manager = Arc::new(Mutex::new(AccountManager::new(&root, config).unwrap()));
        let server = ManagementHttpServer::start(
            ManagementHttpConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                bearer_token: TOKEN.into(),
            },
            Arc::clone(&manager),
        )
        .unwrap();
        Self {
            server,
            manager,
            root,
        }
    }
    fn raw(&self, request: &str) -> (u16, String) {
        let (code, _, body) = self.raw_parts(request);
        (code, body)
    }
    fn raw_parts(&self, request: &str) -> (u16, String, String) {
        let mut stream = TcpStream::connect(self.server.local_addr()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        response_parts(&mut stream)
    }
    fn request(&self, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
        let payload = body.unwrap_or("");
        self.raw(&format!("{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}", self.server.local_addr(), payload.len()))
    }
    fn api(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let body = body.map(Value::to_string);
        let (code, text) = self.request(method, path, body.as_deref());
        (code, serde_json::from_str(&text).unwrap())
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        self.server.shutdown().unwrap();
        self.manager.lock().unwrap().shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn response(stream: &mut TcpStream) -> (u16, String) {
    let (code, _, body) = response_parts(stream);
    (code, body)
}
fn response_parts(stream: &mut TcpStream) -> (u16, String, String) {
    let mut bytes = Vec::new();
    loop {
        if let Some(index) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&bytes[..index]).unwrap();
            let length: usize = headers
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length: "))
                .unwrap()
                .parse()
                .unwrap();
            if bytes.len() >= index + 4 + length {
                assert_eq!(bytes.len(), index + 4 + length);
                break;
            }
        }
        let mut block = [0u8; 4096];
        let count = stream.read(&mut block).unwrap();
        assert_ne!(count, 0, "response closed before Content-Length completed");
        bytes.extend_from_slice(&block[..count]);
    }
    let text = String::from_utf8(bytes).unwrap();
    let (headers, body) = text.split_once("\r\n\r\n").unwrap();
    assert!(headers.contains("Cache-Control: no-store"));
    assert!(headers.contains("frame-ancestors 'none'"));
    assert!(headers.contains("img-src data:"));
    let code = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
    (code, headers.into(), body.into())
}

#[test]
fn selected_account_logs_follow_durable_messages_and_login_verifies_actual_result() {
    let lab = Lab::new();
    let eq = json!({});
    let accounts = "/v1/accounts";
    let first = "/v1/accounts/10001";
    let messages = format!("{first}/messages");
    let verify = format!("{first}/verify-login");
    let start = format!("{first}/start");
    let stop = format!("{first}/stop");
    let exact_account = "9007199254740993";
    let registered = lab.api("POST", accounts, Some(&json!({"account":exact_account})));
    assert_eq!(registered.0, 200);
    assert_eq!(registered.1["account"], exact_account);
    assert_eq!(ManagerConfig::load(&lab.root).unwrap().accounts[2].account.to_string(), exact_account);
    assert_eq!(lab.api("POST", accounts, Some(&json!({"account":exact_account}))).0, 409);
    assert_eq!(lab.api("GET", &messages, None).0, 409);
    assert_eq!(lab.api("POST", &start, Some(&eq)).0, 200);
    assert_eq!(lab.manager.lock().unwrap().running_accounts(), vec![10001]);
    assert_eq!(lab.api("POST", &verify, Some(&eq)).0, 409);
    assert_eq!(lab.api("GET", &messages, None).1["messages"], json!([]));
    let daemon = lab.manager.lock().unwrap().daemon(10001).unwrap();
    let mut bridge = BridgeClient::connect(
        &daemon.pipe_names().0, &daemon.auth_token(), "management-lab", 1, "10001",
        "offline-http-lab", 12, "2026-11-15T00:00:00Z",
    ).unwrap();
    let scope = QueryScope {
        account: "10001".into(), host_nonce: 12, session_generation: 1,
        connection_epoch: daemon.connection_epoch(),
    };
    bridge.send(&BridgeMsg::QueryCapabilities {
        revision: CAPABILITY_QUERY_REVISION, scope,
        capabilities: vec![QueryCapability::LoginInfo],
    }).unwrap();
    bridge.send(&BridgeMsg::Event { event: EventPayload {
        event_seq: 1,
        session_generation: 1,
        session: json!({"account":"10001","kind":"group","peer":"20001"}),
        direction: "incoming".into(),
        sender: "synthetic".into(),
        native_id: "never-exposed-native-id".into(),
        text: "<img src=x onerror=alert(1)> 测试消息".into(),
        platform_time: Some(1700000000),
        wrapper_message: None,
        onebot_projection: Some(caligo_model::OneBotMessageProjection {
            peer_id: 20001, sender_user_id: 9007199254740993, real_id: 77,
            time: 1700000000, sender_nickname: Some("测试发送者".into()),
            sub_type: Some("normal".into()), font: Some(0),
        }),
        observed_at_unix_ms: 1700000000000,
        source: "recv".into(),
    }}).unwrap();
    assert!(matches!(bridge.recv().unwrap(), CoreToBridgeMsg::EventAck { suppressed: false, .. }));
    let (code, snapshot) = lab.api("GET", &messages, None);
    assert_eq!(code, 200);
    assert_eq!(snapshot, json!({"account":"10001", "messages":[{
        "message_id":1, "time":1700000000, "chat_type":"group", "peer":"20001",
        "sender":exact_account, "nickname":"测试发送者",
        "preview":"<img src=x onerror=alert(1)> 测试消息"
    }]}));
    let address = lab.server.local_addr();
    assert_eq!(lab.raw(&format!("GET {messages} HTTP/1.1\r\nHost: {address}\r\n\r\n")).0, 401);
    let other = "/v1/accounts/10002";
    assert_eq!(lab.api("POST", &format!("{other}/start"), Some(&eq)).0, 200);
    assert_eq!(lab.api("GET", &format!("{other}/messages"), None).1["messages"], json!([]));
    let host = std::thread::spawn(move || {
        for user_id in ["10002", "10001"] {
            let CoreToBridgeMsg::Query { request_id, scope, query: HostQuery::LoginInfo, .. } = bridge.recv().unwrap()
            else { panic!("expected current-login query") };
            bridge.send(&BridgeMsg::QueryResult {
                request_id, scope, outcome: QueryOutcome::Success(QueryData::LoginInfo(LoginInfo {
                    user_id: user_id.into(), nickname: "合成 QQ".into(), online: true
                })),
            }).unwrap();
        }
        bridge
    });
    assert_eq!(lab.api("POST", &verify, Some(&eq)).0, 409);
    let (code, verified) = lab.api("POST", &verify, Some(&eq));
    assert_eq!(code, 200);
    assert_eq!(verified["nickname"], "合成 QQ");
    assert_eq!(verified["connection_id"], lab.api("GET", accounts, None).1["accounts"][0]["connection_id"]);
    let verified_view = lab.api("GET", accounts, None).1;
    assert_eq!(verified_view["accounts"][0]["verified"], true);
    assert_eq!(verified_view["accounts"][0]["verified_nickname"], "合成 QQ");
    drop(host.join().unwrap());
    assert_eq!(lab.api("POST", &stop, Some(&eq)).0, 200);
    let stopped_view = lab.api("GET", accounts, None).1;
    assert_eq!(stopped_view["accounts"][0]["verified"], false);
    assert!(stopped_view["accounts"][0]["verified_nickname"].is_null());
    assert_eq!(lab.api("GET", &messages, None).0, 409);
    assert_eq!(lab.api("POST", &start, Some(&eq)).0, 200);
    assert_eq!(lab.api("GET", &messages, None).1, snapshot, "the log replays the account ledger");
    let restarted_view = lab.api("GET", accounts, None).1;
    assert!(restarted_view["accounts"][0]["connection_id"].is_null());
    assert_eq!(restarted_view["accounts"][0]["verified"], false);
}

#[test]
fn login_state_endpoint_keeps_qr_ephemeral_and_feeds_revocation_boundary() {
    use caligo_model::login::{LoginDetail, LoginPhase, LoginStateSnapshot};
    const QR: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==";
    let lab = Lab::new();
    let empty = json!({});
    let start = "/v1/accounts/10001/start";
    let login_path = "/v1/accounts/10001/login";
    assert_eq!(lab.api("GET", login_path, None).0, 409);
    assert_eq!(lab.api("POST", start, Some(&empty)).0, 200);
    let daemon = lab.manager.lock().unwrap().daemon(10001).unwrap();
    let mut bridge = BridgeClient::connect(
        &daemon.pipe_names().0, &daemon.auth_token(), "management-login-lab", 1,
        "10001", "offline-http-lab", 32, "2026-11-15T00:00:00Z",
    ).unwrap();
    let scope = QueryScope {
        account: "10001".into(), host_nonce: 32, session_generation: 1,
        connection_epoch: daemon.connection_epoch(),
    };
    let state = |revision, phase, detail, qr: Option<&str>| LoginStateSnapshot {
        revision,
        phase,
        detail,
        qr_png_base64: qr.map(str::to_owned),
    };
    let wait_login = |expected_revision: u64| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (code, body) = lab.api("GET", login_path, None);
            assert_eq!(code, 200);
            if body["login"]["revision"] == expected_revision {
                return body;
            }
            assert!(Instant::now() < deadline, "login state revision not observed: {body}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    // A wrong-scope state is rejected and never adopted.
    bridge.send(&BridgeMsg::LoginState {
        scope: QueryScope { connection_epoch: scope.connection_epoch + 100, ..scope.clone() },
        state: state(1, LoginPhase::WaitingQr, None, Some(QR)),
    }).unwrap();
    assert!(matches!(bridge.recv().unwrap(), CoreToBridgeMsg::Reject { .. }));
    let (_, before) = lab.api("GET", login_path, None);
    assert!(before["login"].is_null());

    bridge.send(&BridgeMsg::LoginState {
        scope: scope.clone(),
        state: state(2, LoginPhase::WaitingQr, None, Some(QR)),
    }).unwrap();
    let waiting = wait_login(2);
    assert_eq!(waiting["login"]["phase"], "waiting_qr");
    assert_eq!(waiting["login"]["qr_png_base64"], QR);
    let (_, listed) = lab.api("GET", "/v1/accounts", None);
    assert_eq!(listed["accounts"][0]["login"]["phase"], "waiting_qr");
    assert!(listed["accounts"][0]["login"].get("qr_png_base64").is_none());
    // Manual refresh is forwarded only to the exact bound bridge scope.
    assert_eq!(
        lab.api("POST", "/v1/accounts/10001/login-refresh", Some(&empty)).0,
        200
    );
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::LoginRefresh { scope: got } if got == scope
    ));
    // The QR never leaks through account/config endpoints.
    let (_, accounts) = lab.api("GET", "/v1/accounts", None);
    let (_, config) = lab.api("GET", "/v1/config", None);
    assert!(!accounts.to_string().contains(QR));
    assert!(!config.to_string().contains(QR));

    bridge.send(&BridgeMsg::LoginState {
        scope: scope.clone(),
        state: state(3, LoginPhase::Scanned, None, Some(QR)),
    }).unwrap();
    let scanned = wait_login(3);
    assert_eq!(scanned["login"]["phase"], "scanned");
    assert_eq!(scanned["login"]["qr_png_base64"], QR);

    // Account mismatch before confirmation fails without binding/revoking.
    bridge.send(&BridgeMsg::LoginState {
        scope: scope.clone(),
        state: state(4, LoginPhase::Failed, Some(LoginDetail::AccountMismatch), None),
    }).unwrap();
    let failed = wait_login(4);
    assert_eq!(failed["login"]["phase"], "failed");
    assert_eq!(failed["login"]["detail"], "account_mismatch");
    assert!(failed["login"]["qr_png_base64"].is_null());
    assert_eq!(
        lab.api("GET", "/v1/accounts", None).1["accounts"][0]["session_active"],
        true
    );

    // New QR + expired clears the QR; then a confirmed login followed by a
    // disconnect feeds the existing revocation boundary.
    bridge.send(&BridgeMsg::LoginState {
        scope: scope.clone(),
        state: state(5, LoginPhase::WaitingQr, None, Some(QR)),
    }).unwrap();
    wait_login(5);
    bridge.send(&BridgeMsg::LoginState {
        scope: scope.clone(),
        state: state(6, LoginPhase::Expired, Some(LoginDetail::QrExpired), None),
    }).unwrap();
    let expired = wait_login(6);
    assert_eq!(expired["login"]["phase"], "expired");
    assert!(expired["login"]["qr_png_base64"].is_null());

    bridge.send(&BridgeMsg::LoginState {
        scope: scope.clone(),
        state: state(7, LoginPhase::WaitingQr, None, Some(QR)),
    }).unwrap();
    wait_login(7);
    bridge.send(&BridgeMsg::LoginState {
        scope: scope.clone(),
        state: state(8, LoginPhase::Confirmed, None, None),
    }).unwrap();
    let confirmed = wait_login(8);
    assert_eq!(confirmed["login"]["phase"], "confirmed");
    assert!(confirmed["login"]["qr_png_base64"].is_null());
    assert_eq!(
        lab.api("POST", "/v1/accounts/10001/login-refresh", Some(&empty)).0,
        409
    );

    bridge.send(&BridgeMsg::LoginState {
        scope: scope.clone(),
        state: state(9, LoginPhase::Offline, Some(LoginDetail::Disconnected), None),
    }).unwrap();
    let offline = wait_login(9);
    assert_eq!(offline["login"]["phase"], "offline");
    assert!(offline["login"]["qr_png_base64"].is_null());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (_, accounts) = lab.api("GET", "/v1/accounts", None);
        if accounts["accounts"][0]["connection_id"].is_null() {
            assert_eq!(accounts["accounts"][0]["session_active"], false);
            break;
        }
        assert!(Instant::now() < deadline, "confirmed->offline did not revoke: {accounts}");
        std::thread::sleep(Duration::from_millis(10));
    }

    // Closing the bridge clears the in-memory login state.
    drop(bridge);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (_, body) = lab.api("GET", login_path, None);
        if body["login"].is_null() {
            break;
        }
        assert!(Instant::now() < deadline, "bridge disconnect retained login state: {body}");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(lab.api("POST", "/v1/accounts/10001/stop", Some(&empty)).0, 200);
}

#[cfg(feature = "research")]
#[test]
fn quiesced_account_rejects_new_sends_and_acks_inflight_result_across_reconnect() {
    use caligo_core::daemon::ControlClient;
    use caligo_core::ipc::{ControlMsg, CoreToControlMsg};
    use caligo_core::journal::{Journal, JournalRecord, SyncMode};
    use caligo_model::ipc_v3::OutcomePayload;
    use caligo_model::{SessionKey, SessionKind};

    let lab = Lab::new();
    let quiesce = "/v1/accounts/10001/quiesce-sends";
    assert_eq!(lab.api("POST", "/v1/accounts/10001/start", Some(&json!({}))).0, 200);
    let daemon = lab.manager.lock().unwrap().daemon(10001).unwrap();
    let (bridge_pipe, control_pipe) = daemon.pipe_names();
    let auth = daemon.auth_token();
    let connect_bridge = || {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match BridgeClient::connect(
                &bridge_pipe, &auth, "quiesce-lab", 1, "10001",
                "offline-http-lab", 22, "2026-11-15T00:00:00Z",
            ) {
                Ok(bridge) => break bridge,
                Err(error) => {
                    assert!(Instant::now() < deadline, "bridge connection failed: {error}");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    };
    let mut bridge = connect_bridge();
    let connection = || lab.api("GET", "/v1/accounts", None).1["accounts"][0]["connection_id"].clone();
    let first = connection();
    assert!(first.is_string());
    assert_eq!(lab.api("POST", quiesce, Some(&json!({}))).0, 400);
    assert_eq!(lab.api("POST", quiesce, Some(&json!({"connection_id":"stale"}))).0, 409);

    let mut control = ControlClient::connect(&control_pipe, &auth, "quiesce-lab").unwrap();
    let send = |request_id: &str| ControlMsg::SendText {
        request_id: request_id.into(),
        target: json!({"account":"10001","kind":"private","peer":"20002"}),
        text: "synthetic quiesce sample".into(),
        deadline_ms: 30000,
    };
    assert!(matches!(control.request(send("already-dispatched")).unwrap(),
        CoreToControlMsg::SendAccepted { .. }));
    assert!(matches!(bridge.recv().unwrap(), CoreToBridgeMsg::Dispatch { request_id, wire_seq: 1, .. }
        if request_id == "already-dispatched"));

    let fence = json!({"connection_id":first});
    let address = lab.server.local_addr();
    let text = fence.to_string();
    assert_eq!(lab.raw(&format!("POST {quiesce} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}", text.len())).0, 401);
    for _ in 0..2 {
        let (code, body) = lab.api("POST", quiesce, Some(&fence));
        assert_eq!(code, 200);
        assert_eq!(body["status"], "send_admission_closed");
        assert_eq!(body["connection_id"], first);
    }
    let assert_rejected = |control: &mut ControlClient, request_id| {
        assert!(matches!(control.request(send(request_id)).unwrap(), CoreToControlMsg::Reject { reason }
            if reason == "SendAdmissionClosed"));
    };
    assert_rejected(&mut control, "after-fence");
    let target = SessionKey::new("10001", SessionKind::Private, "20002");
    assert!(daemon.submit_onebot_text(target, "blocked OneBot sample".into(), 30000)
        .unwrap_err().contains("SendAdmissionClosed"));
    bridge.send(&BridgeMsg::NativeStarted { request_id: "already-dispatched".into() }).unwrap();
    assert!(matches!(bridge.recv().unwrap(), CoreToBridgeMsg::NativeStartedAck { request_id }
        if request_id == "already-dispatched"));

    drop(bridge);
    let mut bridge = connect_bridge();
    let second = connection();
    assert!(second.is_string());
    assert_ne!(first, second);
    assert_eq!(lab.api("POST", quiesce, Some(&fence)).0, 409);
    assert_rejected(&mut control, "after-reconnect");
    bridge.send(&BridgeMsg::SendResult {
        request_id: "already-dispatched".into(),
        notice_id: 7,
        outcome: OutcomePayload::Success { native_id: "synthetic-native".into() },
    }).unwrap();
    assert!(matches!(bridge.recv().unwrap(), CoreToBridgeMsg::SendResultAck { request_id, notice_id: 7, terminal: true }
        if request_id == "already-dispatched"));
    assert_eq!(lab.api("POST", "/v1/accounts/10001/stop", Some(&json!({}))).0, 200);

    let (_, history) = Journal::open(lab.root.join("account-10001/journal.jsonl"), 1024 * 1024, SyncMode::Always).unwrap();
    let requests: Vec<_> = history.records.iter().filter_map(|record| match record {
        JournalRecord::Request(request) => Some((request.request_id.as_str(), request.state.as_str())),
        _ => None,
    }).collect();
    assert_eq!(requests, [
        ("already-dispatched", "Queued"),
        ("already-dispatched", "DispatchIntent"),
        ("already-dispatched", "NativeStarted"),
        ("already-dispatched", "ConfirmedSuccess"),
    ]);

    drop(bridge);
    drop(control);
    assert_eq!(lab.api("POST", "/v1/accounts/10001/start", Some(&json!({}))).0, 200);
    let _new_bridge = connect_bridge();
    let new_actor_connection = connection();
    assert!(new_actor_connection.is_string());
    assert_ne!(second, new_actor_connection);
    assert_eq!(lab.api("POST", quiesce, Some(&json!({"connection_id": second}))).0, 409);
}

#[cfg(feature = "research")]
#[test]
fn staged_stop_keeps_the_managed_pipe_open_until_owner_and_result_ack_complete() {
    use caligo_bridge::daemon_client::{run_worker, DaemonClientConfig, WorkerExit};
    use caligo_bridge::host_adapter::{HostAdapter, HostError, HostOp, HostOpResult};
    use caligo_bridge::qq_entry::{
        append_stage_simple, arm_stop_observation_with_result_drain, bootstrap, close_daemon_owner,
        install_stop_observation_driver, retain_daemon_for_result_drain, wake_owner_pump, EntryConfig,
    };
    use caligo_bridge::resident::{Resident, ResidentLimits, ResultHandoffGate};
    use caligo_bridge::stop_observation::{Sample, StopIdentity};
    use caligo_core::daemon::ControlClient;
    use caligo_core::ipc::{ControlMsg, CoreToControlMsg};
    use owner_fixture::{close_once, fake_symbols, lab_reset, pump_once, FakeQq, FAKE_CLOSE_CALLS, LAB_WAIT, WAKE_NOTICE};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::mpsc;

    struct FiredHost {
        owner: std::thread::ThreadId,
        sends: Arc<AtomicUsize>,
    }
    impl HostAdapter for FiredHost {
        fn owner_thread_id(&self) -> u64 { 1 }
        fn current_thread_id(&self) -> u64 {
            if std::thread::current().id() == self.owner { 1 } else { 2 }
        }
        fn env_valid(&self) -> bool { true }
        fn current_context_ok(&self) -> bool { true }
        fn native_op(&mut self, op: HostOp) -> Result<HostOpResult, HostError> {
            Ok(match op {
                HostOp::ListenerAdd => HostOpResult::ListenerAdded { token: 7 },
                HostOp::ListenerRemove { token: 7 } => HostOpResult::ListenerRemoved,
                HostOp::SendText { request_id, .. } => {
                    self.sends.fetch_add(1, Ordering::Relaxed);
                    HostOpResult::SendFired { mid: request_id }
                }
                _ => panic!("unexpected fixture host call"),
            })
        }
    }

    lab_reset();
    let lab = Lab::new();
    let empty = json!({});
    assert_eq!(lab.api("POST", "/v1/accounts/10001/start", Some(&empty)).0, 200);
    let daemon = lab.manager.lock().unwrap().daemon(10001).unwrap();
    let (pipe_name, control_pipe) = daemon.pipe_names();
    let auth = daemon.auth_token();
    let cfg = DaemonClientConfig {
        pipe_name, auth_token: auth.clone(), account: "10001".into(),
        module_baseline: "offline-http-lab".into(), session_generation: 1,
        ..DaemonClientConfig::default()
    };
    let identity = StopIdentity {
        account: cfg.account.clone(), host_nonce: cfg.host_nonce, listener_generation: 1,
        wrapper_session: "nt_fixture".into(),
    };
    let report = lab.root.join("owner-entry.jsonl");
    let (_fake, qqnt_base, env, _) = FakeQq::new();
    let handle = bootstrap(&EntryConfig {
        qqnt_base, env, report_path: report.to_str().unwrap().into(),
    }, &fake_symbols()).unwrap();
    let sends = Arc::new(AtomicUsize::new(0));
    let resident = Arc::new(Resident::new(FiredHost {
        owner: std::thread::current().id(), sends: sends.clone(),
    }, ResidentLimits::default()));
    resident.bootstrap().unwrap();
    let stop = handle.daemon_stop_flag();
    stop.store(false, Ordering::Release);
    let worker_finished = Arc::new(AtomicBool::new(false));
    let (notice_tx, notice_rx) = mpsc::channel();
    let (_events_tx, events_rx) = mpsc::channel();
    retain_daemon_for_result_drain(
        resident.clone(), worker_finished.clone(), stop.clone(),
        Arc::new(ResultHandoffGate::default()), notice_tx,
    );
    let owner = resident.clone();
    handle.set_drain_hook(Box::new(move || close_daemon_owner(&owner)));
    let worker = {
        let r = resident.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            let result = run_worker(cfg, r, &wake_owner_pump, notice_rx, events_rx, stop);
            worker_finished.store(true, Ordering::Release);
            result
        })
    };

    let deadline = Instant::now() + LAB_WAIT;
    let connection_id = loop {
        let (_, accounts) = lab.api("GET", "/v1/accounts", None);
        if let Some(id) = accounts["accounts"][0]["connection_id"].as_str() {
            break id.to_string();
        }
        assert!(Instant::now() < deadline, "worker never bound to the account");
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut control = ControlClient::connect(&control_pipe, &auth, "staged-owner-lab").unwrap();
    let send = |id: &str| ControlMsg::SendText {
        request_id: id.into(), text: "synthetic staged stop".into(),
        target: json!({"account":"10001","kind":"private","peer":"20002"}), deadline_ms: 10000,
    };
    assert!(matches!(control.request(send("staged")).unwrap(), CoreToControlMsg::SendAccepted { .. }));
    let deadline = Instant::now() + LAB_WAIT;
    while resident.pending_ingress() == 0 {
        assert!(Instant::now() < deadline, "dispatch did not reach resident");
        std::thread::sleep(Duration::from_millis(5));
    }
    resident.drain().unwrap();
    assert_eq!(sends.load(Ordering::Relaxed), 1);
    append_stage_simple("text_send_trace", true, r#"{"events":[{"seq":1,"stage":"registered"},{"seq":1,"stage":"submit_enter"},{"seq":1,"stage":"submit_return"}],"generation":1,"incomplete":false}"#);
    let (code, response) = lab.api("POST", "/v1/accounts/10001/quiesce-sends", Some(&json!({"connection_id":connection_id})));
    assert_eq!(code, 200);
    assert_eq!(response["status"], "send_admission_closed");
    assert!(matches!(control.request(send("after-quiesce")).unwrap(),
        CoreToControlMsg::Reject { reason } if reason == "SendAdmissionClosed"));

    let journal = lab.root.join("account-10001/journal.jsonl");
    let before = lab.root.join("before-stop.bin");
    let after = lab.root.join("after-stop.bin");
    std::fs::copy(&journal, &before).unwrap();
    let observed = identity.clone();
    install_stop_observation_driver(Box::new(move || Some(observed.clone())), Box::new(|_| {
        // Synthetic active callback metadata. Actual STOP and sample timing
        // come from the driver. The fixture has no late callback.
        append_stage_simple("js_callback_observation", true, &json!({"events":[
            {"association":"matched","current":true,"generation":1,"kind":"matched_add","order":1,"phase":"active","seq":1},
            {"association":"none","current":null,"generation":1,"kind":"stop_begin","order":2,"phase":"stopping","seq":0},
            {"association":"none","current":null,"generation":1,"kind":"stop_end","order":3,"phase":"stopped","seq":0}
        ],"generation":1,"incomplete":false}).to_string());
        Ok(Sample { callbacks_seen: 3 })
    })).unwrap();
    arm_stop_observation_with_result_drain(identity, 1000, 5000).unwrap();
    let (wake_tx, wake_rx) = mpsc::channel();
    *WAKE_NOTICE.lock().unwrap() = Some(wake_tx);
    let closer = std::thread::spawn(|| caligo_bridge::caligo_qq_entry_shutdown(5000));
    wake_rx.recv_timeout(LAB_WAIT).unwrap();
    assert!(!stop.load(Ordering::Acquire));
    pump_once();
    while FAKE_CLOSE_CALLS.load(Ordering::Acquire) == 0 {
        wake_rx.recv_timeout(LAB_WAIT).unwrap();
        pump_once();
    }
    close_once();
    assert_eq!(closer.join().unwrap(), 0);
    *WAKE_NOTICE.lock().unwrap() = None;
    let (counts, exit) = worker.join().unwrap();
    assert_eq!(exit, WorkerExit::LocalStop);
    assert_eq!(counts.results_sent, 1);
    assert_eq!(resident.request_state("staged"), Some("delivery_unknown"));
    assert_eq!(resident.counters().listener_removes, 1);
    assert_eq!(FAKE_CLOSE_CALLS.load(Ordering::Acquire), 1);
    assert_eq!(sends.load(Ordering::Relaxed), 1);
    assert!(!resident.has_unacked_results());
    assert!(lab.manager.lock().unwrap().running_accounts().contains(&10001));
    std::fs::copy(&journal, &after).unwrap();

    let log = std::fs::read_to_string(&report).unwrap();
    let rows: Vec<Value> = log.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let at = |label| rows.iter().find(|r| r["stage"] == "stop_observation" && r["detail"] == label)
        .unwrap()["ts"].as_u64().unwrap();
    let elapsed = at("final_snapshot") - at("listener_stopped");
    assert!(elapsed >= 1000);
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/analyze-text-stop-evidence.mjs");
    let analysis = std::process::Command::new("node")
        .arg(script).arg("--staged").arg(&report).arg(&after).arg(&before).output().unwrap();
    assert_eq!(analysis.status.code(), Some(2));
    let result: Value = serde_json::from_slice(&analysis.stdout).unwrap();
    assert_eq!(result["journal"], "staged_close", "{result}");
    assert_eq!(result["request_state"], "DeliveryUnknown");
    assert_eq!(result["reason"], "missing_late_closure");
    assert_eq!(lab.api("POST", "/v1/shutdown", Some(&empty)).0, 200);
    assert!(lab.manager.lock().unwrap().running_accounts().is_empty());
    assert_eq!(std::fs::read(&journal).unwrap(), std::fs::read(&after).unwrap());
    println!("fixture: manager quiesced, owner observed {elapsed} ms, one submission, worker ACKed staged_close, manager stopped last; late callback unknown");
}

#[test]
fn two_real_accounts_start_stop_and_config_readback_follow_current_config() {
    let lab = Lab::new();
    let (code, accounts) = lab.api("GET", "/v1/accounts", None);
    assert_eq!(code, 200);
    assert_eq!(accounts["accounts"].as_array().unwrap().len(), 2);
    assert_eq!(accounts["accounts"][0]["running"], false);
    assert!(accounts["accounts"][0]["online"].is_null());
    let (code, mut cfg) = lab.api("GET", "/v1/config", None);
    assert_eq!(code, 200);
    cfg["accounts"][0]["module_baseline"] = json!("updated-before-start");
    let (code, saved) = lab.api("PUT", "/v1/config", Some(&cfg));
    assert_eq!(code, 200, "{saved}");
    assert_eq!(saved, cfg);
    assert_eq!(json!(ManagerConfig::load(&lab.root).unwrap()), cfg);
    for id in [10001, 10002] {
        let (code, result) = lab.api(
            "POST",
            &format!("/v1/accounts/{id}/start"),
            Some(&json!({})),
        );
        assert_eq!(code, 200, "{result}");
        assert_eq!(result["running"], true);
        assert!(
            result["online"].is_null(),
            "running must not imply QQ login"
        );
    }
    assert_eq!(
        lab.manager
            .lock()
            .unwrap()
            .daemon(10001)
            .unwrap()
            .config
            .module_baseline,
        "updated-before-start"
    );
    assert_eq!(lab.api("PUT", "/v1/config", Some(&cfg)).0, 409);
    assert_eq!(
        lab.api("POST", "/v1/accounts/10001/start", Some(&json!({})))
            .0,
        409
    );
    let (code, capabilities) = lab.api("GET", "/v1/accounts/10001/capabilities", None);
    assert_eq!(code, 200);
    assert_eq!(
        capabilities["declared"],
        json!(caligo_core::onebot::ACTION_REGISTRY)
    );
    assert_eq!(capabilities["backend_state"], "unknown");
    assert!(capabilities["advertised"].is_null());
    assert!(capabilities.get("enabled").is_none());
    assert_eq!(
        lab.api("POST", "/v1/accounts/10001/stop", Some(&json!({})))
            .0,
        200
    );
    assert_eq!(lab.manager.lock().unwrap().running_accounts(), vec![10002]);
    assert_eq!(
        lab.api("POST", "/v1/accounts/10002/stop", Some(&json!({})))
            .0,
        200
    );
    let (code, mut cfg) = lab.api("GET", "/v1/config", None);
    assert_eq!(code, 200);
    cfg["accounts"][1]["module_baseline"] = json!("updated-after-stop");
    assert_eq!(lab.api("PUT", "/v1/config", Some(&cfg)).0, 200);
    assert_eq!(
        lab.api("POST", "/v1/accounts/10002/start", Some(&json!({})))
            .0,
        200
    );
    assert_eq!(
        lab.manager
            .lock()
            .unwrap()
            .daemon(10002)
            .unwrap()
            .config
            .module_baseline,
        "updated-after-stop"
    );
    let (_, config_body) = lab.request("GET", "/v1/config", None);
    assert!(!config_body.contains(TOKEN));
    assert!(!config_body.contains("auth.token"));
    assert!(!config_body.contains("root"));
}

#[test]
fn strict_config_validation_and_disk_failure_never_report_saved() {
    let lab = Lab::new();
    let (_, cfg) = lab.api("GET", "/v1/config", None);
    let mut invalid = cfg.clone();
    invalid["token"] = json!("forbidden");
    assert_eq!(lab.api("PUT", "/v1/config", Some(&invalid)).0, 400);
    let mut invalid = cfg.clone();
    invalid["accounts"][1]["data_dir"] = json!("../escape");
    assert_eq!(lab.api("PUT", "/v1/config", Some(&invalid)).0, 400);
    let mut invalid = cfg.clone();
    invalid["accounts"][1]["account"] = invalid["accounts"][0]["account"].clone();
    assert_eq!(lab.api("PUT", "/v1/config", Some(&invalid)).0, 400);
    let mut invalid = cfg.clone();
    invalid["accounts"][0]["ports"]["http"] = json!(lab.server.local_addr().port());
    assert_eq!(lab.api("PUT", "/v1/config", Some(&invalid)).0, 409);
    assert_eq!(
        lab.request(
            "PUT",
            "/v1/config",
            Some("{\"version\":1,\"version\":1,\"accounts\":[]}")
        )
        .0,
        400
    );
    assert_eq!(lab.api("GET", "/v1/config", None).1, cfg);
    let path = lab.root.join("accounts.json");
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    let mut changed = cfg.clone();
    changed["accounts"][0]["module_baseline"] = json!("must-not-be-applied");
    assert_eq!(lab.api("PUT", "/v1/config", Some(&changed)).0, 500);
    assert_eq!(lab.api("GET", "/v1/config", None).1, cfg);
    assert_eq!(json!(ManagerConfig::load(&lab.root).unwrap()), cfg);
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
}

#[test]
fn auth_origin_host_query_and_write_contracts_are_enforced() {
    let lab = Lab::new();
    let address = lab.server.local_addr();
    assert_eq!(
        lab.raw(&format!(
            "GET /v1/accounts HTTP/1.1\r\nHost: {address}\r\n\r\n"
        ))
        .0,
        401
    );
    assert_eq!(
        lab.raw(&format!(
            "GET /v1/config HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n\r\n",
            "f".repeat(64)
        ))
        .0,
        401
    );
    for origin in ["null", "https://evil.example", "http://localhost:1"] {
        assert_eq!(lab.raw(&format!("GET /v1/config HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nOrigin: {origin}\r\n\r\n")).0, 403);
    }
    assert_eq!(lab.raw(&format!("GET /v1/config HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nOrigin: http://{address}\r\n\r\n")).0, 200);
    assert_eq!(lab.raw(&format!("GET /v1/config HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer {TOKEN}\r\n\r\n")).0, 403);
    assert_eq!(lab.raw(&format!("GET /v1/config HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nSec-Fetch-Site: cross-site\r\n\r\n")).0, 403);
    assert_eq!(
        lab.request("GET", &format!("/v1/config?token={TOKEN}"), None)
            .0,
        400
    );
    assert_eq!(lab.request("GET", "/v1/accounts/10001/start", None).0, 405);
    assert_eq!(
        lab.api(
            "POST",
            "/v1/accounts/10001/start",
            Some(&json!({"token":TOKEN}))
        )
        .0,
        400
    );
    assert_eq!(
        lab.api("POST", "/v1/accounts/99999/start", Some(&json!({})))
            .0,
        404
    );
    assert_eq!(lab.raw(&format!("POST /v1/accounts/10001/start HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: 2\r\nContent-Type: text/plain\r\n\r\n{{}}")).0, 415);
    assert_eq!(lab.raw(&format!("PUT /v1/config HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\n\r\n")).0, 411);
    assert_eq!(lab.raw(&format!("GET /v1/config HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n")).0, 400);
    assert_eq!(lab.raw(&format!("GET /v1/config HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nTransfer-Encoding: chunked\r\n\r\n")).0, 400);
    assert_eq!(
        lab.manager.lock().unwrap().running_accounts(),
        Vec::<u64>::new()
    );
    assert!(ManagementHttpServer::start(
        ManagementHttpConfig {
            bind: "0.0.0.0:0".parse().unwrap(),
            bearer_token: TOKEN.into()
        },
        Arc::clone(&lab.manager)
    )
    .is_err());
    assert!(ManagementHttpServer::start(
        ManagementHttpConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            bearer_token: "short".into()
        },
        Arc::clone(&lab.manager)
    )
    .is_err());
}

#[test]
fn static_ui_uses_real_routes_and_memory_only_credentials() {
    let lab = Lab::new();
    let address = lab.server.local_addr();
    let (code, headers, html) = lab.raw_parts(&format!("GET / HTTP/1.1\r\nHost: {address}\r\n\r\n"));
    assert_eq!(code, 200);
    assert!(headers.to_ascii_lowercase().contains("content-type: text/html"));
    assert!(headers.contains("script-src 'self'"));
    assert!(headers.contains("style-src 'self'"));
    for expected in [
        "<title>Caligo 控制台</title>",
        "/assets/app.css",
        "/assets/js/app.js",
        "id=\"auth-form\"",
        "id=\"credential\"",
        "id=\"shell\"",
        "id=\"view-root\"",
    ] {
        assert!(html.contains(expected), "missing page anchor: {expected}");
    }
    let assets = [
        ("/assets/app.css", "text/css"),
        ("/assets/js/api.js", "text/javascript"),
        ("/assets/js/ui.js", "text/javascript"),
        ("/assets/js/store.js", "text/javascript"),
        ("/assets/js/app.js", "text/javascript"),
        ("/assets/js/views/overview.js", "text/javascript"),
        ("/assets/js/views/accounts.js", "text/javascript"),
        ("/assets/js/views/messages.js", "text/javascript"),
        ("/assets/js/views/capabilities.js", "text/javascript"),
        ("/assets/js/views/settings.js", "text/javascript"),
        ("/assets/js/views/system.js", "text/javascript"),
    ];
    let mut combined = html;
    for (path, mime) in assets {
        let (code, headers, body) = lab.raw_parts(&format!(
            "GET {path} HTTP/1.1\r\nHost: {address}\r\n\r\n"
        ));
        assert_eq!(code, 200, "asset failed: {path}");
        assert!(
            headers.to_ascii_lowercase().contains(&format!("content-type: {mime}")),
            "unexpected content type for {path}: {headers}"
        );
        assert!(!body.is_empty(), "empty asset: {path}");
        combined.push_str(&body);
    }
    for expected in [
        "fetch(path, requestOptions)",
        "Authorization: 'Bearer '+token",
        "/v1/overview",
        "/v1/config",
        "/v1/shutdown",
        "accountPath('start'",
        "accountPath('stop'",
        "accountPath('capabilities'",
        "accountPath('messages'",
        "accountPath('verify-login'",
        "accountPath('login'",
        "accountPath('login-refresh'",
        "accountPath('actions'",
        "textContent",
        "setInterval(() =>",
        "login-panel",
        "login-qr",
        "login-refresh",
        "id: 'config'",
        "id: 'save'",
    ] {
        assert!(
            combined.contains(expected),
            "missing UI control, route, or safety primitive: {expected}"
        );
    }
    for forbidden in [
        "localStorage",
        "sessionStorage",
        "innerHTML",
        "https://",
        "http://",
        TOKEN,
        "__NONCE__",
    ] {
        assert!(
            !combined.contains(forbidden),
            "unexpected UI content: {forbidden}"
        );
    }
    assert!(!combined.contains(&lab.root.to_string_lossy().to_string()));
    // Only allowlisted GET assets are public; unknown asset names still require auth.
    assert_eq!(
        lab.raw(&format!("GET /assets/js/missing.js HTTP/1.1\r\nHost: {address}\r\n\r\n")).0,
        401
    );
    assert_eq!(lab.request("GET", "/assets/js/missing.js", None).0, 404);
    // Cross-origin and wrong-host asset reads are still rejected before serving static files.
    assert_eq!(
        lab.raw(&format!(
            "GET /assets/app.css HTTP/1.1\r\nHost: {address}\r\nOrigin: https://evil.example\r\n\r\n"
        ))
        .0,
        403
    );
}

#[test]
fn bounded_headers_body_and_shutdown_cancel_stalled_workers() {
    let mut lab = Lab::new();
    let address = lab.server.local_addr();
    assert_eq!(lab.raw(&format!("PUT /v1/config HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: 262145\r\n\r\n")).0, 413);
    let mut stalled = Vec::new();
    for _ in 0..8 {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n").unwrap();
        stalled.push(stream);
    }
    // Wait for the accept loop to admit those eight in order before overload.
    std::thread::sleep(Duration::from_millis(150));
    let (code, _) = lab.request("GET", "/v1/accounts", None);
    assert_eq!(code, 503);
    let started = Instant::now();
    lab.server.shutdown().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    drop(stalled);
}

#[test]
fn absolute_read_deadline_rejects_partial_request() {
    let lab = Lab::new();
    let mut stream = TcpStream::connect(lab.server.local_addr()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    stream.write_all(b"GET / HTTP/1.1\r\n").unwrap();
    let started = Instant::now();
    let (code, _) = response(&mut stream);
    assert_eq!(code, 408);
    assert!(started.elapsed() < Duration::from_secs(7));
}

#[test]
fn authenticated_shutdown_joins_accounts_and_signals_binary_owner() {
    let mut lab = Lab::new();
    assert_eq!(
        lab.api("POST", "/v1/accounts/10001/start", Some(&json!({})))
            .0,
        200
    );
    let (code, body) = lab.api("POST", "/v1/shutdown", Some(&json!({})));
    assert_eq!(code, 200);
    assert_eq!(body["status"], "stopped");
    assert!(lab.server.stop_flag().load(Ordering::Acquire));
    lab.server.shutdown().unwrap();
    assert!(lab.manager.lock().unwrap().running_accounts().is_empty());
}

fn send_projected_event(
    bridge: &mut BridgeClient,
    seq: u64,
    kind: &str,
    peer: &str,
    sender: &str,
    native_id: &str,
    real_id: i32,
    text: &str,
    time: i64,
    nickname: &str,
) {
    let peer_id: u64 = peer.parse().unwrap();
    let sender_id: u64 = sender.parse().unwrap();
    bridge
        .send(&BridgeMsg::Event {
            event: EventPayload {
                event_seq: seq,
                session_generation: 1,
                session: json!({"account":"10001","kind":kind,"peer":peer}),
                direction: "incoming".into(),
                sender: sender.into(),
                native_id: native_id.into(),
                text: text.into(),
                platform_time: Some(time as u64),
                wrapper_message: None,
                onebot_projection: Some(caligo_model::OneBotMessageProjection {
                    peer_id,
                    sender_user_id: sender_id,
                    real_id,
                    time: time as i32,
                    sender_nickname: Some(nickname.into()),
                    sub_type: Some(if kind == "group" { "normal" } else { "friend" }.into()),
                    font: Some(0),
                }),
                observed_at_unix_ms: (time as u64) * 1000,
                source: "recv".into(),
            },
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::EventAck { suppressed: false, .. }
    ));
}

#[test]
fn overview_and_message_query_follow_the_durable_ledger() {
    let lab = Lab::new();
    let empty = json!({});
    assert_eq!(lab.api("POST", "/v1/accounts/10001/start", Some(&empty)).0, 200);
    let (overview_code, overview_raw) = lab.request("GET", "/v1/overview", None);
    assert_eq!(overview_code, 200);
    assert!(!overview_raw.contains(TOKEN));
    assert!(!overview_raw.contains(&lab.root.to_string_lossy().to_string()));
    assert!(!overview_raw.contains("auth.token"));
    let overview: Value = serde_json::from_str(&overview_raw).unwrap();
    assert_eq!(overview["server"]["name"], "Caligo");
    assert_eq!(overview["server"]["api_version"], 1);
    assert_eq!(overview["server"]["loopback_only"], true);
    assert_eq!(overview["server"]["account_limit"], 128);
    assert_eq!(overview["summary"], json!({"accounts":2,"running":1,"connected":0,"verified":0}));
    assert_eq!(overview["recent_messages"], json!([]));

    let daemon = lab.manager.lock().unwrap().daemon(10001).unwrap();
    let mut bridge = BridgeClient::connect(
        &daemon.pipe_names().0, &daemon.auth_token(), "management-overview-lab", 1,
        "10001", "offline-http-lab", 48, "2026-11-15T00:00:00Z",
    ).unwrap();
    send_projected_event(&mut bridge, 1, "group", "20001", "9007199254740993", "m1", 1, "alpha hello", 1700000001, "甲");
    send_projected_event(&mut bridge, 2, "group", "20001", "9007199254740993", "m2", 2, "beta world", 1700000002, "甲");
    send_projected_event(&mut bridge, 3, "private", "20002", "20002", "m3", 3, "gamma alpha", 1700000003, "乙");

    let (code, raw) = lab.request("GET", "/v1/overview", None);
    assert_eq!(code, 200);
    assert!(!raw.contains(TOKEN));
    assert!(!raw.contains(&lab.root.to_string_lossy().to_string()));
    assert!(!raw.contains("qr_png_base64"));
    let overview: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(overview["summary"], json!({"accounts":2,"running":1,"connected":1,"verified":0}));
    let recent = overview["recent_messages"].as_array().unwrap();
    assert_eq!(recent.len(), 3);
    assert_eq!(recent[0]["message_id"], 3);
    assert_eq!(recent[0]["preview"], "gamma alpha");
    assert_eq!(recent[0]["account"], "10001");
    assert_eq!(recent[1]["message_id"], 2);
    assert_eq!(recent[2]["message_id"], 1);
    assert_eq!(overview["accounts"][0]["account"], "10001");
    assert_eq!(overview["accounts"][0]["running"], true);
    assert_eq!(overview["accounts"][0]["session_active"], true);
    assert_eq!(overview["accounts"][0]["verified"], false);

    let detail = lab.api("GET", "/v1/accounts/10001", None);
    assert_eq!(detail.0, 200);
    assert_eq!(detail.1["spec"]["account"], 10001);
    assert_eq!(detail.1["spec"]["data_dir"], "account-10001");
    assert!(detail.1["account"].get("connection_id").unwrap().is_string());
    assert_eq!(lab.api("GET", "/v1/accounts/10002", None).0, 200);

    let query = "/v1/accounts/10001/messages/query";
    let (code, page) = lab.api("POST", query, Some(&json!({})));
    assert_eq!(code, 200, "{page}");
    assert_eq!(page["total"], 3);
    assert_eq!(page["matched"], 3);
    assert_eq!(page["has_more"], false);
    assert!(page["next_before_id"].is_null());
    let rows = page["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["message_id"], 3);
    assert_eq!(rows[0]["chat_type"], "private");
    assert_eq!(rows[0]["kind"], "text");
    assert_eq!(rows[0]["outgoing"], false);
    assert_eq!(rows[0]["nickname"], "乙");
    assert_eq!(rows[1]["message_id"], 2);
    assert_eq!(rows[2]["message_id"], 1);

    let groups = lab.api("POST", query, Some(&json!({"chat_type":"group"})));
    assert_eq!(groups.0, 200);
    assert_eq!(groups.1["matched"], 2);
    assert_eq!(groups.1["messages"][0]["message_id"], 2);
    let searched = lab.api("POST", query, Some(&json!({"query":"ALPHA"})));
    assert_eq!(searched.0, 200);
    assert_eq!(searched.1["matched"], 2);
    assert_eq!(searched.1["messages"][0]["message_id"], 3);
    assert_eq!(searched.1["messages"][1]["message_id"], 1);
    let first = lab.api("POST", query, Some(&json!({"kind":"text","peer":"20001","limit":1})));
    assert_eq!(first.0, 200);
    assert_eq!(first.1["matched"], 2);
    assert_eq!(first.1["has_more"], true);
    assert_eq!(first.1["next_before_id"], 2);
    assert_eq!(first.1["messages"].as_array().unwrap().len(), 1);
    assert_eq!(first.1["messages"][0]["message_id"], 2);
    let next_filtered = lab.api("POST", query, Some(&json!({"kind":"text","peer":"20001","limit":1,"before_id":2})));
    assert_eq!(next_filtered.0, 200);
    assert_eq!(next_filtered.1["matched"], 2, "matched/总匹配数不应随游标分页缩小");
    assert_eq!(next_filtered.1["has_more"], false);
    assert!(next_filtered.1["next_before_id"].is_null());
    assert_eq!(next_filtered.1["messages"][0]["message_id"], 1);
    let older = lab.api("POST", query, Some(&json!({"before_id":2})));
    assert_eq!(older.0, 200);
    assert_eq!(older.1["matched"], 3);
    assert_eq!(older.1["has_more"], false);
    assert_eq!(older.1["messages"][0]["message_id"], 1);

    assert_eq!(lab.api("POST", query, Some(&json!({"limit":101}))).0, 400);
    assert_eq!(lab.api("POST", query, Some(&json!({"limit":0}))).0, 400);
    assert_eq!(lab.api("POST", query, Some(&json!({"before_id":0}))).0, 400);
    assert_eq!(lab.api("POST", query, Some(&json!({"chat_type":"channel"}))).0, 400);
    assert_eq!(lab.api("POST", query, Some(&json!({"kind":"video_unknown"}))).0, 400);
    assert_eq!(lab.api("POST", query, Some(&json!({"unknown":true}))).0, 400);

    drop(bridge);
    assert_eq!(lab.api("POST", "/v1/accounts/10001/stop", Some(&empty)).0, 200);
    assert_eq!(lab.api("POST", query, Some(&json!({}))).0, 409);
    let after = lab.api("GET", "/v1/overview", None).1;
    assert_eq!(after["summary"]["running"], 0);
    assert_eq!(after["summary"]["connected"], 0);
}

#[test]
fn actions_require_explicit_confirmation_and_removal_keeps_private_files() {
    let lab = Lab::new();
    let empty = json!({});
    let action = "/v1/accounts/10001/actions/get_version_info";
    assert_eq!(lab.api("POST", action, Some(&empty)).0, 409);
    assert_eq!(lab.api("POST", "/v1/accounts/10001/start", Some(&empty)).0, 200);

    let (code, version) = lab.api("POST", action, Some(&empty));
    assert_eq!(code, 200, "{version}");
    assert_eq!(version["account"], "10001");
    assert_eq!(version["action"], "get_version_info");
    assert_eq!(version["permission"], "read");
    assert_eq!(version["response"]["status"], "ok");
    assert_eq!(version["response"]["retcode"], 0);
    assert_eq!(version["response"]["data"]["protocol_version"], "v11");
    assert!(version["response"]["wording"].is_null() || version["response"].get("wording").is_none());
    assert_eq!(lab.api("POST", "/v1/accounts/10001/actions/not_an_action", Some(&empty)).0, 404);
    assert_eq!(lab.api("POST", action, Some(&json!({"params":[]}))).0, 400);
    assert_eq!(lab.api("POST", action, Some(&json!({"extra":true}))).0, 400);

    let send = "/v1/accounts/10001/actions/send_private_msg";
    let params = json!({"params":{"user_id":20002,"message":"must not send"}});
    let missing_confirm = lab.api("POST", send, Some(&params));
    assert_eq!(missing_confirm.0, 400);
    assert!(missing_confirm.1["error"].as_str().unwrap().contains("confirm"));
    let mut confirmed = params.clone();
    confirmed["confirm"] = json!(true);
    let (code, result) = lab.api("POST", send, Some(&confirmed));
    assert_eq!(code, 200, "{result}");
    assert_eq!(result["permission"], "write");
    assert_eq!(result["response"]["status"], "failed");
    assert_ne!(result["response"]["retcode"], 0);
    assert_eq!(lab.api("GET", "/v1/accounts/10001/messages", None).1["messages"], json!([]));

    assert_eq!(lab.api("DELETE", "/v1/accounts/10001", None).0, 409);
    assert_eq!(lab.api("POST", "/v1/accounts/10001/stop", Some(&empty)).0, 200);
    let private_dir = lab.root.join("account-10001");
    assert!(private_dir.exists());
    let (code, removed) = lab.api("DELETE", "/v1/accounts/10001", None);
    assert_eq!(code, 200, "{removed}");
    assert_eq!(removed, json!({"account":"10001","removed":true}));
    assert!(private_dir.exists(), "removal must not delete private account files");
    let config = lab.api("GET", "/v1/config", None).1;
    assert_eq!(config["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(config["accounts"][0]["account"], 10002);
    assert_eq!(lab.api("GET", "/v1/accounts/10001", None).0, 404);
    assert_eq!(lab.api("GET", "/v1/overview", None).1["summary"]["accounts"], 1);
    let last = lab.api("DELETE", "/v1/accounts/10002", None);
    assert_eq!(last.0, 409);
    assert!(last.1["error"].as_str().unwrap().contains("至少保留"));
}
