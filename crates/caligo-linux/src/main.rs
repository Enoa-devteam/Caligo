//! Caligo Linux P2 login control-plane CLI.
//!
//! Commands:
//!   caligo-linux init --root <abs> --account <uin>
//!   caligo-linux manage --root <abs> [--terminal]
//!       [--bind 127.0.0.1:57601] [--agent-socket /run/caligo/login.sock]
//!       [--proxy-listen 0.0.0.0:57600 --public-authority 127.0.0.1:57600]
//!   caligo-linux healthcheck --root <abs> [--bind 127.0.0.1:57601] [--require-agent]
//!   caligo-linux verify-qq [--root /opt/QQ]
//!   caligo-linux inspect-qq --pid <pid> [--root /opt/QQ]

#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use caligo_linux::config;
use caligo_linux::control::ControlPlane;
use caligo_linux::inspect;
use caligo_linux::manifest;
use serde_json::json;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const USAGE: &str = "\
Caligo Linux login control plane (P2) and exact-version admission (P3)

Usage
  caligo-linux init --root <absolute-private-root> --account <uin>
  caligo-linux manage --root <absolute-private-root> [--terminal]
      [--bind 127.0.0.1:57601] [--agent-socket /run/caligo/login.sock]
      [--proxy-listen 0.0.0.0:57600 --public-authority 127.0.0.1:57600]
      [--core-pipe-prefix /run/caligo/core]
      [--onebot-http-bind 127.0.0.1:5700] [--onebot-ws-bind 127.0.0.1:6700]
      [--onebot-sse-bind 127.0.0.1:6701] [--onebot-mcp-bind 127.0.0.1:6702]
      [--onebot-http-public-bind 0.0.0.0:5700] [--onebot-ws-public-bind 0.0.0.0:6700]
      [--onebot-sse-public-bind 0.0.0.0:6701] [--onebot-mcp-public-bind 0.0.0.0:6702]
  caligo-linux healthcheck --root <absolute-private-root> [--bind 127.0.0.1:57601]
      [--require-agent]
  caligo-linux verify-qq [--root /opt/QQ]
  caligo-linux inspect-qq --pid <pid> [--root /opt/QQ]

The management HTTP listener is loopback-only. Container browser access uses
the audited reverse proxy with a canonical 127.0.0.1 public authority.
verify-qq checks the pinned Linux QQNT 3.2.36-55723 manifest (exit 0 admitted,
2 rejected); inspect-qq checks a live /proc process, loaded wrapper/major
modules, process generation and the same manifest without modifying it.
";

static STOP_SIGNAL: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_signal(_: i32) {
    STOP_SIGNAL.store(true, Ordering::Release);
}

#[cfg(unix)]
fn install_signals() {
    unsafe {
        libc::signal(libc::SIGTERM, handle_signal as *const () as usize);
        libc::signal(libc::SIGINT, handle_signal as *const () as usize);
    }
}

struct ManageArgs {
    root: PathBuf,
    terminal: bool,
    bind: SocketAddr,
    agent_socket: PathBuf,
    proxy_listen: Option<SocketAddr>,
    public_authority: Option<String>,
    core_pipe_prefix: PathBuf,
    onebot_http: SocketAddr,
    onebot_ws: Option<SocketAddr>,
    onebot_sse: Option<SocketAddr>,
    onebot_mcp: Option<SocketAddr>,
    onebot_http_public: Option<SocketAddr>,
    onebot_ws_public: Option<SocketAddr>,
    onebot_sse_public: Option<SocketAddr>,
    onebot_mcp_public: Option<SocketAddr>,
}

fn parse_manage_args(raw: &[String]) -> Result<ManageArgs, String> {
    let mut root = None;
    let mut terminal = false;
    let mut bind: SocketAddr = "127.0.0.1:57601"
        .parse()
        .map_err(|_| "invalid default bind".to_string())?;
    let mut agent_socket = PathBuf::from("/run/caligo/login.sock");
    let mut proxy_listen = None;
    let mut public_authority = None;
    let mut core_pipe_prefix = PathBuf::from("/run/caligo/core");
    let mut onebot_http: SocketAddr = "127.0.0.1:5700"
        .parse()
        .map_err(|_| "invalid default onebot bind".to_string())?;
    let mut onebot_ws = None;
    let mut onebot_sse = None;
    let mut onebot_mcp = None;
    let mut onebot_http_public: Option<SocketAddr> = None;
    let mut onebot_ws_public: Option<SocketAddr> = None;
    let mut onebot_sse_public: Option<SocketAddr> = None;
    let mut onebot_mcp_public: Option<SocketAddr> = None;
    let mut index = 0;
    while index < raw.len() {
        match raw[index].as_str() {
            "--root" => {
                index += 1;
                root = raw.get(index).map(PathBuf::from);
            }
            "--terminal" => terminal = true,
            "--bind" => {
                index += 1;
                bind = raw
                    .get(index)
                    .ok_or_else(|| "--bind <loopback-address> is required".to_string())?
                    .parse()
                    .map_err(|_| "invalid --bind address".to_string())?;
            }
            "--agent-socket" => {
                index += 1;
                agent_socket = raw
                    .get(index)
                    .map(PathBuf::from)
                    .ok_or_else(|| "--agent-socket <absolute-path> is required".to_string())?;
            }
            "--proxy-listen" => {
                index += 1;
                proxy_listen = Some(
                    raw.get(index)
                        .ok_or_else(|| "--proxy-listen <address> is required".to_string())?
                        .parse()
                        .map_err(|_| "invalid --proxy-listen address".to_string())?,
                );
            }
            "--public-authority" => {
                index += 1;
                public_authority = raw.get(index).cloned();
            }
            "--core-pipe-prefix" => {
                index += 1;
                core_pipe_prefix = raw
                    .get(index)
                    .map(PathBuf::from)
                    .ok_or_else(|| "--core-pipe-prefix <absolute-path> is required".to_string())?;
            }
            "--onebot-http-bind" => {
                index += 1;
                onebot_http = raw
                    .get(index)
                    .ok_or_else(|| "--onebot-http-bind <loopback-address> is required".to_string())?
                    .parse()
                    .map_err(|_| "invalid --onebot-http-bind address".to_string())?;
            }
            "--onebot-ws-bind" => {
                index += 1;
                onebot_ws = Some(
                    raw.get(index)
                        .ok_or_else(|| "--onebot-ws-bind <loopback-address> is required".to_string())?
                        .parse()
                        .map_err(|_| "invalid --onebot-ws-bind address".to_string())?,
                );
            }
            "--onebot-sse-bind" => {
                index += 1;
                onebot_sse = Some(
                    raw.get(index)
                        .ok_or_else(|| "--onebot-sse-bind <loopback-address> is required".to_string())?
                        .parse()
                        .map_err(|_| "invalid --onebot-sse-bind address".to_string())?,
                );
            }
            "--onebot-mcp-bind" => {
                index += 1;
                onebot_mcp = Some(
                    raw.get(index)
                        .ok_or_else(|| "--onebot-mcp-bind <loopback-address> is required".to_string())?
                        .parse()
                        .map_err(|_| "invalid --onebot-mcp-bind address".to_string())?,
                );
            }
            "--onebot-http-public-bind" => {
                index += 1;
                onebot_http_public = Some(
                    raw.get(index)
                        .ok_or_else(|| "--onebot-http-public-bind <address> is required".to_string())?
                        .parse()
                        .map_err(|_| "invalid --onebot-http-public-bind address".to_string())?,
                );
            }
            "--onebot-ws-public-bind" => {
                index += 1;
                onebot_ws_public = Some(
                    raw.get(index)
                        .ok_or_else(|| "--onebot-ws-public-bind <address> is required".to_string())?
                        .parse()
                        .map_err(|_| "invalid --onebot-ws-public-bind address".to_string())?,
                );
            }
            "--onebot-sse-public-bind" => {
                index += 1;
                onebot_sse_public = Some(
                    raw.get(index)
                        .ok_or_else(|| "--onebot-sse-public-bind <address> is required".to_string())?
                        .parse()
                        .map_err(|_| "invalid --onebot-sse-public-bind address".to_string())?,
                );
            }
            "--onebot-mcp-public-bind" => {
                index += 1;
                onebot_mcp_public = Some(
                    raw.get(index)
                        .ok_or_else(|| "--onebot-mcp-public-bind <address> is required".to_string())?
                        .parse()
                        .map_err(|_| "invalid --onebot-mcp-public-bind address".to_string())?,
                );
            }
            value => return Err(format!("unknown option {value}")),
        }
        index += 1;
    }
    let root = root.ok_or_else(|| "--root <absolute-private-root> is required".to_string())?;
    if !root.is_absolute() {
        return Err("--root must be an absolute path".into());
    }
    if !agent_socket.is_absolute() {
        return Err("--agent-socket must be an absolute path".into());
    }
    if !bind.ip().is_loopback() {
        return Err("--bind must be a loopback address".into());
    }
    if !core_pipe_prefix.is_absolute() {
        return Err("--core-pipe-prefix must be an absolute path".into());
    }
    for address in [Some(onebot_http), onebot_ws, onebot_sse, onebot_mcp]
        .into_iter()
        .flatten()
    {
        if !address.ip().is_loopback() {
            return Err("OneBot binds must be loopback addresses".into());
        }
    }
    for address in [onebot_http_public, onebot_ws_public, onebot_sse_public, onebot_mcp_public]
        .into_iter()
        .flatten()
    {
        if !(address.ip().is_loopback() || address.ip().is_unspecified()) {
            return Err("OneBot public relay binds must be loopback or unspecified addresses".into());
        }
    }
    if proxy_listen.is_some() != public_authority.is_some() {
        return Err("--proxy-listen and --public-authority must be provided together".into());
    }
    if let Some(authority) = &public_authority {
        let parsed: SocketAddr = authority
            .parse()
            .map_err(|_| "invalid --public-authority".to_string())?;
        if !parsed.ip().is_loopback() || parsed.to_string() != *authority {
            return Err("--public-authority must be canonical loopback ip:port".into());
        }
    }
    Ok(ManageArgs {
        root,
        terminal,
        bind,
        agent_socket,
        proxy_listen,
        public_authority,
        core_pipe_prefix,
        onebot_http,
        onebot_ws,
        onebot_sse,
        onebot_mcp,
        onebot_http_public,
        onebot_ws_public,
        onebot_sse_public,
        onebot_mcp_public,
    })
}

fn cmd_init(args: &[String]) -> ExitCode {
    let mut root = None;
    let mut account = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--root" => {
                index += 1;
                root = args.get(index).map(PathBuf::from);
            }
            "--account" => {
                index += 1;
                account = args.get(index).cloned();
            }
            value => {
                eprintln!("unknown option {value}");
                return ExitCode::from(2);
            }
        }
        index += 1;
    }
    let Some(root) = root else {
        eprintln!("--root is required");
        return ExitCode::from(2);
    };
    let Some(account) = account else {
        eprintln!("--account is required");
        return ExitCode::from(2);
    };
    match config::init_config(&root, &account) {
        Ok(config) => {
            println!("{}", json!({"root": root, "config": config}));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("init failed: {error}");
            ExitCode::from(3)
        }
    }
}

fn terminal_loop(control: &Arc<ControlPlane>) {
    eprintln!("Caligo Linux 登录控制台（终端）：QQ {}", control.account());
    eprintln!("命令：r 刷新二维码 · v 核验 LoginInfo · b 解除绑定并重新登录 · q 退出");
    eprintln!("终端不打印二维码原文；请在已鉴权的管理页查看二维码。");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut last_key = String::new();
    let mut next_refresh = Instant::now();
    loop {
        if STOP_SIGNAL.load(Ordering::Acquire) {
            return;
        }
        let mut quit = false;
        while let Ok(line) = rx.try_recv() {
            match line.trim().to_ascii_lowercase().as_str() {
                "q" | "quit" | "exit" => quit = true,
                "r" | "refresh" => match control.refresh_qr() {
                    Ok(_) => eprintln!("已请求刷新二维码"),
                    Err(error) => eprintln!("刷新失败：{error}"),
                },
                "v" | "verify" => match control.verify_login() {
                    Ok(value) => {
                        let nickname = value["nickname"].as_str().unwrap_or("");
                        if nickname.is_empty() {
                            eprintln!("LoginInfo 已核验");
                        } else {
                            eprintln!("LoginInfo 已核验 · {nickname}");
                        }
                    }
                    Err(error) => eprintln!("核验失败：{error}"),
                },
                "b" | "rebind" => match control.rebind() {
                    Ok(_) => eprintln!("已解除绑定并请求重新登录"),
                    Err(error) => eprintln!("重绑失败：{error}"),
                },
                other if !other.is_empty() => eprintln!("未知命令：{other}"),
                _ => {}
            }
        }
        if quit {
            return;
        }
        if Instant::now() >= next_refresh {
            next_refresh = Instant::now() + Duration::from_millis(300);
            let full = control.login_full_value();
            let summary = &full["login"];
            let agent = &full["agent"];
            let connected = agent["connected"].as_bool().unwrap_or(false);
            let phase = summary["phase"].as_str().unwrap_or("none");
            let detail = summary["detail"].as_str().unwrap_or("");
            let revision = summary["revision"].as_u64().unwrap_or(0);
            let bound = summary["bound"].as_bool().unwrap_or(false);
            let verified = summary["verified"].as_bool().unwrap_or(false);
            let relogin = summary["need_relogin"].as_bool().unwrap_or(false);
            let key = format!("{connected}|{phase}|{detail}|{revision}|{bound}|{verified}|{relogin}");
            if key != last_key {
                last_key = key;
                if !connected {
                    eprintln!("登录 agent 尚未连接（等待容器内 QQ 登录服务）");
                } else {
                    let label = match phase {
                        "connecting" => "连接中",
                        "waiting_qr" => "等待二维码（请在管理页查看）",
                        "scanned" => "已扫描，请在手机 QQ 确认",
                        "confirmed" => "已确认",
                        "expired" => "二维码已过期",
                        "failed" => "失败",
                        "offline" => "离线",
                        other => other,
                    };
                    let mut line =
                        format!("QQ {} 登录状态：{label} · 修订 #{revision}", control.account());
                    if !detail.is_empty() {
                        line.push_str(&format!(" · {detail}"));
                    }
                    if bound {
                        line.push_str(" · 已绑定");
                    }
                    if verified {
                        line.push_str(" · LoginInfo 已核验");
                    }
                    if relogin {
                        line.push_str(" · 需要重新登录");
                    }
                    eprintln!("{line}");
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
mod unix_manage {
    use super::*;
    use caligo_linux::ipc::AgentServer;
    use caligo_linux::management::{ManagementConfig, ManagementHttpServer};
    use caligo_linux::p3::{P3Config, P3Runtime};
    use caligo_linux::proxy::{ProxyConfig, ProxyServer};
    use std::path::Path;

    fn shutdown_parts(
        control: &Arc<ControlPlane>,
        root: &Path,
        agent_server: &mut AgentServer,
        management: &mut Option<ManagementHttpServer>,
        proxy: &mut Option<ProxyServer>,
        p3: &mut Option<P3Runtime>,
    ) {
        control.shutdown();
        if let Some(mut server) = management.take() {
            let _ = server.shutdown();
        }
        if let Some(mut server) = proxy.take() {
            let _ = server.shutdown();
        }
        let _ = agent_server.shutdown();
        if let Some(mut runtime) = p3.take() {
            runtime.shutdown();
        }
        config::remove_agent_token(root);
    }

    pub fn run(args: ManageArgs) -> ExitCode {
        install_signals();
        let root = args.root;
        let config = match config::load_config(&root) {
            Ok(config) => config,
            Err(error) => {
                eprintln!("configuration load failed: {error}");
                return ExitCode::from(3);
            }
        };
        let management_token = match config::management_token(&root) {
            Ok(token) => token,
            Err(error) => {
                eprintln!("management credential unavailable: {error}");
                return ExitCode::from(3);
            }
        };
        let agent_token = match config::write_agent_token(&root) {
            Ok(token) => token,
            Err(error) => {
                eprintln!("agent IPC credential unavailable: {error}");
                return ExitCode::from(3);
            }
        };
        let control = match ControlPlane::new(
            &root,
            config,
            management_token.clone(),
            agent_token.clone(),
        ) {
            Ok(control) => control,
            Err(error) => {
                eprintln!("control plane initialization failed: {error}");
                config::remove_agent_token(&root);
                return ExitCode::from(4);
            }
        };
        let mut agent_server = match AgentServer::start(Arc::clone(&control), &args.agent_socket) {
            Ok(server) => server,
            Err(error) => {
                eprintln!("agent IPC listener startup failed: {error}");
                control.shutdown();
                config::remove_agent_token(&root);
                return ExitCode::from(5);
            }
        };
        let mut management: Option<ManagementHttpServer> = None;
        let mut proxy: Option<ProxyServer> = None;
        let mut p3: Option<P3Runtime> = None;
        match P3Runtime::start(P3Config {
            root: root.clone(),
            account: control.account().to_string(),
            pipe_prefix: args.core_pipe_prefix.to_string_lossy().into_owned(),
            onebot_http: args.onebot_http,
            onebot_ws: args.onebot_ws,
            onebot_sse: args.onebot_sse,
            onebot_mcp: args.onebot_mcp,
            onebot_http_public: args.onebot_http_public,
            onebot_ws_public: args.onebot_ws_public,
            onebot_sse_public: args.onebot_sse_public,
            onebot_mcp_public: args.onebot_mcp_public,
            access_token: management_token.clone(),
            bridge_token: agent_token.clone(),
        }) {
            Ok(runtime) => {
                control.enable_message_bridge();
                p3 = Some(runtime);
            }
            Err(error) => {
                eprintln!("core/OneBot runtime startup failed: {error}");
                shutdown_parts(
                    &control,
                    &root,
                    &mut agent_server,
                    &mut management,
                    &mut proxy,
                    &mut p3,
                );
                return ExitCode::from(7);
            }
        }
        if !args.terminal {
            let mut server = match ManagementHttpServer::start(
                ManagementConfig {
                    bind: args.bind,
                    bearer_token: management_token.clone(),
                },
                Arc::clone(&control),
            ) {
                Ok(server) => server,
                Err(error) => {
                    eprintln!("management listener startup failed: {error}");
                    shutdown_parts(
                        &control,
                        &root,
                        &mut agent_server,
                        &mut management,
                        &mut proxy,
                        &mut p3,
                    );
                    return ExitCode::from(6);
                }
            };
            if let (Some(listen), Some(authority)) =
                (args.proxy_listen, args.public_authority.clone())
            {
                match ProxyServer::start(ProxyConfig {
                    listen,
                    upstream: server.local_addr(),
                    public_authority: authority,
                }) {
                    Ok(started) => proxy = Some(started),
                    Err(error) => {
                        eprintln!("audited proxy startup failed: {error}");
                        let _ = server.shutdown();
                        shutdown_parts(
                            &control,
                            &root,
                            &mut agent_server,
                            &mut management,
                            &mut proxy,
                            &mut p3,
                        );
                        return ExitCode::from(6);
                    }
                }
            }
            let endpoint = format!("http://{}", server.local_addr());
            management = Some(server);
            let mut metadata = json!({
                "management_endpoint": endpoint,
                "token_file": config::management_token_path(&root),
                "agent_socket": args.agent_socket,
                "root": root,
                "linux_p2": true,
                "linux_p3": true,
                "message_bridge": true,
            });
            if let Some(proxy) = &proxy {
                metadata["proxy_endpoint"] = json!(format!("http://{}", proxy.local_addr()));
                metadata["public_authority"] = json!(args.public_authority);
            }
            if let Some(runtime) = &p3 {
                metadata["p3"] = runtime.endpoint_value();
            }
            println!("{metadata}");
            let _ = std::io::stdout().flush();
        }
        if args.terminal {
            terminal_loop(&control);
            shutdown_parts(
                &control,
                &root,
                &mut agent_server,
                &mut management,
                &mut proxy,
                &mut p3,
            );
            return ExitCode::SUCCESS;
        }
        let management_stop = management.as_ref().map(|server| server.stop_flag());
        loop {
            if STOP_SIGNAL.load(Ordering::Acquire)
                || management_stop
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        shutdown_parts(
            &control,
            &root,
            &mut agent_server,
            &mut management,
            &mut proxy,
            &mut p3,
        );
        ExitCode::SUCCESS
    }
}

#[cfg(not(unix))]
fn cmd_manage_unix(_args: ManageArgs) -> ExitCode {
    eprintln!("manage requires Linux Unix-domain sockets; this build is not Unix");
    ExitCode::from(2)
}

#[cfg(unix)]
fn cmd_manage_unix(args: ManageArgs) -> ExitCode {
    unix_manage::run(args)
}

fn cmd_manage(args: &[String]) -> ExitCode {
    let parsed = match parse_manage_args(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    cmd_manage_unix(parsed)
}

fn cmd_healthcheck(args: &[String]) -> ExitCode {
    let mut root = None;
    let mut bind: SocketAddr = "127.0.0.1:57601".parse().expect("static bind");
    let mut require_agent = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--root" => {
                index += 1;
                root = args.get(index).map(PathBuf::from);
            }
            "--bind" => {
                index += 1;
                bind = match args.get(index).and_then(|value| value.parse().ok()) {
                    Some(address) => address,
                    None => {
                        eprintln!("invalid --bind address");
                        return ExitCode::from(2);
                    }
                };
            }
            "--require-agent" => require_agent = true,
            value => {
                eprintln!("unknown option {value}");
                return ExitCode::from(2);
            }
        }
        index += 1;
    }
    let Some(root) = root else {
        eprintln!("--root is required");
        return ExitCode::from(2);
    };
    if !bind.ip().is_loopback() {
        eprintln!("--bind must be loopback");
        return ExitCode::from(2);
    }
    let token = match config::read_management_token(&root) {
        Ok(token) => token,
        Err(error) => {
            eprintln!("healthcheck credential unavailable: {error}");
            return ExitCode::from(1);
        }
    };
    let mut stream = match TcpStream::connect_timeout(&bind, Duration::from_secs(2)) {
        Ok(stream) => stream,
        Err(_) => {
            eprintln!("healthcheck: management listener unreachable");
            return ExitCode::from(1);
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let request = format!(
        "GET /v1/overview HTTP/1.1\r\nHost: {bind}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        eprintln!("healthcheck: write failed");
        return ExitCode::from(1);
    }
    let mut response = Vec::new();
    let mut block = [0u8; 4096];
    while response.len() < 256 * 1024 {
        match stream.read(&mut block) {
            Ok(0) => break,
            Ok(count) => response.extend_from_slice(&block[..count]),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&response);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        eprintln!("healthcheck: invalid response");
        return ExitCode::from(1);
    };
    if !head.starts_with("HTTP/1.1 200 ") {
        eprintln!("healthcheck: management unhealthy");
        return ExitCode::from(1);
    }
    let value: serde_json::Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(_) => {
            eprintln!("healthcheck: invalid overview JSON");
            return ExitCode::from(1);
        }
    };
    let loopback = value["server"]["loopback_only"].as_bool().unwrap_or(false);
    let agent_connected = value["accounts"][0]["agent"]["connected"]
        .as_bool()
        .unwrap_or(false);
    if !loopback || (require_agent && !agent_connected) {
        eprintln!("healthcheck: agent disconnected or management not loopback-only");
        return ExitCode::from(1);
    }
    let phase = value["accounts"][0]["login"]["phase"]
        .as_str()
        .unwrap_or("none");
    println!("healthy loopback_only=true agent_connected={agent_connected} phase={phase}");
    ExitCode::SUCCESS
}

fn parse_root_option(args: &[String], usage: &str) -> Result<PathBuf, String> {
    let mut root = PathBuf::from(manifest::DEFAULT_QQ_ROOT);
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--root" => {
                index += 1;
                root = args
                    .get(index)
                    .map(PathBuf::from)
                    .ok_or_else(|| "--root <path> is required".to_string())?;
            }
            value => return Err(format!("unknown option {value} ({usage})")),
        }
        index += 1;
    }
    if !root.is_absolute() {
        return Err("--root must be an absolute path".into());
    }
    Ok(root)
}

fn cmd_verify_qq(args: &[String]) -> ExitCode {
    let root = match parse_root_option(args, "verify-qq [--root /opt/QQ]") {
        Ok(root) => root,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let report = manifest::verify_root(&manifest::pinned(), &root);
    if manifest::write_report(&report).is_err() {
        eprintln!("verify-qq: failed to write report");
        return ExitCode::from(1);
    }
    if report.allowed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

fn cmd_inspect_qq(args: &[String]) -> ExitCode {
    let mut pid: Option<u32> = None;
    let mut root = PathBuf::from(manifest::DEFAULT_QQ_ROOT);
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--pid" => {
                index += 1;
                pid = args.get(index).and_then(|value| value.parse::<u32>().ok());
                if pid.is_none() {
                    eprintln!("--pid must be a positive decimal process id");
                    return ExitCode::from(2);
                }
            }
            "--root" => {
                index += 1;
                root = match args.get(index).map(PathBuf::from) {
                    Some(path) => path,
                    None => {
                        eprintln!("--root <path> is required");
                        return ExitCode::from(2);
                    }
                };
            }
            value => {
                eprintln!("unknown option {value} (inspect-qq --pid <pid> [--root /opt/QQ])");
                return ExitCode::from(2);
            }
        }
        index += 1;
    }
    let Some(pid) = pid.filter(|pid| *pid > 0) else {
        eprintln!("inspect-qq requires --pid <positive-process-id>");
        return ExitCode::from(2);
    };
    if !root.is_absolute() {
        eprintln!("--root must be an absolute path");
        return ExitCode::from(2);
    }
    let manifest = manifest::pinned();
    match inspect::inspect_process(pid, &root, &manifest) {
        Ok(report) => {
            if manifest::write_report(&report).is_err() {
                eprintln!("inspect-qq: failed to write report");
                return ExitCode::from(1);
            }
            if report.allowed {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            }
        }
        Err(error) => {
            eprintln!("inspect-qq: {error}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first().map(|(command, rest)| (command.as_str(), rest)) {
        None | Some(("-h" | "--help", [])) => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(("init", rest)) => cmd_init(rest),
        Some(("manage", rest)) => cmd_manage(rest),
        Some(("healthcheck", rest)) => cmd_healthcheck(rest),
        Some(("verify-qq", rest)) => cmd_verify_qq(rest),
        Some(("inspect-qq", rest)) => cmd_inspect_qq(rest),
        Some((command, _)) => {
            eprintln!("unknown command: {command}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
