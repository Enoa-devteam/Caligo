//! Bounded file-backed upload resources.
//!
//! Upload and message send are separate phases: `upload_file` validates and
//! spools one bounded ordinary file with expiry metadata, and a later
//! `send_*_msg` may reference the returned id. The native QQ file upload
//! happens inside the pinned wrapper's `sendMsg`; this store only owns the
//! local resource lifetime and keeps raw paths out of OneBot responses.

use caligo_model::capability::{
    file_upload_id, positive_decimal, FileSendResource, FileUpload, FileUploadRequest,
    MAX_FILE_UPLOADS, MAX_FILE_UPLOAD_TOTAL_BYTES, FILE_UPLOAD_TTL_MS,
};
use sha2::{Digest, Sha256};
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::hash::{BuildHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};

struct Entry {
    resource: FileSendResource,
    size: usize,
}

#[derive(Default)]
pub struct FileUploadStore {
    entries: HashMap<String, Entry>,
    total_bytes: usize,
    counter: u64,
    root: Option<PathBuf>,
}

fn sha256(bytes: &[u8]) -> String {
    caligo_model::hex::hex_lower(Sha256::digest(bytes))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| "file upload spool write failed".to_string())?;
    file.write_all(bytes)
        .map_err(|_| "file upload spool write failed".to_string())?;
    Ok(())
}

impl FileUploadStore {
    pub fn insert(
        &mut self,
        account: &str,
        request: FileUploadRequest,
        work_root: &Path,
        now_ms: u64,
    ) -> Result<FileUpload, String> {
        if !positive_decimal(account) {
            return Err("invalid upload account".into());
        }
        if request.bytes.is_empty() || request.bytes.len() > caligo_model::file::MAX_SEND_BYTES {
            return Err("file size is outside the admitted bounds".into());
        }
        if !caligo_model::file::valid_name(&request.name)
            || !caligo_model::file::supported_format(&request.name)
        {
            return Err("invalid or unsupported file name".into());
        }
        let size = request.bytes.len();
        self.cleanup(now_ms);
        if self.entries.len() >= MAX_FILE_UPLOADS
            || self.total_bytes.saturating_add(size) > MAX_FILE_UPLOAD_TOTAL_BYTES
        {
            return Err("file upload capacity exhausted".into());
        }
        if self.root.is_none() {
            let unique = format!(
                "file-uploads-{}-{:x}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            );
            let root = work_root.join(unique);
            crate::account_manager::ensure_private_dir(&root)
                .map_err(|_| "file upload directory failed".to_string())?;
            self.root = Some(root);
        }
        let root = self.root.clone().ok_or("file upload directory missing")?;
        let sha = sha256(&request.bytes);
        let (upload_id, stem) = {
            let mut guard = 0u64;
            loop {
                guard = guard.checked_add(1).ok_or("upload id exhausted")?;
                if guard > 1024 {
                    return Err("upload id exhausted".into());
                }
                self.counter = self.counter.wrapping_add(1);
                let mut hasher = RandomState::new().build_hasher();
                account.hash(&mut hasher);
                sha.hash(&mut hasher);
                request.name.hash(&mut hasher);
                now_ms.hash(&mut hasher);
                self.counter.hash(&mut hasher);
                let h1 = hasher.finish();
                let stem = format!("{h1:016x}{:016x}", self.counter);
                let id = format!("caligo-file-upload:{account}:{stem}");
                if file_upload_id(&id) && !self.entries.contains_key(&id) {
                    break (id, stem);
                }
            }
        };
        let file_path = root.join(format!("{stem}.bin"));
        if let Err(error) = write_new(&file_path, &request.bytes) {
            let _ = std::fs::remove_file(&file_path);
            return Err(error);
        }
        let info = FileUpload {
            upload_id,
            name: request.name,
            size: size as u32,
            sha256: sha,
            created_at_unix_ms: now_ms,
            expires_at_unix_ms: now_ms.saturating_add(FILE_UPLOAD_TTL_MS),
        };
        let resource = FileSendResource {
            info: info.clone(),
            file_path: file_path.to_string_lossy().into_owned(),
        };
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.entries.insert(
            info.upload_id.clone(),
            Entry {
                resource,
                size,
            },
        );
        Ok(info)
    }

    pub fn resolve(
        &mut self,
        account: &str,
        upload_id: &str,
        now_ms: u64,
    ) -> Option<FileSendResource> {
        self.cleanup(now_ms);
        if !file_upload_id(upload_id)
            || !upload_id.starts_with(&format!("caligo-file-upload:{account}:"))
        {
            return None;
        }
        let entry = self.entries.get(upload_id)?;
        let metadata = std::fs::symlink_metadata(&entry.resource.file_path).ok()?;
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.len() as usize != entry.size
        {
            return None;
        }
        Some(entry.resource.clone())
    }

    pub fn delete(&mut self, account: &str, upload_id: &str, now_ms: u64) -> bool {
        self.cleanup(now_ms);
        if !upload_id.starts_with(&format!("caligo-file-upload:{account}:")) {
            return false;
        }
        self.remove(upload_id)
    }

    fn remove(&mut self, upload_id: &str) -> bool {
        let Some(entry) = self.entries.remove(upload_id) else {
            return false;
        };
        self.total_bytes = self.total_bytes.saturating_sub(entry.size);
        let _ = std::fs::remove_file(&entry.resource.file_path);
        true
    }

    fn cleanup(&mut self, now_ms: u64) {
        let expired = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.resource.info.expires_at_unix_ms <= now_ms)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in expired {
            self.remove(&id);
        }
    }
}

impl Drop for FileUploadStore {
    fn drop(&mut self) {
        if let Some(root) = self.root.take() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "caligo-file-upload-{label}-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn request() -> FileUploadRequest {
        FileUploadRequest {
            name: "probe.txt".into(),
            bytes: b"Caligo bounded file".to_vec(),
        }
    }

    #[test]
    fn upload_lifetime_is_bounded_file_backed_and_account_scoped() {
        let work = root("life");
        let mut store = FileUploadStore::default();
        let info = store.insert("10001", request(), &work, 1_000).unwrap();
        assert_eq!(info.name, "probe.txt");
        assert_eq!(info.size, 19);
        assert_eq!(info.expires_at_unix_ms, 1_000 + FILE_UPLOAD_TTL_MS);
        assert_eq!(info.sha256.len(), 64);
        let resource = store.resolve("10001", &info.upload_id, 1_001).unwrap();
        assert!(std::path::Path::new(&resource.file_path).is_file());
        assert_eq!(std::fs::read(&resource.file_path).unwrap(), request().bytes);
        assert!(store.resolve("20002", &info.upload_id, 1_001).is_none());
        assert!(store.delete("10001", &info.upload_id, 1_002));
        assert!(!std::path::Path::new(&resource.file_path).exists());
        assert!(store.resolve("10001", &info.upload_id, 1_002).is_none());

        let expired = store.insert("10001", request(), &work, 2_000).unwrap();
        let expired_resource = store.resolve("10001", &expired.upload_id, 2_001).unwrap();
        assert!(store
            .resolve("10001", &expired.upload_id, expired.expires_at_unix_ms)
            .is_none());
        assert!(!std::path::Path::new(&expired_resource.file_path).exists());
        drop(store);
        std::fs::remove_dir_all(&work).ok();
    }

    #[test]
    fn upload_rejects_bad_name_format_size_and_capacity() {
        let work = root("reject");
        let mut store = FileUploadStore::default();
        let mut bad = request();
        bad.name = "../probe.txt".into();
        assert!(store.insert("10001", bad, &work, 1_000).is_err());
        let mut bad = request();
        bad.name = "setup.exe".into();
        assert!(store.insert("10001", bad, &work, 1_000).is_err());
        let mut bad = request();
        bad.bytes.clear();
        assert!(store.insert("10001", bad, &work, 1_000).is_err());
        let mut bad = request();
        bad.bytes = vec![0u8; caligo_model::file::MAX_SEND_BYTES + 1];
        assert!(store.insert("10001", bad, &work, 1_000).is_err());
        assert!(store.insert("not-account", request(), &work, 1_000).is_err());
        for _ in 0..MAX_FILE_UPLOADS {
            store.insert("10001", request(), &work, 1_000).unwrap();
        }
        assert!(store.insert("10001", request(), &work, 1_001).is_err());
        drop(store);
        std::fs::remove_dir_all(&work).ok();
    }
}
