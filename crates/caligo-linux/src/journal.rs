//! Append-only login lifecycle ledger for the Linux P2 control plane.
//!
//! This is deliberately not the Windows message/send request ledger. P2 has
//! no send path, so it cannot create or swallow an unknown send request. The
//! file records only bounded fixed labels and revision numbers: never QR
//! payloads, login identity documents, nicknames, chat text or credentials.

use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const JOURNAL_DIR: &str = "journal";
pub const JOURNAL_FILE: &str = "login-events.jsonl";

#[derive(Serialize)]
struct Entry<'a> {
    ts_unix_ms: u64,
    account: &'a str,
    event: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched: Option<bool>,
}

pub struct Journal {
    path: PathBuf,
    file: File,
}

impl Journal {
    pub fn open(root: &Path, account: &str) -> io::Result<Self> {
        let dir = root.join(JOURNAL_DIR);
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        let path = dir.join(JOURNAL_FILE);
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        let journal = Self { path, file };
        journal.write(Entry {
            ts_unix_ms: unix_ms_now(),
            account,
            event: "open",
            phase: None,
            detail: None,
            revision: None,
            count: None,
            matched: None,
        })?;
        Ok(journal)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn phase(
        &self,
        account: &str,
        event: &str,
        phase: &str,
        detail: Option<&str>,
        revision: Option<u64>,
    ) -> io::Result<()> {
        self.write(Entry {
            ts_unix_ms: unix_ms_now(),
            account,
            event,
            phase: Some(phase),
            detail,
            revision,
            count: None,
            matched: None,
        })
    }

    pub fn inventory(
        &self,
        account: &str,
        event: &str,
        count: u32,
        matched: bool,
    ) -> io::Result<()> {
        self.write(Entry {
            ts_unix_ms: unix_ms_now(),
            account,
            event,
            phase: None,
            detail: None,
            revision: None,
            count: Some(count),
            matched: Some(matched),
        })
    }

    pub fn event(&self, account: &str, event: &str) -> io::Result<()> {
        self.write(Entry {
            ts_unix_ms: unix_ms_now(),
            account,
            event,
            phase: None,
            detail: None,
            revision: None,
            count: None,
            matched: None,
        })
    }

    fn write(&self, entry: Entry<'_>) -> io::Result<()> {
        let mut line = serde_json::to_vec(&entry).map_err(io::Error::other)?;
        line.push(b'\n');
        let mut file = &self.file;
        file.write_all(&line)?;
        file.flush()?;
        file.sync_data()
    }
}

pub fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caligo-linux-journal-{name}-{}-{}",
            std::process::id(),
            unix_ms_now()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn journal_appends_fixed_labels_and_preserves_prefix_across_reopen() {
        let root = temp_root("append");
        {
            let journal = Journal::open(&root, "1694717255").unwrap();
            journal.event("1694717255", "manager_start").unwrap();
            journal
                .phase(
                    "1694717255",
                    "login_state",
                    "waiting_qr",
                    None,
                    Some(2),
                )
                .unwrap();
            journal
                .inventory("1694717255", "saved_login_observed", 1, true)
                .unwrap();
        }
        let path = root.join(JOURNAL_DIR).join(JOURNAL_FILE);
        let prefix = fs::read(&path).unwrap();
        {
            let journal = Journal::open(&root, "1694717255").unwrap();
            journal.event("1694717255", "manager_stop").unwrap();
        }
        let full = fs::read_to_string(&path).unwrap();
        assert!(full.as_bytes().starts_with(&prefix));
        assert!(full.contains("\"event\":\"login_state\""));
        assert!(full.contains("\"phase\":\"waiting_qr\""));
        assert!(full.contains("\"event\":\"manager_stop\""));
        assert!(!full.contains("qr_png_base64"));
        assert!(!full.contains("iVBORw0KGgo"));
        assert!(!full.contains("management.token"));
        assert!(!full.contains("nickname"));
        let lines: Vec<_> = full.lines().collect();
        assert!(lines.len() >= 4);
        for line in lines {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(value["account"], "1694717255");
            assert!(value.get("phase").is_none() || value["phase"].is_string());
        }
        let _ = fs::remove_dir_all(&root);
    }
}
