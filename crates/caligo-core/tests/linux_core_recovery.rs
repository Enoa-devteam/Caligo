//! Linux P3 Unix-socket core recovery and OneBot contract tests (issue #43).
//!
//! Uses the real shared core daemon over Unix-domain sockets with a framed
//! fake bridge. Covers: auth/attach, LoginInfo and FriendList query, OneBot
//! HTTP action path, durable incoming text + get_msg projection, exact text
//! send receipt/readback ordering, bridge disconnect/reconnect, core restart
//! over the same journal/message store, unknown requests and a slow/partial
//! bridge client that must not block the control plane.

#![cfg(unix)]

use caligo_core::daemon::{Daemon, DaemonConfig, SessionError};
use caligo_core::ipc::{
    encode_frame, BridgeMsg, ControlMsg, CoreToBridgeMsg, CoreToControlMsg, EventPayload, FrameDecoder,
    OutcomePayload, Role, BUSINESS_PROTOCOL_REVISION, PROTOCOL_VERSION_V3,
};
use caligo_model::ipc_v3::CAPABILITY_QUERY_REVISION;
use caligo_core::onebot::StoreReader;
use caligo_core::onebot_server;
use caligo_core::transport::connect_client;
use caligo_model::capability::{
    FriendInfo, HostQuery, LoginInfo, QueryCapability, QueryData, QueryOutcome, QueryScope,
};
use caligo_model::wrapper_message::{
    WrapperBinding, WrapperElement, WrapperMessage, WrapperMessageEnvelope, WrapperSource, WrapperText,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ACCOUNT: &str = "1694717255";
const BASELINE: &str = "qq-linux-3.2.36-55723";
const HOST_NONCE: u64 = 7_700_003;
const HOST_CREATED: &str = "2027-01-01T00:00:00Z";
const SESSION_GENERATION: u64 = 11;

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("caligo-linux-core-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn unique_pipe_prefix(tag: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("/tmp/cp3-{tag}-{}-{}", std::process::id(), nanos % 1_000_000_000)
}

fn daemon_config(dir: &Path, prefix: &str) -> DaemonConfig {
    DaemonConfig {
        pipe_prefix: prefix.to_string(),
        journal_path: dir.join("journal.jsonl"),
        module_baseline: BASELINE.into(),
        account: ACCOUNT.into(),
        core_build: "caligo-core test".into(),
        expect_client_pid: 0,
        runtime: Default::default(),
        test_fault_break_bridge_after_hello: false,
        test_fault_break_bridge_after_result: false,
    }
}

fn socket_exists(path: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false)
}

fn wait_sockets(names: &(String, String)) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if socket_exists(&names.0) && socket_exists(&names.1) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("daemon sockets did not appear: {names:?}");
}

fn start_daemon(dir: &Path, prefix: &str) -> (Arc<Daemon>, thread::JoinHandle<Result<(), SessionError>>) {
    let daemon = Daemon::start(daemon_config(dir, prefix)).expect("daemon start");
    daemon.set_auth_token("a".repeat(64).as_str());
    let d = Arc::clone(&daemon);
    let runner = thread::spawn(move || d.run());
    wait_sockets(&daemon.pipe_names());
    (daemon, runner)
}

struct RawClient {
    conn: caligo_core::transport::PipeConnection,
    dec: FrameDecoder,
    queue: std::collections::VecDeque<Vec<u8>>,
}

impl RawClient {
    fn connect(name: &str) -> Self {
        let conn = connect_client(name).expect("connect");
        Self {
            conn,
            dec: FrameDecoder::new(),
            queue: std::collections::VecDeque::new(),
        }
    }

    fn send_raw(&self, bytes: &[u8]) {
        self.conn.write_all(bytes).expect("write frame");
    }

    fn send<T: serde::Serialize>(&self, message: &T) {
        let payload = serde_json::to_vec(message).unwrap();
        self.send_raw(&encode_frame(&payload).unwrap());
    }

    fn recv<T: DeserializeOwned>(&mut self) -> T {
        self.try_recv().expect("expected frame")
    }

    fn try_recv<T: DeserializeOwned>(&mut self) -> Option<T> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(payload) = self.queue.pop_front() {
                return Some(serde_json::from_slice(&payload).expect("frame json"));
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let timer_flag = Arc::clone(&cancel);
            let (done_tx, done_rx) = mpsc::channel::<()>();
            let timer = thread::spawn(move || {
                if done_rx.recv_timeout(Duration::from_secs(5)).is_err() {
                    timer_flag.store(true, Ordering::Release);
                }
            });
            let mut buf = [0u8; 4096];
            let outcome = self.conn.read_some(&mut buf, Some(&cancel));
            let _ = done_tx.send(());
            let _ = timer.join();
            match outcome {
                Ok(0) => return None,
                Ok(n) => {
                    let mut out = Vec::new();
                    self.dec.push(&buf[..n], &mut out).expect("decode");
                    self.queue.extend(out);
                }
                Err(caligo_core::transport::TransportError::TimedOut) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                }
                Err(_) => return None,
            }
        }
    }

}

fn connect_bridge(
    name: &str,
    token: &str,
    session_generation: u64,
    host_nonce: u64,
    host_created: &str,
    account: &str,
) -> Result<(RawClient, u64), String> {
    let mut client = RawClient::connect(name);
    client.send(&BridgeMsg::Hello {
        protocol_version: PROTOCOL_VERSION_V3,
        business_protocol_revision: BUSINESS_PROTOCOL_REVISION,
        bridge_build: "caligo-linux-bridge test".into(),
        auth_token: token.into(),
        role: Role::Bridge,
        session_generation,
        account: account.into(),
        module_baseline: BASELINE.into(),
        host_nonce,
        host_process_created_utc: host_created.into(),
    });
    let ack: CoreToBridgeMsg = client.recv();
    match ack {
        CoreToBridgeMsg::HelloAck { accepted, reject_reason, connection_epoch, .. } => {
            if accepted {
                Ok((client, connection_epoch))
            } else {
                Err(reject_reason.unwrap_or_default())
            }
        }
        other => Err(format!("unexpected {other:?}")),
    }
}

fn connect_control(name: &str, token: &str) -> RawClient {
    let mut client = RawClient::connect(name);
    client.send(&ControlMsg::Hello {
        protocol_version: PROTOCOL_VERSION_V3,
        client_build: "caligo-linux test control".into(),
        auth_token: token.into(),
        role: Role::Control,
    });
    let ack: CoreToControlMsg = client.recv();
    match ack {
        CoreToControlMsg::HelloAck { accepted: true, .. } => client,
        other => panic!("control hello failed: {other:?}"),
    }
}

fn scope_for(epoch: u64) -> QueryScope {
    QueryScope {
        account: ACCOUNT.into(),
        host_nonce: HOST_NONCE,
        session_generation: SESSION_GENERATION,
        connection_epoch: epoch,
    }
}

fn advertise(client: &RawClient, epoch: u64) {
    let scope = scope_for(epoch);
    client.send(&BridgeMsg::QueryCapabilities {
        revision: CAPABILITY_QUERY_REVISION,
        scope: scope.clone(),
        capabilities: vec![
            QueryCapability::LoginInfo,
            QueryCapability::SelfProfile,
            QueryCapability::FriendList,
            QueryCapability::GroupList,
        ],
    });
    client.send(&BridgeMsg::SendCapabilities {
        scope,
        private_text: true,
        group_text: true,
        private_voice: false,
        group_voice: false,
        private_image: false,
        group_image: false,
        private_reply: false,
        group_reply: false,
        group_mention: false,
        private_face: false,
        group_face: false,
        private_json: false,
        group_json: false,
        private_markdown: false,
        group_markdown: false,
        private_forward: false,
        group_forward: false,
        private_video: false,
        group_video: false,
        private_file: false,
        group_file: false,
    });
}

fn text_record(
    chat_type: u32,
    peer_uid: &str,
    peer_uin: &str,
    sender_uid: &str,
    sender_uin: &str,
    msg_id: &str,
    msg_time: &str,
    text: &str,
    source: WrapperSource,
    send_status: Option<u32>,
) -> WrapperMessageEnvelope {
    WrapperMessageEnvelope {
        binding: WrapperBinding {
            account: ACCOUNT.into(),
            session_generation: SESSION_GENERATION,
            host_nonce: HOST_NONCE,
            wrapper_session: "nt_1".into(),
        },
        wrapper_session: "nt_1".into(),
        source,
        observed_at_unix_ms: 1_798_790_000_000,
        record: WrapperMessage {
            msg_id: msg_id.into(),
            msg_seq: "1".into(),
            msg_random: "2".into(),
            msg_time: msg_time.into(),
            client_seq: Some("3".into()),
            guild_id: String::new(),
            chat_type,
            msg_type: 1,
            sub_msg_type: 0,
            peer_uid: peer_uid.into(),
            peer_uin: peer_uin.into(),
            sender_uid: sender_uid.into(),
            sender_uin: sender_uin.into(),
            send_status,
            elements: vec![WrapperElement {
                element_type: 1,
                text_element: Some(WrapperText {
                    content: text.into(),
                    at_type: 0,
                    at_uid: String::new(),
                    at_nt_uid: String::new(),
                    at_tiny_id: String::new(),
                }),
                voice: None,
                image: None,
                video: None,
                file: None,
                reply: None,
                face: None,
                ark: None,
                markdown: None,
                multi_forward: None,
            }],
        },
    }
}

fn event_payload(
    seq: u64,
    chat_type: u32,
    peer_uin: &str,
    sender_uin: &str,
    msg_id: &str,
    text: &str,
    direction: &str,
    envelope: WrapperMessageEnvelope,
) -> EventPayload {
    EventPayload {
        event_seq: seq,
        session_generation: SESSION_GENERATION,
        session: json!({
            "account": ACCOUNT,
            "kind": if chat_type == 2 { "group" } else { "private" },
            "peer": peer_uin,
        }),
        direction: direction.into(),
        sender: sender_uin.into(),
        native_id: msg_id.into(),
        text: text.into(),
        platform_time: envelope.record.msg_time.parse().ok(),
        wrapper_message: Some(envelope),
        onebot_projection: None,
        observed_at_unix_ms: 1_798_790_000_000,
        source: "recv".into(),
    }
}

fn http_action(addr: std::net::SocketAddr, token: &str, action: &str, params: Value) -> (u16, Value) {
    let body = json!({"action": action, "params": params, "echo": 1}).to_string();
    let mut stream = TcpStream::connect(addr).expect("http connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let request = format!(
        "POST / HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").expect("http response");
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[test]
fn unix_core_bridge_query_event_send_reconnect_restart_and_onebot() {
    let dir = unique_dir("bridge");
    let prefix = unique_pipe_prefix("bridge");
    let token = "a".repeat(64);
    let (daemon, runner) = start_daemon(&dir, &prefix);
    let (bridge_name, control_name) = daemon.pipe_names();

    // Wrong token is rejected without closing the daemon.
    let err = match connect_bridge(
        &bridge_name,
        "b".repeat(64).as_str(),
        SESSION_GENERATION,
        HOST_NONCE,
        HOST_CREATED,
        ACCOUNT,
    ) {
        Err(reason) => reason,
        Ok(_) => panic!("wrong auth must reject"),
    };
    assert!(err.contains("auth failed"));
    thread::sleep(Duration::from_millis(250));

    let (mut bridge, epoch) =
        connect_bridge(&bridge_name, &token, SESSION_GENERATION, HOST_NONCE, HOST_CREATED, ACCOUNT)
            .expect("bridge hello");
    assert!(epoch >= 2, "failed hello must not be reused; got {epoch}");

    // Advertise query and send capabilities for this exact connection scope.
    advertise(&bridge, epoch);

    // LoginInfo query dispatched while OneBot action waits.
    let handler = onebot_server::action_handler(Arc::clone(&daemon));
    let handler_thread = {
        let handler = Arc::clone(&handler);
        thread::spawn(move || handler("get_login_info", &json!({}), json!("login-echo")))
    };
    let dispatch: CoreToBridgeMsg = bridge.recv();
    let (login_request_id, login_scope) = match dispatch {
        CoreToBridgeMsg::Query { request_id, scope, query, .. } => {
            assert_eq!(query, HostQuery::LoginInfo);
            assert_eq!(scope, scope_for(epoch));
            (request_id, scope)
        }
        other => panic!("expected query, got {other:?}"),
    };
    bridge.send(&BridgeMsg::QueryResult {
        request_id: login_request_id,
        scope: login_scope,
        outcome: QueryOutcome::Success(QueryData::LoginInfo(LoginInfo {
            user_id: ACCOUNT.into(),
            nickname: "LinuxNick".into(),
            online: true,
        })),
    });
    let login_response = handler_thread.join().unwrap();
    assert_eq!(login_response.retcode, 0, "{login_response:?}");
    assert_eq!(login_response.data["user_id"], ACCOUNT.parse::<u64>().unwrap());
    assert_eq!(login_response.data["nickname"], "LinuxNick");
    // Default get_login_info is now durably cached for restart.
    assert_eq!(
        StoreReader::login_info(daemon.as_ref()),
        Some((ACCOUNT.parse::<u64>().unwrap(), "LinuxNick".into()))
    );

    // FriendList query through the same transport.
    let friend_handler = {
        let handler = Arc::clone(&handler);
        thread::spawn(move || handler("get_friend_list", &json!({}), json!("friend-echo")))
    };
    let dispatch: CoreToBridgeMsg = bridge.recv();
    let (friend_request_id, friend_scope) = match dispatch {
        CoreToBridgeMsg::Query { request_id, scope, query, .. } => {
            assert_eq!(query, HostQuery::FriendList);
            (request_id, scope)
        }
        other => panic!("expected friend query, got {other:?}"),
    };
    bridge.send(&BridgeMsg::QueryResult {
        request_id: friend_request_id,
        scope: friend_scope.clone(),
        outcome: QueryOutcome::Success(QueryData::FriendList(vec![FriendInfo {
            user_id: "10002".into(),
            nickname: "Peer".into(),
            remark: "Remark".into(),
        }])),
    });
    let friend_response = friend_handler.join().unwrap();
    assert_eq!(friend_response.retcode, 0, "{friend_response:?}");
    assert_eq!(friend_response.data[0]["user_id"], 10002);

    // Live OneBot HTTP query over the real loopback HTTP component.
    let http_listener = onebot_server::bind_loopback("127.0.0.1:0").unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    let http_daemon = Arc::clone(&daemon);
    let http_token = token.clone();
    let http_stop = Arc::new(AtomicBool::new(false));
    let http_stop_runner = Arc::clone(&http_stop);
    let http_runner = thread::spawn(move || {
        let handler = onebot_server::action_handler(http_daemon);
        caligo_core::onebot_http::serve_parallel(
            &http_listener,
            64 * 1024,
            Some(&http_token),
            move || http_stop_runner.load(Ordering::Relaxed),
            handler,
        );
    });
    // The HTTP runner only exits at process end; exercise one real request.
    let (status, reply) = http_action(http_addr, &token, "get_login_info", json!({}));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["retcode"], 0, "{reply}");
    assert_eq!(reply["data"]["nickname"], "LinuxNick");
    let (status, reply) = http_action(http_addr, &token, "future_unknown_action", json!({}));
    assert_eq!(status, 404, "{reply}");
    assert_eq!(reply["retcode"], 1404, "{reply}");

    // Incoming private text is persisted and projected to get_msg + event bus.
    let (subscription, events_rx) = daemon.subscribe_onebot_events("linux-test");
    let incoming_envelope = text_record(
        1,
        "u_peer",
        "10002",
        "u_peer",
        "10002",
        "7001",
        "1798790000",
        "incoming private",
        WrapperSource::Recv,
        None,
    );
    let incoming_event = event_payload(
        1,
        1,
        "10002",
        "10002",
        "7001",
        "incoming private",
        "incoming",
        incoming_envelope,
    );
    bridge.send(&BridgeMsg::Event { event: incoming_event });
    let ack: CoreToBridgeMsg = bridge.recv();
    match ack {
        CoreToBridgeMsg::EventAck { event_seq, suppressed } => {
            assert_eq!(event_seq, 1);
            assert!(!suppressed);
        }
        other => panic!("expected event_ack, got {other:?}"),
    }
    let pushed = events_rx.recv_timeout(Duration::from_secs(2)).expect("onebot event");
    let pushed: Value = serde_json::from_str(&pushed).unwrap();
    assert_eq!(pushed["message_type"], "private");
    assert_eq!(pushed["user_id"], 10002);
    assert_eq!(pushed["raw_message"], "incoming private");
    assert_eq!(pushed["message_id"], 1);
    let stored = StoreReader::get_msg(daemon.as_ref(), 1).expect("stored message");
    assert_eq!(stored.message_id, 1);
    assert_eq!(stored.message, json!("incoming private"));
    assert_eq!(stored.sender["user_id"], 10002);
    daemon.unsubscribe_onebot_events(subscription);

    // Text send: action handler waits for NativeStarted + durable self-sent
    // projection + terminal result.
    let send_handler = {
        let handler = Arc::clone(&handler);
        thread::spawn(move || {
            handler(
                "send_private_msg",
                &json!({"user_id": 10002, "message": "hello private"}),
                json!("send-echo"),
            )
        })
    };
    let dispatch: CoreToBridgeMsg = bridge.recv();
    let (send_request_id, send_target, send_text) = match dispatch {
        CoreToBridgeMsg::Dispatch { request_id, target, text, .. } => (request_id, target, text),
        other => panic!("expected dispatch, got {other:?}"),
    };
    assert_eq!(send_target["kind"], "private");
    assert_eq!(send_target["peer"], "10002");
    assert_eq!(send_text, "hello private");
    bridge.send(&BridgeMsg::NativeStarted { request_id: send_request_id.clone() });
    let started_ack: CoreToBridgeMsg = bridge.recv();
    assert!(matches!(started_ack, CoreToBridgeMsg::NativeStartedAck { .. }));
    let self_sent_envelope = text_record(
        1,
        "u_peer",
        "10002",
        "u_self",
        ACCOUNT,
        "9001",
        "1798790001",
        "hello private",
        WrapperSource::AddSend,
        Some(2),
    );
    let self_event = event_payload(
        2,
        1,
        "10002",
        ACCOUNT,
        "9001",
        "hello private",
        "self_sent",
        self_sent_envelope,
    );
    bridge.send(&BridgeMsg::Event { event: self_event });
    let self_ack: CoreToBridgeMsg = bridge.recv();
    assert!(matches!(self_ack, CoreToBridgeMsg::EventAck { event_seq: 2, suppressed: false }));
    bridge.send(&BridgeMsg::SendResult {
        request_id: send_request_id.clone(),
        notice_id: 1,
        outcome: OutcomePayload::Success { native_id: "9001".into() },
    });
    let result_ack: CoreToBridgeMsg = bridge.recv();
    assert!(matches!(result_ack, CoreToBridgeMsg::SendResultAck { terminal: true, .. }));
    let send_response = send_handler.join().unwrap();
    assert_eq!(send_response.retcode, 0, "{send_response:?}");
    assert_eq!(send_response.data["message_id"], 2);
    let sent_stored = StoreReader::get_msg(daemon.as_ref(), 2).expect("sent stored");
    assert_eq!(sent_stored.message_id, 2);
    assert_eq!(sent_stored.message, json!("hello private"));
    assert_eq!(sent_stored.sender["user_id"], ACCOUNT.parse::<u64>().unwrap());

    // A slow/partial bridge connection must not block the control plane.
    let slow = RawClient::connect(&bridge_name);
    slow.send_raw(&[0x43, 0x47, 0x4c, 0x31, 0x10]);

    // Bridge disconnect/reconnect keeps the session and existing store.
    drop(bridge);
    thread::sleep(Duration::from_millis(300));
    let bridge2 = RawClient::connect(&bridge_name);
    bridge2.send(&BridgeMsg::Hello {
        protocol_version: PROTOCOL_VERSION_V3,
        business_protocol_revision: BUSINESS_PROTOCOL_REVISION,
        bridge_build: "caligo-linux-bridge test".into(),
        auth_token: token.clone(),
        role: Role::Bridge,
        session_generation: SESSION_GENERATION,
        account: ACCOUNT.into(),
        module_baseline: BASELINE.into(),
        host_nonce: HOST_NONCE,
        host_process_created_utc: HOST_CREATED.into(),
    });
    // The slow partial client occupies the bridge accept slot first; control
    // remains responsive while it waits.
    let mut control = RawClient::connect(&control_name);
    control.send(&ControlMsg::Hello {
        protocol_version: PROTOCOL_VERSION_V3,
        client_build: "linux-test-control".into(),
        auth_token: token.clone(),
        role: Role::Control,
    });
    let ack: CoreToControlMsg = control.recv();
    assert!(matches!(ack, CoreToControlMsg::HelloAck { accepted: true, .. }));
    control.send(&ControlMsg::Health {});
    let health: CoreToControlMsg = control.recv();
    assert!(matches!(health, CoreToControlMsg::HealthAck {}));
    control.send(&ControlMsg::Stop {});
    let stopped: CoreToControlMsg = control.recv();
    assert!(matches!(stopped, CoreToControlMsg::Stopped {}));
    drop(control);
    drop(slow);

    // Slow partial client can be cancelled by stop; runner exits cleanly.
    let runner_result = runner.join().unwrap();
    assert!(runner_result.is_ok(), "{runner_result:?}");
    drop(bridge2);
    http_stop.store(true, Ordering::Release);
    http_runner.join().unwrap();

    // Core restart over the same journal + message store keeps message IDs and
    // the cached LoginInfo; a fresh bridge reconnects with the same identity.
    let (daemon2, runner2) = start_daemon(&dir, &prefix);
    assert_eq!(
        StoreReader::login_info(daemon2.as_ref()),
        Some((ACCOUNT.parse::<u64>().unwrap(), "LinuxNick".into()))
    );
    assert_eq!(
        StoreReader::get_msg(daemon2.as_ref(), 1).expect("persisted message 1").message,
        json!("incoming private")
    );
    assert_eq!(
        StoreReader::get_msg(daemon2.as_ref(), 2).expect("persisted message 2").message,
        json!("hello private")
    );
    let (bridge_name2, control_name2) = daemon2.pipe_names();
    assert_eq!(bridge_name2, bridge_name);
    assert_eq!(control_name2, control_name);
    let (mut bridge3, epoch3) =
        connect_bridge(&bridge_name2, &token, SESSION_GENERATION, HOST_NONCE, HOST_CREATED, ACCOUNT)
            .expect("restart bridge hello");
    assert!(epoch3 >= 1);
    advertise(&bridge3, epoch3);
    // Query after restart still reaches the bridge.
    let handler2 = onebot_server::action_handler(Arc::clone(&daemon2));
    let query_thread = {
        let handler = Arc::clone(&handler2);
        thread::spawn(move || handler("get_friend_list", &json!({}), json!("after-restart")))
    };
    let dispatch: CoreToBridgeMsg = bridge3.recv();
    let (request_id, query_scope) = match dispatch {
        CoreToBridgeMsg::Query { request_id, scope, query, .. } => {
            assert_eq!(query, HostQuery::FriendList);
            (request_id, scope)
        }
        other => panic!("expected post-restart query, got {other:?}"),
    };
    bridge3.send(&BridgeMsg::QueryResult {
        request_id,
        scope: query_scope,
        outcome: QueryOutcome::Success(QueryData::FriendList(vec![FriendInfo {
            user_id: "10002".into(),
            nickname: "Peer2".into(),
            remark: "".into(),
        }])),
    });
    let response = query_thread.join().unwrap();
    assert_eq!(response.retcode, 0, "{response:?}");
    assert_eq!(response.data[0]["nickname"], "Peer2");

    // Stop second daemon through control and verify clean join.
    let mut control2 = connect_control(&control_name2, &token);
    control2.send(&ControlMsg::Stop {});
    let stopped2: CoreToControlMsg = control2.recv();
    assert!(matches!(stopped2, CoreToControlMsg::Stopped {}));
    assert!(runner2.join().unwrap().is_ok());
    drop(bridge3);
    let _ = daemon2;

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bridge_agent_json_shapes_deserialize_in_core_model() {
    // Exact shapes emitted by scripts/linux-login/bridge-agent.js.
    let hello: BridgeMsg = serde_json::from_str(
        r#"{"t":"hello","d":{"protocol_version":3,"business_protocol_revision":4,"bridge_build":"caligo-linux-bridge 0.4.0","auth_token":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","role":"bridge","session_generation":11,"account":"1694717255","module_baseline":"qq-linux-3.2.36-55723","host_nonce":7,"host_process_created_utc":"2027-01-01T00:00:00Z"}}"#,
    )
    .unwrap();
    assert!(matches!(hello, BridgeMsg::Hello { .. }));
    let caps: BridgeMsg = serde_json::from_str(
        r#"{"t":"query_capabilities","d":{"revision":1,"scope":{"account":"1694717255","host_nonce":7,"session_generation":11,"connection_epoch":1},"capabilities":["login_info","self_profile","friend_list","group_list"]}}"#,
    )
    .unwrap();
    assert!(matches!(caps, BridgeMsg::QueryCapabilities { .. }));
    let send_caps: BridgeMsg = serde_json::from_str(
        r#"{"t":"send_capabilities","d":{"scope":{"account":"1694717255","host_nonce":7,"session_generation":11,"connection_epoch":1},"private_text":true,"group_text":true}}"#,
    )
    .unwrap();
    assert!(matches!(send_caps, BridgeMsg::SendCapabilities { private_text: true, group_text: true, .. }));
    let login_state: BridgeMsg = serde_json::from_str(
        r#"{"t":"login_state","d":{"scope":{"account":"1694717255","host_nonce":7,"session_generation":11,"connection_epoch":1},"state":{"revision":1,"phase":"confirmed"}}}"#,
    )
    .unwrap();
    assert!(matches!(login_state, BridgeMsg::LoginState { .. }));
    let query_result: BridgeMsg = serde_json::from_str(
        r#"{"t":"query_result","d":{"request_id":"q1","scope":{"account":"1694717255","host_nonce":7,"session_generation":11,"connection_epoch":1},"outcome":{"status":"success","data":{"kind":"login_info","data":{"user_id":"1694717255","nickname":"nick","online":true}}}}}"#,
    )
    .unwrap();
    assert!(matches!(query_result, BridgeMsg::QueryResult { .. }));
    for outcome in [
        r#"{"status":"unsupported"}"#,
        r#"{"status":"not_ready"}"#,
        r#"{"status":"invalid_response"}"#,
        r#"{"status":"timeout"}"#,
    ] {
        let parsed: QueryOutcome = serde_json::from_str(outcome).unwrap();
        assert!(matches!(
            parsed,
            QueryOutcome::Unsupported
                | QueryOutcome::NotReady
                | QueryOutcome::InvalidResponse
                | QueryOutcome::Timeout
        ));
    }
    let rejected: QueryOutcome = serde_json::from_str(
        r#"{"status":"rejected","data":{"code":1502,"reason":"account mismatch"}}"#,
    )
    .unwrap();
    assert_eq!(
        rejected,
        QueryOutcome::Rejected { code: 1502, reason: "account mismatch".into() }
    );
    for outcome in [
        r#"{"t":"success","d":{"native_id":"9001"}}"#,
        r#"{"t":"failure","d":{"reason":"invalid_target"}}"#,
        r#"{"t":"unknown","d":{"reason":"timeout"}}"#,
    ] {
        let result: BridgeMsg = serde_json::from_str(&format!(
            r#"{{"t":"send_result","d":{{"request_id":"r1","notice_id":1,"outcome":{outcome}}}}}"#
        ))
        .unwrap();
        assert!(matches!(result, BridgeMsg::SendResult { .. }));
    }
    let event: BridgeMsg = serde_json::from_str(
        r#"{"t":"event","d":{"event":{"event_seq":1,"session_generation":11,"session":{"account":"1694717255","kind":"private","peer":"10002"},"direction":"incoming","sender":"10002","native_id":"7001","text":"hi","platform_time":1798790000,"wrapper_message":{"binding":{"account":"1694717255","session_generation":11,"host_nonce":7,"wrapper_session":"nt_1"},"wrapper_session":"nt_1","source":"recv","observed_at_unix_ms":1798790000000,"record":{"msgId":"7001","msgSeq":"1","msgRandom":"2","msgTime":"1798790000","clientSeq":null,"guildId":"","chatType":1,"msgType":1,"subMsgType":0,"peerUid":"u_peer","peerUin":"10002","senderUid":"u_peer","senderUin":"10002","sendStatus":null,"elements":[{"elementType":1,"textElement":{"content":"hi","atType":0,"atUid":"","atNtUid":"","atTinyId":""}}]}},"observed_at_unix_ms":1798790000000,"source":"recv"}}}"#,
    )
    .unwrap();
    assert!(matches!(event, BridgeMsg::Event { .. }));
}

#[test]
fn unix_core_unknown_control_request_and_malformed_frame_do_not_kill_daemon() {
    let dir = unique_dir("unknown");
    let prefix = unique_pipe_prefix("unknown");
    let token = "a".repeat(64);
    let (daemon, runner) = start_daemon(&dir, &prefix);
    let (_bridge, control_name) = daemon.pipe_names();

    let mut control = connect_control(&control_name, &token);
    control.send(&ControlMsg::QueryRequest { request_id: "does-not-exist".into() });
    let reply: CoreToControlMsg = control.recv();
    match reply {
        CoreToControlMsg::QueryResult { state, native_id, .. } => {
            assert!(state.is_none());
            assert!(native_id.is_none());
        }
        other => panic!("unexpected {other:?}"),
    }
    control.send(&ControlMsg::Health {});
    let health: CoreToControlMsg = control.recv();
    assert!(matches!(health, CoreToControlMsg::HealthAck {}));
    drop(control);

    // Malformed frame on a control connection closes only that session.
    let bad = RawClient::connect(&control_name);
    bad.send_raw(b"NOT-A-FRAME!!NOT-A-FRAME!!");
    thread::sleep(Duration::from_millis(300));

    let mut healthy = connect_control(&control_name, &token);
    healthy.send(&ControlMsg::Health {});
    let health: CoreToControlMsg = healthy.recv();
    assert!(matches!(health, CoreToControlMsg::HealthAck {}));
    healthy.send(&ControlMsg::Stop {});
    let stopped: CoreToControlMsg = healthy.recv();
    assert!(matches!(stopped, CoreToControlMsg::Stopped {}));
    assert!(runner.join().unwrap().is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}
