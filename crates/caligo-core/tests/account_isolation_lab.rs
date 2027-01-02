//! Two real core daemons behind one manager plus management HTTP, OneBot HTTP,
//! MCP and the shared-registry SDK. No QQ process is accessed.
#![cfg(windows)]

use caligo_core::account_manager::{AccountManager, AccountSpec, ManagerConfig, PortConfig};
use caligo_core::daemon::{BridgeClient, Daemon};
use caligo_core::ipc::{BridgeMsg, CoreToBridgeMsg, EventPayload};
use caligo_core::management_http::{ManagementHttpConfig, ManagementHttpServer};
use caligo_core::onebot::ACTION_REGISTRY;
use caligo_core::onebot_mcp::serve_mcp;
use caligo_core::onebot_server::serve_http;
use caligo_core::sdk::{ActionReply, OneBotClient};
use caligo_model::capability::{
    HostQuery, LoginInfo, QueryCapability, QueryData, QueryOutcome, QueryScope,
};
use caligo_model::ipc_v3::CAPABILITY_QUERY_REVISION;
use caligo_model::OneBotMessageProjection;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MANAGEMENT_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const BASELINE: &str = "offline-isolation-lab";

fn unique_tag() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

fn connect(daemon: &Arc<Daemon>, account: u64, host_nonce: u64) -> (BridgeClient, QueryScope) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match BridgeClient::connect(
            &daemon.pipe_names().0,
            &daemon.auth_token(),
            "isolation-lab",
            1,
            &account.to_string(),
            BASELINE,
            host_nonce,
            "2026-11-29T00:00:00Z",
        ) {
            Ok(client) => {
                let scope = QueryScope {
                    account: account.to_string(),
                    host_nonce,
                    session_generation: 1,
                    connection_epoch: daemon.connection_epoch(),
                };
                client
                    .send(&BridgeMsg::QueryCapabilities {
                        revision: CAPABILITY_QUERY_REVISION,
                        scope: scope.clone(),
                        capabilities: vec![
                            QueryCapability::LoginInfo,
                            QueryCapability::SelfProfile,
                        ],
                    })
                    .unwrap();
                return (client, scope);
            }
            Err(_) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("bridge {account} connect failed: {error}"),
        }
    }
}

fn event(account: u64, text: &str) -> EventPayload {
    EventPayload {
        event_seq: 1,
        session_generation: 1,
        session: json!({
            "account": account.to_string(),
            "kind": "private",
            "peer": "20001"
        }),
        direction: "incoming".into(),
        sender: "20001".into(),
        native_id: "same-native-id-in-both-accounts".into(),
        text: text.into(),
        platform_time: Some(1700000000),
        wrapper_message: None,
        onebot_projection: Some(OneBotMessageProjection {
            peer_id: 20001,
            sender_user_id: 20001,
            real_id: 77,
            time: 1700000000,
            sender_nickname: Some("isolation-lab".into()),
            sub_type: Some("friend".into()),
            font: Some(0),
        }),
        observed_at_unix_ms: 1700000000000,
        source: "recv".into(),
    }
}

fn persist(bridge: &mut BridgeClient, event: EventPayload) {
    let expected = event.event_seq;
    bridge.send(&BridgeMsg::Event { event }).unwrap();
    match bridge.recv().unwrap() {
        CoreToBridgeMsg::EventAck {
            event_seq,
            suppressed,
        } => {
            assert_eq!(event_seq, expected);
            assert!(!suppressed);
        }
        other => panic!("expected EventAck, got {other:?}"),
    }
}

fn spawn_responder(
    mut bridge: BridgeClient,
    account: u64,
    barrier: Option<Arc<Barrier>>,
    synchronized_rounds: usize,
) -> (JoinHandle<()>, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    let handle = thread::spawn(move || loop {
        match bridge.recv() {
            Ok(CoreToBridgeMsg::Query {
                request_id,
                scope,
                query,
                ..
            }) => {
                let index = seen.fetch_add(1, Ordering::SeqCst);
                if index < synchronized_rounds {
                    if let Some(barrier) = &barrier {
                        barrier.wait();
                    }
                }
                assert_eq!(scope.account, account.to_string());
                let info = LoginInfo {
                    user_id: account.to_string(),
                    nickname: format!("nick-{account}"),
                    online: true,
                };
                let outcome = match query {
                    HostQuery::LoginInfo => QueryOutcome::Success(QueryData::LoginInfo(info)),
                    HostQuery::SelfProfile => QueryOutcome::Success(QueryData::SelfProfile(info)),
                    other => panic!("unexpected query: {other:?}"),
                };
                bridge
                    .send(&BridgeMsg::QueryResult {
                        request_id,
                        scope,
                        outcome,
                    })
                    .unwrap();
            }
            Ok(CoreToBridgeMsg::Stopped {}) => break,
            Ok(_) => {}
            Err(_) => break,
        }
    });
    (handle, count)
}

fn spawn_http(daemon: &Arc<Daemon>, token: &str) -> (SocketAddr, JoinHandle<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let daemon = Arc::clone(daemon);
    let token = token.to_string();
    let handle = thread::spawn(move || serve_http(daemon, &listener, Some(&token)));
    (address, handle)
}

fn spawn_mcp(daemon: &Arc<Daemon>, token: &str) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let listener_for_server = listener.try_clone().unwrap();
    let address = listener.local_addr().unwrap();
    let daemon = Arc::clone(daemon);
    let token = token.to_string();
    let handle = thread::spawn(move || {
        let _ = serve_mcp(daemon, listener_for_server, Some(token));
    });
    (address, handle)
}

fn management_request(
    address: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> (u16, Value) {
    let body = body.unwrap_or("");
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {MANAGEMENT_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let response = String::from_utf8(response).unwrap();
    let status = response
        .split_once(' ')
        .and_then(|(_, rest)| rest.split_once(' '))
        .and_then(|(code, _)| code.parse().ok())
        .unwrap();
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    (status, serde_json::from_str(body).unwrap())
}

fn mcp_call(address: SocketAddr, token: &str, request: Value) -> Value {
    let body = request.to_string();
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let text = String::from_utf8(response).unwrap();
    assert!(text.starts_with("HTTP/1.1 200"), "MCP response: {text}");
    let (_, payload) = text.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(payload).unwrap()
}

fn assert_login(reply: &ActionReply, account: u64) {
    assert!(reply.is_ok(), "{reply:?}");
    assert_eq!(reply.data["user_id"], json!(account));
    assert_eq!(reply.data["nickname"], json!(format!("nick-{account}")));
}

fn simultaneous_sdk_login(
    address_a: SocketAddr,
    token_a: &str,
    address_b: SocketAddr,
    token_b: &str,
) -> (ActionReply, ActionReply) {
    let base_a = format!("http://{address_a}");
    let base_b = format!("http://{address_b}");
    let token_a = token_a.to_string();
    let token_b = token_b.to_string();
    let first = thread::spawn(move || {
        OneBotClient::new(&base_a, &token_a)
            .unwrap()
            .call("get_login_info", &json!({"no_cache": true}))
            .unwrap()
    });
    let second = thread::spawn(move || {
        OneBotClient::new(&base_b, &token_b)
            .unwrap()
            .call("get_login_info", &json!({"no_cache": true}))
            .unwrap()
    });
    (first.join().unwrap(), second.join().unwrap())
}

fn assert_shared_tools_list(address: SocketAddr, token: &str) {
    let listed = mcp_call(
        address,
        token,
        json!({"jsonrpc":"2.0", "id":"list", "method":"tools/list"}),
    );
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let expected: Vec<_> = ACTION_REGISTRY.iter().map(|action| action.name).collect();
    assert_eq!(names, expected);
}

#[test]
fn two_accounts_work_simultaneously_isolated_and_recover_independently() {
    let tag = unique_tag();
    let root = std::env::temp_dir().join(format!("caligo-isolation-{tag}"));
    let cfg = ManagerConfig {
        version: 1,
        accounts: [10001, 10002]
            .into_iter()
            .map(|account| AccountSpec {
                account,
                data_dir: format!("account-{account}"),
                pipe_prefix: format!("caligo-isolation-{tag}-{account}"),
                module_baseline: BASELINE.into(),
                expect_client_pid: std::process::id(),
                ports: PortConfig::default(),
            })
            .collect(),
    };
    cfg.save_atomic(&root).unwrap();
    let manager = Arc::new(Mutex::new(
        AccountManager::new(&root, ManagerConfig::load(&root).unwrap()).unwrap(),
    ));
    manager.lock().unwrap().start_all().unwrap();
    let (daemon_a, daemon_b) = {
        let guard = manager.lock().unwrap();
        (guard.daemon(10001).unwrap(), guard.daemon(10002).unwrap())
    };
    let token_a = daemon_a.auth_token();
    let token_b = daemon_b.auth_token();
    assert_eq!(token_a.len(), 64);
    assert_eq!(token_b.len(), 64);
    assert_ne!(token_a, token_b);
    assert_ne!(token_a, MANAGEMENT_TOKEN);
    assert_ne!(token_b, MANAGEMENT_TOKEN);
    assert_ne!(daemon_a.pipe_names(), daemon_b.pipe_names());
    assert_ne!(daemon_a.config.journal_path, daemon_b.config.journal_path);
    assert!(daemon_a.config.journal_path.starts_with(&root));
    assert!(daemon_b.config.journal_path.starts_with(&root));
    assert_eq!(daemon_a.config.account, "10001");
    assert_eq!(daemon_b.config.account, "10002");

    let (http_a, http_a_task) = spawn_http(&daemon_a, &token_a);
    let (mcp_a, mcp_a_task) = spawn_mcp(&daemon_a, &token_a);
    let (http_b, http_b_task) = spawn_http(&daemon_b, &token_b);
    let (mcp_b, mcp_b_task) = spawn_mcp(&daemon_b, &token_b);
    let mut management = ManagementHttpServer::start(
        ManagementHttpConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            bearer_token: MANAGEMENT_TOKEN.into(),
        },
        Arc::clone(&manager),
    )
    .unwrap();
    let management_address = management.local_addr();

    let (mut bridge_a, _scope_a) = connect(&daemon_a, 10001, 0xAA01);
    let (mut bridge_b, _scope_b) = connect(&daemon_b, 10002, 0xAA02);
    persist(&mut bridge_a, event(10001, "account-10001-only"));
    persist(&mut bridge_b, event(10002, "account-10002-only"));

    let (code, overview) = management_request(management_address, "GET", "/v1/overview", None);
    assert_eq!(code, 200, "{overview}");
    assert_eq!(overview["summary"]["accounts"], 2);
    assert_eq!(overview["summary"]["running"], 2);
    assert_eq!(overview["summary"]["connected"], 2);
    let views = overview["accounts"].as_array().unwrap();
    assert_eq!(views[0]["account"], "10001");
    assert_eq!(views[1]["account"], "10002");
    assert_eq!(views[0]["running"], true);
    assert_eq!(views[1]["running"], true);
    assert_eq!(views[0]["session_active"], true);
    assert_eq!(views[1]["session_active"], true);
    let connection_a = views[0]["connection_id"].as_str().unwrap().to_string();
    let connection_b = views[1]["connection_id"].as_str().unwrap().to_string();
    assert_ne!(connection_a, connection_b);

    for (address, token, account, mcp_address) in [
        (http_a, &token_a, 10001, mcp_a),
        (http_b, &token_b, 10002, mcp_b),
    ] {
        let (code, capabilities) = management_request(
            management_address,
            "GET",
            &format!("/v1/accounts/{account}/capabilities"),
            None,
        );
        assert_eq!(code, 200);
        assert_eq!(capabilities["account"], account.to_string());
        assert_eq!(capabilities["declared"], json!(ACTION_REGISTRY));

        let client = OneBotClient::new(&format!("http://{address}"), token).unwrap();
        assert_eq!(OneBotClient::actions(), ACTION_REGISTRY);
        let version = client.call("get_version_info", &json!({})).unwrap();
        assert!(version.is_ok(), "{version:?}");
        assert_eq!(version.data["protocol_version"], "v11");
        let stored = client.call("get_msg", &json!({"message_id": 1})).unwrap();
        assert!(stored.is_ok(), "{stored:?}");
        assert_eq!(stored.data["message_id"], 1);
        assert_eq!(
            stored.data["message"],
            json!(format!("account-{account}-only"))
        );
        let blocked = client
            .call(
                "send_private_msg",
                &json!({"user_id": 20002, "message": "must not dispatch"}),
            )
            .unwrap();
        assert_eq!(blocked.status, "failed");
        assert_eq!(blocked.retcode, 1404);

        assert_shared_tools_list(mcp_address, token);
    }

    // Three synchronized rounds exercise SDK HTTP, management actions and MCP
    // against both accounts at once; each bridge answers only its own scope.
    let barrier = Arc::new(Barrier::new(2));
    let (responder_a, queries_a) = spawn_responder(bridge_a, 10001, Some(Arc::clone(&barrier)), 3);
    let (responder_b, queries_b) = spawn_responder(bridge_b, 10002, Some(Arc::clone(&barrier)), 3);

    let (login_a, login_b) = simultaneous_sdk_login(http_a, &token_a, http_b, &token_b);
    assert_login(&login_a, 10001);
    assert_login(&login_b, 10002);

    let management_action = move |account: u64| {
        management_request(
            management_address,
            "POST",
            &format!("/v1/accounts/{account}/actions/get_login_info"),
            Some(r#"{"params":{"no_cache":true}}"#),
        )
    };
    let first = thread::spawn(move || management_action(10001));
    let second = thread::spawn(move || management_action(10002));
    let (action_a, action_b) = (first.join().unwrap(), second.join().unwrap());
    assert_eq!(action_a.0, 200, "{}", action_a.1);
    assert_eq!(action_b.0, 200, "{}", action_b.1);
    assert_eq!(action_a.1["account"], "10001");
    assert_eq!(action_b.1["account"], "10002");
    assert_eq!(action_a.1["permission"], "read");
    assert_eq!(action_a.1["response"]["status"], "ok");
    assert_eq!(action_b.1["response"]["status"], "ok");
    assert_eq!(action_a.1["response"]["data"]["user_id"], 10001);
    assert_eq!(action_b.1["response"]["data"]["user_id"], 10002);

    let mcp_tool_call = |address: SocketAddr, token: &str| {
        mcp_call(
            address,
            token,
            json!({
                "jsonrpc":"2.0", "id":1, "method":"tools/call",
                "params":{"name":"get_login_info", "arguments":{"no_cache":true}}
            }),
        )
    };
    let mcp_token_a = token_a.clone();
    let mcp_token_b = token_b.clone();
    let first = thread::spawn(move || mcp_tool_call(mcp_a, &mcp_token_a));
    let second = thread::spawn(move || mcp_tool_call(mcp_b, &mcp_token_b));
    let (mcp_result_a, mcp_result_b) = (first.join().unwrap(), second.join().unwrap());
    for (result, account) in [(&mcp_result_a, 10001), (&mcp_result_b, 10002)] {
        assert_eq!(result["result"]["isError"], false);
        let text = result["result"]["content"][0]["text"].as_str().unwrap();
        let reply: ActionReply = serde_json::from_str(text).unwrap();
        assert_login(&reply, account);
    }
    assert_eq!(queries_a.load(Ordering::SeqCst), 3);
    assert_eq!(queries_b.load(Ordering::SeqCst), 3);

    // Stop account A through management HTTP; B remains running and its
    // bridge, HTTP, MCP and persisted message stay available.
    let (code, stopped) = management_request(
        management_address,
        "POST",
        "/v1/accounts/10001/stop",
        Some("{}"),
    );
    assert_eq!(code, 200, "{stopped}");
    assert_eq!(stopped["account"], "10001");
    assert_eq!(stopped["running"], false);
    assert_eq!(manager.lock().unwrap().running_accounts(), vec![10002]);
    responder_a.join().unwrap();
    assert!(http_a_task.join().unwrap() >= 1);
    mcp_a_task.join().unwrap();

    let (_, after_stop) = management_request(management_address, "GET", "/v1/overview", None);
    assert_eq!(after_stop["summary"]["running"], 1);
    assert_eq!(after_stop["summary"]["connected"], 1);
    assert_eq!(after_stop["accounts"][0]["running"], false);
    assert_eq!(after_stop["accounts"][1]["running"], true);
    assert_eq!(after_stop["accounts"][1]["session_active"], true);
    assert_eq!(
        management_request(
            management_address,
            "GET",
            "/v1/accounts/10001/messages",
            None
        )
        .0,
        409
    );
    let still_b = OneBotClient::new(&format!("http://{http_b}"), &token_b).unwrap();
    let login_b = still_b
        .call("get_login_info", &json!({"no_cache": true}))
        .unwrap();
    assert_login(&login_b, 10002);
    let stored_b = still_b.call("get_msg", &json!({"message_id": 1})).unwrap();
    assert_eq!(stored_b.data["message"], "account-10002-only");
    assert_eq!(
        mcp_call(
            mcp_b,
            &token_b,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_version_info","arguments":{}}})
        )["result"]["isError"],
        false
    );

    // Restarting A reuses its credential and journal, isolates new listeners,
    // and does not replace or disturb B's running generation.
    let (code, started) = management_request(
        management_address,
        "POST",
        "/v1/accounts/10001/start",
        Some("{}"),
    );
    assert_eq!(code, 200, "{started}");
    assert_eq!(started["running"], true);
    let daemon_a2 = manager.lock().unwrap().daemon(10001).unwrap();
    assert_eq!(daemon_a2.auth_token(), token_a);
    assert_eq!(
        manager.lock().unwrap().daemon(10002).unwrap().auth_token(),
        token_b
    );
    let (http_a2, http_a2_task) = spawn_http(&daemon_a2, &token_a);
    let (mcp_a2, mcp_a2_task) = spawn_mcp(&daemon_a2, &token_a);
    let (bridge_a2, _scope_a2) = connect(&daemon_a2, 10001, 0xAA03);
    let (responder_a2, queries_a2) = spawn_responder(bridge_a2, 10001, None, 0);

    let restarted_a = OneBotClient::new(&format!("http://{http_a2}"), &token_a).unwrap();
    let stored_a2 = restarted_a
        .call("get_msg", &json!({"message_id": 1}))
        .unwrap();
    assert_eq!(stored_a2.data["message"], "account-10001-only");
    let login_a2 = restarted_a
        .call("get_login_info", &json!({"no_cache": true}))
        .unwrap();
    assert_login(&login_a2, 10001);
    let mcp_a2_result = mcp_call(
        mcp_a2,
        &token_a,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_login_info","arguments":{"no_cache":true}}}),
    );
    let text = mcp_a2_result["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert_login(&serde_json::from_str::<ActionReply>(text).unwrap(), 10001);
    assert_eq!(queries_a2.load(Ordering::SeqCst), 2);
    let login_b_after = still_b
        .call("get_login_info", &json!({"no_cache": true}))
        .unwrap();
    assert_login(&login_b_after, 10002);
    let (_, overview) = management_request(management_address, "GET", "/v1/overview", None);
    assert_eq!(overview["summary"]["running"], 2);
    assert_eq!(overview["summary"]["connected"], 2);
    assert_ne!(
        overview["accounts"][0]["connection_id"],
        overview["accounts"][1]["connection_id"]
    );

    // Full manager restart: both private credentials and journals recover with
    // no cross-account contamination.
    management.shutdown().unwrap();
    manager.lock().unwrap().shutdown().unwrap();
    responder_a2.join().unwrap();
    responder_b.join().unwrap();
    let _ = http_a2_task.join();
    let _ = mcp_a2_task.join();
    let _ = http_b_task.join();
    let _ = mcp_b_task.join();
    drop(management);

    let mut recovered = AccountManager::new(&root, ManagerConfig::load(&root).unwrap()).unwrap();
    recovered.start_all().unwrap();
    assert_eq!(recovered.running_accounts(), vec![10001, 10002]);
    let recovered_a = recovered.daemon(10001).unwrap();
    let recovered_b = recovered.daemon(10002).unwrap();
    assert_eq!(recovered_a.auth_token(), token_a);
    assert_eq!(recovered_b.auth_token(), token_b);
    let handler_a = recovered.action_handler(10001).unwrap();
    let handler_b = recovered.action_handler(10002).unwrap();
    let read_a = handler_a("get_msg", &json!({"message_id": 1}), json!("a"));
    let read_b = handler_b("get_msg", &json!({"message_id": 1}), json!("b"));
    assert_eq!(read_a.data["message"], "account-10001-only");
    assert_eq!(read_b.data["message"], "account-10002-only");
    assert_eq!(
        recovered.action_handler(10001).unwrap()("get_version_info", &json!({}), json!(0)).retcode,
        0
    );
    recovered.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&root);
}
