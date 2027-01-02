//! OneBot WAV/OGG record transcode -> durable voice dispatch -> exact readback.
#![cfg(windows)]
use base64::{engine::general_purpose::STANDARD, Engine};
use caligo_core::daemon::{BridgeClient, Daemon, DaemonConfig};
use caligo_core::media_tool::{
    LicenseDeclaration, MediaError, MediaProcessRunner, MediaTool, MediaToolConfig, ProcessResult,
    StopToken, ToolDeclaration,
};
use caligo_core::onebot::{
    RET_BAD_PARAMS, RET_NOT_CONFIRMED, RET_NOT_READY, RET_UNSUPPORTED,
};
use caligo_core::onebot_server::action_handler;
use caligo_model::capability::QueryScope;
use caligo_model::ipc_v3::{BridgeMsg, CoreToBridgeMsg, EventPayload, OutcomePayload};
use caligo_model::onebot_traits::StoreReader;
use caligo_model::wrapper_message::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const MODE_NORMAL: u8 = 0;
const MODE_TIMEOUT: u8 = 1;
const MODE_STOPPED: u8 = 2;
const MODE_FAIL: u8 = 3;
const MODE_INVALID_OUTPUT: u8 = 4;
const MODE_OVERSIZED_OUTPUT: u8 = 5;

struct FakeVoiceRunner {
    mode: AtomicU8,
    encodes: AtomicUsize,
}
impl FakeVoiceRunner {
    fn new(mode: u8) -> Self {
        Self {
            mode: AtomicU8::new(mode),
            encodes: AtomicUsize::new(0),
        }
    }
    fn set_mode(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }
    fn encodes(&self) -> usize {
        self.encodes.load(Ordering::SeqCst)
    }
}

impl MediaProcessRunner for FakeVoiceRunner {
    fn run(
        &self,
        _executable: &Path,
        args: &[OsString],
        _cwd: &Path,
        _timeout: Duration,
        _output_limit: u64,
        stop: &StopToken,
    ) -> Result<ProcessResult, MediaError> {
        if stop.is_stopped() {
            return Err(MediaError::Stopped);
        }
        let mode = self.mode.load(Ordering::SeqCst);
        match mode {
            MODE_TIMEOUT => return Err(MediaError::TimedOut),
            MODE_STOPPED => return Err(MediaError::Stopped),
            _ => {}
        }
        if args.first().is_some_and(|arg| arg == "encode") {
            self.encodes.fetch_add(1, Ordering::SeqCst);
            let pcm = fs::read(Path::new(&args[2])).unwrap();
            let output = PathBuf::from(args.last().unwrap());
            if mode == MODE_FAIL {
                return Ok(ProcessResult {
                    success: false,
                    code: Some(17),
                    stdout: Vec::new(),
                    stderr: b"fake encoder failure".to_vec(),
                });
            }
            if mode == MODE_INVALID_OUTPUT {
                fs::write(output, b"not a silk stream").unwrap();
            } else if mode == MODE_OVERSIZED_OUTPUT {
                let mut bytes = b"\x02#!SILK_V3".to_vec();
                bytes.resize(caligo_model::voice::MAX_SEND_BYTES + 1, 0);
                fs::write(output, bytes).unwrap();
            } else {
                let payload = &pcm[..pcm.len().min(16)];
                let mut silk = b"\x02#!SILK_V3".to_vec();
                silk.extend_from_slice(&(payload.len() as i16).to_le_bytes());
                silk.extend_from_slice(payload);
                fs::write(output, silk).unwrap();
            }
            return Ok(ProcessResult {
                success: true,
                code: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        }
        if mode == MODE_FAIL {
            return Ok(ProcessResult {
                success: false,
                code: Some(17),
                stdout: Vec::new(),
                stderr: b"fake ffmpeg failure".to_vec(),
            });
        }
        let input = args
            .windows(2)
            .find(|pair| pair[0] == "-i")
            .map(|pair| Path::new(&pair[1]))
            .expect("ffmpeg input path");
        let bytes = fs::read(input).unwrap();
        let pcm = &bytes[..bytes.len().min(16)];
        fs::write(Path::new(args.last().unwrap()), pcm).unwrap();
        Ok(ProcessResult {
            success: true,
            code: Some(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
}

fn declaration(path: &Path, bytes: &[u8]) -> ToolDeclaration {
    fs::write(path, bytes).unwrap();
    let mut hash = Sha256::new();
    hash.update(bytes);
    ToolDeclaration {
        executable: path.to_path_buf(),
        sha256: caligo_model::hex::hex_lower(hash.finalize()),
        version: "fake-1".into(),
        license: LicenseDeclaration {
            name: "test-license".into(),
            source: "local test fixture".into(),
            path: None,
        },
    }
}

fn media_tool(
    root: &Path,
    runner: Arc<FakeVoiceRunner>,
    max_input_bytes: u64,
) -> MediaTool {
    let encoder = root.join("fake-silk.exe");
    let config = MediaToolConfig {
        ffmpeg: declaration(&root.join("fake-ffmpeg.exe"), b"fake ffmpeg executable"),
        ffprobe: declaration(&root.join("fake-ffprobe.exe"), b"fake ffprobe executable"),
        silk_decoder: None,
        silk_encoder: Some(declaration(&encoder, b"fixture encoder")),
        work_root: root.join("media-jobs"),
        timeout_ms: 100,
        max_stdout_stderr_bytes: 1024,
        max_input_bytes,
        max_output_bytes: 1024 * 1024,
    };
    MediaTool::with_runner_for_tests(config, runner).unwrap()
}

struct Lab {
    daemon: Arc<Daemon>,
    run: Option<JoinHandle<()>>,
    dir: PathBuf,
}
impl Lab {
    fn new(media: Option<MediaTool>) -> Self {
        let tag = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(format!("caligo-voice-transcode-{tag}"));
        fs::create_dir_all(&dir).unwrap();
        let daemon = Daemon::start_with_voice_media(
            DaemonConfig {
                pipe_prefix: format!("caligo-voice-transcode-{tag}"),
                journal_path: dir.join("journal.log"),
                module_baseline: "lab".into(),
                account: "10001".into(),
                core_build: "lab".into(),
                expect_client_pid: std::process::id(),
                runtime: Default::default(),
                test_fault_break_bridge_after_hello: false,
                test_fault_break_bridge_after_result: false,
            },
            media,
        )
        .unwrap();
        let d = daemon.clone();
        let run = std::thread::spawn(move || d.run().unwrap());
        Self {
            daemon,
            run: Some(run),
            dir,
        }
    }
    fn connect(&self) -> (BridgeClient, QueryScope) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(b) = BridgeClient::connect(
                &self.daemon.pipe_names().0,
                &self.daemon.auth_token(),
                "voice-transcode-lab",
                1,
                "10001",
                "lab",
                99,
                "2026-11-13T00:00:00Z",
            ) {
                return (
                    b,
                    QueryScope {
                        account: "10001".into(),
                        host_nonce: 99,
                        session_generation: 1,
                        connection_epoch: self.daemon.connection_epoch(),
                    },
                );
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        self.daemon.stop_flag().store(true, Ordering::Relaxed);
        if let Some(run) = self.run.take() {
            run.join().unwrap();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn advertise(bridge: &mut BridgeClient, scope: QueryScope) {
    bridge
        .send(&BridgeMsg::SendCapabilities {
            scope,
            private_text: true,
            group_text: true,
            private_voice: true,
            group_voice: true,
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
}

fn fixture(format: &str, index: usize) -> Vec<u8> {
    match format {
        "wav" => {
            let mut bytes = b"RIFF".to_vec();
            bytes.extend_from_slice(&(index as u32).to_le_bytes());
            bytes.extend_from_slice(b"WAVE");
            bytes.extend_from_slice(format!("wav-fixture-{index}").as_bytes());
            bytes
        }
        "ogg" => {
            let mut bytes = b"OggS".to_vec();
            bytes.extend_from_slice(format!("ogg-fixture-{index}").as_bytes());
            bytes
        }
        _ => unreachable!(),
    }
}

fn expected_silk(input: &[u8]) -> Vec<u8> {
    let payload = &input[..input.len().min(16)];
    let mut silk = b"\x02#!SILK_V3".to_vec();
    silk.extend_from_slice(&(payload.len() as i16).to_le_bytes());
    silk.extend_from_slice(payload);
    silk
}

fn voice_readback(
    native_id: &str,
    element_id: &str,
    group: bool,
    size: usize,
    seq: u64,
) -> EventPayload {
    let record = WrapperMessage {
        msg_id: native_id.into(),
        msg_seq: "9007199254740993".into(),
        msg_random: "2".into(),
        msg_time: "1794567890".into(),
        client_seq: Some("1".into()),
        guild_id: "local-correlation".into(),
        chat_type: if group { 2 } else { 1 },
        msg_type: 2,
        sub_msg_type: 0,
        peer_uid: if group { "30003".into() } else { "u_friend".into() },
        peer_uin: if group { "30003".into() } else { "20002".into() },
        sender_uid: "u_self".into(),
        sender_uin: "10001".into(),
        send_status: Some(2),
        elements: vec![WrapperElement {
            image: None,
            video: None,
            file: None,
            voice: Some(WrapperVoice {
                element_id: element_id.into(),
                size: size as u32,
                md5: "0123456789abcdef0123456789abcdef".into(),
            }),
            reply: None,
            element_type: 4,
            text_element: None,
            face: None,
            ark: None,
            markdown: None,
            multi_forward: None,
        }],
    };
    EventPayload {
        event_seq: seq,
        session_generation: 1,
        session: json!({
            "account":"10001",
            "kind": if group { "group" } else { "private" },
            "peer": if group { "30003" } else { "20002" },
        }),
        direction: "self_sent".into(),
        sender: "10001".into(),
        native_id: native_id.into(),
        text: String::new(),
        platform_time: Some(1794567890),
        wrapper_message: Some(WrapperMessageEnvelope {
            binding: WrapperBinding {
                account: "10001".into(),
                session_generation: 1,
                host_nonce: 99,
                wrapper_session: "nt_fixture".into(),
            },
            wrapper_session: "nt_fixture".into(),
            source: WrapperSource::AddSend,
            observed_at_unix_ms: 1794567890000,
            record,
        }),
        onebot_projection: None,
        observed_at_unix_ms: 1794567890000,
        source: "recv".into(),
    }
}

fn record_params(target_group: bool, bytes: &[u8]) -> (String, Value) {
    let message = json!([{"type":"record","data":{
        "file":format!("base64://{}",STANDARD.encode(bytes))
    }}]);
    if target_group {
        (
            "send_group_msg".into(),
            json!({"group_id":30003,"message":message}),
        )
    } else {
        (
            "send_private_msg".into(),
            json!({"user_id":20002,"message":message}),
        )
    }
}

#[test]
fn record_wav_ogg_private_and_group_positive_cases_match_readback() {
    let root = std::env::temp_dir().join(format!(
        "caligo-voice-media-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let runner = Arc::new(FakeVoiceRunner::new(MODE_NORMAL));
    let media = media_tool(&root, runner.clone(), 1024 * 1024);
    let lab = Lab::new(Some(media));
    let (mut bridge, scope) = lab.connect();
    advertise(&mut bridge, scope.clone());
    let handler = action_handler(lab.daemon.clone());

    let mut sequence = 0usize;
    for (format, group) in [
        ("wav", false),
        ("ogg", false),
        ("wav", true),
        ("ogg", true),
    ] {
        for case in 0..5usize {
            sequence += 1;
            let input = fixture(format, sequence);
            let (action, params) = record_params(group, &input);
            let echo = json!([format, if group { "group" } else { "private" }, case]);
            let call = handler.clone();
            let echo_for_task = echo.clone();
            let task = std::thread::spawn(move || call(&action, &params, echo_for_task));
            let (request_id, silk) = if group {
                match bridge.recv().unwrap() {
                    CoreToBridgeMsg::DispatchGroupVoice {
                        request_id,
                        scope: actual,
                        group_id,
                        silk,
                        ..
                    } => {
                        assert_eq!(actual, scope);
                        assert_eq!(group_id, "30003");
                        (request_id, silk)
                    }
                    other => panic!("expected group voice dispatch, got {other:?}"),
                }
            } else {
                match bridge.recv().unwrap() {
                    CoreToBridgeMsg::DispatchPrivateVoice {
                        request_id,
                        scope: actual,
                        peer_uin,
                        silk,
                        ..
                    } => {
                        assert_eq!(actual, scope);
                        assert_eq!(peer_uin, "20002");
                        (request_id, silk)
                    }
                    other => panic!("expected private voice dispatch, got {other:?}"),
                }
            };
            assert_eq!(silk, expected_silk(&input));
            assert!(caligo_model::voice::validate_short_tencent_silk(&silk));
            bridge
                .send(&BridgeMsg::NativeStarted {
                    request_id: request_id.clone(),
                })
                .unwrap();
            assert!(matches!(
                bridge.recv().unwrap(),
                CoreToBridgeMsg::NativeStartedAck { .. }
            ));
            let native_id = format!("9007199254740993{sequence:04}");
            bridge
                .send(&BridgeMsg::SendResult {
                    notice_id: sequence as u64,
                    request_id,
                    outcome: OutcomePayload::Success {
                        native_id: native_id.clone(),
                    },
                })
                .unwrap();
            assert!(matches!(
                bridge.recv().unwrap(),
                CoreToBridgeMsg::SendResultAck { terminal: true, .. }
            ));
            assert!(
                !task.is_finished(),
                "transcode and native receipt must not report success before persisted readback"
            );
            let element_id = format!("9007199254740994{sequence:04}");
            let readback = voice_readback(&native_id, &element_id, group, silk.len(), sequence as u64);
            bridge
                .send(&BridgeMsg::Event { event: readback })
                .unwrap();
            assert!(matches!(
                bridge.recv().unwrap(),
                CoreToBridgeMsg::EventAck {
                    suppressed: false,
                    ..
                }
            ));
            let response = task.join().unwrap();
            assert_eq!(response.retcode, 0, "{response:?}");
            assert_eq!(response.echo, echo);
            let id = response.data["message_id"].as_i64().unwrap();
            let stored = handler("get_msg", &json!({"message_id":id}), Value::Null);
            assert_eq!(stored.retcode, 0, "{stored:?}");
            assert_eq!(
                stored.data["message_type"],
                if group { "group" } else { "private" }
            );
            let token = format!("caligo-voice:10001:{id}");
            assert_eq!(
                stored.data["message"],
                json!([{"type":"record","data":{"file":token}}])
            );
            let (info, _) = lab.daemon.voice_record(&token).unwrap();
            assert_eq!(info.size, silk.len() as u32);
            assert_eq!(info.message_id, native_id);
            assert_eq!(info.element_id, element_id);
        }
    }
    assert_eq!(runner.encodes(), 20);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn record_wav_ogg_failures_are_explicit_and_never_dispatch() {
    let root = std::env::temp_dir().join(format!(
        "caligo-voice-errors-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let runner = Arc::new(FakeVoiceRunner::new(MODE_NORMAL));
    let media = media_tool(&root, runner.clone(), 1024 * 1024);
    let lab = Lab::new(Some(media));
    let handler = action_handler(lab.daemon.clone());
    let wav = fixture("wav", 1);
    let mut params = record_params(false, &wav).1;

    for file in [
        "https://example.invalid/voice.wav",
        "C:/voice.wav",
        "base64://not-base64!",
        "base64://",
    ] {
        params["message"][0]["data"]["file"] = json!(file);
        assert_eq!(
            handler("send_private_msg", &params, Value::Null).retcode,
            RET_BAD_PARAMS
        );
    }
    let bad_magic = json!([{"type":"record","data":{
        "file":format!("base64://{}",STANDARD.encode(b"not audio"))
    }}]);
    assert_eq!(
        handler("send_private_msg", &json!({"user_id":20002,"message":bad_magic}), Value::Null).retcode,
        RET_BAD_PARAMS
    );
    const MAX_RECORD_INPUT_BYTES: usize = 4 * 1024 * 1024;
    let oversized = format!(
        "base64://{}",
        "A".repeat(4 * MAX_RECORD_INPUT_BYTES.div_ceil(3) + 1)
    );
    params["message"][0]["data"]["file"] = json!(oversized);
    assert_eq!(
        handler("send_private_msg", &params, Value::Null).retcode,
        RET_BAD_PARAMS
    );
    assert_eq!(runner.encodes(), 0, "input limits must fail before encoding");

    for (mode, expected) in [
        (MODE_TIMEOUT, RET_NOT_CONFIRMED),
        (MODE_STOPPED, RET_NOT_CONFIRMED),
        (MODE_FAIL, RET_NOT_READY),
        (MODE_INVALID_OUTPUT, RET_NOT_READY),
    ] {
        runner.set_mode(mode);
        params = record_params(false, &wav).1;
        let response = handler("send_private_msg", &params, Value::Null);
        assert_eq!(response.retcode, expected, "mode {mode}: {response:?}");
        assert_eq!(response.data, Value::Null);
        assert_eq!(
            handler("send_group_msg", &record_params(true, &wav).1, Value::Null).retcode,
            expected,
            "mode {mode} group"
        );
    }
    let small_root = std::env::temp_dir().join(format!(
        "caligo-voice-limit-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&small_root).unwrap();
    let small_runner = Arc::new(FakeVoiceRunner::new(MODE_NORMAL));
    let small = Lab::new(Some(media_tool(&small_root, small_runner.clone(), 12)));
    let small_handler = action_handler(small.daemon.clone());
    let response =
        small_handler("send_private_msg", &record_params(false, &fixture("wav", 2)).1, Value::Null);
    assert_eq!(response.retcode, RET_BAD_PARAMS, "{response:?}");
    assert_eq!(small_runner.encodes(), 0);
    let _ = fs::remove_dir_all(&small_root);

    runner.set_mode(MODE_OVERSIZED_OUTPUT);
    params = record_params(false, &wav).1;
    let oversized_output = handler("send_private_msg", &params, Value::Null);
    assert_eq!(oversized_output.retcode, RET_UNSUPPORTED, "{oversized_output:?}");
    assert_eq!(oversized_output.data, Value::Null);

    runner.set_mode(MODE_NORMAL);
    let encoded_before = runner.encodes();
    let no_capability = handler("send_private_msg", &params, Value::Null);
    assert_eq!(no_capability.retcode, RET_UNSUPPORTED, "{no_capability:?}");
    assert_eq!(
        runner.encodes(),
        encoded_before + 1,
        "transcode success must still be reported through the send capability path"
    );

    lab.daemon.stop_flag().store(true, Ordering::Relaxed);
    let stopped = handler("send_private_msg", &params, Value::Null);
    assert_eq!(stopped.retcode, RET_NOT_CONFIRMED, "{stopped:?}");
    drop(handler);
    let _ = fs::remove_dir_all(root);

    let missing = Lab::new(None);
    let missing_handler = action_handler(missing.daemon.clone());
    let response = missing_handler("send_private_msg", &record_params(false, &wav).1, Value::Null);
    assert_eq!(response.retcode, RET_UNSUPPORTED, "{response:?}");
    assert_eq!(response.data, Value::Null);
}
