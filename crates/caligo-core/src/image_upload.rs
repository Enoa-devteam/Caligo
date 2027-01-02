//! Bounded in-memory image upload resources.
//!
//! Upload and send are separate phases: this store owns the bytes and lifetime
//! metadata; `send_*_msg` may reference an upload id instead of inlining Base64.
//! Native QQ upload still happens inside the native send, so this is not a
//! claim that a QQ media id exists.

use caligo_model::capability::{
    image_upload_id, positive_decimal, ImageUpload, ImageUploadError, IMAGE_UPLOAD_TTL_MS,
    MAX_IMAGE_UPLOADS, MAX_IMAGE_UPLOAD_TOTAL_BYTES,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};
struct Entry {
    bytes: Vec<u8>,
    info: ImageUpload,
}

#[derive(Default)]
pub struct ImageUploadStore {
    entries: HashMap<String, Entry>,
    total_bytes: usize,
    counter: u64,
}

impl ImageUploadStore {
    pub fn insert(
        &mut self,
        account: &str,
        bytes: Vec<u8>,
        now_ms: u64,
    ) -> Result<ImageUpload, ImageUploadError> {
        if !positive_decimal(account) {
            return Err(ImageUploadError::Invalid);
        }
        let metadata = match caligo_model::image::inspect(&bytes) {
            Ok(metadata) => metadata,
            Err(caligo_model::image::ImageError::UnsupportedFormat) => {
                return Err(ImageUploadError::UnsupportedFormat)
            }
            Err(caligo_model::image::ImageError::TooLarge) => {
                return Err(ImageUploadError::TooLarge)
            }
            Err(caligo_model::image::ImageError::Invalid) => {
                return Err(ImageUploadError::Invalid)
            }
        };
        self.cleanup(now_ms);
        if self.entries.len() >= MAX_IMAGE_UPLOADS
            || self.total_bytes.saturating_add(bytes.len()) > MAX_IMAGE_UPLOAD_TOTAL_BYTES
        {
            return Err(ImageUploadError::Capacity);
        }
        let sha256 = caligo_model::hex::hex_lower(Sha256::digest(&bytes));
        let mut guard = 0u64;
        let upload_id = loop {
            guard = guard
                .checked_add(1)
                .ok_or(ImageUploadError::Storage)?;
            if guard > 1024 {
                return Err(ImageUploadError::Storage);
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
            size: bytes.len() as u32,
            sha256,
            width: metadata.width,
            height: metadata.height,
            format: metadata.format,
            created_at_unix_ms: now_ms,
            expires_at_unix_ms: now_ms.saturating_add(IMAGE_UPLOAD_TTL_MS),
        };
        self.total_bytes = self.total_bytes.saturating_add(bytes.len());
        self.entries.insert(upload_id, Entry { bytes, info: info.clone() });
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
        Some(entry.bytes.clone())
    }

    pub fn delete(&mut self, account: &str, upload_id: &str, now_ms: u64) -> bool {
        self.cleanup(now_ms);
        if !upload_id.starts_with(&format!("caligo-upload:{account}:")) {
            return false;
        }
        self.entries.remove(upload_id).is_some_and(|entry| {
            self.total_bytes = self.total_bytes.saturating_sub(entry.bytes.len());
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
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes.len());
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
    const JPEG_HEX: &str = concat!(
        "ffd8ffe000104a46494600010100000100010000ffdb004300",
        "281c1e231e19282321232d2b28303c64413c37373c7b585d49",
        "64918099968f808c8aa0b4e6c3a0aadaad8a8cc8ffcbdaeef5",
        "ffffff9bc1fffffffaffe6fdfff8ffdb0043012b2d2d3c353c",
        "76414176f8a58ca5f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8",
        "f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8",
        "f8f8f8f8f8f8f8f8ffc0001108000100010301220002110103",
        "1101ffc4001500010100000000000000000000000000000004",
        "ffc40014100100000000000000000000000000000000ffc400",
        "1501010100000000000000000000000000000405ffc4001411",
        "0100000000000000000000000000000000ffda000c03010002",
        "110311003f009401d61fffd9"
    );
    const GIF_HEX: &str = "474946383761010001008000000000000000002c000000000100010000080400010404003b";
    const WEBP_HEX: &str = "524946461c000000574542505650384c0f0000002f000000000710fd8ffe0722a2ff0100";

    fn hex(value: &str) -> Vec<u8> {
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
            .collect()
    }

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
        assert_eq!(
            store.insert("10001", PNG.to_vec(), 1_001),
            Err(ImageUploadError::Capacity)
        );
    }

    #[test]
    fn upload_accepts_each_admitted_format_with_its_own_metadata_and_lifetime() {
        for (bytes, format, width, height) in [
            (PNG.to_vec(), caligo_model::image::ImageFormat::Png, 1, 1),
            (
                hex(JPEG_HEX),
                caligo_model::image::ImageFormat::Jpeg,
                1,
                1,
            ),
            (
                hex(GIF_HEX),
                caligo_model::image::ImageFormat::Gif,
                1,
                1,
            ),
            (
                hex(WEBP_HEX),
                caligo_model::image::ImageFormat::Webp,
                1,
                1,
            ),
        ] {
            let mut store = ImageUploadStore::default();
            let info = store.insert("10001", bytes.clone(), 1_000).unwrap();
            assert_eq!(info.format, format);
            assert_eq!((info.width, info.height), (width, height));
            assert_eq!(info.size, bytes.len() as u32);
            assert_eq!(info.expires_at_unix_ms, 1_000 + IMAGE_UPLOAD_TTL_MS);
            assert_eq!(store.resolve("10001", &info.upload_id, 1_001).unwrap(), bytes);
            assert!(store.resolve("20002", &info.upload_id, 1_001).is_none());
            assert!(store.delete("10001", &info.upload_id, 1_002));
            assert!(store.resolve("10001", &info.upload_id, 1_002).is_none());
            let expired = store.insert("10001", bytes, 2_000).unwrap();
            assert!(store
                .resolve("10001", &expired.upload_id, expired.expires_at_unix_ms)
                .is_none());
        }
    }

    #[test]
    fn upload_rejects_unsupported_corrupt_oversized_and_wrong_account() {
        let mut store = ImageUploadStore::default();
        assert_eq!(
            store.insert("10001", b"BM\x00\x00\x00\x00".to_vec(), 1_000),
            Err(ImageUploadError::UnsupportedFormat)
        );
        assert_eq!(
            store.insert("10001", b"not-png".to_vec(), 1_000),
            Err(ImageUploadError::Invalid)
        );
        let mut truncated = hex(JPEG_HEX);
        truncated.pop();
        assert_eq!(
            store.insert("10001", truncated, 1_000),
            Err(ImageUploadError::Invalid)
        );
        let mut oversized = PNG.to_vec();
        oversized.resize(caligo_model::image::MAX_SEND_BYTES + 1, 0);
        assert_eq!(
            store.insert("10001", oversized, 1_000),
            Err(ImageUploadError::TooLarge)
        );
        assert_eq!(
            store.insert("not-an-account", PNG.to_vec(), 1_000),
            Err(ImageUploadError::Invalid)
        );
        let info = store.insert("10001", PNG.to_vec(), 1_000).unwrap();
        assert!(store.resolve("10001", "caligo-upload:10001:deadbeef", 1_000).is_none());
        assert!(store.delete("10001", &info.upload_id, 1_000));
    }
}
