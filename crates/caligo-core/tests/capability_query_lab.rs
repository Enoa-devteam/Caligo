//! Real Windows named pipes, synthetic host data only; no QQ calls.
#![cfg(windows)]

use caligo_core::daemon::{BridgeClient, ControlClient, Daemon, DaemonConfig};
use caligo_core::runtime::RuntimeConfig;
use caligo_model::capability::{
    FriendInfo, HostQuery, QueryCapability, QueryData, QueryOutcome, QueryScope, VoiceDownload,
    VoiceInfo,
};
use caligo_model::ipc_v3::{
    BridgeMsg, ControlMsg, CoreToBridgeMsg, CoreToControlMsg, CAPABILITY_QUERY_REVISION,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

struct Lab {
    daemon: Arc<Daemon>,
    runner: Option<std::thread::JoinHandle<()>>,
    dir: std::path::PathBuf,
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
        let dir = std::env::temp_dir().join(format!("caligo-query-{unique}"));
        std::fs::create_dir_all(&dir).unwrap();
        let daemon = Daemon::start(DaemonConfig {
            pipe_prefix: format!("caligo-query-{unique}"),
            journal_path: dir.join("journal.log"),
            module_baseline: "lab-baseline".into(),
            account: "10001".into(),
            core_build: caligo_core::CORE_BUILD.into(),
            expect_client_pid: 0,
            runtime: RuntimeConfig::default(),
            test_fault_break_bridge_after_hello: false,
            test_fault_break_bridge_after_result: false,
        })
        .unwrap();
        let d = daemon.clone();
        let runner = std::thread::spawn(move || d.run().unwrap());
        Self {
            daemon,
            runner: Some(runner),
            dir,
        }
    }
    fn bridge(&self) -> (BridgeClient, QueryScope) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let result = BridgeClient::connect(
                &self.daemon.pipe_names().0,
                &self.daemon.auth_token(),
                "query-lab",
                1,
                "10001",
                "lab-baseline",
                11,
                "2026-11-13T00:00:00Z",
            );
            if let Ok(client) = result {
                let scope = QueryScope {
                    account: "10001".into(),
                    host_nonce: 11,
                    session_generation: 1,
                    connection_epoch: self.daemon.connection_epoch(),
                };
                return (client, scope);
            }
            assert!(Instant::now() < deadline, "bridge connect deadline");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn query(&self, timeout: Duration) -> std::thread::JoinHandle<QueryOutcome> {
        let d = self.daemon.clone();
        std::thread::spawn(move || d.query_host(HostQuery::FriendList, timeout))
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        self.daemon.stop_flag().store(true, Ordering::Relaxed);
        if let Some(runner) = self.runner.take() {
            runner.join().unwrap();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
fn advertise(client: &mut BridgeClient, scope: &QueryScope, capabilities: Vec<QueryCapability>) {
    client
        .send(&BridgeMsg::QueryCapabilities {
            revision: CAPABILITY_QUERY_REVISION,
            scope: scope.clone(),
            capabilities,
        })
        .unwrap();
    client
        .send(&BridgeMsg::Health {
            ingress_pending: 0,
            native_ops_total: 0,
        })
        .unwrap();
    assert!(matches!(
        client.recv().unwrap(),
        CoreToBridgeMsg::HealthAck {}
    ));
}
fn request(client: &mut BridgeClient) -> (String, QueryScope) {
    match client.recv().unwrap() {
        CoreToBridgeMsg::Query {
            request_id,
            scope,
            timeout_ms,
            query,
        } => {
            assert_eq!(query, HostQuery::FriendList);
            assert!(timeout_ms > 0 && timeout_ms <= 30_000);
            (request_id, scope)
        }
        other => panic!("expected query, got {other:?}"),
    }
}
fn reply(client: &BridgeClient, request_id: String, scope: QueryScope, outcome: QueryOutcome) {
    client
        .send(&BridgeMsg::QueryResult {
            request_id,
            scope,
            outcome,
        })
        .unwrap();
}
fn empty() -> QueryOutcome {
    QueryOutcome::Success(QueryData::FriendList(vec![]))
}
fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(Instant::now() < deadline, "condition deadline");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn send_capabilities_are_scoped_and_cleared_on_reconnect() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    assert!(!lab.daemon.supports_private_text());
    assert!(!lab.daemon.supports_image(1) && !lab.daemon.supports_image(2));

    // A mismatched advertisement must not grant support and is intentionally ignored.
    let mut wrong_scope = scope.clone();
    wrong_scope.host_nonce += 1;
    bridge
        .send(&BridgeMsg::SendCapabilities {
            scope: wrong_scope,
            private_text: true,
            group_text: true,
            private_voice: false,
            group_voice: false,
            private_image: true,
            group_image: true,
            private_reply: false,
            group_reply: false,
            group_mention: false,
            private_face: true,
            group_face: true,
            private_json: true,
            group_json: true,
            private_markdown: true,
            group_markdown: true,
            private_forward: true,
            group_forward: true,
            private_video: false,
            group_video: false,
            private_file: false,
            group_file: false,
        })
        .unwrap();
    bridge
        .send(&BridgeMsg::Health {
            ingress_pending: 0,
            native_ops_total: 0,
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::HealthAck {}
    ));
    assert!(!lab.daemon.supports_private_text());
    assert!(!lab.daemon.supports_image(1) && !lab.daemon.supports_image(2));

    bridge
        .send(&BridgeMsg::SendCapabilities {
            scope: scope.clone(),
            private_text: true,
            group_text: false,
            private_voice: false,
            group_voice: false,
            private_image: true,
            group_image: true,
            private_reply: false,
            group_reply: false,
            group_mention: false,
            private_face: true,
            group_face: true,
            private_json: true,
            group_json: true,
            private_markdown: true,
            group_markdown: true,
            private_forward: true,
            group_forward: true,
            private_video: false,
            group_video: false,
            private_file: false,
            group_file: false,
        })
        .unwrap();
    bridge
        .send(&BridgeMsg::Health {
            ingress_pending: 0,
            native_ops_total: 0,
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::HealthAck {}
    ));
    assert!(lab.daemon.supports_private_text());
    assert!(lab.daemon.supports_image(1) && lab.daemon.supports_image(2));
    assert!(!lab.daemon.supports_image(3));

    drop(bridge);
    let (_reconnected, new_scope) = lab.bridge();
    assert_ne!(scope.connection_epoch, new_scope.connection_epoch);
    assert!(!lab.daemon.supports_private_text());
    assert!(!lab.daemon.supports_image(1) && !lab.daemon.supports_image(2));
}

#[test]
fn private_voice_dispatch_requires_current_advertisement_and_is_never_replayed() {
    use caligo_model::ipc_v3::OutcomePayload;
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    let silk = b"\x02#!SILK_V3\x03\x00\x44\x55\x66".to_vec();
    let submit = || lab.daemon.submit_private_voice("20002", silk.clone(), 10_000);
    assert!(submit().is_err());
    let advertise_voice = |bridge: &mut BridgeClient, scope: QueryScope| {
        bridge.send(&BridgeMsg::SendCapabilities {
            scope, private_text: false, group_text: false, private_voice: true, group_voice: false, private_image: false, group_image: false,
            private_reply: false,
            group_reply: false,
            group_mention: false,
            private_face: true,
            group_face: true,
            private_json: true,
            group_json: true,
            private_markdown: true,
            group_markdown: true,
            private_forward: true,
            group_forward: true,
            private_video: false,
            group_video: false,
            private_file: false,
            group_file: false,
        }).unwrap();
        bridge.send(&BridgeMsg::Health { ingress_pending: 0, native_ops_total: 0 }).unwrap();
        assert!(matches!(bridge.recv().unwrap(), CoreToBridgeMsg::HealthAck {}));
    };
    let mut stale = scope.clone();
    stale.connection_epoch -= 1;
    advertise_voice(&mut bridge, stale);
    assert!(submit().is_err());
    advertise_voice(&mut bridge, scope.clone());
    assert!(!lab.daemon.supports_private_text());
    assert!(lab.daemon.submit_private_voice("20002", vec![0], 10_000).is_err());
    let request_id = submit().unwrap();
    let CoreToBridgeMsg::DispatchPrivateVoice {
        request_id: actual, scope: actual_scope, wire_seq, timeout_ms, peer_uin, silk: audio,
    } = bridge.recv().unwrap() else { panic!("expected typed voice dispatch") };
    assert_eq!(actual, request_id);
    assert_eq!(actual_scope, scope);
    assert_eq!(peer_uin, "20002");
    assert_eq!(audio, silk);
    assert!(wire_seq > 0 && (1..=10_000).contains(&timeout_ms));
    bridge.send(&BridgeMsg::NativeStarted { request_id: request_id.clone() }).unwrap();
    assert!(matches!(bridge.recv().unwrap(), CoreToBridgeMsg::NativeStartedAck { .. }));
    bridge.send(&BridgeMsg::SendResult { notice_id: 42,
        request_id: request_id.clone(),
        outcome: OutcomePayload::Unknown { reason: Some("voice_submit_unknown".into()) },
    }).unwrap();
    assert!(matches!(bridge.recv().unwrap(), CoreToBridgeMsg::SendResultAck { notice_id: 42, terminal: true, .. }));
    let target = caligo_model::SessionKey::new("10001", caligo_model::SessionKind::Private, "20002");
    assert_eq!(
        lab.daemon.onebot_text_status(&request_id, &target),
        Some((caligo_model::ActionState::DeliveryUnknown, None))
    );
    let journal = std::fs::read(lab.dir.join("journal.log")).unwrap();
    let journal = String::from_utf8_lossy(&journal);
    assert!(journal.contains(&request_id));
    assert!(!journal.contains("SILK_V3") && !journal.contains("private-voice:"));
    drop(bridge);
    let (mut bridge, new_scope) = lab.bridge();
    assert_ne!(new_scope.connection_epoch, scope.connection_epoch);
    assert!(submit().is_err());
    advertise_voice(&mut bridge, scope);
    assert!(submit().is_err());
    advertise_voice(&mut bridge, new_scope);
    assert_eq!(
        lab.daemon.onebot_text_status(&request_id, &target),
        Some((caligo_model::ActionState::DeliveryUnknown, None))
    );
}

#[test]
fn no_advertisement_unsupported_then_immediate_reply_success() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    assert_eq!(
        lab.daemon
            .query_host(HostQuery::FriendList, Duration::from_secs(1)),
        QueryOutcome::Unsupported
    );
    advertise(&mut bridge, &scope, vec![QueryCapability::FriendList]);
    assert_eq!(
        lab.daemon
            .query_host(HostQuery::GroupList, Duration::from_secs(1)),
        QueryOutcome::Unsupported
    );
    let waiter = lab.query(Duration::from_secs(60));
    let (id, returned_scope) = request(&mut bridge);
    assert_eq!(returned_scope, scope);
    assert!(id.starts_with("query-"));
    reply(&bridge, id, scope, empty());
    assert_eq!(waiter.join().unwrap(), empty());
    assert_eq!(lab.daemon.pending_query_count(), 0);
    // Pure queries do not create send request records or message projections.
    let journal = std::fs::read_to_string(lab.dir.join("journal.log")).unwrap_or_default();
    assert!(!journal.contains("query-"));
}

#[test]
fn wrong_scope_and_old_ids_are_audit_only() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    advertise(&mut bridge, &scope, vec![QueryCapability::FriendList]);
    let waiter = lab.query(Duration::from_secs(2));
    let (id, _) = request(&mut bridge);
    for field in 0..4 {
        let mut wrong = scope.clone();
        match field {
            0 => wrong.account = "20002".into(),
            1 => wrong.host_nonce += 1,
            2 => wrong.session_generation += 1,
            _ => wrong.connection_epoch += 1,
        }
        reply(&bridge, id.clone(), wrong, empty());
    }
    reply(
        &bridge,
        "unknown-old-request".into(),
        scope.clone(),
        empty(),
    );
    wait_until(|| lab.daemon.stale_query_result_count() == 5);
    assert_eq!(lab.daemon.pending_query_count(), 1);
    reply(&bridge, id.clone(), scope.clone(), empty());
    assert_eq!(waiter.join().unwrap(), empty());
    reply(&bridge, id, scope, empty());
    wait_until(|| lab.daemon.stale_query_result_count() == 6);
}

#[test]
fn revision_duplicates_and_misscoped_advertisements_fail_closed() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    let mut wrong = scope.clone();
    wrong.connection_epoch += 1;
    for (revision, advertised_scope, capabilities) in [
        (1, wrong, vec![QueryCapability::FriendList]),
        (99, scope.clone(), vec![QueryCapability::FriendList]),
        (1, scope.clone(), vec![QueryCapability::FriendList; 8]),
        (1, scope.clone(), vec![QueryCapability::FriendList; 2]),
    ] {
        bridge
            .send(&BridgeMsg::QueryCapabilities {
                revision,
                scope: advertised_scope,
                capabilities,
            })
            .unwrap();
        assert!(matches!(
            bridge.recv().unwrap(),
            CoreToBridgeMsg::Reject { .. }
        ));
        assert_eq!(
            lab.daemon
                .query_host(HostQuery::FriendList, Duration::from_secs(1)),
            QueryOutcome::Unsupported
        );
    }
}

#[test]
fn timeout_cancel_and_late_result_cleanup() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    advertise(&mut bridge, &scope, vec![QueryCapability::FriendList]);
    let waiter = lab.query(Duration::from_millis(150));
    let (id, _) = request(&mut bridge);
    assert_eq!(waiter.join().unwrap(), QueryOutcome::Timeout);
    assert_eq!(lab.daemon.pending_query_count(), 0);
    reply(&bridge, id, scope.clone(), empty());
    wait_until(|| lab.daemon.stale_query_result_count() == 1);
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let d = lab.daemon.clone();
    let waiter = std::thread::spawn(move || {
        d.query_host_cancellable(HostQuery::FriendList, Duration::from_secs(2), &c)
    });
    let _ = request(&mut bridge);
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        waiter.join().unwrap(),
        QueryOutcome::Rejected { code: -2, .. }
    ));
    assert_eq!(lab.daemon.pending_query_count(), 0);
}

#[test]
fn disconnect_and_reconnect_clear_pending_and_capabilities() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    advertise(&mut bridge, &scope, vec![QueryCapability::FriendList]);
    let waiter = lab.query(Duration::from_secs(20));
    let (old_id, _) = request(&mut bridge);
    drop(bridge);
    assert_eq!(waiter.join().unwrap(), QueryOutcome::Disconnected);
    let (mut bridge, new_scope) = lab.bridge();
    assert_ne!(scope.connection_epoch, new_scope.connection_epoch);
    assert_eq!(
        lab.daemon
            .query_host(HostQuery::FriendList, Duration::from_secs(1)),
        QueryOutcome::Unsupported
    );
    advertise(&mut bridge, &new_scope, vec![QueryCapability::FriendList]);
    reply(&bridge, old_id, scope, empty());
    wait_until(|| lab.daemon.stale_query_result_count() == 1);
    let waiter = lab.query(Duration::from_secs(1));
    let (id, _) = request(&mut bridge);
    reply(&bridge, id, new_scope, empty());
    assert_eq!(waiter.join().unwrap(), empty());
}

#[test]
fn forward_expansion_requires_advertised_scope_and_drops_after_reconnect() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    let query = HostQuery::ForwardMessages {
        chat_type: 2,
        peer_uid: "30003".into(),
        root_message_id: "9001".into(),
        parent_message_id: "9001".into(),
    };
    assert_eq!(
        lab.daemon.query_host(query.clone(), Duration::from_secs(1)),
        QueryOutcome::Unsupported
    );
    advertise(&mut bridge, &scope, vec![QueryCapability::ForwardMessages]);
    let record: caligo_model::capability::ForwardMessageRecord =
        serde_json::from_value(serde_json::json!({
            "message": {
                "msgId":"9001","msgSeq":"1","msgRandom":"2","msgTime":"10",
                "clientSeq":null,"guildId":"","chatType":2,"msgType":2,"subMsgType":0,
                "peerUid":"30003","peerUin":"30003","senderUid":"u_member",
                "senderUin":"20002","sendStatus":null,
                "elements":[{"elementType":1,"textElement":{
                    "content":"hello","atType":0,"atUid":"","atNtUid":"","atTinyId":""
                }}]
            },
            "sender_nickname":"Member"
        }))
        .unwrap();
    let expected = QueryOutcome::Success(QueryData::ForwardMessages(vec![record]));
    let daemon = lab.daemon.clone();
    let submitted = query.clone();
    let waiter = std::thread::spawn(move || daemon.query_host(submitted, Duration::from_secs(3)));
    let CoreToBridgeMsg::Query { request_id, scope: wire_scope, query: wire_query, .. } =
        bridge.recv().unwrap()
    else {
        panic!("missing forward expansion request");
    };
    assert_eq!(wire_query, query);
    assert_eq!(wire_scope, scope);
    reply(&bridge, request_id, scope.clone(), expected.clone());
    assert_eq!(waiter.join().unwrap(), expected);

    drop(bridge);
    let (mut bridge, new_scope) = lab.bridge();
    assert_ne!(scope.connection_epoch, new_scope.connection_epoch);
    assert_eq!(
        lab.daemon.query_host(query.clone(), Duration::from_secs(1)),
        QueryOutcome::Unsupported
    );
    advertise(&mut bridge, &new_scope, vec![QueryCapability::ForwardMessages]);
    let daemon = lab.daemon.clone();
    let submitted = query.clone();
    let waiter = std::thread::spawn(move || daemon.query_host(submitted, Duration::from_secs(3)));
    let CoreToBridgeMsg::Query { request_id, scope: wire_scope, query: wire_query, .. } =
        bridge.recv().unwrap()
    else {
        panic!("missing post-reconnect forward expansion request");
    };
    assert_eq!(wire_query, query);
    assert_eq!(wire_scope, new_scope);
    reply(&bridge, request_id, new_scope, expected.clone());
    assert_eq!(waiter.join().unwrap(), expected);
}

#[test]
fn control_stop_immediately_disconnects_query_waiters() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    advertise(&mut bridge, &scope, vec![QueryCapability::FriendList]);
    let waiter = lab.query(Duration::from_secs(20));
    let _ = request(&mut bridge);
    let mut control = ControlClient::connect(
        &lab.daemon.pipe_names().1,
        &lab.daemon.auth_token(),
        "query-lab-control",
    )
    .unwrap();
    assert!(matches!(
        control.request(ControlMsg::Stop {}).unwrap(),
        CoreToControlMsg::Stopped {}
    ));
    assert_eq!(waiter.join().unwrap(), QueryOutcome::Disconnected);
    assert_eq!(lab.daemon.pending_query_count(), 0);
}

#[test]
fn malformed_and_over_budget_results_are_invalid_response() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    advertise(&mut bridge, &scope, vec![QueryCapability::FriendList]);
    for outcome in [
        QueryOutcome::Success(QueryData::Uin("10001".into())),
        QueryOutcome::Success(QueryData::FriendList(vec![FriendInfo {
            user_id: "10002".into(),
            nickname: "n".repeat(4097),
            remark: "".into(),
        }])),
        QueryOutcome::Rejected {
            code: 1,
            reason: "r".repeat(4097),
        },
        QueryOutcome::Success(QueryData::FriendList(
            (1..=140)
                .map(|n| FriendInfo {
                    user_id: n.to_string(),
                    nickname: "n".repeat(4096),
                    remark: "".into(),
                })
                .collect(),
        )),
    ] {
        let waiter = lab.query(Duration::from_secs(3));
        let (id, _) = request(&mut bridge);
        reply(&bridge, id, scope.clone(), outcome);
        assert_eq!(waiter.join().unwrap(), QueryOutcome::InvalidResponse);
        assert_eq!(lab.daemon.pending_query_count(), 0);
    }
}

#[test]
fn voice_download_requires_scoped_advertisement_and_exact_owned_response() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    let query = HostQuery::VoiceDownload {
        peer_uid: "u_voice".into(),
        message_id: "90071992547409939999".into(),
        element_id: "9007199254740994".into(),
    };
    let timeout = Duration::from_secs(3);
    advertise(&mut bridge, &scope, vec![QueryCapability::VoiceInfo]);
    assert_eq!(
        lab.daemon.query_host(query.clone(), timeout),
        QueryOutcome::Unsupported
    );
    advertise(
        &mut bridge,
        &scope,
        vec![QueryCapability::VoiceInfo, QueryCapability::VoiceDownload],
    );

    let good = VoiceDownload {
        info: VoiceInfo {
            peer_uid: "u_voice".into(),
            message_id: "90071992547409939999".into(),
            element_id: "9007199254740994".into(),
            size: 12,
            md5: "0123456789abcdef0123456789abcdef".into(),
        },
        silk_hex: "02232153494c4b5f563300ff".into(),
    };
    let mut wrong = good.clone();
    wrong.info.element_id = "99".into();
    for (data, expected) in [
        (wrong, QueryOutcome::InvalidResponse),
        (
            good.clone(),
            QueryOutcome::Success(QueryData::VoiceDownload(good)),
        ),
    ] {
        let daemon = lab.daemon.clone();
        let submitted = query.clone();
        let waiter = std::thread::spawn(move || daemon.query_host(submitted, timeout));
        let CoreToBridgeMsg::Query {
            request_id,
            scope: wire_scope,
            query: wire_query,
            ..
        } = bridge.recv().unwrap()
        else {
            panic!("missing voice download request");
        };
        assert_eq!(wire_query, query);
        assert_eq!(wire_scope, scope);
        reply(
            &bridge,
            request_id,
            scope.clone(),
            QueryOutcome::Success(QueryData::VoiceDownload(data)),
        );
        assert_eq!(waiter.join().unwrap(), expected);
    }
}

#[test]
fn image_queries_require_advertised_scope_and_exact_png_response() {
    use caligo_model::capability::{ImageDownload, ImageInfo};
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    let query = HostQuery::ImageDownload {
        chat_type: 2, peer_uid: "30003".into(), sender_uin: "20002".into(),
        message_id: "90071992547409939999".into(), element_id: "9007199254740994".into(),
        format: caligo_model::image::ImageFormat::Png,
    };
    let timeout = Duration::from_secs(3);
    advertise(&mut bridge, &scope, vec![QueryCapability::ImageInfo]);
    assert_eq!(lab.daemon.query_host(query.clone(), timeout), QueryOutcome::Unsupported);
    advertise(&mut bridge, &scope, vec![QueryCapability::ImageInfo, QueryCapability::ImageDownload]);
    let good = ImageDownload {
        info: ImageInfo {
            chat_type: 2, peer_uid: "30003".into(), sender_uin: "20002".into(),
            message_id: "90071992547409939999".into(), element_id: "9007199254740994".into(),
            size: 70, md5: "e605ef58c3bb5f33463782ab90d58295".into(), width: 1, height: 1, pic_type: 1001,
            format: caligo_model::image::ImageFormat::Png, file_uuid: None,
        },
        image_hex: "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63105432fe0f000214016604e0de7f0000000049454e44ae426082".into(),
    };
    let mut wrong_sender = good.clone(); wrong_sender.info.sender_uin = "20003".into();
    let mut wrong_header = good.clone(); wrong_header.info.width = 2;
    let mut over_budget = good.clone(); over_budget.info.size = 131073;
    for (data, expected) in [
        (wrong_sender, QueryOutcome::InvalidResponse),
        (wrong_header, QueryOutcome::InvalidResponse),
        (over_budget, QueryOutcome::InvalidResponse),
        (good.clone(), QueryOutcome::Success(QueryData::ImageDownload(good.clone()))),
    ] {
        let daemon = lab.daemon.clone();
        let submitted = query.clone();
        let waiter = std::thread::spawn(move || daemon.query_host(submitted, timeout));
        let CoreToBridgeMsg::Query { request_id, scope: wire_scope, query: wire_query, .. } = bridge.recv().unwrap() else {
            panic!("missing image query");
        };
        assert_eq!(wire_query, query);
        assert_eq!(wire_scope, scope);
        reply(&bridge, request_id, scope.clone(), QueryOutcome::Success(QueryData::ImageDownload(data)));
        assert_eq!(waiter.join().unwrap(), expected);
    }
    let info_query = HostQuery::ImageInfo {
        chat_type: 2, peer_uid: "30003".into(), sender_uin: "20002".into(),
        message_id: "90071992547409939999".into(), element_id: "9007199254740994".into(),
        format: caligo_model::image::ImageFormat::Png,
    };
    let daemon = lab.daemon.clone();
    let submitted = info_query.clone();
    let waiter = std::thread::spawn(move || daemon.query_host(submitted, timeout));
    let CoreToBridgeMsg::Query { request_id: id, scope: wire_scope, query: wire_query, .. } = bridge.recv().unwrap() else {
        panic!("missing image metadata query");
    };
    assert_eq!(wire_query, info_query);
    assert_eq!(wire_scope, scope);
    let result = QueryOutcome::Success(QueryData::ImageInfo(good.info));
    reply(&bridge, id, scope, result.clone());
    assert_eq!(waiter.join().unwrap(), result);
}

#[test]
fn image_format_capabilities_gate_outbound_queries_and_formats_independently() {
    use caligo_model::image::{ImageCapabilities, ImageFormat};
    use caligo_model::ipc_v3::OutcomePayload;

    fn hex(value: &str) -> Vec<u8> {
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
            .collect()
    }
    const PNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63105432fe0f000214016604e0de7f0000000049454e44ae426082";
    const JPEG_HEX: &str = concat!(
        "ffd8ffe000104a46494600010100000100010000ffdb004300",
        "281c1e231e19282321232d2b28303c64413c37373c7b585d49",
        "64918099968f808c8aa0b4e6c3a0aadaad8a8cc8ffcbdaeef5",
        "ffffff9bc1fffffffaffe6fdfff8ffdb0043012b2d2d3c353c",
        "76414176f8a58ca5f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8",
        "f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8",
        "f8f8f8f8f8f8f8f8ffc0001108000100010301220002110103",
        "1101ffc4001500010100000000000000000000000000000004",
        "ffc40014100100000000000000000000000000000000ffc400",
        "1501010100000000000000000000000000000405ffc4001411",
        "0100000000000000000000000000000000ffda000c03010002",
        "110311003f009401d61fffd9"
    );
    const GIF_HEX: &str =
        "474946383761010001008000000000000000002c000000000100010000080400010404003b";
    const WEBP_HEX: &str =
        "524946461c000000574542505650384c0f0000002f000000000710fd8ffe0722a2ff0100";
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    advertise(
        &mut bridge,
        &scope,
        vec![QueryCapability::ImageInfo, QueryCapability::ImageDownload],
    );
    let caps = ImageCapabilities {
        private_inbound: vec![ImageFormat::Jpeg],
        group_inbound: vec![ImageFormat::Webp],
        private_outbound: vec![ImageFormat::Jpeg],
        group_outbound: vec![ImageFormat::Gif],
    };
    bridge
        .send(&BridgeMsg::ImageCapabilities {
            scope: scope.clone(),
            capabilities: caps.clone(),
        })
        .unwrap();
    bridge
        .send(&BridgeMsg::Health {
            ingress_pending: 0,
            native_ops_total: 0,
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::HealthAck {}
    ));
    let jpeg = hex(JPEG_HEX);
    let png = hex(PNG_HEX);
    let gif = hex(GIF_HEX);
    let webp = hex(WEBP_HEX);
    assert!(lab.daemon.supports_image_format(1, ImageFormat::Jpeg));
    assert!(!lab.daemon.supports_image_format(1, ImageFormat::Png));
    assert!(lab.daemon.supports_image_format(2, ImageFormat::Gif));
    assert!(!lab.daemon.supports_image_format(2, ImageFormat::Jpeg));
    assert!(!lab.daemon.supports_image_format(3, ImageFormat::Jpeg));
    // Unadvertised outbound formats are rejected before any bridge dispatch.
    assert!(lab
        .daemon
        .submit_image(
            caligo_model::SessionKind::Private,
            "20002",
            png.clone(),
            10_000
        )
        .is_err());
    assert!(lab
        .daemon
        .submit_image(caligo_model::SessionKind::Group, "30003", webp, 10_000)
        .is_err());
    // Unadvertised inbound/outbound query directions fail with explicit Unsupported.
    let inbound_denied = HostQuery::ImageInfo {
        chat_type: 1,
        peer_uid: "u_peer".into(),
        sender_uin: "20002".into(),
        message_id: "90071992547409939999".into(),
        element_id: "9007199254740994".into(),
        format: ImageFormat::Png,
    };
    assert_eq!(
        lab.daemon.query_host(inbound_denied, Duration::from_secs(2)),
        QueryOutcome::Unsupported
    );
    let outbound_denied = HostQuery::ImageDownload {
        chat_type: 1,
        peer_uid: "u_peer".into(),
        sender_uin: "10001".into(),
        message_id: "90071992547409939999".into(),
        element_id: "9007199254740994".into(),
        format: ImageFormat::Gif,
    };
    assert_eq!(
        lab.daemon.query_host(outbound_denied, Duration::from_secs(2)),
        QueryOutcome::Unsupported
    );
    // Admitted inbound and outbound directions reach the bridge query path.
    for query in [
        HostQuery::ImageInfo {
            chat_type: 1,
            peer_uid: "u_peer".into(),
            sender_uin: "20002".into(),
            message_id: "90071992547409939999".into(),
            element_id: "9007199254740994".into(),
            format: ImageFormat::Jpeg,
        },
        HostQuery::ImageDownload {
            chat_type: 2,
            peer_uid: "30003".into(),
            sender_uin: "10001".into(),
            message_id: "90071992547409939999".into(),
            element_id: "9007199254740994".into(),
            format: ImageFormat::Gif,
        },
    ] {
        let daemon = lab.daemon.clone();
        let submitted = query.clone();
        let waiter =
            std::thread::spawn(move || daemon.query_host(submitted, Duration::from_secs(3)));
        let CoreToBridgeMsg::Query {
            request_id,
            scope: actual_scope,
            query: actual_query,
            ..
        } = bridge.recv().unwrap()
        else {
            panic!("missing admitted image query")
        };
        assert_eq!(actual_scope, scope);
        assert_eq!(actual_query, query);
        reply(
            &bridge,
            request_id,
            scope.clone(),
            QueryOutcome::InvalidResponse,
        );
        assert_eq!(waiter.join().unwrap(), QueryOutcome::InvalidResponse);
    }
    // Admitted outbound sends dispatch once and carry the original bytes.
    let request_id = lab
        .daemon
        .submit_image(
            caligo_model::SessionKind::Private,
            "20002",
            jpeg.clone(),
            10_000,
        )
        .unwrap();
    let CoreToBridgeMsg::DispatchImage {
        request_id: actual,
        scope: actual_scope,
        chat_type,
        peer_uin,
        png: dispatched,
        ..
    } = bridge.recv().unwrap()
    else {
        panic!("missing admitted jpeg dispatch")
    };
    assert_eq!(actual, request_id);
    assert_eq!(actual_scope, scope);
    assert_eq!((chat_type, peer_uin.as_str()), (1, "20002"));
    assert_eq!(dispatched, jpeg);
    bridge
        .send(&BridgeMsg::NativeStarted {
            request_id: request_id.clone(),
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::NativeStartedAck { .. }
    ));
    bridge
        .send(&BridgeMsg::SendResult {
            request_id: request_id.clone(),
            notice_id: 1,
            outcome: OutcomePayload::Unknown {
                reason: Some("image_submit_unknown".into()),
            },
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::SendResultAck { .. }
    ));
    let group_request = lab
        .daemon
        .submit_image(caligo_model::SessionKind::Group, "30003", gif.clone(), 10_000)
        .unwrap();
    let CoreToBridgeMsg::DispatchImage {
        request_id: actual,
        chat_type,
        png: dispatched,
        ..
    } = bridge.recv().unwrap()
    else {
        panic!("missing admitted gif dispatch")
    };
    assert_eq!(actual, group_request);
    assert_eq!(chat_type, 2);
    assert_eq!(dispatched, gif);
}

#[test]
fn full_query_declaration_is_accepted_without_a_stale_capacity_limit() {
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    advertise(&mut bridge, &scope, QueryCapability::ALL.to_vec());
    let task = lab.query(Duration::from_secs(2));
    let (id, actual_scope) = request(&mut bridge);
    assert_eq!(actual_scope, scope);
    reply(&bridge, id, scope.clone(), empty());
    assert_eq!(task.join().unwrap(), empty());
    let mut duplicate = QueryCapability::ALL.to_vec();
    duplicate.push(QueryCapability::FriendList);
    bridge
        .send(&BridgeMsg::QueryCapabilities {
            revision: CAPABILITY_QUERY_REVISION,
            scope: scope.clone(),
            capabilities: duplicate,
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::Reject { .. }
    ));
    assert_eq!(
        lab.query(Duration::from_secs(1)).join().unwrap(),
        QueryOutcome::Unsupported
    );
}

#[test]
fn image_dispatch_requires_current_advertisement_and_is_never_replayed() {
    use caligo_model::ipc_v3::OutcomePayload;
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    use base64::{engine::general_purpose::STANDARD, Engine};
    let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==").unwrap();
    let submit = || {
        lab.daemon.submit_image(
            caligo_model::SessionKind::Private,
            "20002",
            png.clone(),
            10_000,
        )
    };
    assert!(submit().is_err());
    let advertise_voice = |bridge: &mut BridgeClient, scope: QueryScope| {
        bridge
            .send(&BridgeMsg::SendCapabilities {
                scope,
                private_text: false,
                group_text: false,
                private_voice: false,
                group_voice: false,
                private_image: true,
                group_image: false,
                private_reply: false,
                group_reply: false,
                group_mention: false,
                private_face: true,
                group_face: true,
                private_json: true,
                group_json: true,
                private_markdown: true,
                group_markdown: true,
                private_forward: true,
                group_forward: true,
                private_video: false,
                group_video: false,
                private_file: false,
                group_file: false,
            })
            .unwrap();
        bridge
            .send(&BridgeMsg::Health {
                ingress_pending: 0,
                native_ops_total: 0,
            })
            .unwrap();
        assert!(matches!(
            bridge.recv().unwrap(),
            CoreToBridgeMsg::HealthAck {}
        ));
    };
    let mut stale = scope.clone();
    stale.connection_epoch -= 1;
    advertise_voice(&mut bridge, stale);
    assert!(submit().is_err());
    advertise_voice(&mut bridge, scope.clone());
    assert!(!lab.daemon.supports_private_text());
    assert!(lab
        .daemon
        .submit_image(caligo_model::SessionKind::Private, "20002", vec![0], 10_000)
        .is_err());
    let request_id = submit().unwrap();
    let CoreToBridgeMsg::DispatchImage {
        request_id: actual,
        scope: actual_scope,
        wire_seq,
        timeout_ms,
        peer_uin,
        png: audio,
        chat_type,
    } = bridge.recv().unwrap()
    else {
        panic!("expected typed voice dispatch")
    };
    assert_eq!(actual, request_id);
    assert_eq!(actual_scope, scope);
    assert_eq!(peer_uin, "20002");
    assert_eq!(audio, png);
    assert_eq!(chat_type, 1);
    assert!(wire_seq > 0 && (1..=10_000).contains(&timeout_ms));
    bridge
        .send(&BridgeMsg::NativeStarted {
            request_id: request_id.clone(),
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::NativeStartedAck { .. }
    ));
    bridge
        .send(&BridgeMsg::SendResult { notice_id: 1,
            request_id: request_id.clone(),
            outcome: OutcomePayload::Unknown {
                reason: Some("image_submit_unknown".into()),
            },
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::SendResultAck { .. }
    ));
    let target =
        caligo_model::SessionKey::new("10001", caligo_model::SessionKind::Private, "20002");
    assert_eq!(
        lab.daemon.onebot_text_status(&request_id, &target),
        Some((caligo_model::ActionState::DeliveryUnknown, None))
    );
    let journal = std::fs::read(lab.dir.join("journal.log")).unwrap();
    let journal = String::from_utf8_lossy(&journal);
    assert!(journal.contains(&request_id));
    assert!(!journal.contains(&STANDARD.encode(&png)));
    drop(bridge);
    let (mut bridge, new_scope) = lab.bridge();
    assert_ne!(new_scope.connection_epoch, scope.connection_epoch);
    assert!(submit().is_err());
    advertise_voice(&mut bridge, scope);
    assert!(submit().is_err());
    advertise_voice(&mut bridge, new_scope);
    assert_eq!(
        lab.daemon.onebot_text_status(&request_id, &target),
        Some((caligo_model::ActionState::DeliveryUnknown, None))
    );
}

#[test]
fn video_dispatch_requires_current_advertisement_and_is_never_replayed() {
    use caligo_model::capability::{VideoSendResource, VideoUpload};
    use caligo_model::ipc_v3::OutcomePayload;
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    let resource = VideoSendResource {
        info: VideoUpload {
            upload_id: "caligo-video-upload:10001:0123456789abcdef0123456789abcdef".into(),
            size: 41,
            sha256: "a".repeat(64),
            width: 320,
            height: 240,
            duration_ms: 2000,
            created_at_unix_ms: 1,
            expires_at_unix_ms: 2,
        },
        video_path: "C:/spool/video.mp4".into(),
        thumb_path: "C:/spool/video.png".into(),
        thumb_sha256: "b".repeat(64),
        thumb_size: 70,
    };
    let submit = || {
        lab.daemon.submit_video(
            caligo_model::SessionKind::Private,
            "20002",
            resource.clone(),
            10_000,
        )
    };
    assert!(submit().is_err());
    let advertise_video = |bridge: &mut BridgeClient, scope: QueryScope| {
        bridge
            .send(&BridgeMsg::SendCapabilities {
                scope,
                private_text: false,
                group_text: false,
                private_voice: false,
                group_voice: false,
                private_image: false,
                group_image: false,
                private_reply: false,
                group_reply: false,
                group_mention: false,
                private_face: true,
                group_face: true,
                private_json: true,
                group_json: true,
                private_markdown: true,
                group_markdown: true,
                private_forward: true,
                group_forward: true,
                private_video: true,
                group_video: false,
                private_file: false,
                group_file: false,
            })
            .unwrap();
        bridge
            .send(&BridgeMsg::Health {
                ingress_pending: 0,
                native_ops_total: 0,
            })
            .unwrap();
        assert!(matches!(
            bridge.recv().unwrap(),
            CoreToBridgeMsg::HealthAck {}
        ));
    };
    let mut stale = scope.clone();
    stale.connection_epoch -= 1;
    advertise_video(&mut bridge, stale);
    assert!(submit().is_err());
    advertise_video(&mut bridge, scope.clone());
    assert!(lab.daemon.supports_video(1));
    assert!(!lab.daemon.supports_video(2));
    let request_id = submit().unwrap();
    let CoreToBridgeMsg::DispatchVideo {
        request_id: actual,
        scope: actual_scope,
        wire_seq,
        timeout_ms,
        chat_type,
        peer_uin,
        video_path,
        thumb_path,
        video_sha256,
        thumb_sha256,
        size,
        thumb_size,
        width,
        height,
        duration_ms,
    } = bridge.recv().unwrap()
    else {
        panic!("expected typed video dispatch")
    };
    assert_eq!(actual, request_id);
    assert_eq!(actual_scope, scope);
    assert_eq!(chat_type, 1);
    assert_eq!(peer_uin, "20002");
    assert_eq!(video_path, "C:/spool/video.mp4");
    assert_eq!(thumb_path, "C:/spool/video.png");
    assert_eq!(video_sha256, "a".repeat(64));
    assert_eq!(thumb_sha256, "b".repeat(64));
    assert_eq!((size, thumb_size, width, height, duration_ms), (41, 70, 320, 240, 2000));
    assert!(wire_seq > 0 && (1..=10_000).contains(&timeout_ms));
    bridge
        .send(&BridgeMsg::NativeStarted {
            request_id: request_id.clone(),
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::NativeStartedAck { .. }
    ));
    bridge
        .send(&BridgeMsg::SendResult {
            notice_id: 1,
            request_id: request_id.clone(),
            outcome: OutcomePayload::Unknown {
                reason: Some("video_submit_unknown".into()),
            },
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::SendResultAck { .. }
    ));
    let target =
        caligo_model::SessionKey::new("10001", caligo_model::SessionKind::Private, "20002");
    assert_eq!(
        lab.daemon.onebot_text_status(&request_id, &target),
        Some((caligo_model::ActionState::DeliveryUnknown, None))
    );
    drop(bridge);
    let (mut bridge, new_scope) = lab.bridge();
    assert_ne!(new_scope.connection_epoch, scope.connection_epoch);
    assert!(!lab.daemon.supports_video(1));
    assert!(submit().is_err());
    advertise_video(&mut bridge, scope);
    assert!(submit().is_err());
    advertise_video(&mut bridge, new_scope);
    assert_eq!(
        lab.daemon.onebot_text_status(&request_id, &target),
        Some((caligo_model::ActionState::DeliveryUnknown, None))
    );
}

#[test]
fn file_dispatch_requires_current_advertisement_and_is_never_replayed() {
    use caligo_model::capability::{FileSendResource, FileUpload};
    use caligo_model::ipc_v3::OutcomePayload;
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    let resource = FileSendResource {
        info: FileUpload {
            upload_id: "caligo-file-upload:10001:0123456789abcdef0123456789abcdef".into(),
            name: "probe.txt".into(),
            size: 5,
            sha256: "c".repeat(64),
            created_at_unix_ms: 1,
            expires_at_unix_ms: 2,
        },
        file_path: "C:/spool/file.bin".into(),
    };
    let submit = || {
        lab.daemon.submit_file(
            caligo_model::SessionKind::Private,
            "20002",
            resource.clone(),
            10_000,
        )
    };
    assert!(submit().is_err());
    let advertise_file = |bridge: &mut BridgeClient, scope: QueryScope| {
        bridge
            .send(&BridgeMsg::SendCapabilities {
                scope,
                private_text: false,
                group_text: false,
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
                private_file: true,
                group_file: false,
            })
            .unwrap();
        bridge
            .send(&BridgeMsg::Health {
                ingress_pending: 0,
                native_ops_total: 0,
            })
            .unwrap();
        assert!(matches!(
            bridge.recv().unwrap(),
            CoreToBridgeMsg::HealthAck {}
        ));
    };
    let mut stale = scope.clone();
    stale.connection_epoch -= 1;
    advertise_file(&mut bridge, stale);
    assert!(submit().is_err());
    advertise_file(&mut bridge, scope.clone());
    assert!(lab.daemon.supports_file(1));
    assert!(!lab.daemon.supports_file(2));
    let request_id = submit().unwrap();
    let CoreToBridgeMsg::DispatchFile {
        request_id: actual,
        scope: actual_scope,
        wire_seq,
        timeout_ms,
        chat_type,
        peer_uin,
        file_path,
        file_name,
        file_sha256,
        size,
    } = bridge.recv().unwrap()
    else {
        panic!("expected typed file dispatch")
    };
    assert_eq!(actual, request_id);
    assert_eq!(actual_scope, scope);
    assert_eq!(chat_type, 1);
    assert_eq!(peer_uin, "20002");
    assert_eq!(file_path, "C:/spool/file.bin");
    assert_eq!(file_name, "probe.txt");
    assert_eq!(file_sha256, "c".repeat(64));
    assert_eq!(size, 5);
    assert!(wire_seq > 0 && (1..=10_000).contains(&timeout_ms));
    bridge
        .send(&BridgeMsg::NativeStarted {
            request_id: request_id.clone(),
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::NativeStartedAck { .. }
    ));
    bridge
        .send(&BridgeMsg::SendResult {
            notice_id: 1,
            request_id: request_id.clone(),
            outcome: OutcomePayload::Unknown {
                reason: Some("file_submit_unknown".into()),
            },
        })
        .unwrap();
    assert!(matches!(
        bridge.recv().unwrap(),
        CoreToBridgeMsg::SendResultAck { .. }
    ));
    let target =
        caligo_model::SessionKey::new("10001", caligo_model::SessionKind::Private, "20002");
    assert_eq!(
        lab.daemon.onebot_text_status(&request_id, &target),
        Some((caligo_model::ActionState::DeliveryUnknown, None))
    );
    drop(bridge);
    let (mut bridge, new_scope) = lab.bridge();
    assert_ne!(new_scope.connection_epoch, scope.connection_epoch);
    assert!(!lab.daemon.supports_file(1));
    assert!(submit().is_err());
    advertise_file(&mut bridge, scope);
    assert!(submit().is_err());
    advertise_file(&mut bridge, new_scope);
    assert_eq!(
        lab.daemon.onebot_text_status(&request_id, &target),
        Some((caligo_model::ActionState::DeliveryUnknown, None))
    );
}

#[test]
fn rich_dispatch_requires_current_reply_mention_face_and_json_advertisement() {
    use caligo_model::onebot_traits::{ReplyReference, SendSegment};
    let lab = Lab::new();
    let (mut bridge, scope) = lab.bridge();
    let mention = SendSegment::Mention {
        qq: "20002".into(),
        uid: "u_member".into(),
        name: "member".into(),
    };
    let reply = SendSegment::Reply {
        target: ReplyReference {
            replay_msg_id: "9007199254740993".into(),
            replay_msg_seq: "7".into(),
            sender_uin: "20002".into(),
            reply_msg_client_seq: None,
            peer_chat_type: 2,
            peer_uid: "30003".into(),
            peer_uin: "30003".into(),
        },
    };
    let submit = |segments: Vec<SendSegment>| {
        lab.daemon
            .submit_rich(caligo_model::SessionKind::Group, "30003", segments, 10_000)
    };
    let advertise = |bridge: &mut BridgeClient, scope: QueryScope, reply: bool, mention: bool,
                      face: bool, json: bool, markdown: bool, forward: bool| {
        bridge
            .send(&BridgeMsg::SendCapabilities {
                scope,
                private_text: false,
                group_text: true,
                private_voice: false,
                group_voice: false,
                private_image: false,
                group_image: false,
                private_reply: false,
                group_reply: reply,
                group_mention: mention,
                private_face: face,
                group_face: face,
                private_json: json,
                group_json: json,
                private_markdown: markdown,
                group_markdown: markdown,
                private_forward: forward,
                group_forward: forward,
                private_video: false,
                group_video: false,
                private_file: false,
                group_file: false,
            })
            .unwrap();
        bridge
            .send(&BridgeMsg::Health {
                ingress_pending: 0,
                native_ops_total: 0,
            })
            .unwrap();
        assert!(matches!(
            bridge.recv().unwrap(),
            CoreToBridgeMsg::HealthAck {}
        ));
    };
    assert!(submit(vec![mention.clone()]).is_err());
    advertise(&mut bridge, scope.clone(), false, false, false, false, false, false);
    assert!(submit(vec![mention.clone()]).is_err());
    assert!(submit(vec![SendSegment::Face { id: 14 }]).is_err());
    assert!(submit(vec![SendSegment::Json { data: "{\"app\":\"x\"}".into() }]).is_err());
    assert!(submit(vec![SendSegment::Markdown { content: "# x".into() }]).is_err());
    assert!(submit(vec![SendSegment::Forward { nodes: vec![caligo_model::onebot_traits::ForwardNode::Existing { native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into() }] }]).is_err());
    advertise(&mut bridge, scope.clone(), true, false, true, true, false, true);
    assert!(submit(vec![reply.clone()]).is_ok());
    let CoreToBridgeMsg::DispatchRich {
        segments,
        chat_type,
        peer_uin,
        wire_seq,
        timeout_ms,
        ..
    } = bridge.recv().unwrap()
    else {
        panic!("expected rich dispatch")
    };
    assert_eq!(chat_type, 2);
    assert_eq!(peer_uin, "30003");
    assert_eq!(segments, vec![reply.clone()]);
    assert!(wire_seq > 0 && (1..=10_000).contains(&timeout_ms));
    for segment in [
        SendSegment::Face { id: 14 },
        SendSegment::Json { data: "{\"app\":\"x\"}".into() },
        SendSegment::Forward { nodes: vec![caligo_model::onebot_traits::ForwardNode::Existing { native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into() }] },
    ] {
        assert!(submit(vec![segment]).is_ok());
        let CoreToBridgeMsg::DispatchRich { segments, .. } = bridge.recv().unwrap() else {
            panic!("expected rich dispatch")
        };
        assert_eq!(segments.len(), 1);
    }
    // Field test 2026-12-06: regular-chat markdown had an unknown receipt and
    // no client render, so the production bridge no longer advertises it.
    assert!(submit(vec![SendSegment::Markdown { content: "# x".into() }]).is_err());
    assert!(submit(vec![
        SendSegment::Json { data: "{\"app\":\"x\"}".into() },
        SendSegment::Text { text: " tail".into() },
    ])
    .is_err());
    assert!(submit(vec![
        SendSegment::Forward { nodes: vec![caligo_model::onebot_traits::ForwardNode::Existing { native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into() }] },
        SendSegment::Text { text: " tail".into() },
    ])
    .is_err());
    advertise(&mut bridge, scope.clone(), true, true, true, true, false, false);
    assert!(submit(vec![SendSegment::Forward { nodes: vec![caligo_model::onebot_traits::ForwardNode::Existing { native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into() }] }]).is_err());
    assert!(submit(vec![mention.clone(), SendSegment::Text { text: " hi".into() }]).is_ok());
    let CoreToBridgeMsg::DispatchRich { segments, .. } = bridge.recv().unwrap() else {
        panic!("expected rich dispatch")
    };
    assert_eq!(segments, vec![mention, SendSegment::Text { text: " hi".into() }]);
}
