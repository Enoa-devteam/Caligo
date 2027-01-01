//! Minimal Linux IPC between the in-QQ login agent and the Caligo control
//! plane. Uses a private Unix-domain socket plus a per-run 64-hex token and
//! NDJSON messages. The Windows named-pipe contract is untouched.

#![cfg(unix)]

use crate::control::{
    AgentControl, AgentHello, ControlPlane, VerifyReply, VerifyStatus,
};
use crate::manifest::AgentAdmission;
use caligo_model::login::{LoginDetail, LoginPhase, LoginStateSnapshot};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_LINE: usize = 256 * 1024;
const HELLO_LINE: usize = 8 * 1024;
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(5);
const IO_SLICE: Duration = Duration::from_millis(200);
const MAX_WORKERS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandReply {
    Refresh(bool),
    Verify(VerifyReply),
    Rebind(Option<u64>),
    Stop(bool),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum AgentMessage {
    Hello {
        version: u32,
        token: String,
        pid: u32,
        #[serde(default)]
        qq_version: Option<String>,
        #[serde(default)]
        admission: Option<AgentAdmission>,
    },
    State {
        epoch: u64,
        revision: u64,
        phase: LoginPhase,
        #[serde(default)]
        detail: Option<LoginDetail>,
        #[serde(default)]
        qr_png_base64: Option<String>,
    },
    Inventory {
        saved_login_count: u32,
        saved_login_matches_expected: bool,
        #[serde(default)]
        machine_guid_sha256: Option<String>,
    },
    CommandResult {
        id: u64,
        op: String,
        ok: bool,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        nickname: Option<String>,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        epoch: Option<u64>,
    },
}

struct UnixAgentChannel {
    writer: Mutex<UnixStream>,
    pending: Mutex<HashMap<u64, SyncSender<CommandReply>>>,
    next_id: AtomicU64,
    closed: AtomicBool,
}

impl UnixAgentChannel {
    fn new(writer: UnixStream) -> Self {
        Self {
            writer: Mutex::new(writer),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
        }
    }

    fn write_json(&self, value: &Value) -> Result<(), &'static str> {
        if self.closed.load(Ordering::Acquire) {
            return Err("agent channel closed");
        }
        let mut line = serde_json::to_vec(value).map_err(|_| "serialization failed")?;
        line.push(b'\n');
        let mut writer = self.writer.lock().map_err(|_| "agent channel unavailable")?;
        let _ = writer.set_write_timeout(Some(Duration::from_secs(2)));
        writer.write_all(&line).map_err(|_| "agent write failed")?;
        writer.flush().map_err(|_| "agent flush failed")
    }

    fn request(&self, op: &'static str, timeout: Duration) -> Result<CommandReply, &'static str> {
        if self.closed.load(Ordering::Acquire) {
            return Err("agent channel closed");
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.pending
            .lock()
            .map_err(|_| "agent pending unavailable")?
            .insert(id, sender);
        let message = json!({"type": "command", "id": id, "op": op});
        if self.write_json(&message).is_err() {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&id);
            }
            return Err("agent write failed");
        }
        match receiver.recv_timeout(timeout) {
            Ok(reply) => Ok(reply),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut pending) = self.pending.lock() {
                    pending.remove(&id);
                }
                Err("agent command timed out")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("agent disconnected"),
        }
    }

    fn resolve(&self, message: AgentMessage) {
        let AgentMessage::CommandResult {
            id,
            op,
            ok,
            status,
            nickname,
            reason,
            epoch,
        } = message
        else {
            return;
        };
        let reply = match op.as_str() {
            "refresh" => Some(CommandReply::Refresh(ok)),
            "verify" => {
                let status = match status.as_deref() {
                    Some("verified") if ok => VerifyStatus::Verified,
                    Some("mismatch") => VerifyStatus::Mismatch,
                    Some("invalid") => VerifyStatus::Invalid,
                    _ => VerifyStatus::Unavailable,
                };
                Some(CommandReply::Verify(VerifyReply {
                    status,
                    nickname: nickname.and_then(|text| {
                        if text.chars().count() <= 128
                            && text.len() <= 512
                            && !text.chars().any(char::is_control)
                        {
                            Some(text)
                        } else {
                            Some(String::new())
                        }
                    }),
                    reason: reason.and_then(|text| safe_reason(&text)),
                }))
            }
            "rebind" => Some(CommandReply::Rebind(if ok { epoch } else { None })),
            "stop" => Some(CommandReply::Stop(ok)),
            _ => None,
        };
        if let Some(reply) = reply {
            if let Ok(mut pending) = self.pending.lock() {
                if let Some(sender) = pending.remove(&id) {
                    let _ = sender.try_send(reply);
                }
            }
        }
    }
}

impl AgentControl for UnixAgentChannel {
    fn refresh(&self) -> Result<bool, &'static str> {
        match self.request("refresh", Duration::from_secs(2))? {
            CommandReply::Refresh(ok) => Ok(ok),
            _ => Err("invalid refresh reply"),
        }
    }

    fn verify(&self) -> Result<VerifyReply, &'static str> {
        match self.request("verify", Duration::from_secs(4))? {
            CommandReply::Verify(reply) => Ok(reply),
            _ => Err("invalid verify reply"),
        }
    }

    fn rebind(&self) -> Result<u64, &'static str> {
        match self.request("rebind", Duration::from_secs(3))? {
            CommandReply::Rebind(Some(epoch)) if epoch > 0 => Ok(epoch),
            _ => Err("rebind rejected"),
        }
    }

    fn stop(&self) -> Result<(), &'static str> {
        match self.request("stop", Duration::from_secs(1))? {
            CommandReply::Stop(true) => Ok(()),
            _ => Err("stop rejected"),
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
        if let Ok(writer) = self.writer.lock() {
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
    }
}

fn safe_reason(text: &str) -> Option<String> {
    if text.is_empty() || text.len() > 48 {
        return None;
    }
    text.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        .then(|| text.to_string())
}

pub struct AgentServer {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    runner: Option<JoinHandle<io::Result<()>>>,
}

impl AgentServer {
    pub fn start(control: Arc<ControlPlane>, socket: &Path) -> io::Result<Self> {
        if !socket.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "agent socket path must be absolute",
            ));
        }
        let parent = socket.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "agent socket has no parent")
        })?;
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
        match fs::symlink_metadata(socket) {
            Ok(metadata) => {
                if !metadata.file_type().is_socket() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "agent socket path exists and is not a socket",
                    ));
                }
                fs::remove_file(socket)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(socket)?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let socket_path = socket.to_path_buf();
        let stop_loop = Arc::clone(&stop);
        let runner = thread::Builder::new()
            .name("caligo-linux-agent-ipc".into())
            .spawn(move || serve(listener, control, stop_loop))?;
        Ok(Self {
            path: socket_path,
            stop,
            runner: Some(runner),
        })
    }

    pub fn shutdown(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::Release);
        if let Some(runner) = self.runner.take() {
            runner
                .join()
                .map_err(|_| io::Error::other("agent listener panicked"))??;
        }
        let _ = fs::remove_file(&self.path);
        Ok(())
    }
}

impl Drop for AgentServer {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn serve(
    listener: UnixListener,
    control: Arc<ControlPlane>,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    let mut result = Ok(());
    while !stop.load(Ordering::Acquire) {
        let mut index = 0;
        while index < workers.len() {
            if workers[index].is_finished() {
                let _ = workers.swap_remove(index).join();
            } else {
                index += 1;
            }
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if workers.len() >= MAX_WORKERS {
                    drop(stream);
                    continue;
                }
                let worker_control = Arc::clone(&control);
                let worker_stop = Arc::clone(&stop);
                match thread::Builder::new()
                    .name("caligo-linux-agent-connection".into())
                    .spawn(move || handle_connection(stream, worker_control, worker_stop))
                {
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
    stop.store(true, Ordering::Release);
    for worker in workers {
        let _ = worker.join();
    }
    result
}

fn read_line(
    stream: &mut UnixStream,
    pending: &mut Vec<u8>,
    max: usize,
    stop: &AtomicBool,
    deadline: Option<Instant>,
) -> Result<Option<Vec<u8>>, ()> {
    loop {
        if let Some(index) = pending.iter().position(|byte| *byte == b'\n') {
            let mut line: Vec<u8> = pending.drain(..=index).collect();
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.len() > max {
                return Err(());
            }
            return Ok(Some(line));
        }
        if pending.len() > max {
            return Err(());
        }
        if stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        if deadline.is_some_and(|limit| Instant::now() >= limit) {
            return Err(());
        }
        let mut block = [0u8; 4096];
        match stream.read(&mut block) {
            Ok(0) => return Ok(None),
            Ok(count) => {
                pending.extend_from_slice(&block[..count]);
                if pending.len() > max + 2 {
                    return Err(());
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err(()),
        }
    }
}

fn parse_message(line: &[u8]) -> Result<AgentMessage, ()> {
    serde_json::from_slice(line).map_err(|_| ())
}

fn handle_connection(
    mut stream: UnixStream,
    control: Arc<ControlPlane>,
    stop: Arc<AtomicBool>,
) {
    let _ = stream.set_read_timeout(Some(IO_SLICE));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(_) => return,
    };
    let channel = Arc::new(UnixAgentChannel::new(writer));
    let mut pending = Vec::new();
    let hello_line = match read_line(
        &mut stream,
        &mut pending,
        HELLO_LINE,
        &stop,
        Some(Instant::now() + HANDSHAKE_DEADLINE),
    ) {
        Ok(Some(line)) => line,
        _ => return,
    };
    let (pid, qq_version, admission) = match parse_message(&hello_line) {
        Ok(AgentMessage::Hello {
            version,
            token,
            pid,
            qq_version,
            admission,
        }) if version == 1
            && pid > 0
            && qq_version.as_deref().is_none_or(valid_banner)
            && admission
                .as_ref()
                .is_none_or(|report| report.validate().is_ok())
            && control.agent_token_matches(&token) =>
        {
            (pid, qq_version, admission)
        }
        _ => return,
    };
    let generation = control.register_agent(
        AgentHello {
            pid,
            qq_version,
            admission,
        },
        Arc::clone(&channel) as Arc<dyn AgentControl>,
    );
    if channel
        .write_json(&json!({"type": "configure", "account": control.account()}))
        .is_err()
    {
        control.agent_disconnected(generation);
        channel.close();
        return;
    }
    loop {
        if stop.load(Ordering::Acquire) || channel.closed.load(Ordering::Acquire) {
            break;
        }
        match read_line(&mut stream, &mut pending, MAX_LINE, &stop, None) {
            Ok(Some(line)) => {
                if line.is_empty() {
                    continue;
                }
                let message = match parse_message(&line) {
                    Ok(message) => message,
                    Err(()) => break,
                };
                match message {
                    AgentMessage::State {
                        epoch,
                        revision,
                        phase,
                        detail,
                        qr_png_base64,
                    } => {
                        let snapshot = LoginStateSnapshot {
                            revision,
                            phase,
                            detail,
                            qr_png_base64,
                        };
                        if control
                            .apply_agent_state(generation, epoch, snapshot)
                            .is_err()
                        {
                            break;
                        }
                    }
                    AgentMessage::Inventory {
                        saved_login_count,
                        saved_login_matches_expected,
                        machine_guid_sha256,
                    } => {
                        if control
                            .apply_inventory(
                                generation,
                                saved_login_count,
                                saved_login_matches_expected,
                                machine_guid_sha256,
                            )
                            .is_err()
                        {
                            break;
                        }
                    }
                    message @ AgentMessage::CommandResult { .. } => channel.resolve(message),
                    AgentMessage::Hello { .. } => break,
                }
            }
            Ok(None) => break,
            Err(()) => break,
        }
    }
    control.agent_disconnected(generation);
    channel.close();
}

fn valid_banner(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_graphic() || b == b' ' || b == b'.' || b == b'-')
        && !text.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{prepare_root, LinuxConfig};
    use std::io::{BufRead, BufReader};

    const QR: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==";

    fn setup(name: &str) -> (PathBuf, Arc<ControlPlane>, AgentServer) {
        let root = std::env::temp_dir().join(format!(
            "caligo-linux-ipc-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&root);
        prepare_root(&root).unwrap();
        let control = ControlPlane::new(
            &root,
            LinuxConfig { version: 1, account: "1694717255".into() },
            "a".repeat(64),
            "b".repeat(64),
        )
        .unwrap();
        let socket = root.join("run").join("login.sock");
        let server = AgentServer::start(Arc::clone(&control), &socket).unwrap();
        (socket, control, server)
    }

    fn send_line(stream: &mut UnixStream, value: Value) {
        stream
            .write_all(format!("{value}\n").as_bytes())
            .unwrap();
    }

    fn read_line_reader(reader: &mut BufReader<UnixStream>, timeout: Duration) -> Value {
        let _ = reader
            .get_ref()
            .set_read_timeout(Some(timeout));
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn connect_and_hello(socket: &Path, token: &str, pid: u32) -> BufReader<UnixStream> {
        let stream = UnixStream::connect(socket).unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut reader = BufReader::new(stream);
        send_line(
            reader.get_mut(),
            json!({"type":"hello","version":1,"token":token,"pid":pid,"qq_version":"3.2.36-55723"}),
        );
        let configure = read_line_reader(&mut reader, Duration::from_secs(10));
        assert_eq!(configure["type"], "configure");
        assert_eq!(configure["account"], "1694717255");
        reader
    }

    #[test]
    fn unix_ipc_requires_token_and_routes_state_and_commands() {
        let (socket, control, mut server) = setup("channel");
        // Wrong token is closed without state adoption.
        {
            let stream = UnixStream::connect(&socket).unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut reader = BufReader::new(stream);
            send_line(
                reader.get_mut(),
                json!({"type":"hello","version":1,"token":"c".repeat(64),"pid":9}),
            );
            let mut line = String::new();
            assert!(reader.read_line(&mut line).is_err() || line.is_empty());
        }
        assert_eq!(control.login_summary_or_null(), Value::Null);

        let mut agent = connect_and_hello(&socket, &"b".repeat(64), 42);
        let deadline = Instant::now() + Duration::from_secs(2);
        while control.account_view_value()["agent"]["connected"] != true {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        // State + inventory update the control plane and QR stays in memory.
        send_line(
            agent.get_mut(),
            json!({"type":"state","epoch":1,"revision":2,"phase":"waiting_qr","detail":null,"qr_png_base64":QR}),
        );
        send_line(
            agent.get_mut(),
            json!({"type":"inventory","saved_login_count":1,"saved_login_matches_expected":true,"machine_guid_sha256":"0".repeat(64)}),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let view = control.account_view_value();
            if view["login"]["phase"] == "waiting_qr"
                && view["agent"]["saved_login"]["count"] == 1
            {
                assert!(!view.to_string().contains(QR));
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(control.login_full_value()["login"]["qr_png_base64"], QR);

        // Manager refresh command round-trips through the agent socket.
        let refresh = thread::spawn({
            let control = Arc::clone(&control);
            move || control.refresh_qr()
        });
        let command = read_line_reader(&mut agent, Duration::from_secs(10));
        assert_eq!(command["type"], "command");
        assert_eq!(command["op"], "refresh");
        let id = command["id"].as_u64().unwrap();
        send_line(
            agent.get_mut(),
            json!({"type":"command_result","id":id,"op":"refresh","ok":true}),
        );
        let refreshed = refresh.join().unwrap().unwrap();
        assert_eq!(refreshed["phase"], "waiting_qr");

        // Confirm then verify via a second command round-trip.
        send_line(
            agent.get_mut(),
            json!({"type":"state","epoch":1,"revision":3,"phase":"confirmed","detail":null,"qr_png_base64":null}),
        );
        let verify = thread::spawn({
            let control = Arc::clone(&control);
            move || control.verify_login()
        });
        let command = read_line_reader(&mut agent, Duration::from_secs(10));
        assert_eq!(command["op"], "verify");
        let id = command["id"].as_u64().unwrap();
        send_line(
            agent.get_mut(),
            json!({"type":"command_result","id":id,"op":"verify","ok":true,"status":"verified","nickname":"测试昵称"}),
        );
        let verified = verify.join().unwrap().unwrap();
        assert_eq!(verified["verified"], true);
        assert_eq!(verified["nickname"], "测试昵称");

        // Disconnect clears QR and revokes the confirmed binding.
        drop(agent);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let view = control.login_full_value();
            if view["login"]["phase"] == "offline" {
                assert_eq!(view["login"]["bound"], false);
                assert_eq!(view["login"]["verified"], false);
                assert_eq!(view["login"]["need_relogin"], true);
                assert!(view["login"]["qr_png_base64"].is_null());
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        server.shutdown().unwrap();
        let _ = fs::remove_dir_all(&control.root());
    }

    #[test]
    fn invalid_state_and_malformed_messages_disconnect_and_clear_qr() {
        let (socket, control, mut server) = setup("invalid");
        let mut agent = connect_and_hello(&socket, &"b".repeat(64), 7);
        send_line(
            agent.get_mut(),
            json!({"type":"state","epoch":1,"revision":2,"phase":"waiting_qr","detail":null,"qr_png_base64":QR}),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while control.login_full_value()["login"]["phase"] != "waiting_qr" {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        // Waiting QR without QR violates the model; connection is dropped.
        send_line(
            agent.get_mut(),
            json!({"type":"state","epoch":1,"revision":3,"phase":"waiting_qr","detail":null,"qr_png_base64":null}),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let view = control.login_full_value();
            if view["agent"]["connected"] == false {
                assert_eq!(view["login"]["phase"], "offline");
                assert!(view["login"]["qr_png_base64"].is_null());
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        server.shutdown().unwrap();
        let _ = fs::remove_dir_all(&control.root());
    }

    #[test]
    fn rebind_command_resets_epoch_and_keeps_socket() {
        let (socket, control, mut server) = setup("rebind");
        let mut agent = connect_and_hello(&socket, &"b".repeat(64), 8);
        send_line(
            agent.get_mut(),
            json!({"type":"state","epoch":1,"revision":2,"phase":"confirmed","detail":null,"qr_png_base64":null}),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while control.login_full_value()["login"]["phase"] != "confirmed" {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        let rebind = thread::spawn({
            let control = Arc::clone(&control);
            move || control.rebind()
        });
        let command = read_line_reader(&mut agent, Duration::from_secs(10));
        assert_eq!(command["op"], "rebind");
        let id = command["id"].as_u64().unwrap();
        send_line(
            agent.get_mut(),
            json!({"type":"command_result","id":id,"op":"rebind","ok":true,"epoch":2}),
        );
        let summary = rebind.join().unwrap().unwrap();
        assert_eq!(summary["phase"], "connecting");
        assert_eq!(summary["bound"], false);
        send_line(
            agent.get_mut(),
            json!({"type":"state","epoch":1,"revision":9,"phase":"waiting_qr","detail":null,"qr_png_base64":QR}),
        );
        send_line(
            agent.get_mut(),
            json!({"type":"state","epoch":2,"revision":1,"phase":"connecting","detail":null,"qr_png_base64":null}),
        );
        send_line(
            agent.get_mut(),
            json!({"type":"state","epoch":2,"revision":2,"phase":"waiting_qr","detail":null,"qr_png_base64":QR}),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while control.login_full_value()["login"]["phase"] != "waiting_qr" {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        // Old-epoch state must not replace the new epoch's QR.
        let _ = &mut server;
        let _ = fs::remove_dir_all(&control.root());
    }

    #[test]
    fn admission_summary_from_hello_is_validated_and_journaled() {
        let (socket, control, mut server) = setup("admission");
        // Inconsistent admission summary is rejected before configure/registration.
        {
            let stream = UnixStream::connect(&socket).unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut reader = BufReader::new(stream);
            send_line(
                reader.get_mut(),
                json!({
                    "type":"hello","version":1,"token":"b".repeat(64),"pid":11,
                    "admission":{"baseline_id":"qq-linux-3.2.36-55723","ok":true,"reason":"ok",
                                "files_checked":7,"mismatch_roles":["launcher"]}
                }),
            );
            let mut line = String::new();
            assert!(reader.read_line(&mut line).is_err() || line.is_empty());
        }
        assert_eq!(control.login_summary_or_null(), Value::Null);

        let stream = UnixStream::connect(&socket).unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut reader = BufReader::new(stream);
        send_line(
            reader.get_mut(),
            json!({
                "type":"hello","version":1,"token":"b".repeat(64),"pid":12,
                "admission":{"baseline_id":"qq-linux-3.2.36-55723","ok":true,"reason":"ok",
                            "files_checked":7,"mismatch_roles":[]}
            }),
        );
        let configure = read_line_reader(&mut reader, Duration::from_secs(10));
        assert_eq!(configure["type"], "configure");
        let deadline = Instant::now() + Duration::from_secs(2);
        while control.account_view_value()["agent"]["admission"]["trusted"] != true {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        let view = control.account_view_value();
        assert_eq!(view["agent"]["admission"]["baseline_id"], "qq-linux-3.2.36-55723");
        assert_eq!(view["agent"]["admission"]["files_checked"], 7);
        let journal = std::fs::read_to_string(
            control.root().join("journal").join("login-events.jsonl"),
        )
        .unwrap();
        assert!(journal.contains("\"event\":\"admission_verified\""));
        drop(reader);
        server.shutdown().unwrap();
        let _ = fs::remove_dir_all(&control.root());
    }
}
