//! QQ owner entry, status and shutdown. The managed path uses the exact supported profile.
//!
//! 新路线专用命令:加载 bridge(仅 LoadLibrary+probe)→ 远程调用
//! `caligo_qq_entry_bootstrap`。状态/关闭只访问已映射且匹配的 bridge。
//! 不使用旧 async/exec 载荷;门 1(manifest)+ 门 2(实例确认)与 inject 同源。

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::{verify_manifest, verify_manifest_with_hash_schedule, winutil};

#[derive(Debug, Default, Clone)]
struct QqEntryArgs {
    pid: Option<u32>,
    created_filetime: Option<u64>,
    bridge: Option<PathBuf>,
    manifest: Option<PathBuf>,
    report: Option<PathBuf>,
    env: Option<usize>,
    wait_s: u32,
    wait_ms: u32,
    stop_observe_ms: Option<u32>,
    confirmed: bool,
    /// D7b:daemon 客户端接线(可选;bootstrap 成功后启动)。
    daemon_pipe: Option<String>,
    daemon_auth: Option<String>,
    daemon_auth_file: Option<PathBuf>,
    daemon_generation: Option<u64>,
    daemon_account: Option<String>,
    /// One-shot read-only QQNT identity-map round-trip; paired with uid_map_result.
    uid_map_uin: Option<u64>,
    /// Inspect only whether the active session exposes GroupService.
    uid_map_surface_only: bool,
    /// Use the hash-bound ProfileService round-trip contract.
    uid_map_profile_service: bool,
    /// Obtain current identity from the exact-build ProfileService.
    current_login: bool,
    /// Research-only, one server-source refresh after verified current identity.
    refresh_current_profile: bool,
    uid_map_result: Option<PathBuf>,
    uid_map_timeout_ms: u32,
    /// One-shot research login listener probe (bounded, zero Caligo sends).
    login_probe: bool,
    login_probe_account: Option<u64>,
    login_probe_request_qr: bool,
    /// Research-only controlled native login-service call after QR refresh.
    login_probe_call: Option<String>,
    /// Research-only post-confirm linger for observing logout/disconnect.
    login_probe_logout_test: bool,
}

fn parse_args(args: &[String]) -> Result<QqEntryArgs, String> {
    let mut a = QqEntryArgs {
        wait_s: 600,
        wait_ms: 10_000,
        uid_map_timeout_ms: 60_000,
        ..Default::default()
    };
    let mut i = 0;
    while i < args.len() {
        let next = |i: &mut usize| -> Option<String> {
            *i += 1;
            args.get(*i).cloned()
        };
        match args[i].as_str() {
            "--pid" => a.pid = next(&mut i).and_then(|s| s.parse().ok()),
            "--created-filetime" => {
                a.created_filetime = next(&mut i).and_then(|s| s.parse().ok()).filter(|n| *n > 0);
                if a.created_filetime.is_none() {
                    return Err("--created-filetime requires a positive Windows FILETIME".into());
                }
            }
            "--bridge" => a.bridge = next(&mut i).map(PathBuf::from),
            "--manifest" => a.manifest = next(&mut i).map(PathBuf::from),
            "--report" => a.report = next(&mut i).map(PathBuf::from),
            "--env" => {
                a.env = next(&mut i).and_then(|s| {
                    usize::from_str_radix(s.strip_prefix("0x").unwrap_or(&s), 16).ok()
                });
            }
            "--wait-s" => a.wait_s = next(&mut i).and_then(|s| s.parse().ok()).unwrap_or(600),
            "--wait-ms" => {
                a.wait_ms = next(&mut i).ok_or("--wait-ms requires milliseconds")?
                    .parse::<u32>().map_err(|_| "--wait-ms requires unsigned milliseconds")?;
            }
            "--stop-observe-ms" => {
                if a.stop_observe_ms.is_some() { return Err("duplicate --stop-observe-ms".into()); }
                a.stop_observe_ms = Some(next(&mut i).ok_or("--stop-observe-ms requires milliseconds")?
                    .parse::<u32>().map_err(|_| "--stop-observe-ms requires unsigned milliseconds")?);
            }
            "--confirm-designated-test-instance" => a.confirmed = true,
            "--daemon-pipe" => a.daemon_pipe = next(&mut i),
            "--daemon-auth" => a.daemon_auth = next(&mut i),
            "--daemon-auth-file" => {
                a.daemon_auth_file = Some(next(&mut i).map(PathBuf::from)
                    .ok_or("--daemon-auth-file requires a path")?);
            }
            "--daemon-generation" => {
                a.daemon_generation = next(&mut i).and_then(|s| s.parse().ok());
            }
            "--daemon-account" => a.daemon_account = next(&mut i),
            "--uid-map-uin" => {
                let Some(value) = next(&mut i) else {
                    return Err("--uid-map-uin requires a decimal UIN".into());
                };
                a.uid_map_uin = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| "--uid-map-uin must be a decimal u64".to_string())?,
                );
            }
            "--uid-map-result" => a.uid_map_result = next(&mut i).map(PathBuf::from),
            "--uid-map-surface-only" => a.uid_map_surface_only = true,
            "--uid-map-profile-service" => a.uid_map_profile_service = true,
            "--current-login" => a.current_login = true,
            "--refresh-current-profile" => a.refresh_current_profile = true,
            "--uid-map-timeout-ms" => {
                a.uid_map_timeout_ms = next(&mut i).and_then(|s| s.parse().ok()).unwrap_or(60_000)
            }
            "--login-probe" => a.login_probe = true,
            "--login-probe-account" => {
                let value = next(&mut i).ok_or("--login-probe-account requires a decimal UIN")?;
                let account = value
                    .parse::<u64>()
                    .ok()
                    .filter(|account| *account > 0)
                    .ok_or("--login-probe-account must be a positive decimal UIN")?;
                a.login_probe_account = Some(account);
            }
            "--login-probe-request-qr" => a.login_probe_request_qr = true,
            "--login-probe-logout-test" => a.login_probe_logout_test = true,
            "--login-probe-call" => {
                let value = next(&mut i).ok_or("--login-probe-call requires an operation")?;
                if !matches!(
                    value.as_str(),
                    "connect"
                        | "cancel"
                        | "abort-polling"
                        | "msf-status"
                        | "destroy"
                        | "session-offline-sync-true"
                        | "session-offline-sync-false"
                        | "session-offline"
                        | "session-online"
                        | "session-offline-sync-true-connect"
                        | "session-offline-sync-false-connect"
                        | "session-offline-connect"
                        | "session-offline-online"
                        | "destroy-connect"
                        | "cancel-connect"
                        | "msf-offline"
                        | "msf-online"
                        | "msf-offline-connect"
                        | "msf-offline-online"
                        | "quick-login"
                        | "password-login-empty"
                        | "init-config-empty"
                        | "session-online-offline"
                        | "session-online-offline-sync-true"
                        | "session-online-offline-sync-false"
                        | "session-online-msf-offline"
                        | "session-online-msf-offline-online"
                ) {
                    return Err("--login-probe-call must be connect|cancel|abort-polling|msf-status|destroy|session-offline-sync-true|session-offline-sync-false|session-offline|session-online|session-offline-sync-true-connect|session-offline-sync-false-connect|session-offline-connect|session-offline-online|destroy-connect|cancel-connect|msf-offline|msf-online|msf-offline-connect|msf-offline-online|quick-login|password-login-empty|init-config-empty|session-online-offline|session-online-offline-sync-true|session-online-offline-sync-false|session-online-msf-offline|session-online-msf-offline-online".into());
                }
                a.login_probe_call = Some(value);
            }
            other => return Err(format!("未知参数: {other}")),
        }
        i += 1;
    }
    Ok(a)
}

/// 首入导出结果码 → 判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QqEntryExit {
    Ok,
    NullCtx,
    BadPath,
    Resolve,
    EnvNotFresh,
    LoopChain,
    NoCurrent,
    HandleSize,
    UvInit,
    Timeout,
    Already,
    ShutdownNotReady,
    ShutdownTimeout,
    ShutdownPendingResults,
    OwnerHookFault,
    OwnerCleanupFailed,
    StopObservationFailed,
    Unknown,
}

fn map_code(code: u32) -> QqEntryExit {
    use caligo_bridge::qq_entry_code as c;
    match code {
        c::OK => QqEntryExit::Ok,
        c::ERR_NULL_CTX => QqEntryExit::NullCtx,
        c::ERR_BAD_PATH => QqEntryExit::BadPath,
        c::ERR_RESOLVE => QqEntryExit::Resolve,
        c::ERR_ENV_NOT_FRESH => QqEntryExit::EnvNotFresh,
        c::ERR_LOOP_CHAIN => QqEntryExit::LoopChain,
        c::ERR_NO_CURRENT => QqEntryExit::NoCurrent,
        c::ERR_HANDLE_SIZE => QqEntryExit::HandleSize,
        c::ERR_UV_INIT => QqEntryExit::UvInit,
        c::ERR_TIMEOUT => QqEntryExit::Timeout,
        c::ERR_ALREADY => QqEntryExit::Already,
        c::ERR_SHUTDOWN_NOT_READY => QqEntryExit::ShutdownNotReady,
        c::ERR_SHUTDOWN_TIMEOUT => QqEntryExit::ShutdownTimeout,
        c::ERR_SHUTDOWN_PENDING_RESULTS => QqEntryExit::ShutdownPendingResults,
        c::ERR_OWNER_HOOK_FAULT => QqEntryExit::OwnerHookFault,
        c::ERR_OWNER_CLEANUP_FAILED => QqEntryExit::OwnerCleanupFailed,
        c::ERR_STOP_OBSERVATION_FAILED => QqEntryExit::StopObservationFailed,
        _ => QqEntryExit::Unknown,
    }
}

fn usage() {
    eprintln!(
        "正式托管：qq-entry --pid <n> --created-filetime <n> --bridge <dll> --manifest <json> --report <jsonl> --daemon-pipe <name> --daemon-auth-file <path> --daemon-account <uin> --confirm-designated-test-instance\n      全部正式查询/停止也需提供 --created-filetime。\n研究探针：qq-entry --pid <n> --bridge <dll> --manifest <json> --report <jsonl> --env <hex> [--wait-s n] --confirm-designated-test-instance\n      qq-entry [同上] --uid-map-uin <decimal> --uid-map-result <local-evidence.json> [--uid-map-profile-service] [--uid-map-timeout-ms n]\n      qq-entry [同上] --uid-map-surface-only --uid-map-result <local-evidence.json> [--uid-map-timeout-ms n]\n      qq-entry [同上] (--current-login | --refresh-current-profile) --uid-map-result <local-evidence.json> [--uid-map-timeout-ms n]\n      qq-entry [同上] --login-probe --uid-map-result <local-evidence.json> [--login-probe-account <uin>] [--login-probe-request-qr] [--uid-map-timeout-ms window]\n qq-entry [同上] --login-probe --login-probe-request-qr --login-probe-call <connect|cancel|abort-polling|msf-status|destroy> --uid-map-result <local-evidence.json> [--login-probe-account <uin>] [--uid-map-timeout-ms window]\n qq-entry [同上] --login-probe --login-probe-logout-test --uid-map-result <local-evidence.json> [--login-probe-account <uin>] [--uid-map-timeout-ms window]\n      qq-entry-stop --pid <n> --bridge <dll> --manifest <json> --report <jsonl> [--wait-ms n] --confirm-designated-test-instance\n      research-only: qq-entry-stop [同上，须 --created-filetime] --stop-observe-ms <1..5000> --wait-ms <observe+250..30000>"
    );
}

#[cfg(feature = "research")]
#[derive(Debug)]
enum UidMapRequest {
    RoundTrip { uin: u64, output: PathBuf },
    SurfaceOnly { output: PathBuf },
    CurrentLogin { output: PathBuf, refresh: bool },
    LoginProbe {
        output: PathBuf,
        expected_account: Option<u64>,
        request_qr: bool,
        call: Option<String>,
        logout_test: bool,
    },
}

/// 公共前置:研究门控 + 必填参数 + 门 1(manifest)+ 门 2(实例确认)。
#[allow(clippy::type_complexity)]
fn gates(
    args: &[String],
    need_env: bool,
) -> Result<(u32, PathBuf, PathBuf, usize, u32, u32, QqEntryArgs, Option<winutil::ManagedProcessLock>), ExitCode> {
    let managed = args.iter().any(|arg| arg == "--created-filetime");
    if !managed && !caligo_bridge::gate::research_enabled() {
        eprintln!("{}", caligo_bridge::gate::DISABLED_NOTICE);
        return Err(ExitCode::from(3));
    }
    let mut a = match parse_args(args) {
        Ok(v) => v,
        Err(error) => {
            eprintln!("{error}");
            usage();
            return Err(ExitCode::FAILURE);
        }
    };
    let managed = a.created_filetime.is_some();
    if !managed && !caligo_bridge::gate::research_enabled() {
        eprintln!("{}", caligo_bridge::gate::DISABLED_NOTICE);
        return Err(ExitCode::from(3));
    }
    if let Some(duration) = a.stop_observe_ms {
        if !caligo_bridge::gate::research_enabled() {
            eprintln!("{}", caligo_bridge::gate::DISABLED_NOTICE);
            return Err(ExitCode::from(3));
        }
        if need_env || !managed || !caligo_bridge::validate_stop_observation_config(duration, a.wait_ms) {
            eprintln!("[qq-entry] --stop-observe-ms requires managed research stop, 1..5000ms and wait >= duration+250ms, <=30000ms");
            return Err(ExitCode::FAILURE);
        }
    }
    let diagnostic = a.uid_map_uin.is_some() || a.uid_map_surface_only || a.uid_map_profile_service
        || a.current_login || a.refresh_current_profile || a.uid_map_result.is_some()
        || a.login_probe || a.login_probe_account.is_some() || a.login_probe_request_qr
        || a.login_probe_call.is_some() || a.login_probe_logout_test;
    if diagnostic && !caligo_bridge::gate::research_enabled() {
        eprintln!("{}", caligo_bridge::gate::DISABLED_NOTICE);
        return Err(ExitCode::from(3));
    }
    let daemon_options = a.daemon_pipe.is_some() || a.daemon_auth.is_some()
        || a.daemon_auth_file.is_some() || a.daemon_account.is_some() || a.daemon_generation.is_some();
    if (managed && (diagnostic || a.env.is_some()))
        || (need_env && daemon_options && !managed && !diagnostic)
        || (!need_env && daemon_options)
    {
        eprintln!("[qq-entry] 托管入口与诊断探针参数不兼容；托管时需要 --created-filetime");
        return Err(ExitCode::FAILURE);
    }
    if managed && need_env {
        if a.daemon_pipe.as_deref().is_none_or(str::is_empty)
            || !a.daemon_account.as_deref().is_some_and(|id| {
                id.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == id)
            })
            || a.daemon_generation == Some(0)
            || a.daemon_auth.is_some()
        {
            eprintln!("[qq-entry] 需要有效的账号、管道和私有 --daemon-auth-file");
            return Err(ExitCode::FAILURE);
        }
        use std::io::Read;
        let token = a.daemon_auth_file.as_ref().and_then(|path| {
            let mut bytes = Vec::new();
            std::fs::File::open(path).ok()?.take(65).read_to_end(&mut bytes).ok()?;
            if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            String::from_utf8(bytes).ok()
        });
        if token.is_none() {
            eprintln!("[qq-entry] 无法读取有效的私有桥接凭据文件");
            return Err(ExitCode::FAILURE);
        }
        a.daemon_auth = token;
    }
    if !need_env && (a.uid_map_surface_only || a.uid_map_profile_service || a.current_login || a.refresh_current_profile || a.login_probe) {
        eprintln!("[uid-map] surface-only, current-login, profile-refresh, ProfileService and login-probe modes require qq-entry");
        return Err(ExitCode::FAILURE);
    }
    if (a.login_probe_account.is_some()
        || a.login_probe_request_qr
        || a.login_probe_call.is_some()
        || a.login_probe_logout_test)
        && !a.login_probe
    {
        eprintln!("[login-probe] --login-probe-account/--login-probe-request-qr/--login-probe-call/--login-probe-logout-test require --login-probe");
        return Err(ExitCode::FAILURE);
    }
    if a.login_probe_call.is_some() && a.login_probe_logout_test {
        eprintln!("[login-probe] --login-probe-call and --login-probe-logout-test are mutually exclusive");
        return Err(ExitCode::FAILURE);
    }
    if a.login_probe_call.is_some() && !a.login_probe_request_qr {
        eprintln!("[login-probe] --login-probe-call requires --login-probe-request-qr for a disposable QR experiment");
        return Err(ExitCode::FAILURE);
    }
    let uid_map_mode_valid = if a.login_probe {
        a.uid_map_uin.is_none()
            && !a.uid_map_surface_only
            && !a.uid_map_profile_service
            && !a.current_login
            && !a.refresh_current_profile
            && a.uid_map_result.is_some()
    } else if need_env {
        matches!(
            (
                a.uid_map_uin.is_some(),
                a.uid_map_surface_only,
                a.current_login || a.refresh_current_profile,
                a.uid_map_result.is_some(),
            ),
            (true, false, false, true)
                | (false, true, false, true)
                | (false, false, true, true)
                | (false, false, false, false)
        )
    } else {
        a.uid_map_uin.is_some() == a.uid_map_result.is_some()
    };
    if !uid_map_mode_valid || (a.uid_map_profile_service && a.uid_map_uin.is_none())
        || (a.current_login && a.refresh_current_profile) {
        eprintln!("[uid-map] 请选择单个 --uid-map-uin、--uid-map-surface-only、--current-login、--refresh-current-profile 或 --login-probe，并提供 --uid-map-result");
        return Err(ExitCode::FAILURE);
    }
    if need_env && a.uid_map_uin == Some(0) {
        eprintln!("[uid-map] round-trip UIN 必须大于零");
        return Err(ExitCode::FAILURE);
    }
    if (a.uid_map_uin.is_some() || a.uid_map_surface_only || a.current_login || a.refresh_current_profile || a.login_probe)
        && (a.daemon_pipe.is_some() || a.daemon_auth.is_some()
            || a.daemon_auth_file.is_some() || a.daemon_generation.is_some() || a.daemon_account.is_some())
    {
        eprintln!("[uid-map] 一次性探针不能与 daemon hook 共用 owner pump");
        return Err(ExitCode::FAILURE);
    }
    if !(1_000..=180_000).contains(&a.uid_map_timeout_ms) {
        eprintln!("[uid-map] timeout 必须在 1000–180000 ms 之间");
        return Err(ExitCode::FAILURE);
    }
    let (pid, bridge, manifest, report, env, wait_s, wait_ms, confirmed) = (
        a.pid.clone(),
        a.bridge.clone(),
        a.manifest.clone(),
        a.report.clone(),
        a.env,
        a.wait_s,
        a.wait_ms,
        a.confirmed,
    );
    let (Some(pid), Some(bridge), Some(manifest), Some(report)) = (pid, bridge, manifest, report)
    else {
        usage();
        return Err(ExitCode::FAILURE);
    };
    if need_env && !managed && env.is_none() {
        eprintln!("--env <hex> 必填(envscan 的只读扫描结果;不猜测地址)");
        return Err(ExitCode::FAILURE);
    }
    println!("[gate 1] 核对模块基线 …");
    let verified = if a.stop_observe_ms.is_some() {
        let started = std::time::Instant::now();
        let result = verify_manifest_with_hash_schedule(&manifest, true);
        println!("[stop manifest] elapsed_us={}", started.elapsed().as_micros());
        result
    } else {
        verify_manifest(&manifest)
    };
    match verified {
        Ok(true) => println!("[gate 1] PASS"),
        Ok(false) => {
            eprintln!("[gate 1] REJECT — 基线不匹配,拒绝接入(不猜偏移)");
            return Err(ExitCode::from(2));
        }
        Err(e) => {
            eprintln!("[gate 1] error: {e}");
            return Err(ExitCode::FAILURE);
        }
    }
    if !confirmed {
        eprintln!("[gate 2] REJECT — 缺少 --confirm-designated-test-instance(test-scope §4)");
        return Err(ExitCode::from(2));
    }
    let mut entry_lock = None;
    if let Some(created) = a.created_filetime {
        if !bridge.is_absolute() {
            eprintln!("[qq-entry] 正式入口需要 bridge 的绝对路径");
            return Err(ExitCode::FAILURE);
        }
        if let Err(error) = winutil::check_process_creation(pid, created) {
            eprintln!("[qq-entry] {error}");
            return Err(ExitCode::from(2));
        }
        entry_lock = Some(winutil::ManagedProcessLock::acquire(pid).map_err(|error| {
            eprintln!("[qq-entry] {error}");
            ExitCode::from(2)
        })?);
    }
    println!("[gate 2] PASS — 执行者已确认 PID {pid} 为指定测试实例");
    Ok((pid, bridge, report, env.unwrap_or(0), wait_s, wait_ms, a, entry_lock))
}

#[cfg(feature = "research")]
fn verify_uid_map_profile_build(pid: u32, manifest_path: &Path) -> Result<(), String> {
    // Bind this resolver to the host already investigated in Caligo and the
    // wrapper used by the reference probe. The general manifest gate runs first.
    const MODULES: [(&str, &str, &str); 3] = [
        (
            "node-runtime",
            "QQNT.dll",
            "75B19E58A123B0513E99DF4DF3EBC6524478535BA44651024D6A20821F5086E5",
        ),
        (
            "business-js-native",
            "major.node",
            "4564E402D1CF43A0F15982411596CF38B8D9B8FBC78F5E7CA717E27C24C74A07",
        ),
        (
            "session-shell-wrapper",
            "wrapper.node",
            caligo_bridge::g3::G3_PROFILE_9936_WRAPPER_SHA256,
        ),
    ];
    let manifest: super::Manifest =
        serde_json::from_slice(&std::fs::read(manifest_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let mut sizes = [0; MODULES.len()];
    for ((role, _, expected_hash), size) in MODULES.into_iter().zip(&mut sizes) {
        let mut entries = manifest.modules.iter().filter(|module| module.role == role);
        let entry = entries
            .next()
            .ok_or_else(|| format!("missing {role} in manifest"))?;
        if entries.next().is_some()
            || !entry.hash_checked
            || !entry.sha256.eq_ignore_ascii_case(expected_hash)
        {
            return Err(format!("unsupported {role} manifest for ProfileService"));
        }
        *size = entry.size_bytes;
    }
    let processes = winutil::list_processes("QQ.exe")?;
    let process = processes
        .iter()
        .find(|process| process.pid == pid)
        .ok_or("designated QQ process is unavailable")?;
    for ((_, name, expected_hash), expected_size) in MODULES.into_iter().zip(sizes) {
        let mut loaded = process.modules.iter().map(Path::new).filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|file_name| file_name.eq_ignore_ascii_case(name))
        });
        let path = loaded
            .next()
            .ok_or_else(|| format!("{name} is not loaded"))?;
        if loaded.next().is_some() {
            return Err(format!("multiple loaded modules named {name}"));
        }
        let (hash, size) = super::sha256_file(path)?;
        if !hash.eq_ignore_ascii_case(expected_hash) || size != expected_size {
            return Err(format!(
                "loaded {name} does not match the ProfileService build"
            ));
        }
    }
    Ok(())
}

fn print_report(report: &Path) {
    match std::fs::OpenOptions::new().read(true).open(report) {
        Ok(mut f) => {
            println!("=== entry log ({}) ===", report.display());
            let _ = std::io::stdout().flush();
            let _ = std::io::copy(&mut f, &mut std::io::stdout().lock());
            println!();
        }
        Err(e) => eprintln!("报告读取失败 {}: {e}", report.display()),
    }
}

/// 报告路径绝对化(文件可不存在:绝对化父目录 + 文件名)。
/// D7 缺陷修复:相对路径会按 QQ 进程工作目录解析,阶段日志因此丢失。
fn absolute_report_path(report: &Path) -> PathBuf {
    if let Ok(p) = std::fs::canonicalize(report) {
        return p;
    }
    match (report.parent(), report.file_name()) {
        (Some(parent), Some(name)) => match parent.canonicalize() {
            Ok(p) => p.join(name),
            Err(_) => report.to_path_buf(),
        },
        _ => report.to_path_buf(),
    }
}

/// Reserve a fresh UID-map result only inside ignored local-evidence.
#[cfg(feature = "research")]
fn prepare_uid_map_result(path: &Path) -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("current_dir: {e}"))?;
    let evidence_root = cwd
        .join("local-evidence")
        .canonicalize()
        .map_err(|e| format!("local-evidence directory unavailable: {e}"))?;
    let requested = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let parent = requested
        .parent()
        .ok_or_else(|| "result path has no parent".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("create result directory: {e}"))?;
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("canonicalize result directory: {e}"))?;
    if !parent.starts_with(&evidence_root) {
        return Err("UID-map result path must be under ignored local-evidence".into());
    }
    let name = requested
        .file_name()
        .ok_or_else(|| "result path has no file name".to_string())?;
    let output = parent.join(name);
    let _reservation = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output)
        .map_err(|e| format!("result path must be new and writable: {e}"))?;
    Ok(output)
}

#[cfg(feature = "research")]
fn print_uid_map_summary(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        eprintln!("[uid-map] result file missing: {}", path.display());
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        eprintln!("[uid-map] result file is not valid JSON");
        return false;
    };
    let status = v
        .get("status")
        .and_then(|x| x.as_str())
        .unwrap_or("unknown");
    let uid_count = v
        .get("uid_candidates")
        .and_then(|x| x.as_array())
        .map_or(0, Vec::len);
    let roundtrip = v
        .get("roundtrip_match")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    println!("[uid-map] status={status} uid_candidates={uid_count} reverse_matches_requested_uin={roundtrip}");
    println!(
        "[uid-map] raw identity values kept local at {}",
        path.display()
    );
    status == "roundtrip_match" && uid_count == 1 && roundtrip
}

#[cfg(feature = "research")]
fn print_uid_map_surface_summary(path: &Path, expected_pid: u32) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        eprintln!("[uid-map-surface] result file missing: {}", path.display());
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        eprintln!("[uid-map-surface] result file is not valid JSON");
        return false;
    };
    let status = v
        .get("status")
        .and_then(|x| x.as_str())
        .unwrap_or("unknown");
    let available = v
        .get("group_service_available")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let api_call_attempted = v
        .get("api_call_attempted")
        .and_then(|x| x.as_bool())
        .unwrap_or(true);
    let raw_identity_values_written = v
        .get("raw_identity_values_written")
        .and_then(|x| x.as_bool())
        .unwrap_or(true);
    let raw_chat_text_written = v
        .get("raw_chat_text_written")
        .and_then(|x| x.as_bool())
        .unwrap_or(true);
    let pid_matches = v.get("pid").and_then(|x| x.as_u64()) == Some(u64::from(expected_pid));
    println!("[uid-map-surface] status={status} group_service_available={available} api_call_attempted={api_call_attempted} pid_matches={pid_matches}");
    println!(
        "[uid-map-surface] raw identity values written={raw_identity_values_written}; report={}",
        path.display()
    );
    available
        && !api_call_attempted
        && !raw_identity_values_written
        && !raw_chat_text_written
        && pid_matches
}

#[cfg(feature = "research")]
fn print_current_login_summary(path: &Path, expected_pid: u32, refresh: bool) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let Ok(result) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let status = result.get("status").and_then(|v| v.as_str()).unwrap_or("unknown");
    println!("[current-login] status={status}; identity evidence is local");
    status == if refresh { "profile_refresh_match" } else { "current_login_match" }
        && result.get("pid").and_then(|v| v.as_u64()) == Some(u64::from(expected_pid))
        && result.get("current_login").is_some_and(|v| v.is_object())
        && (!refresh || (result.get("profile_refresh").is_some_and(|v| v.is_object())
            && result.get("listener_registration").and_then(|v| v.as_str()) == Some("remove_returned")))
}

#[cfg(feature = "research")]
fn print_login_probe_summary(path: &Path, expected_pid: u32) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        eprintln!("[login-probe] result file missing: {}", path.display());
        return false;
    };
    if bytes.len() > 512 * 1024 {
        eprintln!("[login-probe] result file exceeds bounded summary size");
        return false;
    }
    let Ok(result) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        eprintln!("[login-probe] result file is not valid JSON");
        return false;
    };
    let status = result.get("status").and_then(|v| v.as_str()).unwrap_or("unknown");
    let listener_start = result.get("listener_start").and_then(|v| v.as_str()).unwrap_or("unknown");
    let stop_ok = result.pointer("/stop/ok").and_then(|v| v.as_bool()).unwrap_or(false);
    let stop_result = result.get("stop").and_then(|v| v.get("result"))
        .and_then(|v| v.as_str()).unwrap_or("unknown");
    let phase = result.pointer("/state/phase").and_then(|v| v.as_str()).unwrap_or("unknown");
    let detail = result.pointer("/state/detail").and_then(|v| v.as_str()).unwrap_or("none");
    let qr_seen = result.pointer("/state/qr_seen").and_then(|v| v.as_bool()).unwrap_or(false);
    let events = result.get("events").and_then(|v| v.as_array()).map_or(0, Vec::len);
    let overflow = result.get("event_overflow").and_then(|v| v.as_bool()).unwrap_or(true);
    let thread_observer = result.get("thread_observer").and_then(|v| v.as_bool()).unwrap_or(false);
    let method_count = result
        .pointer("/surface/instance_methods")
        .and_then(|v| v.as_object())
        .map_or(0, |methods| methods.len());
    let raw_safe = result.get("raw_qr_written").and_then(|v| v.as_bool()) == Some(false)
        && result.get("raw_identity_written").and_then(|v| v.as_bool()) == Some(false)
        && result.get("raw_chat_text_written").and_then(|v| v.as_bool()) == Some(false);
    let pid_matches = result.get("pid").and_then(|v| v.as_u64()) == Some(u64::from(expected_pid));
    println!(
        "[login-probe] status={status} listener_start={listener_start} phase={phase} detail={detail} qr_seen={qr_seen} events={events} overflow={overflow} methods={method_count} thread_observer={thread_observer} stop_ok={stop_ok} stop_result={stop_result} pid_matches={pid_matches} raw_safe={raw_safe}"
    );
    println!("[login-probe] bounded report kept local at {}", path.display());
    matches!(listener_start, "armed" | "already_armed")
        && stop_ok
        && raw_safe
        && pid_matches
        && result.get("schema").and_then(|v| v.as_u64()) == Some(1)
}

fn verify_managed_bridge(bridge: &Path) -> Result<(), String> {
    if !bridge.file_name().is_some_and(|name| name.eq_ignore_ascii_case("caligo_bridge.dll")) {
        return Err("正式接入需要发布包中的 caligo_bridge.dll".into());
    }
    let bytes = std::fs::read(bridge).map_err(|error| format!("read bridge: {error}"))?;
    let table = crate::pe::parse_export_table(&bytes)?;
    const EXPORTS: [&str; 5] = [
        "caligo_qq_managed_entry_abi",
        "caligo_qq_entry_bootstrap",
        "caligo_qq_daemon_client_start",
        "caligo_qq_daemon_status",
        "caligo_qq_entry_shutdown",
    ];
    if table.machine != "x64" || !EXPORTS.iter().all(|required| {
        table.exports.iter().any(|entry| entry.name == *required && !entry.forwarded && entry.function_rva != 0)
    }) {
        return Err("bridge DLL does not support the managed entry ABI".into());
    }
    Ok(())
}

fn checked_managed_environment(pid: u32, created: u64, qqnt_base: usize) -> Result<usize, String> {
    let processes = winutil::list_processes("QQ.exe")?;
    let target = processes.iter().find(|process| process.pid == pid)
        .ok_or("designated target is not a QQ.exe process")?;
    if target.modules.iter().any(|path| {
        Path::new(path).file_name().and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("caligo_bridge.dll"))
    }) {
        return Err("QQ process already has a bridge; use a fresh host generation".into());
    }
    if !caligo_bridge::qq_query::matches_voice_profile(&target.modules) {
        return Err("loaded QQ modules do not match supported profile 9.9.36-53644".into());
    }
    let targets = [crate::envscan::ScanTarget {
        vtable_rva: caligo_bridge::exec::EXPECTED_VTABLE_RVA,
        member_offset: 0,
    }];
    // SAFETY: an operator has designated this process; the scan holds read-only access.
    let scan = unsafe { crate::envscan::scan_process(pid, &targets, 0, false) }?;
    winutil::check_process_creation(pid, created)?;
    if scan.qqnt_base != qqnt_base as u64 || scan.regions_read_failed != 0 || scan.hits.len() != 1 {
        return Err("Environment scan is incomplete, ambiguous, or from a different image".into());
    }
    usize::try_from(scan.hits[0].candidate_env).map_err(|_| "invalid Environment address".into())
}

pub fn cmd_qq_entry(args: &[String]) -> ExitCode {
    let (pid, bridge, report, mut env, wait_s, _wait_ms, extra, _entry_lock) = match gates(args, true) {
        Ok(v) => v,
        Err(c) => return c,
    };
    #[cfg(feature = "research")]
    if extra.uid_map_profile_service
        || extra.current_login
        || extra.refresh_current_profile
        || extra.login_probe
    {
        let manifest = extra
            .manifest
            .as_deref()
            .expect("manifest checked by gates");
        if let Err(error) = verify_uid_map_profile_build(pid, manifest) {
            eprintln!("[uid-map-profile] exact-build gate rejected: {error}");
            return ExitCode::from(2);
        }
        println!("[uid-map-profile] exact loaded-module hashes verified");
    }
    #[cfg(feature = "research")]
    let uid_map = if extra.login_probe {
        let path = extra
            .uid_map_result
            .as_deref()
            .expect("login-probe result path checked by gates");
        match prepare_uid_map_result(path) {
            Ok(output) => Some(UidMapRequest::LoginProbe {
                output,
                    expected_account: extra.login_probe_account,
                    request_qr: extra.login_probe_request_qr,
                    call: extra.login_probe_call.clone(),
                    logout_test: extra.login_probe_logout_test,
                }),
            Err(e) => {
                eprintln!("[login-probe] {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        match (
            extra.uid_map_uin,
            extra.uid_map_surface_only,
            extra.uid_map_result.as_deref(),
        ) {
            (Some(uin), false, Some(path)) => match prepare_uid_map_result(path) {
                Ok(output) => Some(UidMapRequest::RoundTrip { uin, output }),
                Err(e) => {
                    eprintln!("[uid-map] {e}");
                    return ExitCode::FAILURE;
                }
            },
            (None, _, Some(path)) => match prepare_uid_map_result(path) {
                Ok(output) if extra.current_login || extra.refresh_current_profile =>
                    Some(UidMapRequest::CurrentLogin { output, refresh: extra.refresh_current_profile }),
                Ok(output) => Some(UidMapRequest::SurfaceOnly { output }),
                Err(e) => {
                    eprintln!("[uid-map-surface] {e}");
                    return ExitCode::FAILURE;
                }
            },
            _ => None,
        }
    };
    println!("[qq-entry] QQNT 基址解析 …");
    let module_bases = match winutil::module_bases_in(pid) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("module_bases_in: {e}");
            return ExitCode::FAILURE;
        }
    };
    #[cfg(feature = "research")]
    if uid_map.is_some()
        && module_bases
            .keys()
            .any(|name| name.eq_ignore_ascii_case("caligo_bridge.dll"))
    {
        eprintln!("[uid-map] selected QQ process already has a Caligo bridge; use a clean restarted instance");
        return ExitCode::from(2);
    }
    let qqnt_base = *module_bases.get("QQNT.dll").unwrap_or(&0);
    if qqnt_base == 0 {
        eprintln!("QQNT.dll 基址未解析(主进程判据复核:test-scope §4)");
        return ExitCode::FAILURE;
    }
    if let Some(created) = extra.created_filetime {
        if let Err(error) = verify_managed_bridge(&bridge) {
            eprintln!("[qq-entry] {error}");
            return ExitCode::from(2);
        }
        env = match checked_managed_environment(pid, created, qqnt_base) {
            Ok(value) if value != 0 => value,
            Ok(_) => return ExitCode::from(2),
            Err(error) => {
                eprintln!("[qq-entry] {error}");
                return ExitCode::from(2);
            }
        };
    }
    println!("[qq-entry] qqnt_base={qqnt_base:#x} env={env:#x}");

    // Managed attach loads the same bridge without invoking a diagnostic probe.
    println!("[qq-entry] 加载 bridge …");
    let probe_report = report.with_file_name("qq-entry-probe.json");
    let remote_base = match unsafe {
        winutil::inject_and_probe(
            pid,
            &bridge,
            &probe_report,
            None,
            None,
            false,
            20_000,
            None,
            None,
            None,
            None,
            None,
            10_000,
            None,
            10_000,
            None,
            0,
            None,
            None,
            None,
            extra.created_filetime,
        )
    } {
        Ok(o) => o.remote_base,
        Err(e) => {
            eprintln!("[qq-entry] bridge 加载失败:{e}");
            return ExitCode::FAILURE;
        }
    };
    println!("[qq-entry] remote_base={remote_base:#x}");

    // 远程调用 caligo_qq_entry_bootstrap(ctx)。
    let code = unsafe { remote_bootstrap(pid, remote_base, qqnt_base, env, &report, wait_s, extra.created_filetime) };
    let code = match code {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[qq-entry] {e}");
            return ExitCode::FAILURE;
        }
    };
    let verdict = map_code(code);
    println!("[qq-entry] bootstrap exit={code:#x} ({verdict:?})");
    #[cfg(feature = "research")]
    if let Some(request) = uid_map {
        // Both one-shot modes require a fresh owner generation so their pump hook
        // cannot collide with a pre-existing daemon hook.
        if verdict != QqEntryExit::Ok {
            eprintln!("[uid-map] bootstrap was not a fresh success; no UID-map operation was made");
            return ExitCode::from(2);
        }
        let (uin, mode, output) = match request {
            UidMapRequest::RoundTrip { uin, output } => {
                let mode = if extra.uid_map_profile_service { 2 } else { 0 };
                (uin, mode, output)
            }
            UidMapRequest::SurfaceOnly { output } => (0, 1, output),
            UidMapRequest::CurrentLogin { output, refresh } => (0, if refresh { 4 } else { 3 }, output),
            UidMapRequest::LoginProbe { output, expected_account, request_qr, call, logout_test } => {
                let mode = if logout_test { 12 } else { match call.as_deref() {
                    Some("connect") => 7,
                    Some("cancel") => 8,
                    Some("abort-polling") => 9,
                    Some("msf-status") => 10,
                    Some("destroy") => 11,
                    Some("session-offline-sync-true") => 13,
                    Some("session-offline-sync-false") => 14,
                    Some("session-offline") => 15,
                    Some("session-online") => 16,
                    Some("session-offline-sync-true-connect") => 17,
                    Some("session-offline-sync-false-connect") => 18,
                    Some("session-offline-connect") => 19,
                    Some("session-offline-online") => 20,
                    Some("destroy-connect") => 21,
                    Some("cancel-connect") => 22,
                    Some("msf-offline") => 23,
                    Some("msf-online") => 24,
                    Some("msf-offline-connect") => 25,
                    Some("msf-offline-online") => 26,
                    Some("quick-login") => 27,
                    Some("password-login-empty") => 28,
                    Some("init-config-empty") => 29,
                    Some("session-online-offline") => 30,
                    Some("session-online-offline-sync-true") => 31,
                    Some("session-online-offline-sync-false") => 32,
                    Some("session-online-msf-offline") => 33,
                    Some("session-online-msf-offline-online") => 34,
                    None if request_qr => 6,
                    None => 5,
                    Some(_) => return ExitCode::from(2),
                } };
                (expected_account.unwrap_or(0), mode, output)
            }
        };
        let query = unsafe {
            remote_uid_map_probe(
                pid,
                remote_base,
                uin,
                mode,
                &output,
                extra.uid_map_timeout_ms,
            )
        };
        let (query_code, may_run) = match query {
            Ok(code) => (Some(code), false),
            Err((e, may_run)) => {
                eprintln!("[uid-map] {e}");
                (None, may_run)
            }
        };
        if may_run {
            eprintln!("[uid-map] remote query thread completion is unknown; do not retry; close QQ normally to release the pinned bridge");
            return ExitCode::from(2);
        }
        let operation_ok = if query_code == Some(caligo_bridge::uid_map_probe::code::OK) {
            match mode {
                1 => print_uid_map_surface_summary(&output, pid),
                3 | 4 => print_current_login_summary(&output, pid, mode == 4),
                5..=34 => print_login_probe_summary(&output, pid),
                _ => print_uid_map_summary(&output),
            }
        } else {
            if (5..=34).contains(&mode) {
                // A failed probe still writes its bounded local result before
                // returning; print the summary so the failure label is visible.
                let _ = print_login_probe_summary(&output, pid);
            }
            false
        };
        let shutdown = unsafe { remote_shutdown(pid, remote_base, 10_000, extra.created_filetime, None) };
        let shutdown_ok = match shutdown {
            Ok(code) if map_code(code) == QqEntryExit::Ok => {
                println!(
                    "[qq-entry] owner pump closed cleanly; bridge remains mapped until QQ exits"
                );
                true
            }
            Ok(code) => {
                eprintln!(
                    "[qq-entry] owner pump close exit={code:#x} ({:?})",
                    map_code(code)
                );
                false
            }
            Err(e) => {
                eprintln!("[qq-entry] owner pump close failed: {e}; do not hot-unload");
                false
            }
        };
        return if operation_ok && shutdown_ok {
            ExitCode::SUCCESS
        } else {
            if let Some(code) = query_code {
                if code != caligo_bridge::uid_map_probe::code::OK {
                    eprintln!("[uid-map] probe exit={code:#x}; no retry was attempted");
                }
            }
            ExitCode::from(2)
        };
    }
    print_report(&report);
    // D7b:bootstrap 成功后启动 daemon 客户端(可选)。
    if verdict == QqEntryExit::Ok {
        let (Some(pipe), Some(auth), Some(account)) = (
            extra.daemon_pipe.as_deref(),
            extra.daemon_auth.as_deref(),
            extra.daemon_account.as_deref(),
        ) else {
            return ExitCode::SUCCESS;
        };
        let generation = extra.daemon_generation.unwrap_or(1);
        let cfg_json = serde_json::json!({
            "pipe_name": pipe,
            "auth_token": auth,
            "session_generation": generation,
            "account": account,
            "module_baseline": "qq-9.9.33-52230",
            "report_path": absolute_report_path(&report).to_string_lossy(),
            "qqnt_base": format!("{qqnt_base:#x}"),
        });
        let code = unsafe { remote_daemon_start(pid, remote_base, &cfg_json.to_string(), extra.created_filetime) };
        match code {
            Ok(0) => println!("[qq-entry] daemon 客户端已启动(管道 {pipe})"),
            Ok(c) => {
                eprintln!("[qq-entry] daemon 启动失败: {c:#x}");
                return ExitCode::from(2);
            }
            Err(e) => {
                eprintln!("[qq-entry] daemon 远程调用失败: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    match verdict {
        QqEntryExit::Ok => ExitCode::SUCCESS,
        QqEntryExit::Already if extra.created_filetime.is_none() => {
            println!("[qq-entry] 已初始化(每宿主代次一次)—— 单实例判据成立");
            ExitCode::SUCCESS
        }
        QqEntryExit::Timeout => {
            eprintln!("[qq-entry] 首入超时:空闲 QQ 的 JS 间隙延迟属已知候选(K2-03);非失败证据,由执行者决策");
            ExitCode::from(2)
        }
        _ => ExitCode::from(2),
    }
}

/// SAFETY: 前置:bridge 已加载。
/// daemon 启动导出为单指针签名(NUL 结尾 UTF-8 JSON)。
unsafe fn remote_daemon_start(pid: u32, remote_base: usize, cfg_json: &str, expected_created: Option<u64>) -> Result<u32, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Memory::{
        VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
    };
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForSingleObject,
        PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
        PROCESS_VM_WRITE,
    };
    // SAFETY: 文档化远程调用序列。
    unsafe {
        let proc_h = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        );
        if proc_h.is_null() || proc_h == INVALID_HANDLE_VALUE {
            return Err(format!("OpenProcess: Win32 error {}", GetLastError()));
        }
        let result = (|| -> Result<u32, String> {
            winutil::verify_process_creation(proc_h, expected_created)?;
            let addr =
                winutil::read_remote_export(proc_h, remote_base, "caligo_qq_daemon_client_start")?
                    .ok_or("caligo_qq_daemon_client_start not found in mapped bridge")?;
            let mut bytes = cfg_json.as_bytes().to_vec();
            bytes.push(0); // NUL 结尾
            let remote_cfg = VirtualAllocEx(
                proc_h,
                std::ptr::null(),
                bytes.len(),
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if remote_cfg.is_null() {
                return Err(format!("alloc daemon cfg: Win32 error {}", GetLastError()));
            }
            let mut w: usize = 0;
            if WriteProcessMemory(
                proc_h,
                remote_cfg,
                bytes.as_ptr().cast(),
                bytes.len(),
                &mut w,
            ) == 0
                || w != bytes.len()
            {
                VirtualFreeEx(proc_h, remote_cfg, 0, MEM_RELEASE);
                return Err("write daemon cfg incomplete".into());
            }
            let start: winutil::RemoteThreadFn =
                std::mem::transmute::<usize, winutil::RemoteThreadFn>(addr);
            let thread = CreateRemoteThread(
                proc_h,
                std::ptr::null(),
                0,
                Some(start),
                remote_cfg,
                0,
                std::ptr::null_mut(),
            );
            if thread.is_null() {
                VirtualFreeEx(proc_h, remote_cfg, 0, MEM_RELEASE);
                return Err(format!(
                    "CreateRemoteThread(daemon): Win32 error {}",
                    GetLastError()
                ));
            }
            let wr = WaitForSingleObject(thread, 30_000);
            let mut code: u32 = u32::MAX;
            GetExitCodeThread(thread, &mut code);
            CloseHandle(thread);
            if wr != 0 {
                winutil::retain_remote_pub(
                    pid,
                    remote_cfg as usize,
                    bytes.len(),
                    "daemon cfg",
                    "wait-timeout",
                );
                return Err(format!("daemon start wait failed (retained): code {wr:#x}"));
            }
            VirtualFreeEx(proc_h, remote_cfg, 0, MEM_RELEASE);
            Ok(code)
        })();
        CloseHandle(proc_h);
        result
    }
}

/// Resolve only an existing image. Never load/probe as a status/stop fallback.
fn existing_bridge_base(pid: u32, bridge: &Path) -> Result<usize, String> {
    select_mapped_bridge(bridge, &winutil::modules_in(pid)?)
}

fn select_mapped_bridge(bridge: &Path, modules: &[winutil::ModuleInfo]) -> Result<usize, String> {
    let expected = bridge.canonicalize().map_err(|e| format!("bridge path: {e}"))?;
    let expected_hash = super::sha256_file(&expected)?;
    let name = expected.file_name().and_then(|v| v.to_str()).ok_or("invalid bridge filename")?;
    let mut matching = modules.iter().filter(|m| m.name.eq_ignore_ascii_case(name));
    let mapped = matching.next().ok_or("bridge is not mapped; loading is forbidden for status/stop")?;
    if matching.next().is_some() || mapped.base == 0 {
        return Err("ambiguous or invalid mapped bridge".into());
    }
    let actual = mapped.path.canonicalize().map_err(|e| format!("mapped bridge path: {e}"))?;
    if !actual.to_string_lossy().eq_ignore_ascii_case(&expected.to_string_lossy())
        || super::sha256_file(&actual)? != expected_hash {
        return Err("mapped bridge path/hash differs from requested image".into());
    }
    Ok(mapped.base)
}

/// QQ 内 worker 计数取证:远程调用 caligo_qq_daemon_status → 打印报告尾部。
pub fn cmd_qq_status(args: &[String]) -> ExitCode {
    if args.iter().any(|arg| arg == "--stop-observe-ms") {
        eprintln!("[qq-status] --stop-observe-ms is only valid for qq-entry-stop");
        return ExitCode::FAILURE;
    }
    let (pid, bridge, report, _env, _ws, _wm, extra, _entry_lock) = match gates(args, false) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let remote_base = match existing_bridge_base(pid, &bridge) {
        Ok(base) => base,
        Err(error) => {
            eprintln!("[qq-status] 已映射 bridge 校验失败: {error}");
            return ExitCode::FAILURE;
        }
    };
    let code = unsafe { remote_status(pid, remote_base, extra.created_filetime) };
    let code = match code {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[qq-status] {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("[qq-status] exit={code:#x}");
    print_report(&report);
    if code == 0 { ExitCode::SUCCESS } else { ExitCode::from(2) }
}

/// Read-only R2/R3 surface probe: trigger one owner-tick enumeration and print
/// the bounded `surface_probe` report line. It never sends or registers a
/// listener; the probe only records property names and typeof values.
pub fn cmd_qq_surface(args: &[String]) -> ExitCode {
    if args.iter().any(|arg| arg == "--stop-observe-ms") {
        eprintln!("[qq-surface] --stop-observe-ms is only valid for qq-entry-stop");
        return ExitCode::FAILURE;
    }
    let (pid, bridge, report, _env, _ws, _wm, extra, _entry_lock) = match gates(args, false) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let remote_base = match existing_bridge_base(pid, &bridge) {
        Ok(base) => base,
        Err(error) => {
            eprintln!("[qq-surface] 已映射 bridge 校验失败: {error}");
            return ExitCode::FAILURE;
        }
    };
    // The command only requests an owner tick; quiet ticks can lack a JS
    // context, so retry a bounded number of times and print the last result.
    let mut last_line: Option<String> = None;
    let mut ok = false;
    for _ in 0..30 {
        match unsafe {
            remote_export(pid, remote_base, "caligo_qq_surface_probe", extra.created_filetime)
        } {
            Ok(0) => {}
            Ok(code) => {
                eprintln!("[qq-surface] request exit={code:#x}");
                return ExitCode::from(2);
            }
            Err(e) => {
                eprintln!("[qq-surface] {e}");
                return ExitCode::FAILURE;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        if let Ok(text) = std::fs::read_to_string(&report) {
            for line in text.lines().filter(|line| line.contains("\"stage\":\"surface_probe\"")) {
                if line.contains("\"ok\":true") { ok = true; }
                last_line = Some(line.to_string());
            }
        }
        if ok { break; }
    }
    if let Some(line) = &last_line {
        println!("{line}");
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::from(2) }
}

/// Research-only synthetic session network transition (offline/online).
pub fn cmd_qq_net_offline(args: &[String]) -> ExitCode {
    cmd_qq_network(args, false)
}

pub fn cmd_qq_net_online(args: &[String]) -> ExitCode {
    cmd_qq_network(args, true)
}

fn cmd_qq_network(args: &[String], online: bool) -> ExitCode {
    let name = if online { "qq-net-online" } else { "qq-net-offline" };
    if args.iter().any(|arg| arg == "--stop-observe-ms") {
        eprintln!("[{name}] --stop-observe-ms is only valid for qq-entry-stop");
        return ExitCode::FAILURE;
    }
    let (pid, bridge, report, _env, _ws, _wm, extra, _entry_lock) = match gates(args, false) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let remote_base = match existing_bridge_base(pid, &bridge) {
        Ok(base) => base,
        Err(error) => {
            eprintln!("[{name}] 已映射 bridge 校验失败: {error}");
            return ExitCode::FAILURE;
        }
    };
    let export = if online { "caligo_qq_net_online" } else { "caligo_qq_net_offline" };
    match unsafe { remote_export(pid, remote_base, export, extra.created_filetime) } {
        Ok(0) => {}
        Ok(code) => {
            eprintln!("[{name}] request exit={code:#x}");
            return ExitCode::from(2);
        }
        Err(error) => {
            eprintln!("[{name}] {error}");
            return ExitCode::FAILURE;
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let mut last_line: Option<String> = None;
    if let Ok(text) = std::fs::read_to_string(&report) {
        for line in text.lines().filter(|line| line.contains("\"stage\":\"network_toggle\"")) {
            last_line = Some(line.to_string());
        }
    }
    if let Some(line) = &last_line {
        println!("{line}");
    }
    let ok = last_line.as_deref().is_some_and(|line| line.contains("\"ok\":true"));
    if ok { ExitCode::SUCCESS } else { ExitCode::from(2) }
}

/// SAFETY: 前置:bridge 已加载。
unsafe fn remote_status(pid: u32, remote_base: usize, expected_created: Option<u64>) -> Result<u32, String> {
    remote_export(pid, remote_base, "caligo_qq_daemon_status", expected_created)
}

/// SAFETY: bridge 已加载; export 属于本 bridge。
unsafe fn remote_export(
    pid: u32,
    remote_base: usize,
    export: &str,
    expected_created: Option<u64>,
) -> Result<u32, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForSingleObject,
        PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
        PROCESS_VM_WRITE,
    };
    // SAFETY: 文档化远程调用序列;单参占位导出。
    unsafe {
        let proc_h = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        );
        if proc_h.is_null() || proc_h == INVALID_HANDLE_VALUE {
            return Err(format!("OpenProcess: Win32 error {}", GetLastError()));
        }
        if let Err(error) = winutil::verify_process_creation(proc_h, expected_created) {
            CloseHandle(proc_h);
            return Err(error);
        }
        let addr = match winutil::read_remote_export(proc_h, remote_base, export)
        {
            Ok(Some(a)) => a,
            Ok(None) => {
                CloseHandle(proc_h);
                return Err("caligo_qq_daemon_status not found".into());
            }
            Err(e) => {
                CloseHandle(proc_h);
                return Err(e);
            }
        };
        let start: winutil::RemoteThreadFn =
            std::mem::transmute::<usize, winutil::RemoteThreadFn>(addr);
        let thread = CreateRemoteThread(
            proc_h,
            std::ptr::null(),
            0,
            Some(start),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
        );
        if thread.is_null() {
            CloseHandle(proc_h);
            return Err(format!(
                "CreateRemoteThread(status): Win32 error {}",
                GetLastError()
            ));
        }
        let wr = WaitForSingleObject(thread, 15_000);
        let mut code: u32 = u32::MAX;
        GetExitCodeThread(thread, &mut code);
        CloseHandle(thread);
        CloseHandle(proc_h);
        if wr != 0 {
            return Err(format!("{export} wait failed: code {wr:#x}"));
        }
        Ok(code)
    }
}

/// SAFETY: 前置:bridge 已加载、pid 为执行者指定实例。
unsafe fn remote_bootstrap(
    pid: u32,
    remote_base: usize,
    qqnt_base: usize,
    env: usize,
    report: &Path,
    wait_s: u32,
    expected_created: Option<u64>,
) -> Result<u32, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Memory::{
        VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
    };
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForSingleObject,
        PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
        PROCESS_VM_WRITE,
    };
    // SAFETY: 文档化远程调用序列;门控与留存账本同 inject 路径。
    unsafe {
        let proc_h = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        );
        if proc_h.is_null() || proc_h == INVALID_HANDLE_VALUE {
            return Err(format!("OpenProcess: Win32 error {}", GetLastError()));
        }
        let result = (|| -> Result<u32, String> {
            winutil::verify_process_creation(proc_h, expected_created)?;
            let addr =
                winutil::read_remote_export(proc_h, remote_base, "caligo_qq_entry_bootstrap")?
                    .ok_or("caligo_qq_entry_bootstrap not found in mapped bridge")?;
            // D7 缺陷修复:相对路径会按 QQ 进程的工作目录解析(首入阶段日志
            // 即因此丢失)。传给 DLL 的报告路径必须绝对化。
            let report_abs = absolute_report_path(report);
            let wide: Vec<u16> = report_abs
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let remote_path = VirtualAllocEx(
                proc_h,
                std::ptr::null(),
                wide.len() * 2,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if remote_path.is_null() {
                return Err(format!("alloc report path: Win32 error {}", GetLastError()));
            }
            let mut w: usize = 0;
            if WriteProcessMemory(
                proc_h,
                remote_path,
                wide.as_ptr().cast(),
                wide.len() * 2,
                &mut w,
            ) == 0
                || w != wide.len() * 2
            {
                VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
                return Err("write report path incomplete".into());
            }
            // caligo_bridge::QqEntryCtx{qqnt_base, env, report_path, wait_s, pad}。
            let mut ctx: Vec<u8> = Vec::with_capacity(40);
            ctx.extend_from_slice(&qqnt_base.to_le_bytes());
            ctx.extend_from_slice(&env.to_le_bytes());
            ctx.extend_from_slice(&(remote_path as usize).to_le_bytes());
            ctx.extend_from_slice(&wait_s.to_le_bytes());
            let mode = if expected_created.is_some() { caligo_bridge::QQ_MANAGED_ENTRY } else { 0 };
            ctx.extend_from_slice(&mode.to_le_bytes());
            let remote_ctx = VirtualAllocEx(
                proc_h,
                std::ptr::null(),
                ctx.len(),
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if remote_ctx.is_null() {
                VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
                return Err(format!("alloc ctx: Win32 error {}", GetLastError()));
            }
            let mut w2: usize = 0;
            if WriteProcessMemory(proc_h, remote_ctx, ctx.as_ptr().cast(), ctx.len(), &mut w2) == 0
                || w2 != ctx.len()
            {
                VirtualFreeEx(proc_h, remote_ctx, 0, MEM_RELEASE);
                VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
                return Err("write ctx incomplete".into());
            }
            let bootstrap_fn: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
                std::mem::transmute::<
                    usize,
                    unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
                >(addr);
            let start: winutil::RemoteThreadFn =
                std::mem::transmute::<usize, winutil::RemoteThreadFn>(bootstrap_fn as usize);
            let thread = CreateRemoteThread(
                proc_h,
                std::ptr::null(),
                0,
                Some(start),
                remote_ctx,
                0,
                std::ptr::null_mut(),
            );
            if thread.is_null() {
                VirtualFreeEx(proc_h, remote_ctx, 0, MEM_RELEASE);
                VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
                return Err(format!(
                    "CreateRemoteThread(bootstrap): Win32 error {}",
                    GetLastError()
                ));
            }
            // 首入等待 = wait_s + 60s 余量;超时 ≠ 远程线程终止(§5.3):
            // 缓冲转入留存账本,不释放。
            let wait_total = ((wait_s as u64) * 1000 + 60_000).min(u32::MAX as u64) as u32;
            let wr = WaitForSingleObject(thread, wait_total);
            let mut code: u32 = u32::MAX;
            GetExitCodeThread(thread, &mut code);
            CloseHandle(thread);
            if wr != 0 {
                winutil::retain_remote_pub(
                    pid,
                    remote_ctx as usize,
                    ctx.len(),
                    "qq-entry ctx",
                    "wait-timeout",
                );
                winutil::retain_remote_pub(
                    pid,
                    remote_path as usize,
                    wide.len() * 2,
                    "qq-entry report path",
                    "wait-timeout",
                );
                return Err(format!(
                    "bootstrap thread wait failed (buffers retained): code {wr:#x}"
                ));
            }
            VirtualFreeEx(proc_h, remote_ctx, 0, MEM_RELEASE);
            VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
            Ok(code)
        })();
        CloseHandle(proc_h);
        result
    }
}

/// SAFETY: bridge was loaded by the gated `qq-entry` path and PID is the confirmed target.
/// The remote thread only queues a fixed read-only owner-pump operation.
#[cfg(feature = "research")]
unsafe fn remote_uid_map_probe(
    pid: u32,
    remote_base: usize,
    uin: u64,
    mode: u32,
    output: &Path,
    timeout_ms: u32,
) -> Result<u32, (String, bool)> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Memory::{
        VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
    };
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForSingleObject,
        PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
        PROCESS_VM_WRITE,
    };
    // SAFETY: each remote buffer stays allocated through the thread's completion;
    // a wait timeout retains both buffers in the existing remote-allocation ledger.
    unsafe {
        let proc_h = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        );
        if proc_h.is_null() || proc_h == INVALID_HANDLE_VALUE {
            return Err((
                format!("OpenProcess: Win32 error {}", GetLastError()),
                false,
            ));
        }
        let result = (|| -> Result<u32, (String, bool)> {
            let addr = winutil::read_remote_export(proc_h, remote_base, "caligo_qq_uid_map_probe")
                .map_err(|e| (e, false))?
                .ok_or_else(|| {
                    (
                        "caligo_qq_uid_map_probe not found (bridge must be a research build)"
                            .into(),
                        false,
                    )
                })?;
            let output_abs = absolute_report_path(output);
            let wide: Vec<u16> = output_abs
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let remote_path = VirtualAllocEx(
                proc_h,
                std::ptr::null(),
                wide.len() * 2,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if remote_path.is_null() {
                return Err((
                    format!("alloc UID-map result path: Win32 error {}", GetLastError()),
                    false,
                ));
            }
            let mut written = 0usize;
            if WriteProcessMemory(
                proc_h,
                remote_path,
                wide.as_ptr().cast(),
                wide.len() * 2,
                &mut written,
            ) == 0
                || written != wide.len() * 2
            {
                VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
                return Err(("write UID-map result path incomplete".into(), false));
            }
            // repr(C) QqUidMapProbeCtx is { u64, usize, u32, u32 } on x64.
            let mut ctx = Vec::with_capacity(24);
            ctx.extend_from_slice(&uin.to_le_bytes());
            ctx.extend_from_slice(&(remote_path as usize).to_le_bytes());
            ctx.extend_from_slice(&timeout_ms.to_le_bytes());
            ctx.extend_from_slice(&mode.to_le_bytes());
            let remote_ctx = VirtualAllocEx(
                proc_h,
                std::ptr::null(),
                ctx.len(),
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if remote_ctx.is_null() {
                VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
                return Err((
                    format!("alloc UID-map context: Win32 error {}", GetLastError()),
                    false,
                ));
            }
            let mut written_ctx = 0usize;
            if WriteProcessMemory(
                proc_h,
                remote_ctx,
                ctx.as_ptr().cast(),
                ctx.len(),
                &mut written_ctx,
            ) == 0
                || written_ctx != ctx.len()
            {
                VirtualFreeEx(proc_h, remote_ctx, 0, MEM_RELEASE);
                VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
                return Err(("write UID-map context incomplete".into(), false));
            }
            let start: winutil::RemoteThreadFn =
                std::mem::transmute::<usize, winutil::RemoteThreadFn>(addr);
            let thread = CreateRemoteThread(
                proc_h,
                std::ptr::null(),
                0,
                Some(start),
                remote_ctx,
                0,
                std::ptr::null_mut(),
            );
            if thread.is_null() {
                VirtualFreeEx(proc_h, remote_ctx, 0, MEM_RELEASE);
                VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
                return Err((
                    format!(
                        "CreateRemoteThread(uid-map): Win32 error {}",
                        GetLastError()
                    ),
                    false,
                ));
            }
            let wait_total = timeout_ms.saturating_add(30_000);
            let wait = WaitForSingleObject(thread, wait_total);
            let mut code = u32::MAX;
            let exit_read = GetExitCodeThread(thread, &mut code);
            CloseHandle(thread);
            if wait != 0 {
                winutil::retain_remote_pub(
                    pid,
                    remote_ctx as usize,
                    ctx.len(),
                    "qq UID-map probe context",
                    "wait-timeout",
                );
                winutil::retain_remote_pub(
                    pid,
                    remote_path as usize,
                    wide.len() * 2,
                    "qq UID-map result path",
                    "wait-timeout",
                );
                return Err((
                    format!("UID-map remote thread completion unknown: wait={wait:#x}; buffers retained"),
                    true,
                ));
            }
            VirtualFreeEx(proc_h, remote_ctx, 0, MEM_RELEASE);
            VirtualFreeEx(proc_h, remote_path, 0, MEM_RELEASE);
            if exit_read == 0 {
                return Err((
                    format!("GetExitCodeThread(uid-map): Win32 error {}", GetLastError()),
                    false,
                ));
            }
            Ok(code)
        })();
        CloseHandle(proc_h);
        result
    }
}

pub fn cmd_qq_entry_stop(args: &[String]) -> ExitCode {
    let (pid, bridge, report, _env, _wait_s, wait_ms, extra, _entry_lock) = match gates(args, false) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let remote_base = match existing_bridge_base(pid, &bridge) {
        Ok(base) => base,
        Err(error) => {
            eprintln!("[qq-entry-stop] 已映射 bridge 校验失败: {error}");
            return ExitCode::FAILURE;
        }
    };
    // SAFETY: shutdown 导出签名为 extern "system" fn(u32);远程线程首参
    // 经 rcx 到达,u32 读低 32 位即 wait_ms(值语义,不解引用)。
    let code = unsafe { remote_shutdown(pid, remote_base, wait_ms, extra.created_filetime, extra.stop_observe_ms) };
    let code = match code {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[qq-entry-stop] {e}");
            return ExitCode::FAILURE;
        }
    };
    let verdict = map_code(code);
    println!("[qq-entry-stop] shutdown exit={code:#x} ({verdict:?})");
    print_report(&report);
    match verdict {
        QqEntryExit::Ok => ExitCode::SUCCESS,
        QqEntryExit::ShutdownTimeout => {
            eprintln!("[qq-entry-stop] 关闭超时:句柄保留(不冒充成功);按 §6.7 属 Quarantined 候选");
            ExitCode::from(2)
        }
        QqEntryExit::ShutdownPendingResults => {
            eprintln!("[qq-entry-stop] 本地结果尚未收尾或 worker 未退出；resident 保留，不代表 QQ 原生 drain，勿重发或卸载 bridge");
            ExitCode::from(2)
        }
        QqEntryExit::OwnerHookFault => {
            eprintln!("[qq-entry-stop] owner Rust hook 异常，已隔离并保留本地状态；停止未完成，勿重发或卸载 bridge");
            ExitCode::from(2)
        }
        QqEntryExit::OwnerCleanupFailed => {
            eprintln!("[qq-entry-stop] owner 清理失败，已隔离并保留本地状态；停止未完成，不重试原生清理或卸载 bridge");
            ExitCode::from(2)
        }
        QqEntryExit::StopObservationFailed => {
            eprintln!("[qq-entry-stop] research 停止观察未确认，已隔离并保留本地根；不重试清理或卸载 bridge");
            ExitCode::from(2)
        }
        _ => ExitCode::from(2),
    }
}

/// SAFETY: 前置:bridge 已加载。
unsafe fn remote_shutdown(pid: u32, remote_base: usize, wait_ms: u32, expected_created: Option<u64>, observe_ms: Option<u32>) -> Result<u32, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForSingleObject,
        PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
        PROCESS_VM_WRITE,
    };
    // SAFETY: 文档化远程调用序列。
    unsafe {
        let proc_h = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        );
        if proc_h.is_null() || proc_h == INVALID_HANDLE_VALUE {
            return Err(format!("OpenProcess: Win32 error {}", GetLastError()));
        }
        if let Err(error) = winutil::verify_process_creation(proc_h, expected_created) {
            CloseHandle(proc_h);
            return Err(error);
        }
        let export = if observe_ms.is_some() { "caligo_qq_entry_shutdown_observe" } else { "caligo_qq_entry_shutdown" };
        let addr =
            match winutil::read_remote_export(proc_h, remote_base, export) {
                Ok(Some(a)) => a,
                Ok(None) => {
                    CloseHandle(proc_h);
                    return Err("caligo_qq_entry_shutdown not found".into());
                }
                Err(e) => {
                    CloseHandle(proc_h);
                    return Err(e);
                }
            };
        let parameter = observe_ms.map_or(u64::from(wait_ms), |duration| (u64::from(wait_ms) << 32) | u64::from(duration));
        let start: winutil::RemoteThreadFn =
            std::mem::transmute::<usize, winutil::RemoteThreadFn>(addr);
        let thread = CreateRemoteThread(
            proc_h,
            std::ptr::null(),
            0,
            Some(start),
            parameter as usize as *mut core::ffi::c_void,
            0,
            std::ptr::null_mut(),
        );
        if thread.is_null() {
            CloseHandle(proc_h);
            return Err(format!(
                "CreateRemoteThread(shutdown): Win32 error {}",
                GetLastError()
            ));
        }
        let wr = WaitForSingleObject(thread, wait_ms.saturating_add(30_000));
        let mut code: u32 = u32::MAX;
        GetExitCodeThread(thread, &mut code);
        CloseHandle(thread);
        CloseHandle(proc_h);
        if wr != 0 {
            return Err(format!("shutdown wait failed: code {wr:#x}"));
        }
        Ok(code)
    }
}

#[cfg(test)]
mod mapped_bridge_tests {
    use super::{existing_bridge_base, select_mapped_bridge};
    use crate::winutil::ModuleInfo;

    #[test]
    fn existing_image_resolution_reads_own_toolhelp_entry_without_loading() {
        let exe=std::env::current_exe().unwrap();
        let first=existing_bridge_base(std::process::id(),&exe).unwrap();
        assert_ne!(first,0);
        assert_eq!(existing_bridge_base(std::process::id(),&exe).unwrap(),first);
    }

    #[test]
    fn missing_wrong_path_duplicate_and_zero_base_images_are_rejected() {
        let dir=std::env::temp_dir().join(format!("caligo-mapped-{}-{:?}",std::process::id(),std::thread::current().id()));
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let expected=dir.join("caligo_bridge.dll");let other=dir.join("other/caligo_bridge.dll");
        std::fs::write(&expected,b"synthetic image").unwrap();std::fs::write(&other,b"synthetic image").unwrap();
        let image=|path,base|ModuleInfo {name:"caligo_bridge.dll".into(),path,base,size:4096};
        assert!(select_mapped_bridge(&expected,&[]).is_err());
        assert!(select_mapped_bridge(&expected,&[image(other,1)]).is_err());
        assert!(select_mapped_bridge(&expected,&[image(expected.clone(),1),image(expected.clone(),2)]).is_err());
        assert!(select_mapped_bridge(&expected,&[image(expected.clone(),0)]).is_err());
        assert_eq!(select_mapped_bridge(&expected,&[image(expected.clone(),1)]).unwrap(),1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
