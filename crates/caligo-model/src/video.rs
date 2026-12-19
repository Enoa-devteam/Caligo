//! Bounded MP4 container framing for owned outbound video bytes.
//!
//! This validates only the top-level ISO BMFF box structure and the fixed
//! profile brands; duration, dimensions and thumbnail extraction still require
//! the configured local media tools before any native send is considered.

pub const MAX_SEND_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_THUMBNAIL_BYTES: usize = 1024 * 1024;
pub const MAX_DURATION_MS: u32 = 60 * 60 * 1000;
pub const MAX_DIMENSION: u32 = 32768;
pub const MAX_PIXELS: u64 = 100_000_000;
const MAX_TOP_LEVEL_BOXES: usize = 4096;
const MAX_FTYP_BYTES: usize = 4096;

fn box_size(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let size32 = u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?);
    let header = 8usize;
    let size = match size32 {
        0 => bytes.len().checked_sub(at)?,
        1 => {
            let size64 = u64::from_be_bytes(
                bytes.get(at + 8..at.checked_add(16)?)?.try_into().ok()?,
            );
            if size64 < 16 || size64 > (bytes.len() - at) as u64 {
                return None;
            }
            size64 as usize
        }
        size => size as usize,
    };
    let header = if size32 == 1 { 16 } else { header };
    if size < header || size > bytes.len().checked_sub(at)? {
        return None;
    }
    Some((size, header))
}

/// Validate one bounded MP4 file with a fixed ISO brand, top-level `moov` and
/// media-data `mdat`. Unknown/truncated/trailing data is rejected.
pub fn validate_mp4(bytes: &[u8]) -> bool {
    if bytes.len() > MAX_SEND_BYTES || bytes.len() < 24 {
        return false;
    }
    let mut at = 0usize;
    let mut boxes = 0usize;
    let mut seen_moov = false;
    let mut seen_mdat = false;
    let mut ftyp = false;
    while at < bytes.len() {
        let Some((size, _header)) = box_size(bytes, at) else {
            return false;
        };
        let kind = &bytes[at + 4..at + 8];
        if boxes == 0 {
            if kind != b"ftyp" || size < 16 || size > MAX_FTYP_BYTES {
                return false;
            }
            let brand = &bytes[at + 8..at + 12];
            if !matches!(
                brand,
                b"isom" | b"iso2" | b"mp41" | b"mp42" | b"avc1" | b"dash" | b"msnv" | b"M4V " | b"f4v "
            ) {
                return false;
            }
            ftyp = true;
        } else if kind == b"moov" {
            seen_moov = true;
        } else if kind == b"mdat" {
            seen_mdat = true;
        }
        boxes += 1;
        if boxes > MAX_TOP_LEVEL_BOXES {
            return false;
        }
        at += size;
    }
    ftyp && seen_moov && seen_mdat && at == bytes.len()
}

/// Validate probed video metadata against the fixed send bounds.
pub fn valid_metadata(width: u32, height: u32, duration_ms: u32) -> bool {
    (1..=MAX_DIMENSION).contains(&width)
        && (1..=MAX_DIMENSION).contains(&height)
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
        && (1..=MAX_DURATION_MS).contains(&duration_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = 8 + payload.len() as u32;
        let mut out = size.to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    fn sample() -> Vec<u8> {
        let mut ftyp = b"isom".to_vec();
        ftyp.extend_from_slice(&[0, 0, 0, 0]);
        ftyp.extend_from_slice(b"isommp41");
        let mut out = boxed(b"ftyp", &ftyp);
        out.extend(boxed(b"moov", b""));
        out.extend(boxed(b"mdat", b"video"));
        out
    }

    #[test]
    fn bounded_mp4_requires_known_brand_moov_mdat_and_exact_bounds() {
        let good = sample();
        assert!(validate_mp4(&good));
        assert!(!validate_mp4(&good[..good.len() - 1]));
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(!validate_mp4(&trailing));
        let mut bad_brand = good.clone();
        bad_brand[8..12].copy_from_slice(b"qt  ");
        assert!(!validate_mp4(&bad_brand));
        let mut no_mdat = boxed(b"ftyp", b"isom\0\0\0\0isom");
        no_mdat.extend(boxed(b"moov", b""));
        assert!(!validate_mp4(&no_mdat));
        let mut no_moov = boxed(b"ftyp", b"isom\0\0\0\0isom");
        no_moov.extend(boxed(b"mdat", b"x"));
        assert!(!validate_mp4(&no_moov));
        let mut huge = good.clone();
        huge.resize(MAX_SEND_BYTES + 1, 0);
        assert!(!validate_mp4(&huge));
        assert!(!validate_mp4(b"not an mp4 file at all"));
        assert!(valid_metadata(1920, 1080, 12_000));
        assert!(!valid_metadata(0, 1080, 12_000));
        assert!(!valid_metadata(1920, 1080, 0));
    }
}
