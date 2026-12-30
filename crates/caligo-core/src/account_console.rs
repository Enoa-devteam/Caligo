//! Shared account operations for the local browser and terminal.

use crate::daemon::Daemon;
use crate::message_store::{ChatType, StoredMessage};
use crate::runtime::AccountActor;
use caligo_model::capability::{HostQuery, QueryData, QueryOutcome};
use serde::Serialize;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(crate) const MESSAGE_LIMIT: usize = 100;
pub(crate) const MESSAGE_QUERY_LIMIT: usize = 100;
pub(crate) const MESSAGE_KINDS: &[&str] = &[
    "text", "image", "record", "video", "file", "forward", "face", "at", "reply", "json",
    "markdown", "mixed",
];

pub(crate) fn parse_account(text: &str) -> Option<u64> {
    if text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().filter(|account| *account > 0)
}

#[derive(Serialize)]
pub(crate) struct MessageRow {
    pub message_id: i32,
    pub time: i32,
    pub chat_type: &'static str,
    pub peer: String,
    pub sender: Option<String>,
    pub nickname: Option<String>,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MessageDetailRow {
    pub message_id: i32,
    pub time: i32,
    pub chat_type: &'static str,
    pub peer: String,
    pub sender: Option<String>,
    pub nickname: Option<String>,
    pub preview: String,
    pub outgoing: bool,
    pub kind: &'static str,
    pub kinds: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub(crate) struct MessageQuery {
    pub limit: usize,
    pub before_id: Option<i32>,
    pub chat_type: Option<String>,
    pub kind: Option<String>,
    pub query: Option<String>,
    pub peer: Option<String>,
}

impl Default for MessageQuery {
    fn default() -> Self {
        Self {
            limit: 50,
            before_id: None,
            chat_type: None,
            kind: None,
            query: None,
            peer: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct MessagePage {
    pub messages: Vec<MessageDetailRow>,
    pub total: usize,
    pub matched: usize,
    pub has_more: bool,
    pub next_before_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RuntimeSnapshot {
    pub connection_id: Option<String>,
    pub phase: String,
    pub degraded_reason: Option<String>,
    pub pending_queries: usize,
    pub pending_events: usize,
    pub request_ledger: usize,
}

fn preview(value: &str, limit: usize) -> String {
    // Some legacy rows can be very large. Bound character count before copying.
    let mut chars = value.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

fn segment_preview(segment: &Value) -> String {
    let data = &segment["data"];
    match segment["type"].as_str() {
        Some("text") => data["text"].as_str().unwrap_or_default().to_string(),
        Some("image") => "[图片]".into(),
        Some("record") => "[语音]".into(),
        Some("video") => "[视频]".into(),
        Some("file") => match data["name"].as_str() {
            Some(name) if !name.is_empty() => format!("[文件 {}]", preview(name, 96)),
            _ => "[文件]".into(),
        },
        Some("forward") => "[合并转发]".into(),
        Some("face") => "[表情]".into(),
        Some("at") => match data["qq"].as_str() {
            Some(qq) if !qq.is_empty() => format!("@{qq}"),
            _ => "@".into(),
        },
        Some("reply") => match data["id"].as_i64() {
            Some(id) if id > 0 => format!("[回复 #{id}]"),
            _ => "[回复]".into(),
        },
        Some("json") => "[卡片]".into(),
        Some("markdown") => "[Markdown]".into(),
        _ => "[消息元素]".into(),
    }
}

fn message_preview(message: &Value) -> String {
    if let Some(text) = message.as_str() {
        return preview(text, 480);
    }
    let Some(segments) = message.as_array() else {
        return "[消息]".into();
    };
    let mut result = String::new();
    for segment in segments.iter().take(16) {
        result.push_str(&preview(&segment_preview(segment), 480));
        if result.chars().count() > 480 {
            break;
        }
    }
    if segments.len() > 16 && result.chars().count() <= 480 {
        result.push('…');
    }
    preview(&result, 480)
}

fn segment_kind(kind: &str) -> &'static str {
    match kind {
        "text" => "text",
        "image" => "image",
        "record" => "record",
        "video" => "video",
        "file" => "file",
        "forward" => "forward",
        "face" => "face",
        "at" => "at",
        "reply" => "reply",
        "json" => "json",
        "markdown" => "markdown",
        _ => "unknown",
    }
}

fn message_kinds(message: &Value) -> Vec<&'static str> {
    if message.is_string() {
        return vec!["text"];
    }
    let Some(segments) = message.as_array() else {
        return vec!["unknown"];
    };
    let mut kinds = Vec::new();
    for segment in segments {
        let kind = segment_kind(segment["type"].as_str().unwrap_or_default());
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    if kinds.is_empty() {
        kinds.push("unknown");
    }
    kinds
}

fn primary_kind(kinds: &[&'static str]) -> &'static str {
    let mut non_text = kinds.iter().copied().filter(|kind| *kind != "text");
    let Some(first) = non_text.next() else {
        return "text";
    };
    if non_text.next().is_some() {
        "mixed"
    } else {
        first
    }
}

fn chat_type_label(chat_type: &ChatType) -> &'static str {
    match chat_type {
        ChatType::Group => "group",
        ChatType::Private => "private",
    }
}

fn sender_fields(message: &StoredMessage) -> (Option<String>, Option<String>) {
    let sender = message.sender["user_id"]
        .as_u64()
        .map(|id| id.to_string());
    let nickname = message.sender["nickname"]
        .as_str()
        .map(|name| preview(name, 96));
    (sender, nickname)
}

impl From<&StoredMessage> for MessageRow {
    fn from(message: &StoredMessage) -> Self {
        let (sender, nickname) = sender_fields(message);
        Self {
            message_id: message.message_id,
            time: message.time,
            chat_type: chat_type_label(&message.identity.chat_type),
            peer: preview(&message.identity.peer_id, 96),
            sender,
            nickname,
            preview: message_preview(&message.message),
        }
    }
}

impl MessageDetailRow {
    fn from_stored(message: &StoredMessage, account_id: u64) -> Self {
        let (sender, nickname) = sender_fields(message);
        let kinds = message_kinds(&message.message);
        let outgoing = message.sender["user_id"].as_u64() == Some(account_id);
        Self {
            message_id: message.message_id,
            time: message.time,
            chat_type: chat_type_label(&message.identity.chat_type),
            peer: preview(&message.identity.peer_id, 96),
            sender,
            nickname,
            preview: message_preview(&message.message),
            outgoing,
            kind: primary_kind(&kinds),
            kinds,
        }
    }
}

/// Snapshot the active connection under the same actor lock as the phase.
pub(crate) fn connection_id(daemon: &Daemon) -> Option<String> {
    let actor = daemon.actor.lock().ok()?;
    active_connection_id(daemon, &actor)
}

fn active_connection_id(daemon: &Daemon, actor: &AccountActor) -> Option<String> {
    if daemon.stop_flag().load(Ordering::Acquire) || actor.phase() != caligo_model::Phase::Active {
        return None;
    }
    let connection = actor.connection()?;
    Some(format!(
        "{:016x}-{}",
        connection.core_instance_nonce, connection.connection_epoch
    ))
}

/// Bounded read-only runtime state for the management console.
pub(crate) fn runtime_snapshot(daemon: &Daemon) -> Option<RuntimeSnapshot> {
    let actor = daemon.actor.lock().ok()?;
    Some(RuntimeSnapshot {
        connection_id: active_connection_id(daemon, &actor),
        phase: actor.phase().to_string(),
        degraded_reason: actor.degraded_reason().map(str::to_owned),
        pending_queries: actor.pending_queries().len(),
        pending_events: actor.pending_event_queue_len(),
        request_ledger: actor.request_ledger_len(),
    })
}

#[cfg(feature = "research")]
pub(crate) fn quiesce_sends(daemon: &Daemon, expected_connection: &str) -> Result<(), &'static str> {
    let mut actor = daemon.actor.lock().map_err(|_| "account actor unavailable")?;
    if active_connection_id(daemon, &actor).as_deref() != Some(expected_connection)
        || actor.connection().map(|connection| connection.connection_epoch)
            != Some(daemon.connection_epoch())
    {
        return Err("active account connection changed");
    }
    actor.close_send_admission();
    Ok(())
}

pub(crate) fn verify_login(
    daemon: &Daemon,
    cancel: &AtomicBool,
) -> Result<(String, String), &'static str> {
    let id = connection_id(daemon).ok_or("QQ 桥接尚未连接")?;
    let outcome =
        daemon.query_host_cancellable(HostQuery::LoginInfo, Duration::from_secs(4), cancel);
    if connection_id(daemon).as_ref() != Some(&id) || cancel.load(Ordering::Acquire) {
        return Err("连接已变化，请核对当前 QQ 后重新确认");
    }
    match outcome {
        QueryOutcome::Success(QueryData::LoginInfo(info))
            if info.online && info.user_id == daemon.config.account =>
        {
            Ok((id, preview(&info.nickname, 96)))
        }
        QueryOutcome::Unsupported => Err("当前桥接不支持登录核验"),
        QueryOutcome::Timeout => Err("登录核验超时"),
        QueryOutcome::NotReady => Err("桥接尚未就绪"),
        _ => Err("未能核验 QQ 登录与所选账号一致"),
    }
}

pub(crate) fn recent_messages(daemon: &Daemon) -> Result<Vec<MessageRow>, &'static str> {
    daemon
        .actor
        .lock()
        .map(|actor| actor.recent_messages())
        .map_err(|_| "账号消息账本不可用")
}

/// Filtered newest-first view over the durable message ledger. All filters
/// are validated by the HTTP layer before reaching this bounded scanner.
pub(crate) fn query_messages(
    daemon: &Daemon,
    query: &MessageQuery,
) -> Result<MessagePage, &'static str> {
    let actor = daemon.actor.lock().map_err(|_| "账号消息账本不可用")?;
    let store = actor.message_store().ok_or("账号消息账本不可用")?;
    let account_id = daemon.config.account.parse::<u64>().unwrap_or(0);
    let needle = query.query.as_deref().map(str::to_lowercase);
    let mut messages = Vec::with_capacity(query.limit.min(MESSAGE_QUERY_LIMIT));
    let mut matched = 0usize;
    let mut has_more = false;
    for message in store.newest(usize::MAX) {
        if query
            .chat_type
            .as_deref()
            .is_some_and(|kind| kind != chat_type_label(&message.identity.chat_type))
        {
            continue;
        }
        if query
            .peer
            .as_deref()
            .is_some_and(|peer| peer != message.identity.peer_id)
        {
            continue;
        }
        let row = MessageDetailRow::from_stored(message, account_id);
        if let Some(kind) = query.kind.as_deref() {
            let matches = if kind == "mixed" {
                row.kind == "mixed"
            } else {
                row.kinds.iter().any(|candidate| *candidate == kind)
            };
            if !matches {
                continue;
            }
        }
        if let Some(needle) = needle.as_deref() {
            let matches = row.preview.to_lowercase().contains(needle)
                || row.peer.to_lowercase().contains(needle)
                || row
                    .sender
                    .as_deref()
                    .is_some_and(|sender| sender.contains(needle))
                || row
                    .nickname
                    .as_deref()
                    .is_some_and(|nickname| nickname.to_lowercase().contains(needle))
                || row.chat_type.contains(needle);
            if !matches {
                continue;
            }
        }
        matched += 1;
        if query.before_id.is_some_and(|before| message.message_id >= before) {
            continue;
        }
        if messages.len() < query.limit {
            messages.push(row);
        } else {
            has_more = true;
        }
    }
    let next_before_id = if has_more {
        messages.last().map(|row| row.message_id)
    } else {
        None
    };
    Ok(MessagePage {
        messages,
        total: store.len(),
        matched,
        has_more,
        next_before_id,
    })
}
