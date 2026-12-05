//! Bounded in-memory image upload resources.
//!
//! Upload and send are separate phases: this store owns the bytes and lifetime
//! metadata; `send_*_msg` may reference an upload id instead of inlining Base64.
//! Native QQ upload still happens inside the native send, so this is not a
//! claim that a QQ media id exists.

use caligo_model::capability::{
    image_upload_id, positive_decimal, ImageUpload, IMAGE_UPLOAD_TTL_MS, MAX_IMAGE_UPLOADS,
    MAX_IMAGE_UPLOAD_TOTAL_BYTES,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};
struct Entry {
    png: Vec<u8>,
    info: ImageUpload,
}

#[derive(Default)]
pub struct ImageUploadStore {
    entries: HashMap<String, Entry>,
    total_bytes: usize,
    counter: u64,
}

impl ImageUploadStore {
    pub fn insert(&mut self, account: &str, png: Vec<u8>, now_ms: u64) -> Result<ImageUpload, String> {
        if !positive_decimal(account) {
            return Err("invalid upload account".into());
        }
        let Some((width, height)) = caligo_model::png::dimensions(&png) else {
            return Err("upload is not an ordinary PNG".into());
        };
        if png.len() < 33 || png.len() > caligo_model::png::MAX_SEND_BYTES {
            return Err("upload exceeds the bounded PNG size".into());
        }
        self.cleanup(now_ms);
        if self.entries.len() >= MAX_IMAGE_UPLOADS
            || self.total_bytes.saturating_add(png.len()) > MAX_IMAGE_UPLOAD_TOTAL_BYTES
        {
            return Err("image upload capacity exhausted".into());
        }
        let sha256 = format!("{:x}", Sha256::digest(&png));
        let mut guard = 0u64;
        let upload_id = loop {
            guard = guard.checked_add(1).ok_or("upload id exhausted")?;
            if guard > 1024 {
                return Err("upload id exhausted".into());
            }
            self.counter = self.counter.wrapping_add(1);
            let mut hasher = RandomState::new().build_hasher();
            account.hash(&mut hasher);
            sha256.hash(&mut hasher);
            now_ms.hash(&mut hasher);
            self.counter.hash(&mut hasher);
            let id = format!("caligo-upload:{account}:{:016x}{:016x}", hasher.finish(), self.counter);
            if image_upload_id(&id) && !self.entries.contains_key(&id) {
                break id;
            }
        };
        let info = ImageUpload {
            upload_id: upload_id.clone(),
            size: png.len() as u32,
            sha256,
            width,
            height,
            created_at_unix_ms: now_ms,
            expires_at_unix_ms: now_ms.saturating_add(IMAGE_UPLOAD_TTL_MS),
        };
        self.total_bytes = self.total_bytes.saturating_add(png.len());
        self.entries.insert(upload_id, Entry { png, info: info.clone() });
        Ok(info)
    }

    pub fn resolve(&mut self, account: &str, upload_id: &str, now_ms: u64) -> Option<Vec<u8>> {
        self.cleanup(now_ms);
        if !image_upload_id(upload_id) {
            return None;
        }
        let entry = self.entries.get(upload_id)?;
        if !upload_id.starts_with(&format!("caligo-upload:{account}:")) {
            return None;
        }
        Some(entry.png.clone())
    }

    pub fn delete(&mut self, account: &str, upload_id: &str, now_ms: u64) -> bool {
        self.cleanup(now_ms);
        if !upload_id.starts_with(&format!("caligo-upload:{account}:")) {
            return false;
        }
        self.entries.remove(upload_id).is_some_and(|entry| {
            self.total_bytes = self.total_bytes.saturating_sub(entry.png.len());
            true
        })
    }

    fn cleanup(&mut self, now_ms: u64) {
        let expired = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.info.expires_at_unix_ms <= now_ms)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in expired {
            if let Some(entry) = self.entries.remove(&id) {
                self.total_bytes = self.total_bytes.saturating_sub(entry.png.len());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
        0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0x10, 0x54, 0x32, 0xfe, 0x0f, 0x00, 0x02, 0x14, 0x01, 0x66, 0x04, 0xe0,
        0xde, 0x7f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn upload_lifetime_is_bounded_and_account_scoped() {
        let mut store = ImageUploadStore::default();
        let info = store.insert("10001", PNG.to_vec(), 1_000).unwrap();
        assert_eq!(info.width, 1);
        assert_eq!(info.height, 1);
        assert_eq!(info.size, PNG.len() as u32);
        assert_eq!(info.expires_at_unix_ms, 1_000 + IMAGE_UPLOAD_TTL_MS);
        assert_eq!(store.resolve("10001", &info.upload_id, 1_001).unwrap(), PNG);
        assert!(store.resolve("20002", &info.upload_id, 1_001).is_none());
        assert!(store.delete("10001", &info.upload_id, 1_002));
        assert!(!store.delete("10001", &info.upload_id, 1_002));
        assert!(store.resolve("10001", &info.upload_id, 1_002).is_none());

        let expired = store.insert("10001", PNG.to_vec(), 2_000).unwrap();
        assert!(store.resolve("10001", &expired.upload_id, expired.expires_at_unix_ms).is_none());
        assert!(!store.delete("10001", &expired.upload_id, expired.expires_at_unix_ms));
    }

    #[test]
    fn upload_capacity_rejects_the_ninth_entry() {
        let mut store = ImageUploadStore::default();
        for _ in 0..MAX_IMAGE_UPLOADS {
            store.insert("10001", PNG.to_vec(), 1_000).unwrap();
        }
        assert!(store.insert("10001", PNG.to_vec(), 1_001).is_err());
    }

    #[test]
    fn upload_rejects_non_png_and_wrong_account() {
        let mut store = ImageUploadStore::default();
        assert!(store.insert("10001", b"not-png".to_vec(), 1_000).is_err());
        assert!(store.insert("not-an-account", PNG.to_vec(), 1_000).is_err());
        let info = store.insert("10001", PNG.to_vec(), 1_000).unwrap();
        assert!(store.resolve("10001", "caligo-upload:10001:deadbeef", 1_000).is_none());
        assert!(store.delete("10001", &info.upload_id, 1_000));
    }
}
