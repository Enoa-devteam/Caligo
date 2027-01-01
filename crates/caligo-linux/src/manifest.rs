//! Fixed Linux QQNT manifest and native-admission evaluation (issue #43 P3).
//!
//! Unknown or mismatched builds are rejected before any Caligo native call:
//! the pinned manifest records exact file SHA-256 values and sizes, and both
//! the in-QQ agent and the standalone inspection tools evaluate the same data.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path};

pub const DEFAULT_QQ_ROOT: &str = "/opt/QQ";
pub const MANIFEST_PATH: &str = "/opt/caligo/linux-qq-manifest.json";

/// Embedded pinned manifest for Linux QQNT 3.2.36-55723.
pub const PINNED_MANIFEST_JSON: &str =
    include_str!("../../../docs/contracts/linux-qq-3.2.36-55723.manifest.json");

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_MODULES: usize = 32;
const MAX_MODULE_SIZE: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxQq {
    pub package_version: String,
    pub deb_name: String,
    pub deb_sha256: String,
    pub root: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxModule {
    pub role: String,
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default = "default_true")]
    pub hash_checked: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxPolicy {
    pub on_mismatch: String,
    pub auto_multi_version: bool,
    pub recognition: String,
    #[serde(default)]
    pub address_offsets_are_identity: Option<bool>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxManifest {
    #[serde(rename = "$schema_note", default)]
    pub schema_note: Option<String>,
    pub schema_version: u32,
    pub baseline_id: String,
    pub platform: String,
    pub qq: LinuxQq,
    pub modules: Vec<LinuxModule>,
    pub policy: LinuxPolicy,
}

fn valid_label(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn valid_sha256_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn valid_relative_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 256 || path.contains('\\') || path.contains('\0') {
        return false;
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return false;
    }
    let mut components = 0usize;
    for component in candidate.components() {
        match component {
            Component::Normal(_) => components += 1,
            _ => return false,
        }
    }
    components > 0
}

impl LinuxManifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.is_empty() || bytes.len() > MAX_MANIFEST_BYTES {
            return Err("manifest_size");
        }
        let manifest: Self = serde_json::from_slice(bytes).map_err(|_| "manifest_json")?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != 1 {
            return Err("manifest_schema_version");
        }
        if !valid_label(&self.baseline_id, 64) {
            return Err("manifest_baseline_id");
        }
        if self.platform != "linux-x64" {
            return Err("manifest_platform");
        }
        if !valid_label(&self.qq.package_version, 64)
            || !valid_label(&self.qq.deb_name, 128)
            || !valid_sha256_hex(&self.qq.deb_sha256)
            || !self.qq.root.starts_with('/')
            || self.qq.root.len() > 256
        {
            return Err("manifest_qq");
        }
        if self.policy.on_mismatch != "reject_before_native_call"
            || self.policy.auto_multi_version
            || self.policy.recognition != "exact-file-sha256"
        {
            return Err("manifest_policy");
        }
        if self.modules.is_empty() || self.modules.len() > MAX_MODULES {
            return Err("manifest_modules");
        }
        let mut paths = Vec::with_capacity(self.modules.len());
        let mut roles = Vec::with_capacity(self.modules.len());
        for module in &self.modules {
            if !valid_label(&module.role, 48) || !valid_relative_path(&module.path) {
                return Err("manifest_module_shape");
            }
            if !valid_sha256_hex(&module.sha256)
                || module.size_bytes == 0
                || module.size_bytes > MAX_MODULE_SIZE
            {
                return Err("manifest_module_hash");
            }
            if paths.contains(&module.path.as_str()) || roles.contains(&module.role.as_str()) {
                return Err("manifest_module_duplicate");
            }
            paths.push(module.path.as_str());
            roles.push(module.role.as_str());
        }
        for required in ["launcher", "session-shell-wrapper", "business-js-native", "app-bundle"] {
            if !self.modules.iter().any(|module| module.role == required) {
                return Err("manifest_required_module");
            }
        }
        Ok(())
    }

    pub fn baseline_id(&self) -> &str {
        &self.baseline_id
    }
}

pub fn pinned() -> LinuxManifest {
    LinuxManifest::parse(PINNED_MANIFEST_JSON.as_bytes()).expect("pinned Linux manifest is valid")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModuleCheck {
    pub role: String,
    pub path: String,
    pub expected_sha256: String,
    pub expected_size: u64,
    pub actual_sha256: Option<String>,
    pub actual_size: Option<u64>,
    pub status: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdmissionReport {
    pub baseline_id: String,
    pub platform: String,
    pub root: String,
    pub allowed: bool,
    pub reason: &'static str,
    pub mismatched_roles: Vec<String>,
    pub modules: Vec<ModuleCheck>,
}

pub fn sha256_reader(reader: &mut impl Read) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    let digest = hasher.finalize();
    let mut text = String::with_capacity(64);
    for byte in digest {
        text.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        text.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
    }
    Ok(text)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    sha256_reader(&mut file)
}

pub fn verify_root(manifest: &LinuxManifest, root: &Path) -> AdmissionReport {
    let root_text = root.to_string_lossy().into_owned();
    let mut modules = Vec::with_capacity(manifest.modules.len());
    let mut mismatched_roles = Vec::new();
    let mut first_reason: Option<&'static str> = None;

    let root_usable = match fs::symlink_metadata(root) {
        Ok(meta) => meta.file_type().is_dir() && !meta.file_type().is_symlink(),
        Err(_) => false,
    };
    if !root_usable {
        for module in &manifest.modules {
            modules.push(ModuleCheck {
                role: module.role.clone(),
                path: module.path.clone(),
                expected_sha256: module.sha256.clone(),
                expected_size: module.size_bytes,
                actual_sha256: None,
                actual_size: None,
                status: "missing",
            });
            mismatched_roles.push(module.role.clone());
        }
        return AdmissionReport {
            baseline_id: manifest.baseline_id.clone(),
            platform: manifest.platform.clone(),
            root: root_text,
            allowed: false,
            reason: "root_unavailable",
            mismatched_roles,
            modules,
        };
    }

    for module in &manifest.modules {
        let path = root.join(&module.path);
        let mut actual_sha256 = None;
        let mut actual_size = None;
        let status = match fs::symlink_metadata(&path) {
            Err(_) => "missing",
            Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
                "not_regular"
            }
            Ok(meta) => {
                actual_size = Some(meta.len());
                match sha256_file(&path) {
                    Err(_) => "unreadable",
                    Ok(digest) => {
                        let hash_ok = digest == module.sha256;
                        actual_sha256 = Some(digest);
                        if meta.len() != module.size_bytes {
                            "size_mismatch"
                        } else if !hash_ok {
                            "hash_mismatch"
                        } else {
                            "ok"
                        }
                    }
                }
            }
        };
        if status != "ok" {
            mismatched_roles.push(module.role.clone());
            let reason = match status {
                "missing" => "module_missing",
                "not_regular" => "module_not_regular",
                "unreadable" => "module_unreadable",
                "size_mismatch" => "module_size_mismatch",
                "hash_mismatch" => "module_hash_mismatch",
                other => {
                    let _ = other;
                    "module_rejected"
                }
            };
            if first_reason.is_none() {
                first_reason = Some(reason);
            }
        }
        modules.push(ModuleCheck {
            role: module.role.clone(),
            path: module.path.clone(),
            expected_sha256: module.sha256.clone(),
            expected_size: module.size_bytes,
            actual_sha256,
            actual_size,
            status,
        });
    }

    let allowed = mismatched_roles.is_empty();
    AdmissionReport {
        baseline_id: manifest.baseline_id.clone(),
        platform: manifest.platform.clone(),
        root: root_text,
        allowed,
        reason: if allowed { "ok" } else { first_reason.unwrap_or("module_rejected") },
        mismatched_roles,
        modules,
    }
}

/// Agent-reported admission summary carried in the authenticated hello.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentAdmission {
    pub baseline_id: String,
    pub ok: bool,
    pub reason: String,
    pub files_checked: u32,
    #[serde(default)]
    pub mismatch_roles: Vec<String>,
}

impl AgentAdmission {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_label(&self.baseline_id, 64) {
            return Err("invalid admission baseline");
        }
        if !valid_label(&self.reason, 48) {
            return Err("invalid admission reason");
        }
        if self.files_checked > MAX_MODULES as u32 {
            return Err("invalid admission file count");
        }
        if self.mismatch_roles.len() > 16
            || self.mismatch_roles.iter().any(|role| !valid_label(role, 48))
        {
            return Err("invalid admission mismatch roles");
        }
        if self.ok && (self.reason != "ok" || !self.mismatch_roles.is_empty()) {
            return Err("inconsistent admission summary");
        }
        Ok(())
    }

    pub fn trusted_for_pinned(&self) -> bool {
        self.validate().is_ok()
            && self.ok
            && self.baseline_id == pinned().baseline_id
            && self.reason == "ok"
            && self.mismatch_roles.is_empty()
    }
}

pub fn write_report(report: &impl Serialize) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(report).map_err(std::io::Error::other)?;
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.write_all(b"\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caligo-linux-manifest-{tag}-{}-{}",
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

    fn synthetic_manifest(modules: Vec<( &str, &str, &str, u64)>) -> LinuxManifest {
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
            modules: modules
                .into_iter()
                .map(|(role, path, sha256, size_bytes)| LinuxModule {
                    role: role.into(),
                    path: path.into(),
                    sha256: sha256.into(),
                    size_bytes,
                    hash_checked: true,
                })
                .collect(),
            policy: LinuxPolicy {
                on_mismatch: "reject_before_native_call".into(),
                auto_multi_version: false,
                recognition: "exact-file-sha256".into(),
                address_offsets_are_identity: Some(false),
                notes: None,
            },
        }
    }

    fn write_module(root: &Path, rel: &str, bytes: &[u8]) -> (String, u64) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        (
            sha256_file(&path).unwrap(),
            u64::try_from(bytes.len()).unwrap(),
        )
    }

    #[test]
    fn pinned_manifest_matches_linux_qq_3_2_36_55723() {
        let manifest = pinned();
        assert_eq!(manifest.baseline_id, "qq-linux-3.2.36-55723");
        assert_eq!(manifest.platform, "linux-x64");
        assert_eq!(manifest.qq.package_version, "3.2.36-55723");
        assert_eq!(manifest.modules.len(), 7);
        let wrapper = manifest
            .modules
            .iter()
            .find(|module| module.role == "session-shell-wrapper")
            .unwrap();
        assert_eq!(
            wrapper.sha256,
            "5a8a031ed53f591c7a4a9f5adc52f6cc5eff70f3d5dea83e94f30da9c8789513"
        );
        assert_eq!(wrapper.size_bytes, 153_615_760);
        assert_eq!(manifest.policy.on_mismatch, "reject_before_native_call");
    }

    #[test]
    fn manifest_validation_rejects_unknown_shape_and_duplicates() {
        let base = synthetic_manifest(vec![
            ("launcher", "qq", &"a".repeat(64), 1),
            ("session-shell-wrapper", "resources/app/wrapper.node", &"b".repeat(64), 1),
            ("business-js-native", "resources/app/major.node", &"c".repeat(64), 1),
            ("app-bundle", "resources/app/application.asar", &"d".repeat(64), 1),
        ]);
        base.validate().unwrap();

        let mut bad = base.clone();
        bad.platform = "windows-x64".into();
        assert_eq!(bad.validate(), Err("manifest_platform"));

        let mut bad = base.clone();
        bad.policy.on_mismatch = "warn".into();
        assert_eq!(bad.validate(), Err("manifest_policy"));

        let mut bad = base.clone();
        bad.modules[1].path = "../wrapper.node".into();
        assert_eq!(bad.validate(), Err("manifest_module_shape"));

        let mut bad = base.clone();
        bad.modules[1].path = base.modules[0].path.clone();
        assert_eq!(bad.validate(), Err("manifest_module_duplicate"));

        let mut bad = base.clone();
        bad.modules.retain(|module| module.role != "session-shell-wrapper");
        assert_eq!(bad.validate(), Err("manifest_required_module"));

        let mut bad = base;
        bad.modules[0].sha256 = "A".repeat(64);
        assert_eq!(bad.validate(), Err("manifest_module_hash"));
    }

    #[test]
    fn verify_root_admits_exact_tree_and_rejects_each_mismatch() {
        let root = temp_root("verify");
        let a = write_module(&root, "qq", b"launcher-bytes");
        let b = write_module(&root, "resources/app/wrapper.node", b"wrapper-bytes");
        let c = write_module(&root, "resources/app/major.node", b"major-bytes");
        let d = write_module(&root, "resources/app/application.asar", b"asar-bytes");
        let manifest = synthetic_manifest(vec![
            ("launcher", "qq", &a.0, a.1),
            ("session-shell-wrapper", "resources/app/wrapper.node", &b.0, b.1),
            ("business-js-native", "resources/app/major.node", &c.0, c.1),
            ("app-bundle", "resources/app/application.asar", &d.0, d.1),
        ]);

        let ok = verify_root(&manifest, &root);
        assert!(ok.allowed);
        assert_eq!(ok.reason, "ok");
        assert!(ok.mismatched_roles.is_empty());
        assert_eq!(ok.modules.len(), 4);
        assert!(ok.modules.iter().all(|module| module.status == "ok"));

        // Same size, different bytes -> hash mismatch.
        fs::write(root.join("resources/app/wrapper.node"), b"Xrapper-bytes").unwrap();
        let bad = verify_root(&manifest, &root);
        assert!(!bad.allowed);
        assert_eq!(bad.reason, "module_hash_mismatch");
        assert_eq!(bad.mismatched_roles, vec!["session-shell-wrapper".to_string()]);
        assert_eq!(bad.modules[1].status, "hash_mismatch");

        // Missing file is reported distinctly.
        fs::remove_file(root.join("resources/app/application.asar")).unwrap();
        let missing = verify_root(&manifest, &root);
        assert!(!missing.allowed);
        assert_eq!(missing.reason, "module_hash_mismatch");
        assert!(missing.mismatched_roles.contains(&"app-bundle".to_string()));

        // Symlinked module is never accepted as a regular file.
        let root2 = temp_root("symlink");
        let real = root2.join("real-node");
        fs::write(&real, b"wrapper-bytes").unwrap();
        fs::create_dir_all(root2.join("resources/app")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real, root2.join("resources/app/wrapper.node")).unwrap();
        }
        #[cfg(not(unix))]
        {
            fs::copy(&real, root2.join("resources/app/wrapper.node")).unwrap();
        }
        #[cfg(unix)]
        {
            let report = verify_root(&manifest, &root2);
            let check = report
                .modules
                .iter()
                .find(|module| module.role == "session-shell-wrapper")
                .unwrap();
            assert_eq!(check.status, "not_regular");
        }
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&root2);
    }

    #[test]
    fn agent_admission_trust_requires_pinned_baseline_and_ok_shape() {
        let mut admission = AgentAdmission {
            baseline_id: "qq-linux-3.2.36-55723".into(),
            ok: true,
            reason: "ok".into(),
            files_checked: 7,
            mismatch_roles: vec![],
        };
        assert!(admission.validate().is_ok());
        assert!(admission.trusted_for_pinned());

        admission.ok = false;
        admission.reason = "module_hash_mismatch".into();
        admission.mismatch_roles = vec!["session-shell-wrapper".into()];
        assert!(admission.validate().is_ok());
        assert!(!admission.trusted_for_pinned());

        let mut wrong_baseline = AgentAdmission {
            baseline_id: "qq-linux-other".into(),
            ok: true,
            reason: "ok".into(),
            files_checked: 7,
            mismatch_roles: vec![],
        };
        assert!(!wrong_baseline.trusted_for_pinned());

        wrong_baseline.ok = true;
        wrong_baseline.mismatch_roles = vec!["launcher".into()];
        assert_eq!(wrong_baseline.validate(), Err("inconsistent admission summary"));
    }
}
