//! Linux P3 core runtime: shared core daemon over Unix-domain sockets plus
//! loopback OneBot V11 HTTP/WS/SSE/MCP listeners for the Docker login unit.

use crate::relay::RelayServer;
use caligo_core::daemon::{Daemon, DaemonConfig};
use caligo_core::media_tool::{MediaTool, MediaToolConfig};
use caligo_core::onebot_server;
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const DEFAULT_CORE_PIPE_PREFIX: &str = "/run/caligo/core";
pub const LINUX_MODULE_BASELINE: &str = "qq-linux-3.2.36-55723";

pub struct P3Config {
    pub root: PathBuf,
    pub account: String,
    pub pipe_prefix: String,
    pub onebot_http: SocketAddr,
    pub onebot_ws: Option<SocketAddr>,
    pub onebot_sse: Option<SocketAddr>,
    pub onebot_mcp: Option<SocketAddr>,
    /// Optional container-published relays forwarding to the loopback
    /// OneBot listeners above. Tokens are still enforced by OneBot.
    pub onebot_http_public: Option<SocketAddr>,
    pub onebot_ws_public: Option<SocketAddr>,
    pub onebot_sse_public: Option<SocketAddr>,
    pub onebot_mcp_public: Option<SocketAddr>,
    /// Loopback OneBot bearer token. Uses the private management token so no
    /// additional public credential file is exposed.
    pub access_token: String,
    /// Per-run bridge IPC credential shared with login-agent.
    pub bridge_token: String,
}

pub struct P3Runtime {
    daemon: Arc<Daemon>,
    runner: Option<JoinHandle<()>>,
    pub onebot_http: SocketAddr,
    pub onebot_ws: Option<SocketAddr>,
    pub onebot_sse: Option<SocketAddr>,
    pub onebot_mcp: Option<SocketAddr>,
    pub onebot_http_public: Option<SocketAddr>,
    pub onebot_ws_public: Option<SocketAddr>,
    pub onebot_sse_public: Option<SocketAddr>,
    pub onebot_mcp_public: Option<SocketAddr>,
    relays: Vec<RelayServer>,
    bridge_socket: String,
    control_socket: String,
}

impl P3Runtime {
    pub fn start(config: P3Config) -> Result<Self, String> {
        if !config.account.bytes().all(|b| b.is_ascii_digit())
            || config.account.is_empty()
            || config.account.starts_with('0')
            || config.account.len() > 20
        {
            return Err("invalid account for core".into());
        }
        if config.bridge_token.len() != 64
            || !config.bridge_token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid bridge token".into());
        }
        let core_dir = private_core_dir(&config.root)?;
        let journal_path = core_dir.join("journal.jsonl");
        let (voice_media, video_media) = load_media_tools(&config.root)?;
        let daemon = Daemon::start_with_media(DaemonConfig {
            pipe_prefix: config.pipe_prefix,
            journal_path,
            module_baseline: LINUX_MODULE_BASELINE.into(),
            account: config.account.clone(),
            core_build: caligo_core::CORE_BUILD.into(),
            expect_client_pid: 0,
            runtime: Default::default(),
            test_fault_break_bridge_after_hello: false,
            test_fault_break_bridge_after_result: false,
        }, voice_media, video_media)
        .map_err(|_| "core journal/message store startup failed".to_string())?;
        harden_core_files(&core_dir);
        daemon.set_auth_token(&config.bridge_token);
        let (bridge_socket, control_socket) = daemon.pipe_names();

        let http_listener = bind_loopback_socket(&config.onebot_http, "OneBot HTTP")?;
        let onebot_http = http_listener
            .local_addr()
            .map_err(|_| "OneBot HTTP local address unavailable".to_string())?;
        let ws = bind_optional(config.onebot_ws, "OneBot WebSocket")?;
        let sse = bind_optional(config.onebot_sse, "OneBot SSE")?;
        let mcp = bind_optional(config.onebot_mcp, "MCP")?;
        let onebot_ws = ws.as_ref().map(|(_, a)| *a);
        let onebot_sse = sse.as_ref().map(|(_, a)| *a);
        let onebot_mcp = mcp.as_ref().map(|(_, a)| *a);
        let mut relays = Vec::new();
        let mut relay_addr = |listen: Option<SocketAddr>, upstream: SocketAddr| -> Result<Option<SocketAddr>, String> {
            let Some(listen) = listen else { return Ok(None) };
            if !(listen.ip().is_loopback() || listen.ip().is_unspecified()) {
                return Err("OneBot public relay must bind loopback or unspecified address".into());
            }
            let relay = RelayServer::start(listen, upstream)
                .map_err(|_| "OneBot public relay bind failed".to_string())?;
            let addr = relay.local_addr();
            relays.push(relay);
            Ok(Some(addr))
        };
        let onebot_http_public = relay_addr(config.onebot_http_public, onebot_http)?;
        let onebot_ws_public = relay_addr(config.onebot_ws_public, onebot_ws.unwrap_or(onebot_http))?;
        let onebot_sse_public = relay_addr(config.onebot_sse_public, onebot_sse.unwrap_or(onebot_http))?;
        let onebot_mcp_public = relay_addr(config.onebot_mcp_public, onebot_mcp.unwrap_or(onebot_http))?;

        let runner_daemon = Arc::clone(&daemon);
        let runner = thread::Builder::new()
            .name("caligo-linux-p3-core".into())
            .spawn(move || {
                let result = runner_daemon.run();
                runner_daemon.stop_flag().store(true, Ordering::Release);
                if let Err(error) = result {
                    eprintln!("[caligo-linux-p3] core session error: {error}");
                }
            })
            .map_err(|_| "core runner thread failed".to_string())?;

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if runner.is_finished() {
                daemon.stop_flag().store(true, Ordering::Release);
                return Err("core exited during startup".into());
            }
            if socket_exists(&bridge_socket) && socket_exists(&control_socket) {
                break;
            }
            if Instant::now() >= deadline {
                daemon.stop_flag().store(true, Ordering::Release);
                let _ = runner.join();
                return Err("core socket startup timed out".into());
            }
            thread::sleep(Duration::from_millis(10));
        }

        let access_token = config.access_token;
        spawn_http(Arc::clone(&daemon), http_listener, access_token.clone());
        if let Some((listener, _)) = ws {
            let d = Arc::clone(&daemon);
            let token = access_token.clone();
            let _ = thread::Builder::new()
                .name("caligo-linux-p3-ws".into())
                .spawn(move || {
                    caligo_core::onebot_transport::serve_forward_ws(d, listener, Some(token));
                });
        }
        if let Some((listener, _)) = sse {
            let d = Arc::clone(&daemon);
            let token = access_token.clone();
            let _ = thread::Builder::new()
                .name("caligo-linux-p3-sse".into())
                .spawn(move || {
                    let _ = caligo_core::onebot_sse::serve_sse(d, listener, Some(token));
                });
        }
        if let Some((listener, _)) = mcp {
            let d = Arc::clone(&daemon);
            let token = access_token.clone();
            let _ = thread::Builder::new()
                .name("caligo-linux-p3-mcp".into())
                .spawn(move || {
                    let _ = caligo_core::onebot_mcp::serve_mcp(d, listener, Some(token));
                });
        }

        Ok(Self {
            daemon,
            runner: Some(runner),
            onebot_http,
            onebot_ws,
            onebot_sse,
            onebot_mcp,
            onebot_http_public,
            onebot_ws_public,
            onebot_sse_public,
            onebot_mcp_public,
            relays,
            bridge_socket,
            control_socket,
        })
    }

    pub fn daemon(&self) -> &Arc<Daemon> {
        &self.daemon
    }

    pub fn endpoint_value(&self) -> Value {
        json!({
            "bridge_socket": self.bridge_socket,
            "control_socket": self.control_socket,
            "onebot_http": self.onebot_http.to_string(),
            "onebot_ws": self.onebot_ws.map(|value| value.to_string()),
            "onebot_sse": self.onebot_sse.map(|value| value.to_string()),
            "onebot_mcp": self.onebot_mcp.map(|value| value.to_string()),
            "onebot_http_public": self.onebot_http_public.map(|value| value.to_string()),
            "onebot_ws_public": self.onebot_ws_public.map(|value| value.to_string()),
            "onebot_sse_public": self.onebot_sse_public.map(|value| value.to_string()),
            "onebot_mcp_public": self.onebot_mcp_public.map(|value| value.to_string()),
            "module_baseline": LINUX_MODULE_BASELINE,
        })
    }

    pub fn shutdown(&mut self) {
        self.daemon.stop_flag().store(true, Ordering::Release);
        for relay in &mut self.relays {
            relay.shutdown();
        }
        if let Some(runner) = self.runner.take() {
            let _ = runner.join();
        }
    }
}

impl Drop for P3Runtime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn load_media_tools(
    root: &Path,
) -> Result<(Option<MediaTool>, Option<MediaTool>), String> {
    let Some(path) = std::env::var_os("CALIGO_MEDIA_CONFIG") else {
        return Ok((None, None));
    };
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err("media config path must be absolute".into());
    }
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|_| "media config unavailable".to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("media config must be a regular file".into());
    }
    let mut media_config = MediaToolConfig::read_from(&path)
        .map_err(|error| format!("media config invalid: {error}"))?;
    media_config.work_root = root.join("media-jobs");
    let voice = MediaTool::for_voice_records(media_config.clone())
        .map_err(|error| format!("voice media tools unavailable: {error}"))?;
    let video = MediaTool::for_video_send(media_config)
        .map_err(|error| format!("video media tools unavailable: {error}"))?;
    Ok((Some(voice), Some(video)))
}

fn private_core_dir(root: &Path) -> Result<PathBuf, String> {
    let core_dir = root.join("core");
    match std::fs::symlink_metadata(&core_dir) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err("core data path must be a real directory".into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&core_dir).map_err(|_| "cannot create core data dir".to_string())?;
            std::fs::set_permissions(&core_dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| "cannot harden core data dir".to_string())?;
        }
        Err(_) => return Err("core data path unavailable".into()),
    }
    harden_core_files(&core_dir);
    Ok(core_dir)
}

fn harden_core_files(core_dir: &Path) {
    for name in ["journal.jsonl", "journal.messages.jsonl", "login.private.json"] {
        let path = core_dir.join(name);
        if path.exists() {
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
    }
}

fn bind_loopback_socket(
    address: &SocketAddr,
    label: &str,
) -> Result<TcpListener, String> {
    if !address.ip().is_loopback() {
        return Err(format!("{label} must bind to a loopback address"));
    }
    onebot_server::bind_loopback(&address.to_string())
        .map_err(|_| format!("{label} bind failed"))
}

fn bind_optional(
    address: Option<SocketAddr>,
    label: &str,
) -> Result<Option<(TcpListener, SocketAddr)>, String> {
    let Some(address) = address else { return Ok(None) };
    let listener = bind_loopback_socket(&address, label)?;
    let local = listener
        .local_addr()
        .map_err(|_| format!("{label} local address unavailable"))?;
    Ok(Some((listener, local)))
}

fn socket_exists(path: &str) -> bool {
    std::fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_socket())
        .unwrap_or(false)
}

fn spawn_http(daemon: Arc<Daemon>, listener: TcpListener, access_token: String) {
    let _ = thread::Builder::new()
        .name("caligo-linux-p3-http".into())
        .spawn(move || {
            let token = access_token;
            onebot_server::serve_http(daemon, &listener, Some(&token));
        });
}


