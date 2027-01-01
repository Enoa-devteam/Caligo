//! Private Linux login-control configuration, credentials and atomic files.
//!
//! One container observes one official Linux QQ login window. The expected
//! account is stored separately from the Windows multi-account manager schema
//! so this minimal Linux surface cannot mutate or weaken the named-pipe
//! contract. Secrets and the QR image never enter this file.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const CONFIG_FILE: &str = "config.json";
pub const MANAGEMENT_TOKEN_FILE: &str = "management.token";
pub const AGENT_TOKEN_FILE: &str = "agent.token";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxConfig {
    pub version: u32,
    pub account: String,
}

impl LinuxConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1 {
            return Err("config version must be 1");
        }
        if !valid_account(&self.account) {
            return Err("account must be a positive decimal QQ uin");
        }
        Ok(())
    }
}

pub fn valid_account(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 20
        && bytes[0] != b'0'
        && bytes.iter().all(u8::is_ascii_digit)
}

fn unix_error(message: &str) -> String {
    message.to_string()
}

pub fn prepare_root(root: &Path) -> Result<(), String> {
    if !root.is_absolute() {
        return Err(unix_error("root must be absolute"));
    }
    fs::create_dir_all(root).map_err(|_| unix_error("cannot create private root"))?;
    let metadata =
        fs::symlink_metadata(root).map_err(|_| unix_error("cannot inspect private root"))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(unix_error("private root must be a real directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = metadata.permissions();
        if permissions.mode() & 0o777 != 0o700 {
            permissions.set_mode(0o700);
            fs::set_permissions(root, permissions)
                .map_err(|_| unix_error("private root must be mode 0700"))?;
        }
    }
    Ok(())
}

fn check_private_file(path: &Path) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path).map_err(|_| unix_error("private file unavailable"))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(unix_error("private file must be a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(unix_error("private file permissions are too open"));
        }
    }
    Ok(metadata)
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|_| unix_error("cannot open private file"))?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unix_error("cannot read private file"))?;
    if bytes.len() > limit {
        return Err(unix_error("private file is too large"));
    }
    Ok(bytes)
}

fn create_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|_| unix_error("cannot create private file"))?;
    file.write_all(bytes)
        .map_err(|_| unix_error("cannot write private file"))?;
    file.sync_all()
        .map_err(|_| unix_error("cannot sync private file"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|_| unix_error("cannot set private file mode"))?;
    }
    Ok(())
}

fn atomic_private_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| unix_error("private path has no parent"))?;
    fs::create_dir_all(parent).map_err(|_| unix_error("cannot create private parent"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
            .map_err(|_| unix_error("cannot secure private parent"))?;
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| unix_error("private file name invalid"))?;
    let temp = parent.join(format!(".{name}.tmp-{}", std::process::id()));
    let _ = fs::remove_file(&temp);
    create_private(&temp, bytes)?;
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(format!("atomic private replace failed: {error}"));
    }
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn parse_hex_token(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(unix_error("token must be 64 hex characters"));
    }
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| unix_error("token is not valid text"))
}

pub fn random_token() -> Result<String, String> {
    #[cfg(unix)]
    {
        let mut bytes = [0u8; 32];
        let mut file = File::open("/dev/urandom")
            .map_err(|_| unix_error("OS random source unavailable"))?;
        file.read_exact(&mut bytes)
            .map_err(|_| unix_error("OS random source read failed"))?;
        let mut token = String::with_capacity(64);
        for byte in bytes {
            token.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
            token.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
        }
        Ok(token)
    }
    #[cfg(not(unix))]
    {
        Err(unix_error("OS random source is only implemented for Linux"))
    }
}

pub fn config_path(root: &Path) -> PathBuf {
    root.join(CONFIG_FILE)
}

pub fn management_token_path(root: &Path) -> PathBuf {
    root.join(MANAGEMENT_TOKEN_FILE)
}

pub fn agent_token_path(root: &Path) -> PathBuf {
    root.join(AGENT_TOKEN_FILE)
}

pub fn load_config(root: &Path) -> Result<LinuxConfig, String> {
    prepare_root(root)?;
    let path = config_path(root);
    check_private_file(&path)?;
    let bytes = read_bounded(&path, 4096)?;
    let config: LinuxConfig = serde_json::from_slice(&bytes)
        .map_err(|_| unix_error("invalid Linux login config JSON"))?;
    config.validate()?;
    Ok(config)
}

pub fn save_config(root: &Path, config: &LinuxConfig) -> Result<LinuxConfig, String> {
    config.validate()?;
    prepare_root(root)?;
    let bytes = serde_json::to_vec_pretty(config)
        .map_err(|_| unix_error("config serialization failed"))?;
    atomic_private_write(&config_path(root), &bytes)?;
    let readback = load_config(root)?;
    if readback != *config {
        return Err(unix_error("config readback mismatch"));
    }
    Ok(readback)
}

/// Idempotent initializer used by container startup. It never overwrites a
/// different account configuration.
pub fn init_config(root: &Path, account: &str) -> Result<LinuxConfig, String> {
    if !valid_account(account) {
        return Err(unix_error("account must be a positive decimal QQ uin"));
    }
    prepare_root(root)?;
    let path = config_path(root);
    if path.try_exists().map_err(|_| unix_error("config path unavailable"))? {
        let existing = load_config(root)?;
        if existing.account != account {
            return Err(unix_error("existing config account differs; refusing overwrite"));
        }
        return Ok(existing);
    }
    save_config(
        root,
        &LinuxConfig {
            version: 1,
            account: account.to_string(),
        },
    )
}

pub fn read_management_token(root: &Path) -> Result<String, String> {
    prepare_root(root)?;
    let path = management_token_path(root);
    check_private_file(&path)?;
    parse_hex_token(&read_bounded(&path, 64)?)
}

pub fn management_token(root: &Path) -> Result<String, String> {
    prepare_root(root)?;
    let path = management_token_path(root);
    if path
        .try_exists()
        .map_err(|_| unix_error("management token path unavailable"))?
    {
        check_private_file(&path)?;
        let bytes = read_bounded(&path, 64)?;
        return parse_hex_token(&bytes);
    }
    let token = random_token()?;
    atomic_private_write(&path, token.as_bytes())?;
    check_private_file(&path)?;
    let readback = parse_hex_token(&read_bounded(&path, 64)?)?;
    if readback != token {
        return Err(unix_error("management token readback mismatch"));
    }
    Ok(readback)
}

/// Write the per-run agent IPC credential. It is regenerated on every manager
/// start and removed on shutdown; the agent reads it from the private volume.
pub fn write_agent_token(root: &Path) -> Result<String, String> {
    prepare_root(root)?;
    let token = random_token()?;
    atomic_private_write(&agent_token_path(root), token.as_bytes())?;
    check_private_file(&agent_token_path(root))?;
    Ok(token)
}

pub fn remove_agent_token(root: &Path) {
    let _ = fs::remove_file(agent_token_path(root));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caligo-linux-config-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn account_validation_is_bounded_decimal() {
        for good in ["10001", "1694717255", "12345678901234567890"] {
            assert!(valid_account(good), "{good}");
        }
        for bad in ["", "0", "0123", "-1", "123456789012345678901", "12a", " 12"] {
            assert!(!valid_account(bad), "{bad}");
        }
    }

    #[test]
    fn init_is_idempotent_and_refuses_silent_account_rewrite() {
        let root = temp_root("init");
        let config = init_config(&root, "1694717255").unwrap();
        assert_eq!(config.account, "1694717255");
        assert_eq!(init_config(&root, "1694717255").unwrap(), config);
        assert!(init_config(&root, "10001").is_err());
        assert_eq!(load_config(&root).unwrap().account, "1694717255");
        let raw = fs::read_to_string(config_path(&root)).unwrap();
        assert!(!raw.contains("qr"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_rejects_unknown_fields_and_open_permissions_on_unix() {
        let root = temp_root("strict");
        prepare_root(&root).unwrap();
        fs::write(
            config_path(&root),
            br#"{"version":1,"account":"10001","extra":true}"#,
        )
        .unwrap();
        assert!(load_config(&root).is_err());
        #[cfg(unix)]
        {
            fs::write(config_path(&root), br#"{"version":1,"account":"10001"}"#).unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(config_path(&root), fs::Permissions::from_mode(0o644)).unwrap();
            assert!(load_config(&root).is_err());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn management_token_is_persisted_private_and_64_hex() {
        let root = temp_root("token");
        let first = management_token(&root).unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(management_token(&root).unwrap(), first);
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(management_token_path(&root))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode, 0o600);
        let agent = write_agent_token(&root).unwrap();
        assert_ne!(agent, first);
        remove_agent_token(&root);
        assert!(!agent_token_path(&root).exists());
        let _ = fs::remove_dir_all(&root);
    }
}
