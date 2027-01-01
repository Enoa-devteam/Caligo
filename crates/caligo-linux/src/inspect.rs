//! Read-only Linux QQ process and loaded-module admission inspection.
//!
//! Replaces the Windows PE/envscan path for the fixed Linux build: reads
//! `/proc/<pid>` (executable, command line, process start time = generation,
//! uid and memory-mapped module paths) and verifies the executable plus loaded
//! `wrapper.node`/`major.node` against the pinned exact-hash manifest.

use crate::manifest::{sha256_file, AdmissionReport, LinuxManifest, ModuleCheck};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoadedModule {
    pub role: String,
    pub basename: String,
    pub path: String,
    pub expected_sha256: String,
    pub expected_size: u64,
    pub actual_sha256: Option<String>,
    pub actual_size: Option<u64>,
    pub status: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub comm: String,
    pub state: String,
    pub ppid: Option<u32>,
    pub uid: Option<u32>,
    pub start_ticks_since_boot: Option<u64>,
    pub boot_time_unix_s: Option<u64>,
    pub clock_ticks_per_s: u64,
    pub start_time_unix_ms: Option<u64>,
    pub started_at_utc: Option<String>,
    pub process_generation: Option<String>,
    pub exe: Option<String>,
    pub cmdline: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InspectionReport {
    pub baseline_id: String,
    pub platform: String,
    pub root: String,
    pub pid: u32,
    pub identity: ProcessIdentity,
    pub root_admission: AdmissionReport,
    pub loaded: Vec<LoadedModule>,
    pub allowed: bool,
    pub reason: String,
    pub mismatched: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcStat {
    pub comm: String,
    pub state: String,
    pub ppid: Option<u32>,
    pub starttime_ticks: Option<u64>,
}

/// Parse `/proc/<pid>/stat`. The comm field is parenthesized and may itself
/// contain spaces or parentheses; fields after the last `)` are positional.
pub fn parse_proc_stat(stat: &str) -> Option<ProcStat> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    if close < open || close + 1 >= stat.len() {
        return None;
    }
    let comm = stat[open + 1..close].to_string();
    let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    let state = rest.first()?.to_string();
    // rest[0] = field 3 (state); field 4 = index 1; field 22 (starttime) = index 19.
    let ppid = rest
        .get(1)
        .and_then(|value| value.parse::<u32>().ok());
    let starttime_ticks = rest
        .get(19)
        .and_then(|value| value.parse::<u64>().ok());
    Some(ProcStat {
        comm,
        state,
        ppid,
        starttime_ticks,
    })
}

fn decode_mount_escape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && bytes[index + 1].is_ascii_digit()
            && bytes[index + 2].is_ascii_digit()
            && bytes[index + 3].is_ascii_digit()
        {
            let digits = &text[index + 1..index + 4];
            if let Ok(value) = u8::from_str_radix(digits, 8) {
                if value >= 0x20 && value != 0x7f {
                    out.push(value as char);
                    index += 4;
                    continue;
                }
            }
        }
        let ch = text[index..].chars().next().unwrap_or('\0');
        if ch != '\0' {
            out.push(ch);
        }
        index += ch.len_utf8().max(1);
    }
    out
}

/// Parse file-backed mappings from `/proc/<pid>/maps` (bounded, unique).
pub fn parse_maps_paths(maps: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in maps.lines().take(65536) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 {
            continue;
        }
        let raw = fields[5..].join(" ");
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('[') {
            continue;
        }
        let decoded = decode_mount_escape(raw);
        if decoded.is_empty() || decoded.starts_with('[') {
            continue;
        }
        let path = PathBuf::from(decoded);
        if !paths.contains(&path) {
            paths.push(path);
        }
        if paths.len() >= 4096 {
            break;
        }
    }
    paths
}

pub fn parse_status_uid(status: &str) -> Option<u32> {
    for line in status.lines().take(512) {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<u32>().ok());
        }
    }
    None
}

pub fn parse_cmdline(bytes: &[u8]) -> Vec<String> {
    let mut args = Vec::new();
    for part in bytes.split(|byte| *byte == 0) {
        if part.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(part);
        let bounded: String = text
            .chars()
            .filter(|ch| !ch.is_control())
            .take(256)
            .collect();
        if !bounded.is_empty() {
            args.push(bounded);
        }
        if args.len() >= 16 {
            break;
        }
    }
    args
}

pub fn parse_boot_time(proc_stat: &str) -> Option<u64> {
    for line in proc_stat.lines().take(4096) {
        if let Some(rest) = line.strip_prefix("btime ") {
            return rest.trim().parse::<u64>().ok();
        }
    }
    None
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

pub fn format_utc_ms(unix_ms: u64) -> String {
    let seconds = unix_ms / 1000;
    let days = (seconds / 86_400) as i64;
    let rem = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

#[cfg(unix)]
fn ticks_per_second() -> u64 {
    let value = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(value).ok().filter(|value| *value > 0).unwrap_or(100)
}

fn expected_role_for_basename(manifest: &LinuxManifest, basename: &str) -> Option<&'static str> {
    match basename {
        "wrapper.node" if manifest.modules.iter().any(|m| m.role == "session-shell-wrapper") => {
            Some("session-shell-wrapper")
        }
        "major.node" if manifest.modules.iter().any(|m| m.role == "business-js-native") => {
            Some("business-js-native")
        }
        _ => None,
    }
}

fn same_canonical_path(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => left == right,
    }
}

fn check_loaded_file(
    role: &str,
    basename: &str,
    path: &Path,
    manifest: &LinuxManifest,
    root: &Path,
) -> LoadedModule {
    let module = manifest
        .modules
        .iter()
        .find(|module| module.role == role)
        .expect("manifest validation requires launcher/wrapper/major roles");
    let expected_path = root.join(&module.path);
    let mut actual_sha256 = None;
    let mut actual_size = None;
    let status = if path
        .to_string_lossy()
        .ends_with(" (deleted)")
    {
        "deleted"
    } else {
        match fs::symlink_metadata(path) {
            Err(_) => "missing",
            Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
                "not_regular"
            }
            Ok(meta) => {
                actual_size = Some(meta.len());
                if !same_canonical_path(path, &expected_path) {
                    "unexpected_path"
                } else if meta.len() != module.size_bytes {
                    "size_mismatch"
                } else {
                    match sha256_file(path) {
                        Err(_) => "unreadable",
                        Ok(digest) => {
                            let hash_ok = digest == module.sha256;
                            actual_sha256 = Some(digest);
                            if hash_ok {
                                "ok"
                            } else {
                                "hash_mismatch"
                            }
                        }
                    }
                }
            }
        }
    };
    LoadedModule {
        role: role.to_string(),
        basename: basename.to_string(),
        path: path.to_string_lossy().into_owned(),
        expected_sha256: module.sha256.clone(),
        expected_size: module.size_bytes,
        actual_sha256,
        actual_size,
        status,
    }
}

fn loaded_reason(status: &'static str) -> &'static str {
    match status {
        "ok" => "ok",
        "deleted" => "loaded_module_deleted",
        "missing" => "loaded_module_missing",
        "not_regular" => "loaded_module_not_regular",
        "unexpected_path" => "loaded_module_unexpected_path",
        "size_mismatch" => "loaded_module_size_mismatch",
        "unreadable" => "loaded_module_unreadable",
        "hash_mismatch" => "loaded_module_hash_mismatch",
        _ => "loaded_module_rejected",
    }
}

/// Evaluate the process executable and mapped wrapper/major modules against
/// the manifest. Pure over provided paths so it is testable off Linux.
pub fn evaluate_loaded(
    manifest: &LinuxManifest,
    root: &Path,
    exe_path: &Path,
    map_paths: &[PathBuf],
) -> (Vec<LoadedModule>, Vec<String>, &'static str) {
    let mut loaded = Vec::new();
    let mut mismatched = Vec::new();
    let mut first_reason: Option<&'static str> = None;
    let exe = check_loaded_file("launcher", "qq", exe_path, manifest, root);
    if exe.status != "ok" {
        mismatched.push("launcher".to_string());
        first_reason = Some(loaded_reason(exe.status));
    }
    loaded.push(exe);

    for basename in ["wrapper.node", "major.node"] {
        let Some(role) = expected_role_for_basename(manifest, basename) else {
            continue;
        };
        let mut paths: Vec<&PathBuf> = map_paths
            .iter()
            .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some(basename))
            .collect();
        paths.sort();
        paths.dedup();
        if paths.is_empty() {
            let module = manifest
                .modules
                .iter()
                .find(|module| module.role == role)
                .expect("manifest validation requires role");
            loaded.push(LoadedModule {
                role: role.to_string(),
                basename: basename.to_string(),
                path: String::new(),
                expected_sha256: module.sha256.clone(),
                expected_size: module.size_bytes,
                actual_sha256: None,
                actual_size: None,
                status: "missing",
            });
            mismatched.push(role.to_string());
            if first_reason.is_none() {
                first_reason = Some("loaded_module_missing");
            }
            continue;
        }
        let mut all_ok = true;
        for path in paths {
            let entry = check_loaded_file(role, basename, path, manifest, root);
            if entry.status != "ok" {
                all_ok = false;
                mismatched.push(role.to_string());
                if first_reason.is_none() {
                    first_reason = Some(loaded_reason(entry.status));
                }
            }
            loaded.push(entry);
        }
        let _ = all_ok;
    }
    let reason = if mismatched.is_empty() {
        "ok"
    } else {
        first_reason.unwrap_or("loaded_module_rejected")
    };
    (loaded, mismatched, reason)
}

#[cfg(unix)]
pub fn inspect_process(
    pid: u32,
    root: &Path,
    manifest: &LinuxManifest,
) -> Result<InspectionReport, String> {
    if pid == 0 {
        return Err("pid must be positive".into());
    }
    let proc_dir = PathBuf::from("/proc").join(pid.to_string());
    let maps = fs::read_to_string(proc_dir.join("maps"))
        .map_err(|_| format!("cannot read /proc/{pid}/maps (process missing or permission denied)"))?;
    let stat_text = fs::read_to_string(proc_dir.join("stat"))
        .map_err(|_| format!("cannot read /proc/{pid}/stat"))?;
    let status_text = fs::read_to_string(proc_dir.join("status")).unwrap_or_default();
    let cmdline_bytes = fs::read(proc_dir.join("cmdline")).unwrap_or_default();
    let proc_stat_text = fs::read_to_string("/proc/stat").unwrap_or_default();
    let exe = fs::read_link(proc_dir.join("exe"))
        .ok()
        .map(|path| path.to_string_lossy().into_owned());
    let exe_path = exe
        .as_deref()
        .map(|text| PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(text)));

    let parsed_stat = parse_proc_stat(&stat_text);
    let boot_time_unix_s = parse_boot_time(&proc_stat_text);
    let clock_ticks_per_s = ticks_per_second();
    let start_ticks_since_boot = parsed_stat.as_ref().and_then(|stat| stat.starttime_ticks);
    let start_time_unix_ms = match (boot_time_unix_s, start_ticks_since_boot) {
        (Some(boot), Some(ticks)) => {
            Some(boot.saturating_mul(1000).saturating_add(ticks.saturating_mul(1000) / clock_ticks_per_s))
        }
        _ => None,
    };
    let process_generation = start_time_unix_ms.map(|ms| format!("{pid}@{ms}"));
    let identity = ProcessIdentity {
        pid,
        comm: parsed_stat
            .as_ref()
            .map(|stat| stat.comm.clone())
            .unwrap_or_default(),
        state: parsed_stat
            .as_ref()
            .map(|stat| stat.state.clone())
            .unwrap_or_default(),
        ppid: parsed_stat.as_ref().and_then(|stat| stat.ppid),
        uid: parse_status_uid(&status_text),
        start_ticks_since_boot,
        boot_time_unix_s,
        clock_ticks_per_s,
        start_time_unix_ms,
        started_at_utc: start_time_unix_ms.map(format_utc_ms),
        process_generation,
        exe,
        cmdline: parse_cmdline(&cmdline_bytes),
    };

    let root_admission = crate::manifest::verify_root(manifest, root);
    let map_paths = parse_maps_paths(&maps);
    let (loaded, mismatched, loaded_reason) = match exe_path.as_ref() {
        Some(path) => evaluate_loaded(manifest, root, path, &map_paths),
        None => {
            let (entries, mut mismatched, _) = evaluate_loaded(
                manifest,
                root,
                Path::new("/nonexistent-caligo-exe"),
                &map_paths,
            );
            let loaded: Vec<LoadedModule> = entries
                .into_iter()
                .filter(|entry| entry.role != "launcher")
                .collect();
            if !mismatched.contains(&"launcher".to_string()) {
                mismatched.push("launcher".to_string());
            }
            (loaded, mismatched, "exe_unavailable")
        }
    };
    let (allowed, reason, mismatched) = if !root_admission.allowed {
        let reason = if root_admission.reason.starts_with("root_") {
            root_admission.reason.to_string()
        } else {
            format!("root_{}", root_admission.reason)
        };
        (false, reason, root_admission.mismatched_roles.clone())
    } else if !mismatched.is_empty() {
        (false, loaded_reason.to_string(), mismatched)
    } else {
        (true, "ok".to_string(), Vec::new())
    };
    Ok(InspectionReport {
        baseline_id: manifest.baseline_id.clone(),
        platform: manifest.platform.clone(),
        root: root.to_string_lossy().into_owned(),
        pid,
        identity,
        root_admission,
        loaded,
        allowed,
        reason,
        mismatched,
    })
}

#[cfg(not(unix))]
pub fn inspect_process(
    _pid: u32,
    _root: &Path,
    _manifest: &LinuxManifest,
) -> Result<InspectionReport, String> {
    Err("process inspection requires Linux /proc".into())
}

/// Convenience for tests/CLI: summarized module check vector.
pub fn admission_checks(report: &AdmissionReport) -> &[ModuleCheck] {
    &report.modules
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{LinuxManifest, LinuxModule, LinuxPolicy, LinuxQq};
    use std::fs;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caligo-linux-inspect-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(root: &Path, rel: &str, bytes: &[u8]) -> (PathBuf, String, u64) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        (
            path,
            sha256_file(&root.join(rel)).unwrap(),
            u64::try_from(bytes.len()).unwrap(),
        )
    }

    fn synthetic_manifest(root: &Path, exe: &(PathBuf, String, u64), wrapper: &(PathBuf, String, u64), major: &(PathBuf, String, u64), asar: &(PathBuf, String, u64)) -> LinuxManifest {
        let _ = root;
        LinuxManifest {
            schema_note: None,
            schema_version: 1,
            baseline_id: "qq-linux-test".into(),
            platform: "linux-x64".into(),
            qq: LinuxQq {
                package_version: "1.0".into(),
                deb_name: "qq.deb".into(),
                deb_sha256: "a".repeat(64),
                root: "/opt/QQ".into(),
            },
            modules: vec![
                LinuxModule { role: "launcher".into(), path: "qq".into(), sha256: exe.1.clone(), size_bytes: exe.2, hash_checked: true },
                LinuxModule { role: "session-shell-wrapper".into(), path: "resources/app/wrapper.node".into(), sha256: wrapper.1.clone(), size_bytes: wrapper.2, hash_checked: true },
                LinuxModule { role: "business-js-native".into(), path: "resources/app/major.node".into(), sha256: major.1.clone(), size_bytes: major.2, hash_checked: true },
                LinuxModule { role: "app-bundle".into(), path: "resources/app/application.asar".into(), sha256: asar.1.clone(), size_bytes: asar.2, hash_checked: true },
            ],
            policy: LinuxPolicy {
                on_mismatch: "reject_before_native_call".into(),
                auto_multi_version: false,
                recognition: "exact-file-sha256".into(),
                address_offsets_are_identity: Some(false),
                notes: None,
            },
        }
    }

    #[test]
    fn proc_stat_parses_comm_with_spaces_and_starttime() {
        let mut fields = vec!["S".to_string(), "1234".to_string()];
        while fields.len() < 20 {
            fields.push("0".to_string());
        }
        fields[19] = "987654".to_string();
        let stat = format!("4242 (qq (test) name) {} 999 999\n", fields.join(" "));
        let parsed = parse_proc_stat(&stat).unwrap();
        assert_eq!(parsed.comm, "qq (test) name");
        assert_eq!(parsed.state, "S");
        assert_eq!(parsed.ppid, Some(1234));
        assert_eq!(parsed.starttime_ticks, Some(987654));
    }

    #[test]
    fn maps_and_status_and_cmdline_parsers_are_bounded() {
        let maps = "7f00-7f01 r-xp 00000000 08:01 123 /opt/QQ/qq\n\
                    7f02-7f03 r-xp 00000000 08:01 124 /opt/QQ/resources/app/wrapper.node\n\
                    7f04-7f05 rw-p 00000000 00:00 0 [heap]\n\
                    7f06-7f07 r--p 00000000 08:01 125 /tmp/with\\040space.node\n";
        let paths = parse_maps_paths(maps);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/opt/QQ/qq"),
                PathBuf::from("/opt/QQ/resources/app/wrapper.node"),
                PathBuf::from("/tmp/with space.node"),
            ]
        );
        assert_eq!(
            parse_status_uid("Name:\tqq\nUid:\t1000\t1000\t1000\t1000\n"),
            Some(1000)
        );
        let args = parse_cmdline(b"/opt/QQ/qq\0--no-sandbox\0\0");
        assert_eq!(args, vec!["/opt/QQ/qq".to_string(), "--no-sandbox".to_string()]);
        assert_eq!(parse_boot_time("cpu  1 2\nbtime 1798780000\n"), Some(1_798_780_000));
    }

    #[test]
    fn utc_format_matches_fixed_epochs() {
        assert_eq!(format_utc_ms(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_ms(1_798_780_000_000), "2027-01-01T05:06:40Z");
    }

    #[test]
    fn evaluate_loaded_admits_exact_and_rejects_path_hash_and_missing() {
        let root = temp_root("loaded");
        let exe = write_file(&root, "qq", b"launcher");
        let wrapper = write_file(&root, "resources/app/wrapper.node", b"wrapper-bytes");
        let major = write_file(&root, "resources/app/major.node", b"major-bytes");
        let asar = write_file(&root, "resources/app/application.asar", b"asar-bytes");
        let manifest = synthetic_manifest(&root, &exe, &wrapper, &major, &asar);

        let (loaded, mismatched, reason) =
            evaluate_loaded(&manifest, &root, &exe.0, &[exe.0.clone(), wrapper.0.clone(), major.0.clone()]);
        assert_eq!(reason, "ok");
        assert!(mismatched.is_empty());
        assert_eq!(loaded.len(), 3);
        assert!(loaded.iter().all(|entry| entry.status == "ok"));

        // Missing wrapper mapping is rejected before any native call.
        let (_, mismatched, reason) = evaluate_loaded(&manifest, &root, &exe.0, &[exe.0.clone(), major.0.clone()]);
        assert_eq!(reason, "loaded_module_missing");
        assert!(mismatched.contains(&"session-shell-wrapper".to_string()));

        // Unexpected second wrapper path (e.g. an injected foreign module).
        let foreign = write_file(&root, "foreign/wrapper.node", b"wrapper-bytes");
        let (_, mismatched, reason) = evaluate_loaded(
            &manifest,
            &root,
            &exe.0,
            &[exe.0.clone(), wrapper.0.clone(), major.0.clone(), foreign.0.clone()],
        );
        assert_eq!(reason, "loaded_module_unexpected_path");
        assert!(mismatched.contains(&"session-shell-wrapper".to_string()));

        // Tampered mapped wrapper bytes -> hash mismatch.
        fs::write(&wrapper.0, b"Xrapper-bytes").unwrap();
        let (_, mismatched, reason) =
            evaluate_loaded(&manifest, &root, &exe.0, &[exe.0.clone(), wrapper.0.clone(), major.0.clone()]);
        assert_eq!(reason, "loaded_module_hash_mismatch");
        assert!(mismatched.contains(&"session-shell-wrapper".to_string()));

        // Deleted executable path is never admitted.
        let deleted = PathBuf::from(format!("{} (deleted)", exe.0.display()));
        let (_, mismatched, reason) =
            evaluate_loaded(&manifest, &root, &deleted, &[exe.0.clone(), wrapper.0.clone(), major.0.clone()]);
        assert_eq!(reason, "loaded_module_deleted");
        assert!(mismatched.contains(&"launcher".to_string()));

        let _ = fs::remove_dir_all(&root);
    }
}
