//! One-shot research login probe (research build only).
//!
//! Registers the native login listener through the shared login observer
//! script on a fresh pre-login headed QQ instance, records bounded callback
//! shapes/order/thread IDs for a bounded window, optionally requests one QR
//! refresh only when the caller explicitly allowed it, then removes the
//! listener and writes a local-evidence result without QR or identity values.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::login_observer::{self, LoginMode};

pub mod code {
    pub const OK: u32 = 0;
    pub const ERR_NOT_BOOTSTRAPPED: u32 = 1;
    pub const ERR_V8_RESOLVE: u32 = 2;
    pub const ERR_BUSY: u32 = 3;
    pub const ERR_WAKE: u32 = 4;
    pub const ERR_TIMEOUT: u32 = 5;
    pub const ERR_V8: u32 = 6;
    pub const ERR_REPORT: u32 = 7;
    pub const ERR_BAD_TIMEOUT: u32 = 8;
    pub const ERR_STOP: u32 = 9;
}

const MAX_EVENTS: usize = 128;
const MAX_RESULT_BYTES: usize = 256 * 1024;

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn sanitize_start_detail(output: &str) -> String {
    output
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(240)
        .collect::<String>()
        .trim()
        .to_string()
}

fn safe_start_label(output: &str) -> &'static str {
    if output.starts_with("ARMED") {
        "armed"
    } else if output.starts_with("ALREADY") {
        "already_armed"
    } else if output.starts_with("ERR:listener_add") {
        "listener_add_error"
    } else if output.starts_with("ERR:bind_") {
        "start_bind_error"
    } else if output.starts_with("ERR:class_") {
        "start_class_error"
    } else if output.starts_with("ERR:get_") {
        "start_get_error"
    } else if output.starts_with("ERR:surface_") {
        "start_surface_error"
    } else if output.starts_with("ERR:add_") {
        "start_add_error"
    } else if output.starts_with("ERR:init_") {
        "start_init_error"
    } else if output.starts_with("ERR:login_service_missing") {
        "login_service_missing"
    } else if output.starts_with("ERR:login_service_unavailable") {
        "login_service_unavailable"
    } else if output.starts_with("ERR:missing_expected_account") {
        "missing_expected_account"
    } else if output.starts_with("ERR:invalid_expected_account") {
        "invalid_expected_account"
    } else if output.starts_with("ERR:") {
        "start_error"
    } else {
        "unexpected"
    }
}

fn stop_label(result: &Result<String, crate::qq_v8::V8Error>) -> (&'static str, bool) {
    match result {
        Ok(output) if output.starts_with("STOPPED") => {
            let pass = output.contains("stop_probe=pass");
            (if pass { "stopped_pass" } else { "stopped_probe_failed" }, pass)
        }
        Ok(output) if output.starts_with("NOT_ARMED") || output.starts_with("ALREADY_STOPPED") => {
            ("not_armed", true)
        }
        Ok(output) if output.starts_with("ERR:listener_remove_failed") => {
            ("listener_remove_failed", false)
        }
        Ok(output) if output.starts_with("ERR:listener_remove_surface_missing") => {
            ("listener_remove_surface_missing", false)
        }
        Ok(_) => ("stop_error", false),
        Err(crate::qq_v8::V8Error::NoCurrentContext) => ("stop_no_context", false),
        Err(_) => ("stop_error", false),
    }
}

struct State {
    done: bool,
    failed: Option<u32>,
    started: Option<Instant>,
    start_label: &'static str,
    start_detail: String,
    thread_observer: bool,
    refresh_enabled: bool,
    refresh_called: bool,
    refresh_at: Duration,
    qr_seen: bool,
    confirm_linger: Duration,
    confirmed_at: Option<Instant>,
    phase_failed_at: Option<Instant>,
    offline_at: Option<Instant>,
    latest: Option<Value>,
    events: Vec<Value>,
    event_overflow: bool,
    callback_counts: Value,
    surface: Value,
    refresh_requested: bool,
    refresh_result: Value,
    control_op: Option<&'static str>,
    control_plan: Vec<&'static str>,
    control_next: usize,
    control_delay: Duration,
    control_called: bool,
    control_called_at: Option<Instant>,
    control_result: Value,
    control_results: Vec<Value>,
    stop_attempted: bool,
    stop_label: &'static str,
    stop_ok: bool,
    status: &'static str,
}

impl State {
    fn new(
        request_qr: bool,
        control_op: Option<&'static str>,
        confirm_linger: Duration,
        window: Duration,
    ) -> Self {
        let control_plan = control_op
            .map(|op| op.split(',').filter(|part| !part.is_empty()).take(3).collect())
            .unwrap_or_default();
        Self {
            done: false,
            failed: None,
            started: None,
            start_label: "not_started",
            start_detail: String::new(),
            thread_observer: false,
            refresh_enabled: request_qr,
            refresh_called: false,
            refresh_at: (window / 2).max(Duration::from_millis(1_000)).min(Duration::from_secs(10)),
            qr_seen: false,
            confirm_linger,
            confirmed_at: None,
            phase_failed_at: None,
            offline_at: None,
            latest: None,
            events: Vec::new(),
            event_overflow: false,
            callback_counts: json!({}),
            surface: Value::Null,
            refresh_requested: false,
            refresh_result: Value::Null,
            control_op,
            control_plan,
            control_next: 0,
            control_delay: Duration::from_millis(12_000),
            control_called: false,
            control_called_at: None,
            control_result: Value::Null,
            control_results: Vec::new(),
            stop_attempted: false,
            stop_label: "not_attempted",
            stop_ok: false,
            status: "running",
        }
    }
}

fn merge_poll(state: &mut State, poll: Value) -> bool {
    let mut had_events = false;
    if let Some(items) = poll.get("events").and_then(Value::as_array) {
        had_events = !items.is_empty();
        for item in items {
            if state.events.len() < MAX_EVENTS {
                state.events.push(item.clone());
            } else {
                state.event_overflow = true;
            }
        }
    }
    if poll.get("event_overflow").and_then(Value::as_bool) == Some(true) {
        state.event_overflow = true;
    }
    if let Some(surface) = poll.get("surface") {
        if !surface.is_null() {
            state.surface = surface.clone();
        }
    }
    if let Some(counts) = poll.get("callback_counts") {
        if counts.is_object() {
            state.callback_counts = counts.clone();
        }
    }
    if poll.get("qr_present").and_then(Value::as_bool) == Some(true) {
        state.qr_seen = true;
    }
    if let Some(refresh) = poll.get("refresh_result") {
        if !refresh.is_null() {
            state.refresh_result = refresh.clone();
        }
    }
    if poll.get("refresh_requested").and_then(Value::as_bool) == Some(true) {
        state.refresh_requested = true;
    }
    if poll.get("phase").and_then(Value::as_str) == Some("confirmed") && state.confirmed_at.is_none() {
        state.confirmed_at = Some(Instant::now());
    }
    match poll.get("phase").and_then(Value::as_str) {
        Some("failed") if state.phase_failed_at.is_none() => {
            state.phase_failed_at = Some(Instant::now());
        }
        Some("offline") if state.offline_at.is_none() => {
            state.offline_at = Some(Instant::now());
        }
        _ => {}
    }
    state.latest = Some(poll);
    had_events
}

fn write_intermediate(state: &State, output: &PathBuf, window_ms: u32) {
    if state.done {
        return;
    }
    let document = report_document(state, window_ms, state.refresh_enabled);
    let Ok(bytes) = serde_json::to_vec_pretty(&document) else {
        return;
    };
    if bytes.len() <= MAX_RESULT_BYTES {
        let _ = std::fs::write(output, bytes);
    }
}

fn report_document(state: &State, window_ms: u32, request_qr: bool) -> Value {
    let latest = state.latest.as_ref();
    let phase = latest.and_then(|v| v.get("phase")).cloned().unwrap_or(Value::Null);
    let detail = latest.and_then(|v| v.get("detail")).cloned().unwrap_or(Value::Null);
    let revision = latest.and_then(|v| v.get("revision")).cloned().unwrap_or(Value::Null);
    let registration = latest
        .and_then(|v| v.get("listener_registration"))
        .cloned()
        .unwrap_or(Value::Null);
    let qr_shape = latest.and_then(|v| v.get("qr_shape")).cloned().unwrap_or(Value::Null);
    let control_promise = latest
        .and_then(|v| v.get("control_promise"))
        .cloned()
        .unwrap_or(Value::Null);
    let listener_id_shape = latest
        .and_then(|v| v.get("listener_id_shape"))
        .cloned()
        .unwrap_or(Value::Null);
    json!({
        "schema": 1,
        "captured_unix_ms": unix_ms_now(),
        "pid": std::process::id(),
        "window_ms": window_ms,
        "request_qr": request_qr,
        "status": state.status,
        "listener_start": state.start_label,
        "listener_start_detail": state.start_detail,
        "thread_observer": state.thread_observer,
        "surface": state.surface,
        "state": {
            "phase": phase,
            "detail": detail,
            "revision": revision,
            "listener_registration": registration,
            "listener_id_shape": listener_id_shape,
            "qr_seen": state.qr_seen,
            "qr_shape": qr_shape,
        },
        "events": state.events,
        "event_overflow": state.event_overflow,
        "callback_counts": state.callback_counts,
        "refresh_requested": state.refresh_requested,
        "refresh_result": state.refresh_result,
        "control_op": state.control_op.unwrap_or("none"),
        "control_result": state.control_result,
        "control_results": state.control_results,
        "control_promise": control_promise,
        "stop": {
            "attempted": state.stop_attempted,
            "ok": state.stop_ok,
            "result": state.stop_label,
        },
        "raw_qr_written": false,
        "raw_identity_written": false,
        "raw_chat_text_written": false,
    })
}

struct StateInternal {
    state: State,
    window_ms: u32,
}

fn finish_and_write(
    internal: &mut StateInternal,
    output: &PathBuf,
    status: &'static str,
    code_override: Option<u32>,
    tx: &mpsc::SyncSender<Result<(), u32>>,
) {
    if internal.state.done {
        return;
    }
    internal.state.status = status;
    internal.state.done = true;
    let document = report_document(
        &internal.state,
        internal.window_ms,
        internal.state.refresh_enabled,
    );
    let bytes = serde_json::to_vec_pretty(&document);
    let written = bytes
        .ok()
        .filter(|bytes| bytes.len() <= MAX_RESULT_BYTES)
        .and_then(|bytes| std::fs::write(output, bytes).ok())
        .is_some();
    let code = code_override.unwrap_or(if !written {
        code::ERR_REPORT
    } else if internal.state.stop_attempted && !internal.state.stop_ok {
        code::ERR_STOP
    } else if internal.state.failed.is_some() {
        internal.state.failed.unwrap_or(code::ERR_V8)
    } else {
        code::OK
    });
    crate::qq_entry::append_stage_simple(
        "login_probe",
        code == code::OK,
        match status {
        "confirmed_observed" => "confirmed callback observed; bounded result written locally",
        "failed_observed" => "failed callback observed; bounded result written locally",
        "offline_observed" => "offline callback observed; bounded result written locally",
        "control_observed" => "controlled method experiment observed; bounded result written locally",
        "window_elapsed" => "observation window elapsed; bounded result written locally",
            "start_failed" => "login listener start failed; bounded result written locally",
            "stop_failed" => "login listener stop or removal was not verified",
            "timeout" => "outer timeout; probe stopped or retained without retry",
            _ => "bounded login probe result written locally",
        },
    );
    let _ = tx.try_send(if code == code::OK { Ok(()) } else { Err(code) });
}

pub fn run(
    expected_account: Option<u64>,
    request_qr: bool,
    control_op: Option<&'static str>,
    confirm_linger_ms: u32,
    output_path: PathBuf,
    window_ms: u32,
) -> u32 {
    if !(1_000..=180_000).contains(&window_ms) {
        return code::ERR_BAD_TIMEOUT;
    }
    if !crate::qq_entry::is_ready() {
        return code::ERR_NOT_BOOTSTRAPPED;
    }
    let qqnt_base = crate::qq_entry::qqnt_base();
    let Some(syms) = crate::qq_v8::V8Symbols::resolve(qqnt_base, "") else {
        return code::ERR_V8_RESOLVE;
    };
    crate::qq_v8::store_symbols_raw(syms);

    let (tx, rx) = mpsc::sync_channel::<Result<(), u32>>(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let hook_cancelled = cancelled.clone();
    let hook_output = output_path;
    let hook_tx = tx.clone();
    let expected = expected_account.map(|account| account.to_string());
    let hook_state = Arc::new(Mutex::new(StateInternal {
        state: State::new(
            request_qr,
            control_op,
            Duration::from_millis(u64::from(confirm_linger_ms)),
            Duration::from_millis(window_ms as u64),
        ),
        window_ms,
    }));
    let hook_window = Duration::from_millis(window_ms as u64);

    let installed = crate::qq_entry::try_install_drain_hook(Box::new(move || {
        let Ok(mut guard) = hook_state.try_lock() else { return 0; };
        if guard.state.done {
            return 0;
        }
        if hook_cancelled.load(Ordering::Acquire) {
            if guard.state.started.is_some() {
                let result = login_observer::stop();
                let (label, ok) = stop_label(&result);
                guard.state.stop_attempted = true;
                guard.state.stop_label = label;
                guard.state.stop_ok = ok;
            }
            finish_and_write(&mut *guard, &hook_output, "timeout", Some(code::ERR_TIMEOUT), &hook_tx);
            return 1;
        }
        if guard.state.started.is_none() {
            if crate::qq_v8::install_login_thread_observer() {
                guard.state.thread_observer = true;
            }
            let result = login_observer::start(LoginMode::Probe, expected.as_deref());
            match result {
                Ok(output) => {
                    guard.state.start_label = safe_start_label(&output);
                    guard.state.start_detail = sanitize_start_detail(&output);
                    if output.starts_with("ARMED") || output.starts_with("ALREADY") {
                        guard.state.started = Some(Instant::now());
                        crate::qq_entry::append_stage_simple(
                            "login_probe_armed",
                            true,
                            guard.state.start_label,
                        );
                    } else {
                        guard.state.failed = Some(code::ERR_V8);
                        finish_and_write(
                            &mut *guard,
                            &hook_output,
                            "start_failed",
                            Some(code::ERR_V8),
                            &hook_tx,
                        );
                        return 1;
                    }
                }
                Err(crate::qq_v8::V8Error::NoCurrentContext) => return 0,
                Err(_) => {
                    guard.state.failed = Some(code::ERR_V8);
                    finish_and_write(&mut *guard, &hook_output, "start_failed", Some(code::ERR_V8), &hook_tx);
                    return 1;
                }
            }
        }
        let poll_had_events = match login_observer::poll_probe() {
            Ok(Some(poll)) => merge_poll(&mut guard.state, poll),
            Ok(None) => false,
            Err(login_observer::LoginPollError::NoCurrentContext) => return 0,
            Err(_) => {
                guard.state.failed = Some(code::ERR_V8);
                finish_and_write(&mut *guard, &hook_output, "start_failed", Some(code::ERR_V8), &hook_tx);
                return 1;
            }
        };
        if poll_had_events {
            write_intermediate(&guard.state, &hook_output, window_ms);
        }
        let started = guard.state.started.expect("started above");
        let elapsed = started.elapsed();
        if guard.state.refresh_enabled
            && !guard.state.refresh_called
            && !guard.state.qr_seen
            && elapsed >= guard.state.refresh_at
        {
            guard.state.refresh_called = true;
            guard.state.refresh_requested = true;
            if let Ok(output) = login_observer::request_qr() {
                if output.starts_with("REQUESTED:") {
                    guard.state.refresh_result = json!({
                        "type": output.trim_start_matches("REQUESTED:"),
                        "requested": true,
                    });
                } else if output.starts_with("ERR:") {
                    guard.state.refresh_result = json!({
                        "type": "error",
                        "requested": false,
                        "error": "refresh_error",
                    });
                }
            }
        }
        if let Some(op) = guard.state.control_plan.get(guard.state.control_next).copied() {
            let due = guard.state.control_delay
                + Duration::from_secs(3 * guard.state.control_next as u64);
            if elapsed >= due {
                guard.state.control_next += 1;
                if guard.state.control_next == guard.state.control_plan.len() {
                    guard.state.control_called = true;
                    guard.state.control_called_at = Some(Instant::now());
                }
                let (ok, detail, result) = match login_observer::control(op) {
                    Ok(output) => {
                        let value = serde_json::from_str::<Value>(&output)
                            .unwrap_or_else(|_| Value::String(sanitize_start_detail(&output)));
                        (true, op, value)
                    }
                    Err(_) => (false, op, json!({"op": op, "error": "v8_unavailable"})),
                };
                guard.state.control_result = result.clone();
                guard.state.control_results.push(result);
                crate::qq_entry::append_stage_simple("login_probe_control", ok, detail);
            }
        }
        let controls_pending = guard.state.control_next < guard.state.control_plan.len();
        let controls_settling = guard
            .state
            .control_called_at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(8));
        let controls_gate = controls_pending || controls_settling;
        let confirmed_grace_done = !controls_gate
            && guard
                .state
                .confirmed_at
                .is_some_and(|at| at.elapsed() >= guard.state.confirm_linger);
        let failed_grace_done = !controls_gate
            && guard
                .state
                .phase_failed_at
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(2));
        let offline_grace_done = !controls_gate
            && guard
                .state
                .offline_at
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(2));
        let control_grace_done = guard
            .state
            .control_called_at
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(8));
        let window_done = elapsed >= hook_window;
        if confirmed_grace_done || failed_grace_done || offline_grace_done || control_grace_done || window_done {
            let result = login_observer::stop();
            let (label, ok) = stop_label(&result);
            guard.state.stop_attempted = true;
            guard.state.stop_label = label;
            guard.state.stop_ok = ok;
            let status = if !ok {
                "stop_failed"
            } else if confirmed_grace_done {
                "confirmed_observed"
            } else if failed_grace_done {
                "failed_observed"
            } else if offline_grace_done {
                "offline_observed"
            } else if control_grace_done {
                "control_observed"
            } else {
                "window_elapsed"
            };
            finish_and_write(&mut *guard, &hook_output, status, None, &hook_tx);
            return 1;
        }
        1
    }));
    if !installed {
        return code::ERR_BUSY;
    }

    let deadline = Instant::now() + hook_window + Duration::from_secs(15);
    loop {
        if let Ok(result) = rx.try_recv() {
            crate::qq_entry::clear_drain_hook();
            return result.map_or_else(|e| e, |_| code::OK);
        }
        if Instant::now() >= deadline {
            cancelled.store(true, Ordering::Release);
            let _ = crate::qq_entry::wake_owner_pump();
            let _ = rx.recv_timeout(Duration::from_millis(500));
            crate::qq_entry::clear_drain_hook();
            return code::ERR_TIMEOUT;
        }
        if !crate::qq_entry::wake_owner_pump() {
            crate::qq_entry::clear_drain_hook();
            return code::ERR_WAKE;
        }
        if let Ok(result) = rx.recv_timeout(Duration::from_millis(100)) {
            crate::qq_entry::clear_drain_hook();
            return result.map_or_else(|e| e, |_| code::OK);
        }
    }
}
