//! Bounded file-backed video upload resources.
//!
//! Upload and message send are separate phases: `upload_video` validates and
//! spools one bounded MP4 plus its PNG thumbnail with expiry metadata, and a
//! later `send_*_msg` may reference the returned id. The native NTV2 upload
//! still happens inside the pinned wrapper's `sendMsg`; this store only owns
//! the local resource lifetime and keeps raw paths out of OneBot responses.

use caligo_model::capability::{
    positive_decimal, video_upload_id, VideoSendResource, VideoUpload, VideoUploadRequest,
    MAX_VIDEO_UPLOADS, MAX_VIDEO_UPLOAD_TOTAL_BYTES, VIDEO_UPLOAD_TTL_MS,
};
use sha2::{Digest, Sha256};
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::hash::{BuildHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};

struct Entry {
    resource: VideoSendResource,
    video_size: usize,
    thumb_size: usize,
}

#[derive(Default)]
pub struct VideoUploadStore {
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
        .map_err(|_| "video upload spool write failed".to_string())?;
    file.write_all(bytes)
        .map_err(|_| "video upload spool write failed".to_string())?;
    Ok(())
}

impl VideoUploadStore {
    pub fn insert(
        &mut self,
        account: &str,
        request: VideoUploadRequest,
        work_root: &Path,
        now_ms: u64,
    ) -> Result<VideoUpload, String> {
        if !positive_decimal(account) {
            return Err("invalid upload account".into());
        }
        if !caligo_model::video::validate_mp4(&request.mp4) {
            return Err("upload is not a bounded ordinary MP4".into());
        }
        if request.thumb_png.len() > caligo_model::video::MAX_THUMBNAIL_BYTES
            || caligo_model::png::dimensions(&request.thumb_png).is_none()
        {
            return Err("video thumbnail is not a bounded ordinary PNG".into());
        }
        if !caligo_model::video::valid_metadata(
            request.width,
            request.height,
            request.duration_ms,
        ) {
            return Err("video metadata is outside the admitted bounds".into());
        }
        let video_size = request.mp4.len();
        let thumb_size = request.thumb_png.len();
        let total = video_size
            .checked_add(thumb_size)
            .ok_or("video upload size overflow")?;
        self.cleanup(now_ms);
        if self.entries.len() >= MAX_VIDEO_UPLOADS
            || self.total_bytes.saturating_add(total) > MAX_VIDEO_UPLOAD_TOTAL_BYTES
        {
            return Err("video upload capacity exhausted".into());
        }
        if self.root.is_none() {
            let unique = format!(
                "video-uploads-{}-{:x}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            );
            let root = work_root.join(unique);
            crate::account_manager::ensure_private_dir(&root)
                .map_err(|_| "video upload directory failed".to_string())?;
            self.root = Some(root);
        }
        let root = self.root.clone().ok_or("video upload directory missing")?;
        let video_sha = sha256(&request.mp4);
        let thumb_sha = sha256(&request.thumb_png);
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
                video_sha.hash(&mut hasher);
                now_ms.hash(&mut hasher);
                self.counter.hash(&mut hasher);
                let h1 = hasher.finish();
                let stem = format!("{h1:016x}{:016x}", self.counter);
                let id = format!("caligo-video-upload:{account}:{stem}");
                if video_upload_id(&id) && !self.entries.contains_key(&id) {
                    break (id, stem);
                }
            }
        };
        let video_path = root.join(format!("{stem}.mp4"));
        let thumb_path = root.join(format!("{stem}.png"));
        if let Err(error) = write_new(&video_path, &request.mp4) {
            let _ = std::fs::remove_file(&video_path);
            return Err(error);
        }
        if let Err(error) = write_new(&thumb_path, &request.thumb_png) {
            let _ = std::fs::remove_file(&video_path);
            let _ = std::fs::remove_file(&thumb_path);
            return Err(error);
        }
        let info = VideoUpload {
            upload_id,
            size: video_size as u32,
            sha256: video_sha,
            width: request.width,
            height: request.height,
            duration_ms: request.duration_ms,
            created_at_unix_ms: now_ms,
            expires_at_unix_ms: now_ms.saturating_add(VIDEO_UPLOAD_TTL_MS),
        };
        let resource = VideoSendResource {
            info: info.clone(),
            video_path: video_path.to_string_lossy().into_owned(),
            thumb_path: thumb_path.to_string_lossy().into_owned(),
            thumb_sha256: thumb_sha,
            thumb_size: thumb_size as u32,
        };
        self.total_bytes = self.total_bytes.saturating_add(total);
        self.entries.insert(
            info.upload_id.clone(),
            Entry {
                resource,
                video_size,
                thumb_size,
            },
        );
        Ok(info)
    }

    pub fn resolve(
        &mut self,
        account: &str,
        upload_id: &str,
        now_ms: u64,
    ) -> Option<VideoSendResource> {
        self.cleanup(now_ms);
        if !video_upload_id(upload_id)
            || !upload_id.starts_with(&format!("caligo-video-upload:{account}:"))
        {
            return None;
        }
        let entry = self.entries.get(upload_id)?;
        let video_meta = std::fs::symlink_metadata(&entry.resource.video_path).ok()?;
        let thumb_meta = std::fs::symlink_metadata(&entry.resource.thumb_path).ok()?;
        if video_meta.file_type().is_symlink()
            || !video_meta.is_file()
            || video_meta.len() as usize != entry.video_size
            || thumb_meta.file_type().is_symlink()
            || !thumb_meta.is_file()
            || thumb_meta.len() as usize != entry.thumb_size
        {
            return None;
        }
        Some(entry.resource.clone())
    }

    pub fn delete(&mut self, account: &str, upload_id: &str, now_ms: u64) -> bool {
        self.cleanup(now_ms);
        if !upload_id.starts_with(&format!("caligo-video-upload:{account}:")) {
            return false;
        }
        self.remove(upload_id)
    }

    fn remove(&mut self, upload_id: &str) -> bool {
        let Some(entry) = self.entries.remove(upload_id) else {
            return false;
        };
        self.total_bytes = self
            .total_bytes
            .saturating_sub(entry.video_size.saturating_add(entry.thumb_size));
        let _ = std::fs::remove_file(&entry.resource.video_path);
        let _ = std::fs::remove_file(&entry.resource.thumb_path);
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

impl Drop for VideoUploadStore {
    fn drop(&mut self) {
        if let Some(root) = self.root.take() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caligo_model::capability::MAX_VIDEO_UPLOADS;

    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
        0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0x10, 0x54, 0x32, 0xfe, 0x0f, 0x00, 0x02, 0x14, 0x01, 0x66, 0x04, 0xe0,
        0xde, 0x7f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn mp4() -> Vec<u8> {
        let boxed = |kind: &[u8; 4], payload: &[u8]| {
            let mut out = (8 + payload.len() as u32).to_be_bytes().to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(payload);
            out
        };
        let mut ftyp = b"isom".to_vec();
        ftyp.extend_from_slice(&[0, 0, 0, 0]);
        ftyp.extend_from_slice(b"isommp41");
        let mut out = boxed(b"ftyp", &ftyp);
        out.extend(boxed(b"moov", b""));
        out.extend(boxed(b"mdat", b"video"));
        out
    }

    fn root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "caligo-video-upload-{label}-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn request() -> VideoUploadRequest {
        VideoUploadRequest {
            mp4: mp4(),
            thumb_png: PNG.to_vec(),
            width: 320,
            height: 240,
            duration_ms: 2_500,
        }
    }

    #[test]
    fn upload_lifetime_is_bounded_file_backed_and_account_scoped() {
        let work = root("life");
        let mut store = VideoUploadStore::default();
        let info = store.insert("10001", request(), &work, 1_000).unwrap();
        assert_eq!(info.width, 320);
        assert_eq!(info.height, 240);
        assert_eq!(info.duration_ms, 2_500);
        assert_eq!(info.size, mp4().len() as u32);
        assert_eq!(info.expires_at_unix_ms, 1_000 + VIDEO_UPLOAD_TTL_MS);
        let resource = store.resolve("10001", &info.upload_id, 1_001).unwrap();
        assert!(std::path::Path::new(&resource.video_path).is_file());
        assert!(std::path::Path::new(&resource.thumb_path).is_file());
        assert_eq!(std::fs::read(&resource.video_path).unwrap(), mp4());
        assert_eq!(std::fs::read(&resource.thumb_path).unwrap(), PNG);
        assert!(store.resolve("20002", &info.upload_id, 1_001).is_none());
        assert!(store.delete("10001", &info.upload_id, 1_002));
        assert!(!std::path::Path::new(&resource.video_path).exists());
        assert!(!std::path::Path::new(&resource.thumb_path).exists());
        assert!(store.resolve("10001", &info.upload_id, 1_002).is_none());

        let expired = store.insert("10001", request(), &work, 2_000).unwrap();
        let expired_resource = store.resolve("10001", &expired.upload_id, 2_001).unwrap();
        assert!(store
            .resolve("10001", &expired.upload_id, expired.expires_at_unix_ms)
            .is_none());
        assert!(!std::path::Path::new(&expired_resource.video_path).exists());
        drop(store);
        std::fs::remove_dir_all(&work).ok();
    }

    #[test]
    fn upload_rejects_bad_video_thumbnail_metadata_and_capacity() {
        let work = root("reject");
        let mut store = VideoUploadStore::default();
        let mut bad = request();
        bad.mp4 = b"not mp4".to_vec();
        assert!(store.insert("10001", bad, &work, 1_000).is_err());
        let mut bad = request();
        bad.thumb_png = b"not png".to_vec();
        assert!(store.insert("10001", bad, &work, 1_000).is_err());
        let mut bad = request();
        bad.width = 0;
        assert!(store.insert("10001", bad, &work, 1_000).is_err());
        assert!(store.insert("not-account", request(), &work, 1_000).is_err());
        for _ in 0..MAX_VIDEO_UPLOADS {
            store.insert("10001", request(), &work, 1_000).unwrap();
        }
        assert!(store.insert("10001", request(), &work, 1_001).is_err());
        drop(store);
        std::fs::remove_dir_all(&work).ok();
    }
}
