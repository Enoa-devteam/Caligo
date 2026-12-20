//! Bounded ordinary image formats shared by upload, send, receive and download.
//!
//! Only PNG, JPEG, GIF and WebP are admitted. Validation checks magic,
//! container structure and bounded dimensions; it does not decode pixels.

use serde::{Deserialize, Serialize};

pub const MAX_SEND_BYTES: usize = crate::png::MAX_SEND_BYTES;
pub const MAX_PIXELS: u64 = 100_000_000;
pub const MAX_DIMENSION: u32 = 32_768;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl Default for ImageFormat {
    fn default() -> Self {
        Self::Png
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageError {
    Invalid,
    UnsupportedFormat,
    TooLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageMetadata {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
}

impl ImageFormat {
    pub const ALL: &'static [ImageFormat] = &[
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::Gif,
        ImageFormat::Webp,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Gif => "gif",
            Self::Webp => "webp",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
            Self::Webp => "webp",
        }
    }

    pub fn min_bytes(self) -> u32 {
        match self {
            Self::Png => 33,
            Self::Jpeg => 4,
            Self::Gif => 14,
            Self::Webp => 20,
        }
    }

    /// Native `picType` sent for outbound image elements. PNG and JPEG keep
    /// the pinned reference's default `1000`; GIF maps to `2000` and WebP to
    /// `PicType.NEWPIC_WEBP` (`1002`).
    pub fn send_pic_type(self) -> u32 {
        match self {
            Self::Png | Self::Jpeg => 1000,
            Self::Gif => 2000,
            Self::Webp => 1002,
        }
    }

    /// Native `picType` values admitted for foreign incoming elements.
    pub fn accepts_inbound_pic_type(self, pic_type: u32) -> bool {
        match self {
            Self::Png => pic_type == 1001,
            Self::Jpeg => matches!(pic_type, 1000 | 1003),
            Self::Gif => pic_type == 2000,
            Self::Webp => pic_type == 1002,
        }
    }

    /// Native `picType` values admitted for self-sent readback. The wrapper
    /// may return the default `1000` for our PNG send or `1001` for an
    /// original PNG.
    pub fn accepts_self_pic_type(self, pic_type: u32) -> bool {
        match self {
            Self::Png => matches!(pic_type, 1000 | 1001),
            Self::Jpeg => matches!(pic_type, 1000 | 1003),
            Self::Gif => pic_type == 2000,
            Self::Webp => pic_type == 1002,
        }
    }

    pub fn accepts_pic_type(self, pic_type: u32) -> bool {
        self.accepts_self_pic_type(pic_type)
    }
}

/// Per-direction and per-chat image format admission advertised by the
/// bridge. Empty lists are explicit denials; an absent advertisement keeps
/// the legacy PNG-only contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageCapabilities {
    #[serde(default)]
    pub private_inbound: Vec<ImageFormat>,
    #[serde(default)]
    pub group_inbound: Vec<ImageFormat>,
    #[serde(default)]
    pub private_outbound: Vec<ImageFormat>,
    #[serde(default)]
    pub group_outbound: Vec<ImageFormat>,
}

impl Default for ImageCapabilities {
    fn default() -> Self {
        Self {
            private_inbound: Vec::new(),
            group_inbound: Vec::new(),
            private_outbound: Vec::new(),
            group_outbound: Vec::new(),
        }
    }
}

impl ImageCapabilities {
    pub fn all() -> Self {
        let all = ImageFormat::ALL.to_vec();
        Self {
            private_inbound: all.clone(),
            group_inbound: all.clone(),
            private_outbound: all.clone(),
            group_outbound: all,
        }
    }

    pub fn inbound(&self, chat_type: u32) -> &[ImageFormat] {
        match chat_type {
            1 => &self.private_inbound,
            2 => &self.group_inbound,
            _ => &[],
        }
    }

    pub fn outbound(&self, chat_type: u32) -> &[ImageFormat] {
        match chat_type {
            1 => &self.private_outbound,
            2 => &self.group_outbound,
            _ => &[],
        }
    }

    pub fn allows_inbound(&self, chat_type: u32, format: ImageFormat) -> bool {
        self.inbound(chat_type).contains(&format)
    }

    pub fn allows_outbound(&self, chat_type: u32, format: ImageFormat) -> bool {
        self.outbound(chat_type).contains(&format)
    }

    pub fn validate(&self) -> bool {
        let valid = |list: &[ImageFormat]| {
            list.len() <= ImageFormat::ALL.len()
                && list
                    .iter()
                    .enumerate()
                    .all(|(i, format)| !list[..i].contains(format))
        };
        valid(&self.private_inbound)
            && valid(&self.group_inbound)
            && valid(&self.private_outbound)
            && valid(&self.group_outbound)
    }
}

pub fn valid_dimensions(width: u32, height: u32) -> bool {
    (1..=MAX_DIMENSION).contains(&width)
        && (1..=MAX_DIMENSION).contains(&height)
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

pub fn inspect(bytes: &[u8]) -> Result<ImageMetadata, ImageError> {
    if bytes.len() > MAX_SEND_BYTES {
        return Err(ImageError::TooLarge);
    }
    if bytes.is_empty() {
        return Err(ImageError::Invalid);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        if let Some((width, height)) = crate::png::dimensions(bytes) {
            return Ok(ImageMetadata {
                format: ImageFormat::Png,
                width,
                height,
            });
        }
        return Err(if png_has_animation_chunk(bytes) {
            ImageError::UnsupportedFormat
        } else {
            ImageError::Invalid
        });
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let (width, height) = jpeg_dimensions(bytes)?;
        return Ok(ImageMetadata {
            format: ImageFormat::Jpeg,
            width,
            height,
        });
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        let (width, height) = gif_dimensions(bytes)?;
        return Ok(ImageMetadata {
            format: ImageFormat::Gif,
            width,
            height,
        });
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let (width, height) = webp_dimensions(bytes)?;
        return Ok(ImageMetadata {
            format: ImageFormat::Webp,
            width,
            height,
        });
    }
    if looks_like_unsupported_image(bytes) {
        Err(ImageError::UnsupportedFormat)
    } else {
        Err(ImageError::Invalid)
    }
}

fn png_has_animation_chunk(bytes: &[u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    let mut at = 8usize;
    while at + 12 <= bytes.len() {
        let Some(length) = bytes
            .get(at..at + 4)
            .and_then(|value| value.try_into().ok())
            .map(u32::from_be_bytes)
        else {
            return false;
        };
        let Some(end) = at
            .checked_add(12)
            .and_then(|value| value.checked_add(length as usize))
        else {
            return false;
        };
        if end > bytes.len() {
            return false;
        }
        let kind = &bytes[at + 4..at + 8];
        if matches!(kind, b"acTL" | b"fcTL" | b"fdAT") {
            return true;
        }
        if kind == b"IEND" {
            return false;
        }
        at = end;
    }
    false
}

fn looks_like_unsupported_image(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"BM")
        || bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*")
        || bytes.starts_with(b"\0\0\x01\0")
    {
        return true;
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return true;
    }
    let start = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let trimmed = bytes.get(start..).unwrap_or(&[]);
    trimmed.starts_with(b"<svg") || trimmed.starts_with(b"<?xml") || trimmed.starts_with(b"<SVG")
}

fn jpeg_dimensions(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    if bytes.len() < 4 {
        return Err(ImageError::Invalid);
    }
    let mut at = 2usize;
    let mut dimensions = None;
    let mut saw_sos = false;
    loop {
        let byte = *bytes.get(at).ok_or(ImageError::Invalid)?;
        if byte != 0xFF {
            return Err(ImageError::Invalid);
        }
        while bytes.get(at) == Some(&0xFF) {
            at += 1;
        }
        let marker = *bytes.get(at).ok_or(ImageError::Invalid)?;
        at += 1;
        match marker {
            0x00 | 0xD8 => return Err(ImageError::Invalid),
            0xD9 => {
                return if saw_sos && dimensions.is_some() && at == bytes.len() {
                    dimensions.ok_or(ImageError::Invalid)
                } else {
                    Err(ImageError::Invalid)
                };
            }
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let length = u16::from_be_bytes(
            bytes
                .get(at..at + 2)
                .ok_or(ImageError::Invalid)?
                .try_into()
                .map_err(|_| ImageError::Invalid)?,
        ) as usize;
        if length < 2 || at + length > bytes.len() {
            return Err(ImageError::Invalid);
        }
        let payload = &bytes[at + 2..at + length];
        at += length;
        let is_sof = (0xC0..=0xCF).contains(&marker)
            && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            if dimensions.is_some() || payload.len() < 6 {
                return Err(ImageError::Invalid);
            }
            let height = u16::from_be_bytes([payload[1], payload[2]]) as u32;
            let width = u16::from_be_bytes([payload[3], payload[4]]) as u32;
            let components = payload[5] as usize;
            if components == 0 || payload.len() != 6 + 3 * components {
                return Err(ImageError::Invalid);
            }
            if !valid_dimensions(width, height) {
                return Err(ImageError::Invalid);
            }
            dimensions = Some((width, height));
        }
        if marker == 0xDA {
            if dimensions.is_none() {
                return Err(ImageError::Invalid);
            }
            saw_sos = true;
            loop {
                let value = *bytes.get(at).ok_or(ImageError::Invalid)?;
                if value != 0xFF {
                    at += 1;
                    continue;
                }
                let mut next = at + 1;
                while bytes.get(next) == Some(&0xFF) {
                    next += 1;
                }
                let code = *bytes.get(next).ok_or(ImageError::Invalid)?;
                if code == 0x00 || (0xD0..=0xD7).contains(&code) {
                    at = next + 1;
                    continue;
                }
                if code == 0xD9 {
                    return if next + 1 == bytes.len() && dimensions.is_some() {
                        dimensions.ok_or(ImageError::Invalid)
                    } else {
                        Err(ImageError::Invalid)
                    };
                }
                break;
            }
        }
    }
}

fn gif_dimensions(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    if bytes.len() < 13 {
        return Err(ImageError::Invalid);
    }
    let width = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
    let height = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    if !valid_dimensions(width, height) {
        return Err(ImageError::Invalid);
    }
    let packed = bytes[10];
    let mut at = 13usize;
    if packed & 0x80 != 0 {
        let entries = 3usize << ((packed & 7) as usize + 1);
        at = at.checked_add(entries).ok_or(ImageError::Invalid)?;
    }
    let mut images = 0u32;
    loop {
        let block = *bytes.get(at).ok_or(ImageError::Invalid)?;
        at += 1;
        match block {
            0x3B => {
                return if images > 0 && at == bytes.len() {
                    Ok((width, height))
                } else {
                    Err(ImageError::Invalid)
                };
            }
            0x2C => {
                let descriptor = bytes.get(at..at + 9).ok_or(ImageError::Invalid)?;
                let image_width = u16::from_le_bytes([descriptor[4], descriptor[5]]) as u32;
                let image_height = u16::from_le_bytes([descriptor[6], descriptor[7]]) as u32;
                if !valid_dimensions(image_width, image_height) {
                    return Err(ImageError::Invalid);
                }
                let image_packed = descriptor[8];
                at += 9;
                if image_packed & 0x80 != 0 {
                    let entries = 3usize << ((image_packed & 7) as usize + 1);
                    at = at.checked_add(entries).ok_or(ImageError::Invalid)?;
                }
                let min_code = *bytes.get(at).ok_or(ImageError::Invalid)?;
                at += 1;
                if !(2..=8).contains(&min_code) {
                    return Err(ImageError::Invalid);
                }
                skip_gif_sub_blocks(bytes, &mut at)?;
                images += 1;
                if images > 4096 {
                    return Err(ImageError::Invalid);
                }
            }
            0x21 => {
                let _label = *bytes.get(at).ok_or(ImageError::Invalid)?;
                at += 1;
                skip_gif_sub_blocks(bytes, &mut at)?;
            }
            _ => return Err(ImageError::Invalid),
        }
    }
}

fn skip_gif_sub_blocks(bytes: &[u8], at: &mut usize) -> Result<(), ImageError> {
    loop {
        let length = *bytes.get(*at).ok_or(ImageError::Invalid)? as usize;
        *at += 1;
        if length == 0 {
            return Ok(());
        }
        *at = (*at).checked_add(length).ok_or(ImageError::Invalid)?;
        if *at > bytes.len() {
            return Err(ImageError::Invalid);
        }
    }
}

fn webp_dimensions(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    if bytes.len() < 20 {
        return Err(ImageError::Invalid);
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if riff_size.checked_add(8) != Some(bytes.len()) {
        return Err(ImageError::Invalid);
    }
    let mut at = 12usize;
    let mut main = None;
    let mut canvas = None;
    let mut chunks = 0u32;
    while at < bytes.len() {
        let header = bytes.get(at..at + 8).ok_or(ImageError::Invalid)?;
        let kind: [u8; 4] = header[..4].try_into().map_err(|_| ImageError::Invalid)?;
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        at += 8;
        let end = at.checked_add(size).ok_or(ImageError::Invalid)?;
        let payload = bytes.get(at..end).ok_or(ImageError::Invalid)?;
        at = end;
        if size % 2 == 1 {
            if at >= bytes.len() {
                return Err(ImageError::Invalid);
            }
            at += 1;
        }
        chunks += 1;
        if chunks > 64 {
            return Err(ImageError::Invalid);
        }
        match &kind {
            b"VP8 " => {
                if main.is_some() {
                    return Err(ImageError::Invalid);
                }
                main = Some(vp8_dimensions(payload)?);
            }
            b"VP8L" => {
                if main.is_some() {
                    return Err(ImageError::Invalid);
                }
                main = Some(vp8l_dimensions(payload)?);
            }
            b"VP8X" => {
                if canvas.is_some() {
                    return Err(ImageError::Invalid);
                }
                canvas = Some(vp8x_dimensions(payload)?);
            }
            b"ANIM" | b"ANMF" => return Err(ImageError::UnsupportedFormat),
            b"ALPH" | b"ICCP" | b"EXIF" | b"XMP " => {}
            _ => return Err(ImageError::Invalid),
        }
    }
    let dimensions = main.ok_or(ImageError::Invalid)?;
    if let Some(canvas) = canvas {
        if canvas != dimensions {
            return Err(ImageError::Invalid);
        }
    }
    if !valid_dimensions(dimensions.0, dimensions.1) {
        return Err(ImageError::Invalid);
    }
    Ok(dimensions)
}

fn vp8_dimensions(payload: &[u8]) -> Result<(u32, u32), ImageError> {
    if payload.len() < 10
        || payload[0] & 1 != 0
        || &payload[3..6] != b"\x9d\x01\x2a"
    {
        return Err(ImageError::Invalid);
    }
    let width = (u16::from_le_bytes([payload[6], payload[7]]) & 0x3fff) as u32;
    let height = (u16::from_le_bytes([payload[8], payload[9]]) & 0x3fff) as u32;
    if !valid_dimensions(width, height) {
        return Err(ImageError::Invalid);
    }
    Ok((width, height))
}

fn vp8l_dimensions(payload: &[u8]) -> Result<(u32, u32), ImageError> {
    if payload.len() < 5 || payload[0] != 0x2f {
        return Err(ImageError::Invalid);
    }
    let bits = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
    if bits >> 29 != 0 {
        return Err(ImageError::Invalid);
    }
    let width = (bits & 0x3fff) + 1;
    let height = ((bits >> 14) & 0x3fff) + 1;
    if !valid_dimensions(width, height) {
        return Err(ImageError::Invalid);
    }
    Ok((width, height))
}

fn vp8x_dimensions(payload: &[u8]) -> Result<(u32, u32), ImageError> {
    if payload.len() < 10 {
        return Err(ImageError::Invalid);
    }
    let flags = payload[0];
    if flags & 0xC1 != 0 {
        return Err(ImageError::Invalid);
    }
    if flags & 0x02 != 0 {
        return Err(ImageError::UnsupportedFormat);
    }
    if payload[1..4] != [0, 0, 0] {
        return Err(ImageError::Invalid);
    }
    let width = 1 + (u32::from(payload[4]) | (u32::from(payload[5]) << 8) | (u32::from(payload[6]) << 16));
    let height = 1 + (u32::from(payload[7]) | (u32::from(payload[8]) << 8) | (u32::from(payload[9]) << 16));
    if !valid_dimensions(width, height) {
        return Err(ImageError::Invalid);
    }
    Ok((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(value: &str) -> Vec<u8> {
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
            .collect()
    }

    const PNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63105432fe0f000214016604e0de7f0000000049454e44ae426082";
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

    #[test]
    fn bounded_inspection_admits_exactly_the_fixed_formats_and_rejects_corruption() {
        let png = hex(PNG_HEX);
        assert_eq!(
            inspect(&png),
            Ok(ImageMetadata {
                format: ImageFormat::Png,
                width: 1,
                height: 1
            })
        );
        let jpeg = hex(JPEG_HEX);
        assert_eq!(
            inspect(&jpeg),
            Ok(ImageMetadata {
                format: ImageFormat::Jpeg,
                width: 1,
                height: 1
            })
        );
        let gif = hex(GIF_HEX);
        assert_eq!(
            inspect(&gif),
            Ok(ImageMetadata {
                format: ImageFormat::Gif,
                width: 1,
                height: 1
            })
        );
        let webp = hex(WEBP_HEX);
        assert_eq!(
            inspect(&webp),
            Ok(ImageMetadata {
                format: ImageFormat::Webp,
                width: 1,
                height: 1
            })
        );
        for bytes in [&png, &jpeg, &gif, &webp] {
            for length in 0..bytes.len() {
                assert!(inspect(&bytes[..length]).is_err(), "{length}");
            }
            let mut trailing = bytes.clone();
            trailing.push(0);
            assert_eq!(inspect(&trailing), Err(ImageError::Invalid));
            let mut oversized = bytes.clone();
            oversized.resize(MAX_SEND_BYTES + 1, 0);
            assert_eq!(inspect(&oversized), Err(ImageError::TooLarge));
        }
        let mut bad_jpeg_dims = jpeg.clone();
        let sof = bad_jpeg_dims
            .windows(2)
            .position(|window| window == [0xff, 0xc0])
            .unwrap();
        bad_jpeg_dims[sof + 5] = 0;
        bad_jpeg_dims[sof + 6] = 0;
        assert_eq!(inspect(&bad_jpeg_dims), Err(ImageError::Invalid));
        let mut animated_webp = webp.clone();
        animated_webp[12..16].copy_from_slice(b"ANIM");
        assert_eq!(inspect(&animated_webp), Err(ImageError::UnsupportedFormat));
        assert_eq!(
            inspect(b"BM\x00\x00\x00\x00"),
            Err(ImageError::UnsupportedFormat)
        );
        assert_eq!(
            inspect(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Err(ImageError::UnsupportedFormat)
        );
        assert_eq!(inspect(b"not-an-image"), Err(ImageError::Invalid));
    }

    #[test]
    fn format_mapping_and_capabilities_are_independent_per_direction_and_chat() {
        assert_eq!(ImageFormat::Png.send_pic_type(), 1000);
        assert_eq!(ImageFormat::Jpeg.send_pic_type(), 1000);
        assert_eq!(ImageFormat::Gif.send_pic_type(), 2000);
        assert_eq!(ImageFormat::Webp.send_pic_type(), 1002);
        assert!(ImageFormat::Png.accepts_inbound_pic_type(1001));
        assert!(!ImageFormat::Png.accepts_inbound_pic_type(1000));
        assert!(ImageFormat::Png.accepts_self_pic_type(1000));
        assert!(ImageFormat::Jpeg.accepts_inbound_pic_type(1000));
        assert!(ImageFormat::Jpeg.accepts_inbound_pic_type(1003));
        assert!(ImageFormat::Gif.accepts_inbound_pic_type(2000));
        assert!(ImageFormat::Webp.accepts_inbound_pic_type(1002));
        assert!(!ImageFormat::Jpeg.accepts_inbound_pic_type(1001));
        let mut caps = ImageCapabilities::default();
        caps.private_inbound = vec![ImageFormat::Jpeg];
        caps.group_outbound = vec![ImageFormat::Gif];
        assert!(caps.validate());
        assert!(caps.allows_inbound(1, ImageFormat::Jpeg));
        assert!(!caps.allows_inbound(1, ImageFormat::Png));
        assert!(!caps.allows_inbound(2, ImageFormat::Jpeg));
        assert!(caps.allows_outbound(2, ImageFormat::Gif));
        assert!(!caps.allows_outbound(1, ImageFormat::Gif));
        let mut duplicate = caps.clone();
        duplicate.private_inbound.push(ImageFormat::Jpeg);
        assert!(!duplicate.validate());
    }
}
