//! Shared-registry SDK over a real loopback OneBot HTTP listener. No QQ access.
use caligo_core::daemon::{Daemon, DaemonConfig};
use caligo_core::onebot::ACTION_REGISTRY;
use caligo_core::onebot_server::serve_http;
use caligo_core::runtime::RuntimeConfig;
use caligo_core::sdk::{ActionReply, OneBotClient, SdkError};
use serde_json::json;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

struct Lab {
    daemon: Arc<Daemon>,
    server: Option<JoinHandle<usize>>,
    dir: PathBuf,
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.daemon.stop_flag().store(true, Ordering::Release);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start() -> (Lab, String) {
    let unique = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(format!("caligo-sdk-lab-{unique}"));
    std::fs::create_dir_all(&dir).unwrap();
    let daemon = Daemon::start(DaemonConfig {
        pipe_prefix: format!("caligo-sdk-lab-{unique}"),
        journal_path: dir.join("journal.jsonl"),
        module_baseline: "sdk-lab".into(),
        account: "10001".into(),
        core_build: caligo_core::CORE_BUILD.into(),
        expect_client_pid: 0,
        runtime: RuntimeConfig::default(),
        test_fault_break_bridge_after_hello: false,
        test_fault_break_bridge_after_result: false,
    })
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let token = daemon.auth_token();
    let server_daemon = Arc::clone(&daemon);
    let server = std::thread::spawn(move || serve_http(server_daemon, &listener, Some(&token)));
    (
        Lab {
            daemon,
            server: Some(server),
            dir,
        },
        address.to_string(),
    )
}

#[test]
fn sdk_calls_share_the_onebot_registry_and_reject_non_contract_inputs() {
    let (lab, address) = start();
    let token = lab.daemon.auth_token();
    assert_eq!(token.len(), 64);
    let base = format!("http://{address}");
    let client = OneBotClient::new(&base, &token).unwrap();
    assert_eq!(OneBotClient::actions().len(), ACTION_REGISTRY.len());
    for action in ACTION_REGISTRY {
        assert_eq!(
            OneBotClient::action(action.name).map(|definition| definition.name),
            Some(action.name)
        );
    }
    assert!(!format!("{client:?}").contains(&token));

    let version = client.call("get_version_info", &json!({})).unwrap();
    assert_eq!(version.status, "ok");
    assert_eq!(version.retcode, 0);
    assert_eq!(version.data["protocol_version"], "v11");
    assert_eq!(version.echo, serde_json::Value::Null);
    assert!(version.is_ok() && !version.is_async() && !version.is_failed());

    let echoed = client
        .call_with_echo("get_version_info", &json!({}), json!({"trace": 7}))
        .unwrap();
    assert_eq!(echoed.echo, json!({"trace": 7}));

    // A write action absent from the bridge capability scope fails through the
    // shared action layer; the SDK never falls back to a direct/native path.
    let blocked = client
        .call(
            "send_private_msg",
            &json!({"user_id": 20002, "message": "must not dispatch"}),
        )
        .unwrap();
    assert_eq!(blocked.status, "failed");
    assert_eq!(blocked.retcode, 1404);
    assert!(blocked.wording.as_deref().unwrap_or("").contains("能力"));
    let wording = blocked.wording.clone();
    assert_eq!(
        blocked,
        ActionReply {
            status: "failed".into(),
            retcode: 1404,
            data: serde_json::Value::Null,
            echo: serde_json::Value::Null,
            wording,
        }
    );

    let status = client.call("get_status", &json!({})).unwrap();
    assert!(status.is_ok());
    assert_eq!(status.data["online"], false);

    let missing = client.call("get_msg", &json!({"message_id": 99})).unwrap();
    assert!(missing.is_failed());
    assert_eq!(missing.retcode, 1440);
    assert_eq!(missing.echo, serde_json::Value::Null);

    assert_eq!(
        client.call("not_registered", &json!({})).unwrap_err(),
        SdkError::UnsupportedAction
    );
    assert_eq!(
        client
            .call("get_version_info", &json!(["not", "object"]))
            .unwrap_err(),
        SdkError::InvalidParams
    );

    let wrong_token = "f".repeat(64);
    let unauthorized = OneBotClient::new(&base, &wrong_token).unwrap();
    assert_eq!(
        unauthorized
            .call("get_version_info", &json!({}))
            .unwrap_err(),
        SdkError::HttpStatus(403)
    );

    let token_file = lab.dir.join("auth.token");
    std::fs::write(&token_file, format!("{token}\n")).unwrap();
    let from_file = OneBotClient::from_token_file(&base, &token_file).unwrap();
    assert_eq!(
        from_file
            .call("get_version_info", &json!({}))
            .unwrap()
            .retcode,
        0
    );
}
