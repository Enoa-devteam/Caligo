//! Hex encoding helpers for digest output and identifier hashing.

const LOWER: &[u8; 16] = b"0123456789abcdef";
const UPPER: &[u8; 16] = b"0123456789ABCDEF";

fn encode(bytes: &[u8], digits: &[u8; 16]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(digits[(byte >> 4) as usize] as char);
        out.push(digits[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Lowercase hexadecimal encoding, preserving leading zero nibbles.
pub fn hex_lower(bytes: impl AsRef<[u8]>) -> String {
    encode(bytes.as_ref(), LOWER)
}

/// Uppercase hexadecimal encoding, preserving leading zero nibbles.
pub fn hex_upper(bytes: impl AsRef<[u8]>) -> String {
    encode(bytes.as_ref(), UPPER)
}

#[cfg(test)]
mod tests {
    use super::{hex_lower, hex_upper};

    #[test]
    fn hex_preserves_leading_zero_nibbles_and_case() {
        assert_eq!(hex_lower([0x00, 0x0f, 0xf0, 0xff]), "000ff0ff");
        assert_eq!(hex_upper([0x00, 0x0f, 0xf0, 0xff]), "000FF0FF");
        assert_eq!(hex_lower([]), "");
    }
}
