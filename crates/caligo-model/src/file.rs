//! Bounded ordinary-file framing for owned outbound file bytes.
//!
//! Caligo accepts only a bounded, non-executable file name and bounded bytes.
//! The native wrapper performs the actual QQ file upload when `sendMsg`
//! receives the single `fileElement`; no OIDB/highway path is implemented here.

pub const MAX_SEND_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_NAME_BYTES: usize = 255;

/// Executable/script/installer formats are explicitly unsupported. Ordinary
/// documents, archives, media and data files remain ordinary files.
const UNSUPPORTED_EXTENSIONS: &[&str] = &[
    "exe", "dll", "com", "bat", "cmd", "scr", "pif", "msi", "msp", "cpl", "hta", "vbs", "vbe",
    "js", "jse", "wsf", "wsh", "ps1", "psm1", "jar", "reg", "lnk", "url", "sys", "drv", "iso",
    "img",
];

const RESERVED_STEMS: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Validate one bounded file name that may be shown in QQ and used as the
/// native cache basename. Path separators, control characters, traversal
/// names, trailing dots/spaces and Windows device stems are rejected.
pub fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > MAX_NAME_BYTES
        || name.trim() != name
        || name == "."
        || name == ".."
        || name.ends_with('.')
        || name.chars().any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    !RESERVED_STEMS.contains(&stem.as_str())
}

fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Supported formats are ordinary files; executable/script/installer formats
/// are explicitly rejected before any spool or native dispatch.
pub fn supported_format(name: &str) -> bool {
    extension(name).is_none_or(|ext| !UNSUPPORTED_EXTENSIONS.contains(&ext.as_str()))
}

/// Validate bytes for an ordinary bounded file. Empty, oversized and
/// unsupported-name inputs are rejected explicitly.
pub fn validate_upload(name: &str, bytes: &[u8]) -> bool {
    valid_name(name)
        && supported_format(name)
        && !bytes.is_empty()
        && bytes.len() <= MAX_SEND_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_file_name_and_format_are_explicit() {
        assert!(valid_name("probe.txt"));
        assert!(valid_name("报告-2026.pdf"));
        assert!(valid_name("archive.tar.gz"));
        assert!(!valid_name(""));
        assert!(!valid_name("."));
        assert!(!valid_name(".."));
        assert!(!valid_name("../probe.txt"));
        assert!(!valid_name("a/b.txt"));
        assert!(!valid_name("a\\b.txt"));
        assert!(!valid_name("bad\nname.txt"));
        assert!(!valid_name(" trailing.txt"));
        assert!(!valid_name("trailing.txt "));
        assert!(!valid_name("trailing.txt."));
        assert!(!valid_name("CON.txt"));
        assert!(!valid_name(&"a".repeat(MAX_NAME_BYTES + 1)));

        assert!(supported_format("probe.txt"));
        assert!(supported_format("no-extension"));
        assert!(!supported_format("setup.EXE"));
        assert!(!supported_format("run.ps1"));
        assert!(!supported_format("lib.dll"));
        assert!(!supported_format("shortcut.lnk"));

        let good = b"bounded ordinary file";
        assert!(validate_upload("probe.txt", good));
        assert!(!validate_upload("probe.txt", b""));
        assert!(!validate_upload("setup.exe", good));
        assert!(!validate_upload("probe.txt", &vec![0u8; MAX_SEND_BYTES + 1]));
    }
}
