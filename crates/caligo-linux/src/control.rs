//! Linux P2 login control plane: authoritative login state, account binding,
//! LoginInfo verification cache and ephemeral QR lifecycle.
//!
//! The QR image lives only inside an in-memory `LoginStateSnapshot`. It is
//! returned only by the authenticated full-login view and is never written to
//! the journal, config, token files, logs or management summaries.

use crate::config::{self, LinuxConfig};
use crate::journal::{unix_ms_now, Journal};
use crate::manifest::{pinned, AgentAdmission};
use caligo_model::login::{LoginDetail, LoginPhase, LoginStateSnapshot};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Explicit refresh cooldown prevents high-frequency QR refresh loops.
pub const REFRESH_COOLDOWN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyStatus {
    Verified,
    Mismatch,
    Invalid,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReply {
    pub status: VerifyStatus,
    pub nickname: Option<String>,
    pub reason: Option<String>,
}

/// Minimal command surface used by the manager to drive the in-QQ agent.
/// Implemented by the Unix-domain-socket channel; tests may inject a fake.
pub trait AgentControl: Send + Sync {
    fn refresh(&self) -> Result<bool, &'static str>;
    fn verify(&self) -> Result<VerifyReply, &'static str>;
    fn rebind(&self) -> Result<u64, &'static str>;
    fn stop(&self) -> Result<(), &'static str>;
    fn close(&self);
}

#[derive(Debug, Clone)]
pub struct AgentHello {
    pub pid: u32,
    pub qq_version: Option<String>,
    pub admission: Option<AgentAdmission>,
}

struct AgentLink {
    generation: u64,
    control: Arc<dyn AgentControl>,
}

struct VerifiedSession {
    generation: u64,
    nickname: Option<String>,
}

#[derive(Default)]
struct Inner {
    agent: Option<AgentLink>,
    generation: u64,
    login: Option<LoginStateSnapshot>,
    observed_unix_ms: u64,
    current_epoch: Option<u64>,
    last_revision: u64,
    bound: bool,
    verified: Option<VerifiedSession>,
    verification_detail: Option<&'static str>,
    saved_login_count: u32,
    saved_login_matches_expected: bool,
    inventory_received: bool,
    machine_guid_sha256: Option<String>,
    qq_version: Option<String>,
    agent_pid: Option<u32>,
    admission: Option<AgentAdmission>,
    last_refresh_at: Option<Instant>,
    last_refresh_unix_ms: Option<u64>,
    refresh_in_flight: bool,
    verify_in_flight: bool,
    shutdown_done: bool,
}

pub struct ControlPlane {
    root: PathBuf,
    config: LinuxConfig,
    management_token: String,
    agent_token: String,
    journal: Mutex<Journal>,
    inner: Mutex<Inner>,
    started: Instant,
    started_unix_ms: u64,
    message_bridge: AtomicBool,
}

impl ControlPlane {
    pub fn new(
        root: &Path,
        config: LinuxConfig,
        management_token: String,
        agent_token: String,
    ) -> Result<Arc<Self>, String> {
        config.validate()?;
        if management_token.len() != 64 || !management_token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("management token must be 64 hex characters".to_string());
        }
        if agent_token.len() != 64 || !agent_token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("agent token must be 64 hex characters".to_string());
        }
        config::prepare_root(root)?;
        let journal = Journal::open(root, &config.account)
            .map_err(|_| "cannot open login journal".to_string())?;
        let control = Arc::new(Self {
            root: root.to_path_buf(),
            config,
            management_token,
            agent_token,
            journal: Mutex::new(journal),
            inner: Mutex::new(Inner::default()),
            started: Instant::now(),
            started_unix_ms: unix_ms_now(),
            message_bridge: AtomicBool::new(false),
        });
        control
            .log_event("manager_start")
            .map_err(|_| "cannot append login journal".to_string())?;
        Ok(control)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn enable_message_bridge(&self) {
        self.message_bridge.store(true, Ordering::Release);
    }

    pub fn message_bridge_enabled(&self) -> bool {
        self.message_bridge.load(Ordering::Acquire)
    }

    pub fn account(&self) -> &str {
        &self.config.account
    }

    pub fn management_token(&self) -> &str {
        &self.management_token
    }

    pub fn agent_token_matches(&self, supplied: &str) -> bool {
        const_equal(supplied, &self.agent_token)
    }

    fn log_event(&self, event: &str) -> std::io::Result<()> {
        if let Ok(journal) = self.journal.lock() {
            journal.event(&self.config.account, event)?;
        }
        Ok(())
    }

    fn log_phase(
        &self,
        event: &str,
        phase: LoginPhase,
        detail: Option<LoginDetail>,
        revision: Option<u64>,
    ) -> std::io::Result<()> {
        if let Ok(journal) = self.journal.lock() {
            journal.phase(
                &self.config.account,
                event,
                phase_label(phase),
                detail.map(detail_label),
                revision,
            )?;
        }
        Ok(())
    }

    /// Register a freshly authenticated agent connection. Returns its
    /// generation; older generations are rejected on any later update.
    pub fn register_agent(&self, hello: AgentHello, control: Arc<dyn AgentControl>) -> u64 {
        let (generation, old) = {
            let mut inner = self.inner.lock().expect("control lock poisoned");
            let old = inner.agent.take().map(|link| link.control);
            inner.generation = inner.generation.wrapping_add(1);
            let generation = inner.generation;
            inner.agent = Some(AgentLink {
                generation,
                control,
            });
            inner.login = Some(connecting_snapshot(1));
            inner.observed_unix_ms = unix_ms_now();
            inner.current_epoch = None;
            inner.last_revision = 0;
            inner.bound = false;
            inner.verified = None;
            inner.verification_detail = None;
            inner.saved_login_count = 0;
            inner.saved_login_matches_expected = false;
            inner.inventory_received = false;
            inner.machine_guid_sha256 = None;
            inner.qq_version = hello.qq_version;
            inner.agent_pid = Some(hello.pid);
            inner.admission = hello.admission;
            inner.last_refresh_at = None;
            inner.last_refresh_unix_ms = None;
            inner.refresh_in_flight = false;
            inner.verify_in_flight = false;
            (generation, old)
        };
        if let Some(old) = old {
            old.close();
        }
        if let Some(admission) = self.admission_value() {
            let _ = self.log_event(if admission {
                "admission_verified"
            } else {
                "admission_rejected"
            });
        }
        let _ = self.log_phase("agent_connected", LoginPhase::Connecting, None, Some(1));
        generation
    }

    pub fn agent_disconnected(&self, generation: u64) {
        let mut inner = self.inner.lock().expect("control lock poisoned");
        if inner.agent.as_ref().map(|link| link.generation) != Some(generation) {
            return;
        }
        inner.agent = None;
        inner.refresh_in_flight = false;
        inner.verify_in_flight = false;
        inner.admission = None;
        let previous_phase = inner.login.as_ref().map(|snapshot| snapshot.phase);
        let revision = inner
            .login
            .as_ref()
            .map(|snapshot| snapshot.revision.saturating_add(1).max(1))
            .unwrap_or(1);
        inner.login = Some(LoginStateSnapshot {
            revision,
            phase: LoginPhase::Offline,
            detail: Some(LoginDetail::Disconnected),
            qr_png_base64: None,
        });
        inner.observed_unix_ms = unix_ms_now();
        inner.current_epoch = None;
        inner.last_revision = 0;
        let revoked = previous_phase == Some(LoginPhase::Confirmed);
        inner.bound = false;
        inner.verified = None;
        if revoked {
            inner.verification_detail = Some("revoked");
        }
        drop(inner);
        let _ = self.log_phase(
            "agent_disconnected",
            LoginPhase::Offline,
            Some(LoginDetail::Disconnected),
            Some(revision),
        );
        if revoked {
            let _ = self.log_event("binding_revoked");
        }
    }

    pub fn apply_agent_state(
        &self,
        generation: u64,
        epoch: u64,
        snapshot: LoginStateSnapshot,
    ) -> Result<(), &'static str> {
        if epoch == 0 || snapshot.validate().is_err() {
            return Err("invalid login state");
        }
        let mut inner = self.inner.lock().expect("control lock poisoned");
        if inner.agent.as_ref().map(|link| link.generation) != Some(generation) {
            return Err("stale agent generation");
        }
        match inner.current_epoch {
            Some(current) if epoch < current => return Ok(()),
            Some(current) if epoch == current && snapshot.revision <= inner.last_revision => {
                return Ok(());
            }
            Some(current) if epoch == current => {}
            _ => {
                inner.last_revision = 0;
            }
        }
        inner.current_epoch = Some(epoch);
        inner.last_revision = snapshot.revision;
        let previous_phase = inner.login.as_ref().map(|previous| previous.phase);
        let was_bound = inner.bound;
        let was_verified = inner.verified.is_some();
        let phase = snapshot.phase;
        let detail = snapshot.detail;
        inner.login = Some(snapshot.clone());
        inner.observed_unix_ms = unix_ms_now();

        let mut journal_events: Vec<&'static str> = Vec::new();
        if phase == LoginPhase::Confirmed {
            if previous_phase != Some(LoginPhase::Confirmed) || !was_bound {
                inner.bound = true;
                inner.verified = None;
                inner.verification_detail = None;
                journal_events.push("binding_confirmed");
            }
        } else {
            if previous_phase == Some(LoginPhase::Confirmed) || was_bound || was_verified {
                inner.bound = false;
                inner.verified = None;
                inner.verification_detail = Some("revoked");
                journal_events.push("binding_revoked");
            } else if phase == LoginPhase::Failed
                && matches!(
                    detail,
                    Some(LoginDetail::AccountMismatch | LoginDetail::InvalidIdentity)
                )
            {
                inner.bound = false;
                inner.verified = None;
                inner.verification_detail = Some(match detail {
                    Some(LoginDetail::AccountMismatch) => "account_mismatch",
                    _ => "invalid_identity",
                });
                journal_events.push("binding_rejected");
            } else {
                inner.bound = false;
                inner.verified = None;
            }
            if inner.verification_detail.is_none()
                && matches!(
                    detail,
                    Some(LoginDetail::AccountMismatch | LoginDetail::InvalidIdentity)
                )
            {
                inner.verification_detail = Some(match detail {
                    Some(LoginDetail::AccountMismatch) => "account_mismatch",
                    _ => "invalid_identity",
                });
            }
        }
        if inner.verified.is_some() {
            if let Some(verified) = &inner.verified {
                if verified.generation != generation {
                    inner.verified = None;
                }
            }
        }
        // QR is valid only in pending phases by model validation; this is an
        // extra defense so no other phase can ever retain the credential.
        if let Some(snapshot) = &mut inner.login {
            if !matches!(snapshot.phase, LoginPhase::WaitingQr | LoginPhase::Scanned) {
                snapshot.qr_png_base64 = None;
            }
        }
        drop(inner);
        for event in journal_events {
            let _ = self.log_event(event);
        }
        let _ = self.log_phase(
            "login_state",
            phase,
            detail,
            Some(snapshot.revision),
        );
        Ok(())
    }

    pub fn apply_inventory(
        &self,
        generation: u64,
        count: u32,
        matches_expected: bool,
        machine_guid_sha256: Option<String>,
    ) -> Result<(), &'static str> {
        if count > 64 {
            return Err("inventory count out of range");
        }
        if let Some(hash) = &machine_guid_sha256 {
            if hash.len() != 64
                || !hash.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err("invalid machine guid digest");
            }
        }
        let mut inner = self.inner.lock().expect("control lock poisoned");
        if inner.agent.as_ref().map(|link| link.generation) != Some(generation) {
            return Err("stale agent generation");
        }
        inner.saved_login_count = count;
        inner.saved_login_matches_expected = matches_expected;
        inner.inventory_received = true;
        inner.machine_guid_sha256 = machine_guid_sha256;
        drop(inner);
        if let Ok(journal) = self.journal.lock() {
            let _ = journal.inventory(
                &self.config.account,
                "saved_login_observed",
                count,
                matches_expected,
            );
        }
        Ok(())
    }

    fn admission_value(&self) -> Option<bool> {
        let inner = self.inner.lock().ok()?;
        inner
            .admission
            .as_ref()
            .map(|admission| admission.trusted_for_pinned())
    }

    fn admission_gate(&self, inner: &Inner) -> Result<(), &'static str> {
        match &inner.admission {
            Some(admission) if !admission.trusted_for_pinned() => {
                Err("QQ 版本未通过精确 hash 准入")
            }
            _ => Ok(()),
        }
    }

    pub fn refresh_qr(&self) -> Result<Value, &'static str> {
        let (generation, control) = {
            let mut inner = self.inner.lock().map_err(|_| "登录状态不可用")?;
            self.admission_gate(&inner)?;
            let link = inner.agent.as_ref().ok_or("登录 agent 尚未连接")?;
            let generation = link.generation;
            let control = Arc::clone(&link.control);
            let snapshot = inner.login.as_ref().ok_or("登录状态尚未就绪")?;
            if snapshot.phase == LoginPhase::Confirmed {
                return Err("登录已确认，无需刷新二维码");
            }
            if inner.refresh_in_flight || inner.verify_in_flight {
                return Err("登录控制命令正在处理中");
            }
            if let Some(last) = inner.last_refresh_at {
                if last.elapsed() < REFRESH_COOLDOWN {
                    return Err("二维码刷新过于频繁，请稍后重试");
                }
            }
            inner.refresh_in_flight = true;
            (generation, control)
        };
        let result = control.refresh();
        let mut inner = self.inner.lock().map_err(|_| "登录状态不可用")?;
        let current = inner
            .agent
            .as_ref()
            .map(|link| link.generation)
            == Some(generation);
        if !current {
            return Err("登录 agent 已断开");
        }
        inner.refresh_in_flight = false;
        match result {
            Ok(true) => {
                inner.last_refresh_at = Some(Instant::now());
                inner.last_refresh_unix_ms = Some(unix_ms_now());
                drop(inner);
                let _ = self.log_event("refresh_requested");
                Ok(self.login_summary_or_null())
            }
            Ok(false) => Err("二维码刷新请求未生效"),
            Err(_) => Err("登录 agent 未响应刷新请求"),
        }
    }

    pub fn verify_login(&self) -> Result<Value, &'static str> {
        let (generation, control) = {
            let mut inner = self.inner.lock().map_err(|_| "登录状态不可用")?;
            self.admission_gate(&inner)?;
            let link = inner.agent.as_ref().ok_or("登录 agent 尚未连接")?;
            let generation = link.generation;
            let control = Arc::clone(&link.control);
            let snapshot = inner.login.as_ref().ok_or("登录状态尚未就绪")?;
            if snapshot.phase != LoginPhase::Confirmed || !inner.bound {
                return Err("登录尚未确认，无法核验");
            }
            if inner.verify_in_flight {
                return Err("登录核验正在处理中");
            }
            inner.verify_in_flight = true;
            (generation, control)
        };
        let reply = control.verify();
        let mut inner = self.inner.lock().map_err(|_| "登录状态不可用")?;
        let current = inner
            .agent
            .as_ref()
            .map(|link| link.generation)
            == Some(generation);
        if !current {
            return Err("登录 agent 已断开");
        }
        inner.verify_in_flight = false;
        let still_confirmed = inner.bound
            && inner
                .login
                .as_ref()
                .is_some_and(|snapshot| snapshot.phase == LoginPhase::Confirmed);
        if !still_confirmed {
            return Err("登录状态已变化");
        }
        let reply = match reply {
            Ok(reply) => reply,
            Err(_) => {
                inner.verified = None;
                inner.verification_detail = Some("agent_timeout");
                drop(inner);
                let _ = self.log_event("verify_failed");
                return Err("登录 agent 未响应核验请求");
            }
        };
        match reply.status {
            VerifyStatus::Verified => {
                let nickname = match reply.nickname {
                    Some(text) => match clean_nickname(&text) {
                        Some(clean) => Some(clean),
                        None => {
                            inner.verified = None;
                            inner.verification_detail = Some("nickname_invalid");
                            drop(inner);
                            let _ = self.log_event("verify_failed");
                            return Err("LoginInfo 昵称无效");
                        }
                    },
                    None => None,
                };
                let value = json!({
                    "verified": true,
                    "nickname": nickname.clone(),
                    "verification_detail": "verified",
                });
                inner.verified = Some(VerifiedSession {
                    generation,
                    nickname,
                });
                inner.verification_detail = Some("verified");
                drop(inner);
                let _ = self.log_event("verify_verified");
                Ok(value)
            }
            VerifyStatus::Mismatch => {
                inner.verified = None;
                inner.verification_detail = Some("account_mismatch");
                drop(inner);
                let _ = self.log_event("verify_rejected");
                Err("LoginInfo 账号与所选账号不一致")
            }
            VerifyStatus::Invalid => {
                inner.verified = None;
                inner.verification_detail = Some("invalid_identity");
                drop(inner);
                let _ = self.log_event("verify_rejected");
                Err("LoginInfo 身份无效")
            }
            VerifyStatus::Unavailable => {
                inner.verified = None;
                inner.verification_detail = Some("login_info_unavailable");
                drop(inner);
                let _ = self.log_event("verify_unavailable");
                Err("LoginInfo 核验当前不可用")
            }
        }
    }

    pub fn rebind(&self) -> Result<Value, &'static str> {
        let (generation, control) = {
            let mut inner = self.inner.lock().map_err(|_| "登录状态不可用")?;
            self.admission_gate(&inner)?;
            let link = inner.agent.as_ref().ok_or("登录 agent 尚未连接")?;
            let generation = link.generation;
            let control = Arc::clone(&link.control);
            if inner.refresh_in_flight || inner.verify_in_flight {
                return Err("登录控制命令正在处理中");
            }
            inner.refresh_in_flight = true;
            (generation, control)
        };
        let result = control.rebind();
        let mut inner = self.inner.lock().map_err(|_| "登录状态不可用")?;
        if inner
            .agent
            .as_ref()
            .map(|link| link.generation)
            != Some(generation)
        {
            return Err("登录 agent 已断开");
        }
        inner.refresh_in_flight = false;
        let epoch = match result {
            Ok(epoch) if epoch > 0 => epoch,
            Ok(_) => return Err("登录 agent 返回了无效重绑代次"),
            Err(_) => return Err("登录 agent 未响应重绑请求"),
        };
        let already_fresh = inner.current_epoch == Some(epoch) && inner.last_revision >= 1;
        inner.current_epoch = Some(epoch);
        if !already_fresh {
            inner.last_revision = 0;
            inner.login = Some(connecting_snapshot(1));
            inner.observed_unix_ms = unix_ms_now();
        }
        if let Some(snapshot) = &mut inner.login {
            if !matches!(snapshot.phase, LoginPhase::WaitingQr | LoginPhase::Scanned) {
                snapshot.qr_png_base64 = None;
            }
        }
        inner.bound = false;
        inner.verified = None;
        inner.verification_detail = Some("rebind_required");
        inner.refresh_in_flight = false;
        drop(inner);
        let _ = self.log_event("rebind_requested");
        Ok(self.login_summary_or_null())
    }

    pub fn shutdown(&self) {
        let (control, account) = {
            let mut inner = self.inner.lock().expect("control lock poisoned");
            if inner.shutdown_done {
                return;
            }
            inner.shutdown_done = true;
            let control = inner.agent.take().map(|link| link.control);
            inner.login = None;
            inner.observed_unix_ms = 0;
            inner.current_epoch = None;
            inner.last_revision = 0;
            inner.bound = false;
            inner.verified = None;
            inner.verification_detail = None;
            inner.refresh_in_flight = false;
            inner.verify_in_flight = false;
            (control, self.config.account.clone())
        };
        if let Some(control) = control {
            let _ = control.stop();
            control.close();
        }
        if let Ok(journal) = self.journal.lock() {
            let _ = journal.event(&account, "manager_stop");
        }
    }

    pub fn login_summary_or_null(&self) -> Value {
        match self.inner.lock() {
            Ok(inner) => login_summary_value(&inner),
            Err(_) => Value::Null,
        }
    }

    pub fn login_full_value(&self) -> Value {
        let inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return Value::Null,
        };
        let connection_id = inner
            .agent
            .as_ref()
            .map(|link| format!("linux-agent-{}", link.generation));
        let mut login = login_summary_value(&inner);
        if let Some(object) = login.as_object_mut() {
            object.insert(
                "qr_png_base64".to_string(),
                match inner.login.as_ref().and_then(|snapshot| snapshot.qr_png_base64.clone()) {
                    Some(qr) => Value::String(qr),
                    None => Value::Null,
                },
            );
        }
        json!({
            "account": self.config.account,
            "connection_id": connection_id,
            "login": login,
            "agent": agent_summary_value(&inner),
        })
    }

    pub fn account_view_value(&self) -> Value {
        let inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return json!({"account": self.config.account}),
        };
        let connected = inner.agent.is_some();
        let connection_id = inner
            .agent
            .as_ref()
            .map(|link| format!("linux-agent-{}", link.generation));
        let verified = inner.verified.is_some();
        let verified_nickname = inner
            .verified
            .as_ref()
            .and_then(|entry| entry.nickname.clone());
        json!({
            "account": self.config.account,
            "running": connected,
            "session_active": connected,
            "connection_id": connection_id,
            "online": null,
            "online_reason": if self.message_bridge_enabled() {
                "Linux P3 bridge endpoints enabled; login confirmation and bridge connection required"
            } else {
                "Linux P2 observes login only; message bridge is P3"
            },
            "status": if connected { "running" } else { "waiting_agent" },
            "phase": "linux_login_control",
            "verified": verified,
            "verified_nickname": verified_nickname,
            "login": login_summary_value(&inner),
            "agent": agent_summary_value(&inner),
            "cached_login": null,
            "pending_queries": 0,
            "pending_events": 0,
            "request_ledger": 0,
        })
    }

    pub fn overview_value(&self) -> Value {
        let account = self.account_view_value();
        let summary = json!({
            "accounts": 1,
            "running": account["running"].as_bool().unwrap_or(false) as u8,
            "connected": account["session_active"].as_bool().unwrap_or(false) as u8,
            "verified": account["verified"].as_bool().unwrap_or(false) as u8,
        });
        json!({
            "server": {
                "name": "Caligo Linux Login Control",
                "version": env!("CARGO_PKG_VERSION"),
                "core_build": crate::CORE_BUILD,
                "api_version": 1,
                "started_unix_ms": self.started_unix_ms,
                "uptime_ms": self.started.elapsed().as_millis().min(u64::MAX as u128) as u64,
                "loopback_only": true,
                "account_limit": 1,
                "linux_p2": true,
                "linux_p3": self.message_bridge_enabled(),
                "message_bridge": self.message_bridge_enabled(),
                "send_path": self.message_bridge_enabled(),
            },
            "summary": summary,
            "accounts": [account],
            "recent_messages": [],
            "capabilities": {
                "login_control": true,
                "login_info_verify": true,
                "message_bridge": self.message_bridge_enabled(),
                "onebot_actions": self.message_bridge_enabled(),
            },
        })
    }
}

fn connecting_snapshot(revision: u64) -> LoginStateSnapshot {
    LoginStateSnapshot {
        revision: revision.max(1),
        phase: LoginPhase::Connecting,
        detail: None,
        qr_png_base64: None,
    }
}

fn login_summary_value(inner: &Inner) -> Value {
    let Some(snapshot) = &inner.login else {
        return Value::Null;
    };
    let verified = inner
        .verified
        .as_ref()
        .is_some_and(|entry| entry.generation == inner.generation);
    let verified_nickname = if verified {
        inner.verified.as_ref().and_then(|entry| entry.nickname.clone())
    } else {
        None
    };
    json!({
        "phase": serde_json::to_value(snapshot.phase).unwrap_or(Value::Null),
        "detail": snapshot.detail.map(|detail| serde_json::to_value(detail).unwrap_or(Value::Null)),
        "revision": snapshot.revision,
        "observed_unix_ms": inner.observed_unix_ms,
        "bound": inner.bound,
        "verified": verified,
        "verified_nickname": verified_nickname,
        "need_relogin": matches!(snapshot.phase, LoginPhase::Expired | LoginPhase::Offline | LoginPhase::Failed),
        "verification_detail": inner.verification_detail,
        "last_refresh_unix_ms": inner.last_refresh_unix_ms,
        "refresh_in_flight": inner.refresh_in_flight,
        "verify_in_flight": inner.verify_in_flight,
    })
}

fn agent_summary_value(inner: &Inner) -> Value {
    json!({
        "connected": inner.agent.is_some(),
        "pid": inner.agent_pid,
        "qq_version": inner.qq_version,
        "admission": inner.admission.as_ref().map(|admission| json!({
            "baseline_id": admission.baseline_id,
            "ok": admission.ok,
            "reason": admission.reason,
            "files_checked": admission.files_checked,
            "mismatch_roles": admission.mismatch_roles,
            "trusted": admission.trusted_for_pinned(),
            "pinned_baseline_id": pinned().baseline_id,
        })),
        "machine_guid_sha256": inner.machine_guid_sha256,
        "saved_login": if inner.inventory_received {
            Some(json!({
                "count": inner.saved_login_count,
                "matches_expected": inner.saved_login_matches_expected,
            }))
        } else {
            None
        },
        "generation": inner.agent.as_ref().map(|link| link.generation),
    })
}

pub fn phase_label(phase: LoginPhase) -> &'static str {
    match phase {
        LoginPhase::Connecting => "connecting",
        LoginPhase::WaitingQr => "waiting_qr",
        LoginPhase::Scanned => "scanned",
        LoginPhase::Confirmed => "confirmed",
        LoginPhase::Expired => "expired",
        LoginPhase::Failed => "failed",
        LoginPhase::Offline => "offline",
    }
}

pub fn detail_label(detail: LoginDetail) -> &'static str {
    match detail {
        LoginDetail::Connected => "connected",
        LoginDetail::Disconnected => "disconnected",
        LoginDetail::QrExpired => "qr_expired",
        LoginDetail::QrSessionFailed => "qr_session_failed",
        LoginDetail::LoginFailed => "login_failed",
        LoginDetail::AccountMismatch => "account_mismatch",
        LoginDetail::InvalidQrPicture => "invalid_qr_picture",
        LoginDetail::InvalidIdentity => "invalid_identity",
        LoginDetail::Logout => "logout",
        LoginDetail::ListenerUnavailable => "listener_unavailable",
        LoginDetail::AdmissionRejected => "admission_rejected",
    }
}

pub fn clean_nickname(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 128
        || trimmed.len() > 512
        || trimmed.chars().any(|ch| ch.is_control())
    {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn const_equal(actual: &str, expected: &str) -> bool {
    let mut mismatch = actual.len() ^ expected.len();
    for (index, byte) in expected.bytes().enumerate() {
        mismatch |= usize::from(byte ^ actual.as_bytes().get(index).copied().unwrap_or(0));
    }
    mismatch == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use caligo_model::login::MAX_QR_PNG_BASE64_BYTES;

    const QR: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==";

    struct FakeAgent {
        refresh_ok: bool,
        verify: VerifyReply,
        rebind_epoch: u64,
        calls: Mutex<Vec<&'static str>>,
    }
    impl AgentControl for FakeAgent {
        fn refresh(&self) -> Result<bool, &'static str> {
            self.calls.lock().unwrap().push("refresh");
            Ok(self.refresh_ok)
        }
        fn verify(&self) -> Result<VerifyReply, &'static str> {
            self.calls.lock().unwrap().push("verify");
            Ok(self.verify.clone())
        }
        fn rebind(&self) -> Result<u64, &'static str> {
            self.calls.lock().unwrap().push("rebind");
            Ok(self.rebind_epoch)
        }
        fn stop(&self) -> Result<(), &'static str> {
            self.calls.lock().unwrap().push("stop");
            Ok(())
        }
        fn close(&self) {}
    }

    fn fake(status: VerifyStatus) -> Arc<FakeAgent> {
        Arc::new(FakeAgent {
            refresh_ok: true,
            verify: VerifyReply {
                status,
                nickname: Some("测试昵称".into()),
                reason: None,
            },
            rebind_epoch: 2,
            calls: Mutex::new(Vec::new()),
        })
    }

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caligo-linux-control-{name}-{}-{}",
            std::process::id(),
            unix_ms_now()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn control(name: &str) -> Arc<ControlPlane> {
        let root = temp_root(name);
        let config = LinuxConfig {
            version: 1,
            account: "1694717255".into(),
        };
        ControlPlane::new(
            &root,
            config,
            "a".repeat(64),
            "b".repeat(64),
        )
        .unwrap()
    }

    fn snapshot(revision: u64, phase: LoginPhase, detail: Option<LoginDetail>, qr: Option<&str>) -> LoginStateSnapshot {
        LoginStateSnapshot {
            revision,
            phase,
            detail,
            qr_png_base64: qr.map(str::to_owned),
        }
    }

    #[test]
    fn qr_lifecycle_binding_and_revocation_follow_p0_contract() {
        let control = control("lifecycle");
        let agent = fake(VerifyStatus::Verified);
        let generation = control.register_agent(
            AgentHello {
                pid: 42,
                qq_version: Some("3.2.36-55723".into()),
                admission: None,
            },
            agent.clone(),
        );
        assert_eq!(generation, 1);
        let account = control.account_view_value();
        assert_eq!(account["running"], true);
        assert_eq!(account["login"]["phase"], "connecting");

        control
            .apply_agent_state(generation, 1, snapshot(2, LoginPhase::WaitingQr, None, Some(QR)))
            .unwrap();
        let full = control.login_full_value();
        assert_eq!(full["login"]["phase"], "waiting_qr");
        assert_eq!(full["login"]["qr_png_base64"], QR);
        let summary = control.account_view_value();
        assert_eq!(summary["login"]["phase"], "waiting_qr");
        assert!(summary["login"].get("qr_png_base64").is_none());
        assert!(!summary.to_string().contains(QR));
        assert!(!control.overview_value().to_string().contains(QR));

        control
            .apply_agent_state(generation, 1, snapshot(3, LoginPhase::Scanned, None, Some(QR)))
            .unwrap();
        assert_eq!(control.login_full_value()["login"]["qr_png_base64"], QR);

        // Account mismatch before login never binds and clears the QR.
        control
            .apply_agent_state(
                generation,
                1,
                snapshot(4, LoginPhase::Failed, Some(LoginDetail::AccountMismatch), None),
            )
            .unwrap();
        let failed = control.login_full_value();
        assert_eq!(failed["login"]["phase"], "failed");
        assert_eq!(failed["login"]["detail"], "account_mismatch");
        assert_eq!(failed["login"]["bound"], false);
        assert_eq!(failed["login"]["need_relogin"], true);
        assert!(failed["login"]["qr_png_base64"].is_null());

        control
            .apply_agent_state(generation, 1, snapshot(5, LoginPhase::WaitingQr, None, Some(QR)))
            .unwrap();
        control
            .apply_agent_state(generation, 1, snapshot(6, LoginPhase::Confirmed, None, None))
            .unwrap();
        let confirmed = control.login_full_value();
        assert_eq!(confirmed["login"]["phase"], "confirmed");
        assert_eq!(confirmed["login"]["bound"], true);
        assert_eq!(confirmed["login"]["verified"], false);
        assert!(confirmed["login"]["qr_png_base64"].is_null());
        assert_eq!(control.refresh_qr().unwrap_err(), "登录已确认，无需刷新二维码");

        let verify = control.verify_login().unwrap();
        assert_eq!(verify["verified"], true);
        assert_eq!(verify["nickname"], "测试昵称");
        let verified = control.account_view_value();
        assert_eq!(verified["verified"], true);
        assert_eq!(verified["verified_nickname"], "测试昵称");

        // A disconnect revokes the previous confirmed binding and clears QR.
        control.agent_disconnected(generation);
        let offline = control.login_full_value();
        assert_eq!(offline["login"]["phase"], "offline");
        assert_eq!(offline["login"]["detail"], "disconnected");
        assert_eq!(offline["login"]["bound"], false);
        assert_eq!(offline["login"]["verified"], false);
        assert_eq!(offline["login"]["need_relogin"], true);
        assert_eq!(offline["agent"]["connected"], false);
        assert!(offline["login"]["qr_png_base64"].is_null());
        let journal_path = control.root().join("journal").join("login-events.jsonl");
        let journal = std::fs::read_to_string(journal_path).unwrap();
        assert!(journal.contains("\"event\":\"binding_confirmed\""));
        assert!(journal.contains("\"event\":\"binding_rejected\""));
        assert!(journal.contains("\"event\":\"binding_revoked\""));
        assert!(!journal.contains(QR));
        assert!(!journal.contains("测试昵称"));
    }

    #[test]
    fn expired_and_login_state_mapping_never_retain_qr() {
        let control = control("expired");
        let generation = control.register_agent(
            AgentHello {
                pid: 42,
                qq_version: None,
                admission: None,
            },
            fake(VerifyStatus::Unavailable),
        );
        control
            .apply_agent_state(generation, 1, snapshot(2, LoginPhase::WaitingQr, None, Some(QR)))
            .unwrap();
        control
            .apply_agent_state(
                generation,
                1,
                snapshot(3, LoginPhase::Expired, Some(LoginDetail::QrExpired), None),
            )
            .unwrap();
        let expired = control.login_full_value();
        assert_eq!(expired["login"]["phase"], "expired");
        assert_eq!(expired["login"]["need_relogin"], true);
        assert!(expired["login"]["qr_png_base64"].is_null());

        // Invalid state combinations are rejected and do not replace state.
        assert!(control
            .apply_agent_state(
                generation,
                1,
                snapshot(4, LoginPhase::WaitingQr, None, None)
            )
            .is_err());
        assert_eq!(control.login_full_value()["login"]["phase"], "expired");
        // Stale revisions are ignored.
        control
            .apply_agent_state(generation, 1, snapshot(2, LoginPhase::WaitingQr, None, Some(QR)))
            .unwrap();
        assert_eq!(control.login_full_value()["login"]["phase"], "expired");
    }

    #[test]
    fn verify_statuses_update_explicit_details_without_binding_errors() {
        for (status, expected_detail) in [
            (VerifyStatus::Mismatch, "account_mismatch"),
            (VerifyStatus::Invalid, "invalid_identity"),
            (VerifyStatus::Unavailable, "login_info_unavailable"),
        ] {
            let control = control(&format!("verify-{expected_detail}"));
            let generation = control.register_agent(
                AgentHello {
                    pid: 7,
                    qq_version: None,
                    admission: None,
                },
                fake(status),
            );
            control
                .apply_agent_state(generation, 1, snapshot(2, LoginPhase::Confirmed, None, None))
                .unwrap();
            assert!(control.verify_login().is_err());
            let view = control.login_full_value();
            assert_eq!(view["login"]["verified"], false);
            assert_eq!(view["login"]["verification_detail"], expected_detail);
            assert_eq!(view["login"]["bound"], true);
        }
    }

    #[test]
    fn refresh_is_explicit_cooldown_bounded_and_rebind_resets_epoch() {
        let control = control("refresh");
        let agent = fake(VerifyStatus::Verified);
        let generation = control.register_agent(
            AgentHello {
                pid: 8,
                qq_version: None,
                admission: None,
            },
            agent.clone(),
        );
        control
            .apply_agent_state(generation, 1, snapshot(2, LoginPhase::Expired, Some(LoginDetail::QrExpired), None))
            .unwrap();
        control.refresh_qr().unwrap();
        assert_eq!(control.refresh_qr().unwrap_err(), "二维码刷新过于频繁，请稍后重试");
        assert_eq!(
            agent.calls.lock().unwrap().iter().filter(|call| **call == "refresh").count(),
            1
        );
        // rebind requests a fresh observer epoch; stale epoch states are ignored.
        let summary = control.rebind().unwrap();
        assert_eq!(summary["phase"], "connecting");
        control
            .apply_agent_state(generation, 1, snapshot(5, LoginPhase::WaitingQr, None, Some(QR)))
            .unwrap();
        assert_eq!(control.login_full_value()["login"]["phase"], "connecting");
        control
            .apply_agent_state(
                generation,
                2,
                snapshot(1, LoginPhase::Connecting, None, None),
            )
            .unwrap();
        control
            .apply_agent_state(generation, 2, snapshot(2, LoginPhase::WaitingQr, None, Some(QR)))
            .unwrap();
        assert_eq!(control.login_full_value()["login"]["phase"], "waiting_qr");
        assert_eq!(control.login_full_value()["login"]["qr_png_base64"], QR);
        // Unknown/oversized QR is rejected by the shared model validator.
        let mut too_long = "iVBORw0KGgo".to_string();
        too_long.push_str(&"A".repeat(MAX_QR_PNG_BASE64_BYTES));
        assert!(control
            .apply_agent_state(generation, 2, snapshot(3, LoginPhase::WaitingQr, None, Some(&too_long)))
            .is_err());
    }

    #[test]
    fn agent_registration_is_generation_scoped_and_old_updates_rejected() {
        let control = control("generation");
        let first = control.register_agent(
            AgentHello {
                pid: 1,
                qq_version: None,
                admission: None,
            },
            fake(VerifyStatus::Verified),
        );
        let second = control.register_agent(
            AgentHello {
                pid: 2,
                qq_version: None,
                admission: None,
            },
            fake(VerifyStatus::Verified),
        );
        assert_eq!((first, second), (1, 2));
        assert!(control
            .apply_agent_state(first, 1, snapshot(2, LoginPhase::WaitingQr, None, Some(QR)))
            .is_err());
        assert!(control
            .apply_inventory(first, 1, true, None)
            .is_err());
        assert!(control
            .apply_agent_state(second, 1, snapshot(1, LoginPhase::WaitingQr, None, Some(QR)))
            .is_ok());
        control
            .apply_inventory(second, 1, true, Some("0".repeat(64)))
            .unwrap();
        let view = control.account_view_value();
        assert_eq!(view["agent"]["saved_login"]["count"], 1);
        assert_eq!(view["agent"]["saved_login"]["matches_expected"], true);
    }

    #[test]
    fn admission_summary_is_reported_and_untrusted_build_is_rejected() {
        let admitted = control("admission");
        let agent = fake(VerifyStatus::Verified);
        let generation = admitted.register_agent(
            AgentHello {
                pid: 9,
                qq_version: Some("3.2.36-55723".into()),
                admission: Some(AgentAdmission {
                    baseline_id: "qq-linux-3.2.36-55723".into(),
                    ok: true,
                    reason: "ok".into(),
                    files_checked: 7,
                    mismatch_roles: vec![],
                }),
            },
            agent.clone(),
        );
        let view = admitted.account_view_value();
        assert_eq!(view["agent"]["admission"]["trusted"], true);
        assert_eq!(view["agent"]["admission"]["files_checked"], 7);
        assert_eq!(view["agent"]["admission"]["pinned_baseline_id"], "qq-linux-3.2.36-55723");
        admitted
            .apply_agent_state(generation, 1, snapshot(2, LoginPhase::WaitingQr, None, Some(QR)))
            .unwrap();
        assert!(admitted.refresh_qr().is_ok());

        let rejected = control("admission-rejected");
        let rejected_agent = fake(VerifyStatus::Verified);
        let rejected_generation = rejected.register_agent(
            AgentHello {
                pid: 10,
                qq_version: Some("3.2.36-55723".into()),
                admission: Some(AgentAdmission {
                    baseline_id: "qq-linux-3.2.36-55723".into(),
                    ok: false,
                    reason: "module_hash_mismatch".into(),
                    files_checked: 7,
                    mismatch_roles: vec!["session-shell-wrapper".into()],
                }),
            },
            rejected_agent.clone(),
        );
        let view = rejected.account_view_value();
        assert_eq!(view["running"], true);
        assert_eq!(view["agent"]["admission"]["trusted"], false);
        assert_eq!(view["agent"]["admission"]["ok"], false);
        assert_eq!(view["agent"]["admission"]["reason"], "module_hash_mismatch");
        let state = rejected.login_full_value();
        assert_eq!(state["login"]["phase"], "connecting");
        assert_eq!(rejected.refresh_qr().unwrap_err(), "QQ 版本未通过精确 hash 准入");
        assert_eq!(rejected.verify_login().unwrap_err(), "QQ 版本未通过精确 hash 准入");
        assert_eq!(rejected.rebind().unwrap_err(), "QQ 版本未通过精确 hash 准入");
        assert!(rejected_agent.calls.lock().unwrap().is_empty());
        let journal = std::fs::read_to_string(
            rejected.root().join("journal").join("login-events.jsonl"),
        )
        .unwrap();
        assert!(journal.contains("\"event\":\"admission_rejected\""));
        assert!(!journal.contains("\"event\":\"admission_verified\""));
        // Disconnect clears the admission summary for the next generation.
        rejected.agent_disconnected(rejected_generation);
        assert!(rejected.account_view_value()["agent"]["admission"].is_null());
    }
}
