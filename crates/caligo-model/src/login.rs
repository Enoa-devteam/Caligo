//! Ephemeral native QQ login observation state.
//!
//! These values travel only over the authenticated local bridge pipe and stay
//! in memory. They are never journaled, persisted or written to logs. A QR
//! image is a short-lived login credential; it is carried as bounded base64 of
//! a PNG while the login window is waiting for a scan, and cleared as soon as
//! the state leaves the pending phases.

use serde::{Deserialize, Serialize};

/// Upper bound for a QR image represented as standard padded base64.
/// A QQ login QR PNG is a few KiB; this leaves generous room without allowing
/// unbounded IPC or management payloads.
pub const MAX_QR_PNG_BASE64_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginPhase {
    Connecting,
    WaitingQr,
    Scanned,
    Confirmed,
    Expired,
    Failed,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginDetail {
    Connected,
    Disconnected,
    QrExpired,
    QrSessionFailed,
    LoginFailed,
    AccountMismatch,
    InvalidQrPicture,
    InvalidIdentity,
    Logout,
    ListenerUnavailable,
    AdmissionRejected,
}

/// Bounded, fixed-label login state. `revision` is monotonic for one observer
/// generation so stale updates can be ignored after a reconnect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginStateSnapshot {
    pub revision: u64,
    pub phase: LoginPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<LoginDetail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qr_png_base64: Option<String>,
}

/// Validate the standard padded base64 prefix of a PNG image without a
/// base64 dependency. The PNG signature (`89 50 4E 47 0D 0A 1A 0A`) encodes to
/// `iVBORw0KGgo`; the full payload length and alphabet are bounded.
pub fn valid_png_base64(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 16
        || bytes.len() > MAX_QR_PNG_BASE64_BYTES
        || bytes.len() % 4 != 0
        || !value.starts_with("iVBORw0KGgo")
    {
        return false;
    }
    let pad = bytes.iter().rev().take_while(|byte| **byte == b'=').count();
    if pad > 2 {
        return false;
    }
    let data = &bytes[..bytes.len() - pad];
    data.iter().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/')
    })
}

impl LoginStateSnapshot {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.revision == 0 {
            return Err("login revision must be positive");
        }
        if let Some(qr) = &self.qr_png_base64 {
            if !valid_png_base64(qr) {
                return Err("invalid login QR PNG base64");
            }
        }
        let qr = self.qr_png_base64.is_some();
        let valid = match self.phase {
            LoginPhase::Connecting => {
                !qr && matches!(self.detail, None | Some(LoginDetail::Connected))
            }
            LoginPhase::WaitingQr => {
                qr && matches!(
                    self.detail,
                    None | Some(LoginDetail::Connected)
                )
            }
            LoginPhase::Scanned => matches!(self.detail, None),
            LoginPhase::Confirmed => !qr && self.detail.is_none(),
            LoginPhase::Expired => {
                !qr && matches!(self.detail, Some(LoginDetail::QrExpired))
            }
            LoginPhase::Failed => {
                !qr
                    && matches!(
                        self.detail,
                        Some(
                            LoginDetail::QrSessionFailed
                                | LoginDetail::LoginFailed
                                | LoginDetail::AccountMismatch
                                | LoginDetail::InvalidQrPicture
                                | LoginDetail::InvalidIdentity
                                | LoginDetail::ListenerUnavailable
                                | LoginDetail::AdmissionRejected
                        )
                    )
            }
            LoginPhase::Offline => {
                !qr
                    && matches!(
                        self.detail,
                        Some(LoginDetail::Disconnected | LoginDetail::Logout)
                    )
            }
        };
        if valid {
            Ok(())
        } else {
            Err("login state and QR presence are inconsistent")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNTHETIC_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==";

    fn snapshot(phase: LoginPhase, detail: Option<LoginDetail>, qr: Option<&str>) -> LoginStateSnapshot {
        LoginStateSnapshot {
            revision: 1,
            phase,
            detail,
            qr_png_base64: qr.map(str::to_owned),
        }
    }

    #[test]
    fn pending_phases_are_the_only_ones_carrying_a_qr() {
        assert!(snapshot(LoginPhase::WaitingQr, None, Some(SYNTHETIC_PNG)).validate().is_ok());
        assert!(snapshot(LoginPhase::Scanned, None, Some(SYNTHETIC_PNG)).validate().is_ok());
        assert!(snapshot(LoginPhase::Scanned, None, None).validate().is_ok());
        assert!(snapshot(
            LoginPhase::Scanned,
            Some(LoginDetail::AccountMismatch),
            None
        )
        .validate()
        .is_err());
        assert!(snapshot(LoginPhase::WaitingQr, None, None).validate().is_err());
        for phase in [LoginPhase::Connecting, LoginPhase::Confirmed, LoginPhase::Offline] {
            let detail = match phase {
                LoginPhase::Offline => Some(LoginDetail::Disconnected),
                _ => None,
            };
            assert!(snapshot(phase, detail, Some(SYNTHETIC_PNG)).validate().is_err());
        }
        assert!(snapshot(LoginPhase::Expired, Some(LoginDetail::QrExpired), Some(SYNTHETIC_PNG)).validate().is_err());
    }

    #[test]
    fn invalid_qr_encodings_and_inconsistent_details_are_rejected() {
        for bad in [
            "",
            "iVBORw0KGgo",
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==",
            "iVBORw0KGgo!!!!",
            "iVBORw0KGgoAAAANSUhEUg====",
            "AAAA",
        ] {
            assert!(!valid_png_base64(bad), "{bad}");
        }
        let mut too_long = "iVBORw0KGgo".to_string();
        too_long.push_str(&"A".repeat(MAX_QR_PNG_BASE64_BYTES));
        assert!(!valid_png_base64(&too_long));
        assert!(snapshot(LoginPhase::Expired, Some(LoginDetail::LoginFailed), None).validate().is_err());
        assert!(snapshot(LoginPhase::Failed, Some(LoginDetail::AccountMismatch), None).validate().is_ok());
        assert!(snapshot(LoginPhase::Failed, None, None).validate().is_err());
        assert!(snapshot(LoginPhase::Offline, Some(LoginDetail::Logout), None).validate().is_ok());
        assert!(snapshot(LoginPhase::Confirmed, Some(LoginDetail::Connected), None).validate().is_err());
        let mut zero = snapshot(LoginPhase::Connecting, None, None);
        zero.revision = 0;
        assert!(zero.validate().is_err());
    }

    #[test]
    fn serde_uses_fixed_snake_case_labels_and_rejects_unknown_fields() {
        let value = serde_json::to_value(snapshot(
            LoginPhase::WaitingQr,
            None,
            Some(SYNTHETIC_PNG),
        )).unwrap();
        assert_eq!(value["phase"], "waiting_qr");
        assert_eq!(value["qr_png_base64"], SYNTHETIC_PNG);
        assert!(serde_json::from_value::<LoginStateSnapshot>(serde_json::json!({
            "revision": 1, "phase": "confirmed", "extra": true
        })).is_err());
    }
}
