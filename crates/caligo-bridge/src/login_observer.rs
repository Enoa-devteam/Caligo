//! Native QQ login observer and research probe surface.
//!
//! The JS side registers a Proxy listener on the existing headed QQ login
//! service in observer mode (no initConfig/connect/getQRCodePicture calls).
//! Rust drains only bounded, validated fields. Observer mode may carry the QR
//! PNG for the authenticated management page; research probe mode never puts
//! QR contents, `qrcodeUrl` or identity strings into the report.

use std::sync::atomic::{AtomicBool, Ordering};

use caligo_model::login::{valid_png_base64, LoginDetail, LoginPhase, LoginStateSnapshot};
use serde_json::{json, Map, Value};

static OBSERVER_ARMED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginMode {
    Observer,
    Probe,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginPollError {
    NoCurrentContext,
    Script,
    Invalid,
}

impl LoginPollError {
    pub fn label(&self) -> &'static str {
        match self {
            Self::NoCurrentContext => "no_current_context",
            Self::Script => "script_error",
            Self::Invalid => "invalid_state",
        }
    }
}

pub fn armed() -> bool {
    OBSERVER_ARMED.load(Ordering::Acquire)
}

#[doc(hidden)]
pub fn reset_for_test() {
    OBSERVER_ARMED.store(false, Ordering::Release);
}

fn run(config: &Value) -> Result<String, crate::qq_v8::V8Error> {
    let script = format!("({})({})", include_str!("login_observer.js"), config);
    crate::qq_v8::run_fixed_query_script(&script)
}

fn map_v8(error: crate::qq_v8::V8Error) -> LoginPollError {
    match error {
        crate::qq_v8::V8Error::NoCurrentContext => LoginPollError::NoCurrentContext,
        _ => LoginPollError::Script,
    }
}

/// Research-only controlled native login-service call (explicitly gated by
/// the probe CLI; never used by the product observer path).
pub fn control(op: &str) -> Result<String, crate::qq_v8::V8Error> {
    run(&json!({"action": "control", "op": op}))
}

pub fn start(mode: LoginMode, expected_account: Option<&str>) -> Result<String, crate::qq_v8::V8Error> {
    let mut config = json!({
        "action": "start",
        "mode": match mode { LoginMode::Observer => "observer", LoginMode::Probe => "probe" },
    });
    if let Some(account) = expected_account {
        config["expected_account"] = json!(account);
    }
    let output = run(&config)?;
    if output.starts_with("ARMED") || output.starts_with("ALREADY") {
        OBSERVER_ARMED.store(true, Ordering::Release);
    }
    Ok(output)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObserverUpdate {
    pub snapshot: LoginStateSnapshot,
    /// Fixed callback names only; raw callback arguments stay out of the
    /// product path (the research probe retains separately sanitized shapes).
    pub events: Vec<&'static str>,
    pub event_overflow: bool,
}

pub fn poll_observer() -> Result<Option<ObserverUpdate>, LoginPollError> {
    let output = run(&json!({"action": "poll"})).map_err(map_v8)?;
    if output == "NOT_ARMED" {
        return Ok(None);
    }
    if output.starts_with("ERR:") || output.len() > 256 * 1024 {
        return Err(LoginPollError::Script);
    }
    let value: Value = serde_json::from_str(&output).map_err(|_| LoginPollError::Invalid)?;
    if value.get("stopped").and_then(Value::as_bool) == Some(true) {
        return Ok(None);
    }
    let revision = value
        .get("revision")
        .and_then(Value::as_u64)
        .filter(|revision| *revision > 0)
        .ok_or(LoginPollError::Invalid)?;
    let phase = decode_phase(value.get("phase")).ok_or(LoginPollError::Invalid)?;
    let detail = match value.get("detail") {
        None | Some(Value::Null) => None,
        Some(other) => Some(decode_detail(other).ok_or(LoginPollError::Invalid)?),
    };
    let qr = match value.get("qr_png_base64") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if valid_png_base64(text) => Some(text.clone()),
        _ => return Err(LoginPollError::Invalid),
    };
    let snapshot = LoginStateSnapshot {
        revision,
        phase,
        detail,
        qr_png_base64: qr,
    };
    snapshot.validate().map_err(|_| LoginPollError::Invalid)?;
    let mut events = Vec::new();
    if let Some(items) = value.get("events").and_then(Value::as_array) {
        for item in items.iter().take(64) {
            let kind = item
                .get("kind")
                .and_then(Value::as_str)
                .and_then(|kind| CALLBACK_KINDS.iter().copied().find(|known| *known == kind))
                .unwrap_or("other_callback");
            events.push(kind);
        }
    }
    let event_overflow = value
        .get("event_overflow")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(Some(ObserverUpdate {
        snapshot,
        events,
        event_overflow,
    }))
}

pub fn stop() -> Result<String, crate::qq_v8::V8Error> {
    let output = run(&json!({"action": "stop"}))?;
    if output.starts_with("STOPPED") || output.starts_with("NOT_ARMED") || output.starts_with("ALREADY_STOPPED") {
        OBSERVER_ARMED.store(false, Ordering::Release);
    }
    Ok(output)
}

pub fn request_qr() -> Result<String, crate::qq_v8::V8Error> {
    run(&json!({"action": "request_qr"}))
}

/// Poll and sanitize the research probe snapshot. All strings retained are
/// fixed labels or safe method names; QR contents and identity values are
/// never copied into the result, even if the JS side were to include them.
pub fn poll_probe() -> Result<Option<Value>, LoginPollError> {
    let output = run(&json!({"action": "poll"})).map_err(map_v8)?;
    if output == "NOT_ARMED" {
        return Ok(None);
    }
    if output.starts_with("ERR:") || output.len() > 512 * 1024 {
        return Err(LoginPollError::Script);
    }
    let raw: Value = serde_json::from_str(&output).map_err(|_| LoginPollError::Invalid)?;
    let sanitized = sanitize_probe_snapshot(&raw).ok_or(LoginPollError::Invalid)?;
    let text = serde_json::to_string(&sanitized).map_err(|_| LoginPollError::Invalid)?;
    if text.len() > 256 * 1024 {
        return Err(LoginPollError::Invalid);
    }
    Ok(Some(sanitized))
}

fn decode_phase(value: Option<&Value>) -> Option<LoginPhase> {
    match value?.as_str()? {
        "connecting" => Some(LoginPhase::Connecting),
        "waiting_qr" => Some(LoginPhase::WaitingQr),
        "scanned" => Some(LoginPhase::Scanned),
        "confirmed" => Some(LoginPhase::Confirmed),
        "expired" => Some(LoginPhase::Expired),
        "failed" => Some(LoginPhase::Failed),
        "offline" => Some(LoginPhase::Offline),
        _ => None,
    }
}

fn decode_detail(value: &Value) -> Option<LoginDetail> {
    match value.as_str()? {
        "connected" => Some(LoginDetail::Connected),
        "disconnected" => Some(LoginDetail::Disconnected),
        "qr_expired" => Some(LoginDetail::QrExpired),
        "qr_session_failed" => Some(LoginDetail::QrSessionFailed),
        "login_failed" => Some(LoginDetail::LoginFailed),
        "account_mismatch" => Some(LoginDetail::AccountMismatch),
        "invalid_qr_picture" => Some(LoginDetail::InvalidQrPicture),
        "invalid_identity" => Some(LoginDetail::InvalidIdentity),
        "logout" => Some(LoginDetail::Logout),
        "listener_unavailable" => Some(LoginDetail::ListenerUnavailable),
        _ => None,
    }
}

const CALLBACK_KINDS: &[&str] = &[
    "onQRCodeGetPicture",
    "onQRCodeSessionUserScaned",
    "onQRCodeLoginSucceed",
    "onQRCodeSessionFailed",
    "onLoginConnected",
    "onLoginDisConnected",
    "onLoginConnecting",
    "onLoginState",
    "onLoginFailed",
    "onLogoutSucceed",
    "onLogoutFailed",
    "onUserLoggedIn",
    "onQRCodeSessionQuickLoginFailed",
    "onPasswordLoginFailed",
    "onQQLoginNumLimited",
    "onQRCodeLoginPollingStarted",
    "onLoginRecordUpdate",
];

const LABELS: &[&str] = &[
    "missing",
    "null",
    "number",
    "boolean",
    "string",
    "object",
    "function",
    "undefined",
    "error",
    "other",
    "decimal",
    "uid",
    "empty",
    "short",
    "data_image_png_base64",
    "data_other",
    "plain",
    "none",
    "https",
    "http",
    "data",
    "pass",
    "fail",
    "error_label",
    "promise",
];

fn safe_label(value: &Value) -> Option<Value> {
    let text = value.as_str()?;
    LABELS.contains(&text).then(|| json!(text))
}

fn safe_identifier(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'?' | b'@' | b'.' | b'-'))
}

fn sanitize_string_list(value: Option<&Value>) -> Vec<Value> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .take(96)
        .filter_map(Value::as_str)
        .filter(|text| safe_identifier(text))
        .map(|text| json!(text))
        .collect()
}

fn sanitize_surface(value: &Value) -> Option<Value> {
    let obj = value.as_object()?;
    let mut out = Map::new();
    if let Some(flag) = obj.get("class_available").and_then(Value::as_bool) {
        out.insert("class_available".into(), json!(flag));
    }
    for key in ["class_keys", "class_proto", "instance_keys", "instance_proto"] {
        if obj.contains_key(key) {
            out.insert(key.into(), Value::Array(sanitize_string_list(obj.get(key))));
        }
    }
    let method_entry = |value: &Value| -> Option<Value> {
        let entry = value.as_object()?;
        let kind = safe_label(entry.get("type")?)?;
        let mut out = Map::new();
        out.insert("type".into(), kind);
        if let Some(arity) = entry.get("arity").and_then(Value::as_u64) {
            if arity <= 64 {
                out.insert("arity".into(), json!(arity));
            }
        }
        Some(Value::Object(out))
    };
    if let Some(get) = obj.get("static_get") {
        if let Some(entry) = method_entry(get) {
            out.insert("static_get".into(), entry);
        }
    }
    for key in ["static_methods", "instance_methods"] {
        if let Some(methods) = obj.get(key).and_then(Value::as_object) {
            let mut map = Map::new();
            for (name, entry) in methods.iter().take(96) {
                if safe_identifier(name) {
                    if let Some(entry) = method_entry(entry) {
                        map.insert(name.clone(), entry);
                    }
                }
            }
            out.insert(key.into(), Value::Object(map));
        }
    }
    Some(Value::Object(out))
}

fn sanitize_shape(value: &Value, depth: u8) -> Option<Value> {
    if depth > 3 {
        return None;
    }
    match value {
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                if (-2_147_483_648..=2_147_483_647).contains(&value) {
                    return Some(json!(value));
                }
            }
            number.as_u64().filter(|v| *v <= 1_000_000_000).map(|v| json!(v))
        }
        Value::Bool(flag) => Some(json!(flag)),
        Value::String(_) => safe_label(value),
        Value::Array(items) => {
            if items.len() > 32 {
                return None;
            }
            let mut out = Vec::new();
            for item in items {
                out.push(sanitize_shape(item, depth + 1)?);
            }
            Some(Value::Array(out))
        }
        Value::Object(obj) => {
            let mut out = Map::new();
            for (key, item) in obj.iter().take(32) {
                if !safe_identifier(key) {
                    continue;
                }
                if key == "keys" {
                    out.insert(key.clone(), Value::Array(sanitize_string_list(Some(item))));
                    continue;
                }
                if let Some(item) = sanitize_shape(item, depth + 1) {
                    out.insert(key.clone(), item);
                }
            }
            Some(Value::Object(out))
        }
        Value::Null => None,
    }
}

fn sanitize_event(value: &Value) -> Option<Value> {
    let obj = value.as_object()?;
    let kind = obj.get("kind")?.as_str()?;
    if !CALLBACK_KINDS.contains(&kind) {
        return None;
    }
    let order = obj.get("order")?.as_u64().filter(|v| *v > 0 && *v <= 1_000_000)?;
    let tid = match obj.get("tid") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().filter(|n| *n > 0 && *n <= u32::MAX as u64)?),
    };
    let phase_before = obj.get("phase_before")?.as_str()?;
    let phase_after = obj.get("phase_after")?.as_str()?;
    let phases = ["connecting", "waiting_qr", "scanned", "confirmed", "expired", "failed", "offline"];
    if !phases.contains(&phase_before) || !phases.contains(&phase_after) {
        return None;
    }
    let args = obj.get("args")?.as_array()?;
    if args.len() > 4 {
        return None;
    }
    let mut clean_args = Vec::new();
    for arg in args {
        clean_args.push(sanitize_shape(arg, 0)?);
    }
    Some(json!({
        "order": order,
        "kind": kind,
        "tid": tid,
        "phase_before": phase_before,
        "phase_after": phase_after,
        "args": clean_args,
    }))
}

fn sanitize_callback_counts(value: &Value) -> Value {
    let mut out = Map::new();
    if let Some(obj) = value.as_object() {
        for kind in CALLBACK_KINDS {
            if let Some(count) = obj.get(*kind).and_then(Value::as_u64) {
                out.insert((*kind).into(), json!(count.min(4_294_967_295)));
            }
        }
    }
    Value::Object(out)
}

fn sanitize_refresh_result(value: &Value) -> Option<Value> {
    let obj = value.as_object()?;
    let kind = obj.get("type")?.as_str()?;
    if !["number", "boolean", "string", "object", "undefined", "promise", "error"].contains(&kind) {
        return None;
    }
    let mut out = Map::new();
    out.insert("type".into(), json!(kind));
    if let Some(flag) = obj.get("value").and_then(Value::as_bool) {
        out.insert("value".into(), json!(flag));
    }
    if let Some(error) = obj.get("error").and_then(Value::as_str) {
        if error.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && error.len() <= 32 {
            out.insert("error".into(), json!(error));
        }
    }
    Some(Value::Object(out))
}

fn sanitize_probe_snapshot(raw: &Value) -> Option<Value> {
    let obj = raw.as_object()?;
    let phase = obj.get("phase")?.as_str()?;
    let phases = ["connecting", "waiting_qr", "scanned", "confirmed", "expired", "failed", "offline"];
    if !phases.contains(&phase) {
        return None;
    }
    let detail = match obj.get("detail") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let details = [
                "connected", "disconnected", "qr_expired", "qr_session_failed", "login_failed",
                "account_mismatch", "invalid_qr_picture", "invalid_identity", "logout",
                "listener_unavailable",
            ];
            details
                .contains(&text.as_str())
                .then(|| json!(text))
        }
        _ => None,
    };
    let revision = obj.get("revision")?.as_u64()?.clamp(1, 9_007_199_254_740_991);
    let stopped = obj.get("stopped").and_then(Value::as_bool).unwrap_or(false);
    let registration = match obj.get("listener_registration").and_then(Value::as_str) {
        Some(
            label @ ("registered" | "removed" | "add_failed" | "id_invalid" | "remove_unknown" | "unknown"),
        ) => json!(label),
        _ => json!("unknown"),
    };
    let qr_present = obj.get("qr_present").and_then(Value::as_bool).unwrap_or(false);
    let qr_shape = obj.get("qr_shape").and_then(|v| sanitize_shape(v, 0)).unwrap_or(Value::Null);
    let mut events = Vec::new();
    if let Some(items) = obj.get("events").and_then(Value::as_array) {
        for item in items.iter().take(128) {
            if let Some(event) = sanitize_event(item) {
                events.push(event);
            }
        }
    }
    let event_overflow = obj.get("event_overflow").and_then(Value::as_bool).unwrap_or(false)
        || obj.get("events").and_then(Value::as_array).is_some_and(|items| items.len() > 128);
    let surface = obj.get("surface").and_then(sanitize_surface).unwrap_or(Value::Null);
    let refresh_result = obj
        .get("refresh_result")
        .and_then(sanitize_refresh_result)
        .unwrap_or(Value::Null);
    let control_promise = obj
        .get("control_promise")
        .and_then(Value::as_object)
        .and_then(|promise| {
            let op = promise.get("op")?.as_str()?;
            let status = promise.get("status")?.as_str()?;
            if !safe_identifier(op) || !["pending", "resolved", "rejected"].contains(&status) {
                return None;
            }
            let mut out = Map::new();
            out.insert("op".into(), json!(op));
            out.insert("status".into(), json!(status));
            if let Some(error) = promise
                .get("error")
                .and_then(Value::as_str)
                .filter(|error| error.len() <= 32 && error.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            {
                out.insert("error".into(), json!(error));
            }
            Some(Value::Object(out))
        })
        .unwrap_or(Value::Null);
    let refresh_requested = obj.get("refresh_requested").and_then(Value::as_bool).unwrap_or(false);
    let listener_id_shape = obj
        .get("listener_id_shape")
        .and_then(|v| sanitize_shape(v, 0))
        .unwrap_or(Value::Null);
    Some(json!({
        "phase": phase,
        "detail": detail,
        "revision": revision,
        "stopped": stopped,
        "listener_registration": registration,
        "qr_present": qr_present,
        "qr_shape": qr_shape,
        "events": events,
        "event_overflow": event_overflow,
        "callback_counts": sanitize_callback_counts(obj.get("callback_counts").unwrap_or(&Value::Null)),
        "refresh_requested": refresh_requested,
        "refresh_result": refresh_result,
        "control_promise": control_promise,
        "listener_id_shape": listener_id_shape,
        "surface": surface,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_sanitizer_drops_raw_qr_identity_and_unknown_callbacks() {
        let raw = json!({
            "phase": "waiting_qr",
            "detail": null,
            "revision": 2,
            "stopped": false,
            "listener_registration": "registered",
            "qr_png_base64": "iVBORw0KGgoPRIVATE_QR",
            "qr_present": true,
            "qr_shape": {
                "type": "object", "keys": ["pngBase64QrcodeData", "qrcodeUrl"],
                "fields": {"png_length": 1234, "png_prefix": "data_image_png_base64",
                    "png_bytes_valid": true, "qrcode_url": {"type": "string", "length": 44, "prefix": "https"}}
            },
            "events": [
                {"order": 1, "kind": "onQRCodeGetPicture", "tid": 77, "phase_before": "connecting",
                 "phase_after": "waiting_qr", "args": [
                    {"type": "object", "keys": ["pngBase64QrcodeData"], "fields": {"png_type": "string"}}
                 ]},
                {"order": 2, "kind": "PRIVATE_CALLBACK", "tid": 1, "phase_before": "connecting",
                 "phase_after": "failed", "args": []},
                {"order": 3, "kind": "onQRCodeLoginSucceed", "tid": 77, "phase_before": "scanned",
                 "phase_after": "confirmed", "args": [
                    {"type": "object", "fields": {"uin": {"type": "string", "kind": "decimal", "length": 10},
                     "uin_matches_expected": true}}
                 ]}
            ],
            "callback_counts": {"onQRCodeGetPicture": 1, "PRIVATE": 9},
            "refresh_result": {"type": "boolean", "value": true},
            "control_promise": {"op": "session-offline", "status": "rejected", "error": "Error"},
            "listener_id_shape": {"type": "string", "kind": "decimal", "length": 2},
            "surface": {
                "class_available": true,
                "class_keys": ["get", "PRIVATE SPACE"],
                "instance_keys": ["addKernelLoginListener", "removeKernelLoginListener"],
                "static_get": {"type": "function", "arity": 0},
                "instance_methods": {"addKernelLoginListener": {"type": "function", "arity": 1}}
            }
        });
        let clean = sanitize_probe_snapshot(&raw).unwrap();
        let text = clean.to_string();
        assert!(!text.contains("PRIVATE"));
        assert!(!text.contains("iVBORw0KGgo"));
        assert_eq!(clean["phase"], "waiting_qr");
        assert_eq!(clean["events"].as_array().unwrap().len(), 2);
        assert_eq!(clean["events"][1]["kind"], "onQRCodeLoginSucceed");
        assert_eq!(clean["callback_counts"], json!({"onQRCodeGetPicture": 1}));
        assert_eq!(
            clean["control_promise"],
            json!({"op": "session-offline", "status": "rejected", "error": "Error"})
        );
        assert_eq!(clean["surface"]["class_keys"], json!(["get"]));
        assert_eq!(clean["surface"]["instance_methods"]["addKernelLoginListener"]["arity"], 1);
    }

    #[test]
    fn observer_snapshot_decoder_is_strict() {
        let valid_qr = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==";
        let value = json!({"phase":"waiting_qr","detail":null,"revision":2,"qr_png_base64":valid_qr});
        let revision = value["revision"].as_u64().unwrap();
        let phase = decode_phase(value.get("phase")).unwrap();
        assert_eq!(phase, LoginPhase::WaitingQr);
        let snapshot = LoginStateSnapshot {
            revision,
            phase,
            detail: None,
            qr_png_base64: value["qr_png_base64"].as_str().map(str::to_owned),
        };
        assert!(snapshot.validate().is_ok());
        assert!(decode_phase(Some(&json!("PRIVATE"))).is_none());
        assert!(decode_detail(&json!("PRIVATE")).is_none());
    }
}
