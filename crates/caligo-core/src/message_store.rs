//! Account-scoped message-ID journal used by OneBot get_msg.
//!
//! Message identity is `(account, chat type, peer, native identity)`. Native
//! `seq`, request IDs, cookies, and text are never used to invent a message ID.
//! The append is flushed before the int32 OneBot ID is returned to a caller.

use crate::onebot::StoreReader;
use caligo_model::{capability::{HostQuery, VoiceInfo, ImageInfo, VideoInfo, FileInfo}, onebot_traits::StoredMessageView, EventSource, MsgEvent, SessionKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatType {
    Group,
    Private,
}

/// OneBot segments from an admitted wrapper message. The mention display text
/// is not repeated after the `at` segment when it starts with `@`; any text
/// after the first whitespace is retained. A reply ID is mapped to the local
/// OneBot message ID when that native message is already persisted in the same
/// conversation; otherwise the native replay ID is kept truthful.
fn wrapper_segments_value(
    store: &MessageStore,
    segments: &[caligo_model::wrapper_message::WrapperSegment],
    chat_type: &ChatType,
    peer_id: &str,
) -> Value {
    use caligo_model::wrapper_message::WrapperSegment;
    let mut out = Vec::new();
    for segment in segments {
        match segment {
            WrapperSegment::Text { content, mention: None } => {
                if !content.is_empty() {
                    out.push(serde_json::json!({"type":"text","data":{"text":content}}));
                }
            }
            WrapperSegment::Text { content, mention: Some(mention) } => {
                out.push(serde_json::json!({"type":"at","data":{"qq":mention.at_uid}}));
                let rest = mention_remainder(content);
                if !rest.is_empty() {
                    out.push(serde_json::json!({"type":"text","data":{"text":rest}}));
                }
            }
            WrapperSegment::Reply {
                replay_msg_id,
                replay_msg_seq,
                source_msg_id_in_records,
                ..
            } => {
                let _ = source_msg_id_in_records;
                if let Some(id) = reply_id_value(
                    Some(store),
                    chat_type,
                    peer_id,
                    replay_msg_id,
                    replay_msg_seq,
                ) {
                    out.push(serde_json::json!({"type":"reply","data":{"id":id}}));
                }
            }
            WrapperSegment::Face { face_index, .. } => {
                out.push(serde_json::json!({"type":"face","data":{"id":face_index.to_string()}}));
            }
            WrapperSegment::Ark { data } => {
                out.push(serde_json::json!({"type":"json","data":{"data":data}}));
            }
            WrapperSegment::Markdown { content } => {
                out.push(serde_json::json!({"type":"markdown","data":{"content":content}}));
            }
            WrapperSegment::Forward { res_id } => {
                out.push(serde_json::json!({"type":"forward","data":{"id":res_id}}));
            }
        }
    }
    Value::Array(out)
}

pub(crate) fn mention_remainder(content: &str) -> &str {
    let Some(rest) = content.strip_prefix('@') else {
        return content;
    };
    match rest.char_indices().find(|(_, value)| value.is_whitespace()) {
        Some((index, _)) => &rest[index..],
        None => "",
    }
}

fn numeric_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.bytes().any(|b| b != b'0')
}

/// Resolve an inbound reply target to the durable local OneBot message ID.
/// Real inbound QQ replies on the pinned wrapper carry a zero `replayMsgId`
/// placeholder; `replayMsgSeq` is the target message's native sequence and
/// resolves to the local ID in the same conversation. `sourceMsgIdInRecords`
/// is not the target identity on this build (field samples showed a
/// non-target record id), so it is preserved for diagnostics only. Unknown
/// targets keep a positive native `replayMsgId` when present; unresolved
/// placeholders omit the segment instead of forwarding a misleading `0`.
pub(crate) fn reply_id_value(
    store: Option<&MessageStore>,
    chat_type: &ChatType,
    peer_id: &str,
    replay_msg_id: &str,
    replay_msg_seq: &str,
) -> Option<Value> {
    if let Some(store) = store {
        if let Some(local) = store.resolve_reply_local_id(
            chat_type,
            peer_id,
            replay_msg_id,
            replay_msg_seq,
        ) {
            return Some(Value::from(local));
        }
    }
    numeric_id(replay_msg_id).then(|| Value::String(replay_msg_id.to_owned()))
}

fn reply_reference_valid(reference: &caligo_model::onebot_traits::ReplyReference) -> bool {
    let positive = |value: &str| {
        !value.is_empty()
            && value.len() <= 128
            && !value.starts_with('0')
            && value.bytes().all(|b| b.is_ascii_digit())
    };
    let decimal = |value: &str| {
        !value.is_empty() && value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit())
    };
    positive(&reference.replay_msg_id)
        && positive(&reference.replay_msg_seq)
        && positive(&reference.sender_uin)
        && positive(&reference.peer_uin)
        && reference
            .reply_msg_client_seq
            .as_deref()
            .is_none_or(decimal)
        && (reference.peer_chat_type != 1 || reference.reply_msg_client_seq.is_some())
        && match reference.peer_chat_type {
            1 => reference.peer_uid.len() > 2
                && reference.peer_uid.starts_with("u_")
                && reference.peer_uid[2..]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
            2 => positive(&reference.peer_uid),
            _ => false,
        }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MessageIdentity {
    pub account_id: u64,
    pub chat_type: ChatType,
    pub peer_id: String,
    /// Native message identity received from QQ. Empty identity is rejected.
    pub native_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub message_id: i32,
    pub identity: MessageIdentity,
    pub real_id: i32,
    pub sender: Value,
    pub message: Value,
    pub time: i32,
    #[serde(default)]
    pub native_seq: Option<u64>,
    /// Native client sequence observed on the wrapper record. Private replies
    /// use it; group replies treat zero/absent as a group quote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_client_seq: Option<String>,
    /// Native peer UID (`u_...` for private) for the reply target peer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_peer_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<VoiceInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileInfo>,
}

#[derive(Debug, Serialize, Deserialize)]
struct JournalEntry {
    version: u32,
    message: StoredMessage,
}

/// Single-writer account store. A failed append leaves both the ID counter and
/// in-memory indexes unchanged, so a caller cannot report a non-durable ID.
pub struct MessageStore {
    path: Option<PathBuf>,
    account_id: u64,
    nickname: Option<String>,
    online: Option<bool>,
    by_id: BTreeMap<i32, StoredMessage>,
    by_identity: HashMap<MessageIdentity, i32>,
    next_id: i32,
}

impl MessageStore {
    pub fn in_memory(
        account_id: u64,
        nickname: Option<String>,
        online: Option<bool>,
        first_id: i32,
    ) -> Self {
        Self {
            path: None,
            account_id,
            nickname,
            online,
            by_id: BTreeMap::new(),
            by_identity: HashMap::new(),
            next_id: first_id.max(1),
        }
    }

    /// Open/replay an append-only JSONL ID journal. Any malformed record or
    /// duplicate identity with a conflicting ID stops startup for repair.
    pub fn open(
        path: impl AsRef<Path>,
        account_id: u64,
        nickname: Option<String>,
    ) -> std::io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        if path.exists() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        let mut store = Self {
            path: Some(path.clone()),
            account_id,
            nickname,
            online: None,
            by_id: BTreeMap::new(),
            by_identity: HashMap::new(),
            next_id: 1,
        };
        if !path.exists() {
            return Ok(store);
        }
        let file = std::fs::File::open(path)?;
        for (line_no, line) in std::io::BufReader::new(file).lines().enumerate() {
            let line = line?;
            if line.is_empty() {
                continue;
            }
            let entry: JournalEntry = serde_json::from_str(&line).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("message journal line {}: {e}", line_no + 1),
                )
            })?;
            if (entry.version != 1 && entry.version != 2)
                || entry.message.identity.account_id != account_id
                || entry.message.message_id <= 0
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "message journal line {} violates account/version/id contract",
                        line_no + 1
                    ),
                ));
            }
            let prior_id = store.by_identity.get(&entry.message.identity).copied();
            let prior_message = store.by_id.get(&entry.message.message_id);
            let is_revision = entry.version == 2
                && prior_id == Some(entry.message.message_id)
                && prior_message.is_some();
            if (entry.version != 1 && entry.version != 2)
                || (entry.version == 1
                    && (store.by_id.contains_key(&entry.message.message_id)
                        || prior_id.is_some()))
                || (entry.version == 2 && !is_revision)
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "message journal line {} duplicates or conflicts with an ID or identity",
                        line_no + 1
                    ),
                ));
            }
            store.next_id = store
                .next_id
                .max(entry.message.message_id.checked_add(1).ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "message ID space exhausted",
                    )
                })?);
            store
                .by_identity
                .insert(entry.message.identity.clone(), entry.message.message_id);
            store.by_id.insert(entry.message.message_id, entry.message);
        }
        Ok(store)
    }

    pub fn set_online_status(&mut self, online: Option<bool>) {
        self.online = online;
    }

    /// Persist one message with an observed native identity. Repeated identity
    /// is idempotent and returns the original ID without rewriting its fields.
    pub fn insert_confirmed(
        &mut self,
        identity: MessageIdentity,
        real_id: i32,
        sender: Value,
        message: Value,
        time: i32,
        native_seq: Option<u64>,
    ) -> Result<i32, String> {
        self.insert_message(StoredMessage {
            message_id: self.next_id,
            identity,
            real_id,
            sender,
            message,
            time,
            native_seq,
            native_client_seq: None,
            native_peer_uid: None,
            voice: None,
            image: None,
            video: None,
            file: None,
        })
    }

    fn insert_message(&mut self, stored: StoredMessage) -> Result<i32, String> {
        let identity = &stored.identity;
        if identity.account_id != self.account_id
            || identity.peer_id.is_empty()
            || identity.native_id.is_empty()
        {
            return Err("message identity is incomplete or belongs to another account".into());
        }
        if let Some(id) = self.by_identity.get(identity) {
            return Ok(*id);
        }
        let id = self.next_id;
        if id <= 0 {
            return Err("OneBot int32 message ID space exhausted".into());
        }
        let next_id = id
            .checked_add(1)
            .ok_or("OneBot int32 message ID space exhausted")?;
        self.append_entry(1, &stored)?;
        self.next_id = next_id;
        self.by_identity.insert(identity.clone(), id);
        self.by_id.insert(id, stored);
        Ok(id)
    }

    /// Persist a projected message, preserving its ID when an update revises it.
    /// Opaque native fields never fill numeric OneBot IDs or timestamps.
    pub fn insert_event(&mut self, event: &MsgEvent) -> Result<Option<i32>, String> {
        if event.onebot_projection.is_none() && event.wrapper_message.is_some() {
            return self.insert_wrapper_event(event);
        }
        let Some(projection) = event.onebot_projection.as_ref() else {
            return Ok(None);
        };
        let account_id = event
            .session
            .account
            .0
            .parse::<u64>()
            .map_err(|_| "OneBot message account is not a numeric QQ ID".to_string())?;
        if account_id == 0
            || account_id != self.account_id
            || projection.peer_id == 0
            || projection.sender_user_id == 0
            || event.native_id.0.is_empty()
            || event.text.is_empty()
        {
            return Err("OneBot message projection is incomplete or mismatched".into());
        }

        let chat_type = match event.session.kind {
            SessionKind::Group => ChatType::Group,
            SessionKind::Private => ChatType::Private,
        };
        let identity = MessageIdentity {
            account_id,
            chat_type,
            peer_id: projection.peer_id.to_string(),
            native_id: event.native_id.0.clone(),
        };
        let mut sender = serde_json::Map::new();
        sender.insert("user_id".into(), Value::from(projection.sender_user_id));
        if let Some(nickname) = projection.sender_nickname.as_ref() {
            sender.insert("nickname".into(), Value::String(nickname.clone()));
        }
        if event.source != EventSource::Update {
            return self
                .insert_confirmed(
                    identity,
                    projection.real_id,
                    Value::Object(sender),
                    Value::String(event.text.clone()),
                    projection.time,
                    None,
                )
                .map(Some);
        }
        let Some(id) = self.by_identity.get(&identity).copied() else {
            return Ok(None);
        };
        let mut message = self
            .by_id
            .get(&id)
            .cloned()
            .ok_or("message identity index is inconsistent")?;
        if message.voice.is_some() || message.image.is_some() || message.video.is_some() {
            return Ok(Some(id));
        }
        message.real_id = projection.real_id;
        message.sender = Value::Object(sender);
        message.message = Value::String(event.text.clone());
        message.time = projection.time;
        message.native_seq = None;

        message.message_id = id;
        if self.by_id.get(&id) != Some(&message) {
            self.append_entry(2, &message)?;
            self.by_id.insert(id, message);
        }
        Ok(Some(id))
    }

    fn insert_wrapper_event(&mut self, event: &MsgEvent) -> Result<Option<i32>, String> {
        let envelope = event.wrapper_message.as_ref().ok_or("wrapper record is missing")?;
        envelope.validate().map_err(|_| "wrapper record is invalid")?;
        let record = &envelope.record;
        let account_id = event
            .session
            .account
            .0
            .parse::<u64>()
            .map_err(|_| "wrapper account is not numeric")?;
        let bound_account = envelope.binding.account.parse::<u64>()
            .map_err(|_| "wrapper binding account is not numeric")?;
        let peer_id = record
            .peer_uin
            .parse::<u64>()
            .map_err(|_| "wrapper peer UIN is not numeric")?;
        let sender_id = record
            .sender_uin
            .parse::<u64>()
            .map_err(|_| "wrapper sender UIN is not numeric")?;
        let platform_time = record
            .msg_time
            .parse::<u64>()
            .map_err(|_| "wrapper message time is invalid")?;
        let expected_kind = match event.session.kind {
            SessionKind::Private if record.chat_type == 1 => ChatType::Private,
            SessionKind::Group if record.chat_type == 2 => ChatType::Group,
            _ => return Err("wrapper chat type does not match session".into()),
        };
        let voice = envelope.voice();
        let image = envelope.image();
        let video = envelope.video();
        let file = envelope.file();
        let rich = voice.is_none() && image.is_none() && video.is_none() && file.is_none();
        let segments = if rich {
            envelope.segments().map_err(|_| "wrapper segments are invalid")?
        } else {
            Vec::new()
        };
        let text = if rich {
            envelope.plain_text().map_err(|_| "wrapper text is invalid")?
        } else {
            String::new()
        };
        if account_id == 0
            || account_id != self.account_id
            || account_id != bound_account
            || event.session_generation != envelope.binding.session_generation
            || event.session.peer.0 != record.peer_uin
            || peer_id == 0
            || sender_id == 0
            || event.sender != record.sender_uin
            || event.native_id.0 != record.msg_id
            || event.text != text
            || event.platform_time != Some(platform_time)
            || (voice.is_some() || image.is_some() || video.is_some() || file.is_some()) && (event.source != EventSource::Recv
                || match envelope.source {
                    caligo_model::wrapper_message::WrapperSource::Recv =>
                        event.direction != caligo_model::Direction::Incoming,
                    caligo_model::wrapper_message::WrapperSource::AddSend =>
                        event.direction != caligo_model::Direction::SelfSent,
                    caligo_model::wrapper_message::WrapperSource::Update => true,
                })
            || event.direction == caligo_model::Direction::SelfSent
                && record.sender_uin != envelope.binding.account
        {
            return Err("wrapper record does not match normalized event".into());
        }
        let identity = MessageIdentity {
            account_id,
            chat_type: expected_kind.clone(),
            peer_id: peer_id.to_string(),
            native_id: record.msg_id.clone(),
        };
        let native_seq = record.msg_seq.parse::<u64>().ok();
        let native_client_seq = record.client_seq.clone().filter(|seq| !seq.is_empty());
        let native_peer_uid = Some(record.peer_uid.clone());
        let mut sender = serde_json::Map::new();
        sender.insert("user_id".into(), Value::from(sender_id));
        let rich_body = segments.iter().any(|segment| {
            !matches!(
                segment,
                caligo_model::wrapper_message::WrapperSegment::Text { mention: None, .. }
            )
        });
        let body = if rich_body {
            wrapper_segments_value(self, &segments, &expected_kind, &peer_id.to_string())
        } else {
            Value::String(text)
        };
        let time = i32::try_from(platform_time).map_err(|_| "OneBot message time exceeds int32")?;

        if event.source == EventSource::Update {
            let Some(id) = self.by_identity.get(&identity).copied() else {
                return Ok(None);
            };
            let mut revised = self
                .by_id
                .get(&id)
                .cloned()
                .ok_or("message identity index is inconsistent")?;
            if revised.voice.is_some()
                || revised.image.is_some()
                || revised.video.is_some()
                || revised.file.is_some()
            {
                return Ok(Some(id));
            }
            revised.real_id = id;
            revised.sender = Value::Object(sender);
            revised.message = body;
            revised.time = time;
            revised.native_seq = native_seq;
            revised.native_client_seq = native_client_seq.clone();
            revised.native_peer_uid = native_peer_uid.clone();
            if self.by_id.get(&id) != Some(&revised) {
                self.append_entry(2, &revised)?;
                self.by_id.insert(id, revised);
            }
            return Ok(Some(id));
        }

        let id = self.next_id;
        if let Some(voice) = voice {
            let token = caligo_model::onebot_traits::voice_file_token(account_id, id);
            return self.insert_message(StoredMessage {
                message_id: id,
                identity,
                real_id: id,
                sender: Value::Object(sender),
                message: serde_json::json!([{"type":"record","data":{"file":token}}]),
                time,
                native_seq,
                native_client_seq,
                native_peer_uid,
                image: None,
                video: None,
                file: None,
                voice: Some(VoiceInfo {
                    peer_uid: record.peer_uid.clone(),
                    message_id: record.msg_id.clone(),
                    element_id: voice.element_id.clone(),
                    size: voice.size,
                    md5: voice.md5.clone(),
                }),
            }).map(Some);
        }
        if let Some(image) = image {
            let token = caligo_model::onebot_traits::image_file_token(account_id, id);
            return self.insert_message(StoredMessage {
                message_id:id, identity, real_id:id, sender:Value::Object(sender),
                message:{
                    let mut data=serde_json::json!({"file":token});
                    if let Some(media_id)=image.file_uuid.as_ref() {
                        data["file_id"]=serde_json::json!(media_id);
                    }
                    serde_json::json!([{"type":"image","data":data}])
                },
                time, native_seq, native_client_seq, native_peer_uid,
                voice:None, image:Some(image.clone()), video:None, file:None,
            }).map(Some);
        }
        if let Some(video) = video {
            let token = caligo_model::onebot_traits::video_file_token(account_id, id);
            let mut data = serde_json::json!({
                "file": token,
                "width": video.width,
                "height": video.height,
                "duration_ms": video.duration_ms
            });
            if let Some(media_id) = video.file_uuid.as_ref() {
                data["file_id"] = serde_json::json!(media_id);
            }
            return self.insert_message(StoredMessage {
                message_id: id,
                identity,
                real_id: id,
                sender: Value::Object(sender),
                message: serde_json::json!([{"type":"video","data":data}]),
                time,
                native_seq,
                native_client_seq,
                native_peer_uid,
                voice: None,
                image: None,
                video: Some(video.clone()),
                file: None,
            }).map(Some);
        }
        if let Some(file) = file {
            let token = caligo_model::onebot_traits::file_file_token(account_id, id);
            let mut data = serde_json::json!({
                "file": token,
                "name": file.name,
                "size": file.size,
                "hash": file.md5
            });
            if let Some(media_id) = file.file_uuid.as_ref() {
                data["file_id"] = serde_json::json!(media_id);
            }
            return self.insert_message(StoredMessage {
                message_id: id,
                identity,
                real_id: id,
                sender: Value::Object(sender),
                message: serde_json::json!([{"type":"file","data":data}]),
                time,
                native_seq,
                native_client_seq,
                native_peer_uid,
                voice: None,
                image: None,
                video: None,
                file: Some(file.clone()),
            }).map(Some);
        }
        self.insert_message(StoredMessage {
            message_id: id,
            identity,
            real_id: id,
            sender: Value::Object(sender),
            message: body,
            time,
            native_seq,
            native_client_seq,
            native_peer_uid,
            voice: None,
            image: None,
            video: None,
            file: None,
        })
        .map(Some)
    }

    fn append_entry(&self, version: u32, message: &StoredMessage) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let entry = JournalEntry { version, message: message.clone() };
        let mut bytes = serde_json::to_vec(&entry).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(path)
            .map_err(|e| format!("open message journal: {e}"))?;
        file.write_all(&bytes).map_err(|e| format!("append message journal: {e}"))?;
        file.sync_all().map_err(|e| format!("flush message journal: {e}"))
    }

    pub fn get(&self, message_id: i32) -> Option<&StoredMessage> {
        self.by_id.get(&message_id)
    }

    pub(crate) fn newest(&self, limit: usize) -> impl Iterator<Item = &StoredMessage> {
        self.by_id.values().rev().take(limit)
    }

    /// Resolve a OneBot ID only for an identity already persisted from a
    /// complete native message projection.
    pub fn message_id_for_identity(&self, identity: &MessageIdentity) -> Option<i32> {
        self.by_identity.get(identity).copied()
    }

    fn resolve_reply_local_id(
        &self,
        chat_type: &ChatType,
        peer_id: &str,
        replay_msg_id: &str,
        replay_msg_seq: &str,
    ) -> Option<i32> {
        let by_native = |native_id: &str| -> Option<i32> {
            if !numeric_id(native_id) {
                return None;
            }
            self.by_identity
                .get(&MessageIdentity {
                    account_id: self.account_id,
                    chat_type: chat_type.clone(),
                    peer_id: peer_id.to_owned(),
                    native_id: native_id.to_owned(),
                })
                .copied()
        };
        if let Some(id) = by_native(replay_msg_id) {
            return Some(id);
        }
        let seq = replay_msg_seq.parse::<u64>().ok().filter(|seq| *seq > 0)?;
        self.by_id
            .values()
            .rev()
            .find(|message| {
                message.identity.chat_type == *chat_type
                    && message.identity.peer_id == peer_id
                    && message.native_seq == Some(seq)
            })
            .map(|message| message.message_id)
    }

    /// Build compatibility fields from a durable wrapper-backed local message ID.
    /// The pinned SnowCat contract maps C2C to friend and group to normal, with font 14.
    pub fn projection_for_event(&self, event: &MsgEvent) -> Option<caligo_model::OneBotMessageProjection> {
        let envelope = event.wrapper_message.as_ref()?;
        envelope.validate().ok()?;
        let voice = envelope.voice();
        let image = envelope.image();
        let video = envelope.video();
        let file = envelope.file();
        let account_id = event.session.account.0.parse::<u64>().ok()?;
        let peer_id = envelope.record.peer_uin.parse::<u64>().ok()?;
        let sender_user_id = envelope.record.sender_uin.parse::<u64>().ok()?;
        let (chat_type, sub_type) = match (event.session.kind, envelope.record.chat_type) {
            (SessionKind::Private, 1) => (ChatType::Private, "friend"),
            (SessionKind::Group, 2) => (ChatType::Group, "normal"),
            _ => return None,
        };
        let identity = MessageIdentity {
            account_id,
            chat_type,
            peer_id: peer_id.to_string(),
            native_id: envelope.record.msg_id.clone(),
        };
        if account_id != self.account_id
            || envelope.binding.account.parse::<u64>().ok()? != account_id
            || event.session_generation != envelope.binding.session_generation
            || event.session.peer.0 != envelope.record.peer_uin
            || event.sender != envelope.record.sender_uin
            || event.native_id.0 != envelope.record.msg_id
            || if voice.is_some() || image.is_some() || video.is_some() || file.is_some() {
                !event.text.is_empty()
            } else {
                event.text != envelope.plain_text().ok()?
            }
            || event.platform_time != Some(envelope.record.msg_time.parse::<u64>().ok()?)
        {
            return None;
        }
        let message_id = self.by_identity.get(&identity).copied()?;
        let stored = self.by_id.get(&message_id)?;
        if stored.sender.get("user_id")?.as_u64()? != sender_user_id {
            return None;
        }
        match (voice, &stored.voice) {
            (None, None) => {}
            (Some(element), Some(info))
                if info.peer_uid == envelope.record.peer_uid
                    && info.message_id == envelope.record.msg_id
                    && info.element_id == element.element_id
                    && info.size == element.size
                    && info.md5 == element.md5 => {}
            _ => return None,
        }
        if image != stored.image.as_ref() { return None; }
        if video != stored.video.as_ref() { return None; }
        if file != stored.file.as_ref() { return None; }
        Some(caligo_model::OneBotMessageProjection {
            peer_id,
            sender_user_id,
            real_id: message_id,
            time: stored.time,
            sender_nickname: stored.sender.get("nickname").and_then(Value::as_str).map(str::to_owned),
            sub_type: Some(sub_type.into()),
            font: Some(14),
        })
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

impl StoreReader for MessageStore {
    fn voice_info(&self, file: &str) -> Option<VoiceInfo> {
        self.voice_record(file).map(|(info, _)| info)
    }

    fn voice_record(&self, file: &str) -> Option<(VoiceInfo, HostQuery)> {
        let (account, id) = file.strip_prefix("caligo-voice:")?.split_once(':')?;
        let message = self.get(id.parse::<i32>().ok()?)?;
        let voice = message.voice.as_ref()?;
        if account != self.account_id.to_string() || id != message.message_id.to_string()
            || message.identity.native_id != voice.message_id
        {
            return None;
        }
        let sender = message.sender.get("user_id")?.as_u64()?;
        let query = if message.identity.chat_type == ChatType::Private && sender != self.account_id {
            HostQuery::VoiceDownload {
                peer_uid: voice.peer_uid.clone(),
                message_id: voice.message_id.clone(),
                element_id: voice.element_id.clone(),
            }
        } else {
            HostQuery::ExactVoiceDownload {
                chat_type: match message.identity.chat_type {
                    ChatType::Private => 1,
                    ChatType::Group => 2,
                },
                peer_uid: voice.peer_uid.clone(),
                sender_uin: sender.to_string(),
                message_id: voice.message_id.clone(),
                element_id: voice.element_id.clone(),
            }
        };
        query.validate().ok()?;
        Some((voice.clone(), query))
    }

    fn image_info(&self, file: &str) -> Option<ImageInfo> {
        let (account, id) = file.strip_prefix("caligo-image:")?.split_once(':')?;
        let message = self.get(id.parse().ok()?)?;
        let info = message.image.as_ref()?;
        if account != self.account_id.to_string() || id != message.message_id.to_string()
            || message.identity.native_id != info.message_id
            || message.sender.get("user_id")?.as_u64()?.to_string() != info.sender_uin
            || info.chat_type != match message.identity.chat_type { ChatType::Private=>1, ChatType::Group=>2 }
            || (info.chat_type == 2 && message.identity.peer_id != info.peer_uid) { return None; }
        Some(info.clone())
    }

    fn group_peers(&self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for m in self.by_id.values() {
            if matches!(m.identity.chat_type, ChatType::Group) {
                set.insert(m.identity.peer_id.clone());
            }
        }
        set.into_iter().collect()
    }

    fn reply_reference(&self, message_id: i32) -> Option<caligo_model::onebot_traits::ReplyReference> {
        let message = self.by_id.get(&message_id)?;
        let replay_msg_seq = message.native_seq?.to_string();
        let sender_uin = message.sender.get("user_id")?.as_u64()?.to_string();
        let peer_uid = message.native_peer_uid.clone()?;
        let peer_chat_type = match message.identity.chat_type {
            ChatType::Private => 1,
            ChatType::Group => 2,
        };
        if message.identity.native_id.is_empty() {
            return None;
        }
        let reference = caligo_model::onebot_traits::ReplyReference {
            replay_msg_id: message.identity.native_id.clone(),
            replay_msg_seq,
            sender_uin,
            reply_msg_client_seq: message.native_client_seq.clone(),
            peer_chat_type,
            peer_uid,
            peer_uin: message.identity.peer_id.clone(),
        };
        reply_reference_valid(&reference).then_some(reference)
    }

    fn forward_reference(
        &self,
        message_id: i32,
    ) -> Option<caligo_model::onebot_traits::ForwardReference> {
        let message = self.by_id.get(&message_id)?;
        if message.identity.native_id.is_empty() {
            return None;
        }
        Some(caligo_model::onebot_traits::ForwardReference {
            native_id: message.identity.native_id.clone(),
            peer_chat_type: match message.identity.chat_type {
                ChatType::Private => 1,
                ChatType::Group => 2,
            },
            peer_uin: message.identity.peer_id.clone(),
            peer_uid: message.native_peer_uid.clone()?,
            native_time: i64::from(message.time),
        })
    }

    fn forward_reference_by_res_id(
        &self,
        res_id: &str,
    ) -> Option<caligo_model::onebot_traits::ForwardReference> {
        if res_id.is_empty()
            || res_id.len() > 512
            || res_id.chars().any(char::is_whitespace)
        {
            return None;
        }
        self.by_id
            .values()
            .rev()
            .find(|message| {
                message.message.as_array().is_some_and(|items| {
                    items.iter().any(|item| {
                        item.get("type").and_then(Value::as_str) == Some("forward")
                            && item
                                .get("data")
                                .and_then(|data| data.get("id"))
                                .and_then(Value::as_str)
                                == Some(res_id)
                    })
                })
            })
            .and_then(|message| self.forward_reference(message.message_id))
    }

    fn get_msg(&self, message_id: i32) -> Option<StoredMessageView> {
        let m = self.by_id.get(&message_id)?;
        Some(StoredMessageView {
            message_id: m.message_id,
            message_type: match m.identity.chat_type {
                ChatType::Group => "group",
                ChatType::Private => "private",
            }
            .into(),
            real_id: m.real_id,
            sender: m.sender.clone(),
            message: m.message.clone(),
            time: m.time,
        })
    }

    fn login_info(&self) -> Option<(u64, String)> {
        self.nickname
            .clone()
            .map(|nickname| (self.account_id, nickname))
    }

    fn online_status(&self) -> Option<bool> {
        self.online
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_PATH: AtomicU64 = AtomicU64::new(0);

    fn identity(
        account_id: u64,
        chat_type: ChatType,
        peer: &str,
        native_id: &str,
    ) -> MessageIdentity {
        MessageIdentity {
            account_id,
            chat_type,
            peer_id: peer.into(),
            native_id: native_id.into(),
        }
    }

    fn journal_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "caligo-message-store-{}.jsonl",
            NEXT_PATH.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn message_id_is_durable_and_stable_after_restart() {
        let path = journal_path();
        let msg = serde_json::json!([{"type":"text","data":{"text":"hello"}}]);
        let id = MessageStore::open(&path, 100, Some("bot".into()))
            .unwrap()
            .insert_confirmed(
                identity(100, ChatType::Group, "g1", "native-A"),
                901,
                serde_json::json!({"user_id": 1001, "nickname": "nick", "sex": "unknown", "age": 0}),
                msg.clone(),
                123,
                Some(999),
            )
            .unwrap();
        let mut reopened = MessageStore::open(&path, 100, Some("bot".into())).unwrap();
        assert_eq!(reopened.get(id).unwrap().message, msg);
        assert_eq!(
            reopened
                .insert_confirmed(
                    identity(100, ChatType::Group, "g1", "native-A"),
                    0,
                    Value::Null,
                    Value::Null,
                    0,
                    None
                )
                .unwrap(),
            id
        );
        let next = reopened
            .insert_confirmed(
                identity(100, ChatType::Group, "g1", "native-B"),
                902,
                serde_json::json!({"user_id": 1002, "nickname": "n2"}),
                Value::String("next".into()),
                124,
                None,
            )
            .unwrap();
        assert_eq!(next, id + 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn update_appends_revision_and_keeps_the_allocated_id_after_reopen() {
        let path = journal_path();
        let mut store = MessageStore::open(&path, 100, None).unwrap();
        let mut initial = MsgEvent {
            event_seq: 1,
            session_generation: 1,
            session: caligo_model::SessionKey::new("100", SessionKind::Group, "g1"),
            direction: caligo_model::Direction::Incoming,
            sender: "1001".into(),
            native_id: caligo_model::NativeMessageId("native-A".into()),
            text: "sending".into(),
            platform_time: Some(10),
            wrapper_message: None,
            onebot_projection: Some(caligo_model::OneBotMessageProjection {
                peer_id: 200,
                sender_user_id: 1001,
                real_id: 0,
                time: 10,
                sender_nickname: None,
                sub_type: Some("normal".into()),
                font: Some(14),
            }),
            observed_at_unix_ms: 1,
            source: EventSource::Recv,
        };
        let id = store.insert_event(&initial).unwrap().unwrap();
        initial.source = EventSource::Update;
        initial.event_seq = 2;
        initial.text = "sent".into();
        initial.onebot_projection.as_mut().unwrap().real_id = id;
        initial.onebot_projection.as_mut().unwrap().time = 11;
        assert_eq!(store.insert_event(&initial).unwrap(), Some(id));
        assert_eq!(store.get(id).unwrap().message, Value::String("sent".into()));
        drop(store);

        let reopened = MessageStore::open(&path, 100, None).unwrap();
        let message = reopened.get(id).unwrap();
        assert_eq!(message.real_id, id);
        assert_eq!(message.message, Value::String("sent".into()));
        assert_eq!(message.time, 11);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn typed_wrapper_message_gets_durable_local_id_and_updates_in_place() {
        let path = journal_path();
        let mut store = MessageStore::open(&path, 10001, None).unwrap();
        let make_event = |source, text: &str, status| {
            let element = caligo_model::wrapper_message::WrapperElement {
                element_type: 1,
                voice: None,
                image: None,
                video: None,
                file: None,
                reply: None,
                text_element: Some(caligo_model::wrapper_message::WrapperText {
                    content: text.into(), at_type: 0, at_uid: String::new(),
                    at_nt_uid: String::new(), at_tiny_id: String::new(),
                }),
                face: None,
                ark: None,
                markdown: None,
                multi_forward: None,
            };
            let mut event = MsgEvent {
                event_seq: 0,
                session_generation: 1,
                session: caligo_model::SessionKey::new("10001", SessionKind::Private, "20002"),
                direction: caligo_model::Direction::Incoming,
                sender: "20002".into(),
                native_id: caligo_model::NativeMessageId("90071992547409931234".into()),
                text: text.into(),
                platform_time: Some(1_794_567_890),
                wrapper_message: None,
                onebot_projection: None,
                observed_at_unix_ms: 10,
                source,
            };
            event.wrapper_message = Some(caligo_model::wrapper_message::WrapperMessageEnvelope {
                binding: caligo_model::wrapper_message::WrapperBinding {
                    account: "10001".into(), session_generation: 1, host_nonce: 9,
                    wrapper_session: "nt_fixture".into(),
                },
                wrapper_session: "nt_fixture".into(),
                source: if source == EventSource::Update {
                    caligo_model::wrapper_message::WrapperSource::Update
                } else {
                    caligo_model::wrapper_message::WrapperSource::Recv
                },
                observed_at_unix_ms: 10,
                record: caligo_model::wrapper_message::WrapperMessage {
                    msg_id: "90071992547409931234".into(), msg_seq: "1".into(),
                    msg_random: "2".into(), msg_time: "1794567890".into(),
                    client_seq: None, guild_id: String::new(), chat_type: 1, msg_type: 2,
                    sub_msg_type: 0, peer_uid: "u_friend".into(), peer_uin: "20002".into(),
                    sender_uid: "u_friend".into(), sender_uin: "20002".into(),
                    send_status: status, elements: vec![element],
                },
            });
            event
        };

        let first = make_event(EventSource::Recv, "sending", Some(1));
        let id = store.insert_event(&first).unwrap().unwrap();
        let before = store.projection_for_event(&first).unwrap();
        assert_eq!(before.real_id, id);
        assert_eq!(before.font, Some(14));
        assert_eq!(before.sub_type.as_deref(), Some("friend"));

        let update = make_event(EventSource::Update, "sent", Some(2));
        assert_eq!(store.insert_event(&update).unwrap(), Some(id));
        assert_eq!(store.get(id).unwrap().message, Value::String("sent".into()));
        drop(store);
        let reopened = MessageStore::open(&path, 10001, None).unwrap();
        assert_eq!(reopened.get(id).unwrap().message, Value::String("sent".into()));
        assert_eq!(reopened.projection_for_event(&update).unwrap().real_id, id);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn wrapper_mention_and_reply_render_as_onebot_segments() {
        use caligo_model::wrapper_message::{
            WrapperBinding, WrapperElement, WrapperMessage, WrapperMessageEnvelope, WrapperReply,
            WrapperSource, WrapperText,
        };
        let mut store = MessageStore::in_memory(10001, None, None, 1);
        let text = |content: &str, at_type: u32, at_uid: &str| WrapperText {
            content: content.into(),
            at_type,
            at_uid: at_uid.into(),
            at_nt_uid: if at_type == 0 { String::new() } else { "u_member".into() },
            at_tiny_id: if at_type == 0 { String::new() } else { "20002".into() },
        };
        let elements = vec![
            WrapperElement {
                element_type: 7,
                text_element: None,
                voice: None,
                image: None,
                video: None,
                file: None,
                reply: Some(WrapperReply {
                    replay_msg_id: "9007199254740993".into(),
                    replay_msg_seq: "7".into(),
                    source_msg_id_in_records: None,
                    source_msg_text: String::new(),
                }),
                face: None,
                ark: None,
                markdown: None,
                multi_forward: None,
            },
            WrapperElement {
                element_type: 1,
                text_element: Some(text("@Bot hi", 2, "20002")),
                voice: None,
                image: None,
                video: None,
                file: None,
                reply: None,
                face: None,
                ark: None,
                markdown: None,
                multi_forward: None,
            },
            WrapperElement {
                element_type: 1,
                text_element: Some(text(" tail", 0, "")),
                voice: None,
                image: None,
                video: None,
                file: None,
                reply: None,
                face: None,
                ark: None,
                markdown: None,
                multi_forward: None,
            },
        ];
        let envelope = WrapperMessageEnvelope {
            binding: WrapperBinding {
                account: "10001".into(),
                session_generation: 1,
                host_nonce: 9,
                wrapper_session: "nt_fixture".into(),
            },
            wrapper_session: "nt_fixture".into(),
            source: WrapperSource::Recv,
            observed_at_unix_ms: 10,
            record: WrapperMessage {
                msg_id: "9007199254740994".into(),
                msg_seq: "8".into(),
                msg_random: "9".into(),
                msg_time: "1794567891".into(),
                client_seq: None,
                guild_id: String::new(),
                chat_type: 2,
                msg_type: 2,
                sub_msg_type: 0,
                peer_uid: "30003".into(),
                peer_uin: "30003".into(),
                sender_uid: "u_member".into(),
                sender_uin: "20002".into(),
                send_status: None,
                elements,
            },
        };
        let event = MsgEvent {
            event_seq: 0,
            session_generation: 1,
            session: caligo_model::SessionKey::new("10001", SessionKind::Group, "30003"),
            direction: caligo_model::Direction::Incoming,
            sender: "20002".into(),
            native_id: caligo_model::NativeMessageId("9007199254740994".into()),
            text: envelope.plain_text().unwrap(),
            platform_time: Some(1_794_567_891),
            wrapper_message: Some(envelope),
            onebot_projection: None,
            observed_at_unix_ms: 10,
            source: EventSource::Recv,
        };
        let id = store.insert_event(&event).unwrap().unwrap();
        assert_eq!(store.get(id).unwrap().message, serde_json::json!([
            {"type":"reply","data":{"id":"9007199254740993"}},
            {"type":"at","data":{"qq":"20002"}},
            {"type":"text","data":{"text":" hi"}},
            {"type":"text","data":{"text":" tail"}}
        ]));
        assert_eq!(store.projection_for_event(&event).unwrap().real_id, id);
        let view = store.get_msg(id).unwrap();
        assert_eq!(view.message, store.get(id).unwrap().message);
    }

    #[test]
    fn wrapper_face_ark_and_markdown_get_msg_keeps_every_segment() {
        use caligo_model::wrapper_message::{
            WrapperArk, WrapperBinding, WrapperElement, WrapperFace, WrapperMarkdown,
            WrapperMessage, WrapperMessageEnvelope, WrapperMultiForward, WrapperSource,
            WrapperText,
        };
        let mut store = MessageStore::in_memory(10001, None, None, 1);
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let text = |content: &str| WrapperText {
            content: content.into(), at_type: 0, at_uid: String::new(),
            at_nt_uid: String::new(), at_tiny_id: String::new(),
        };
        let insert = |store: &mut MessageStore, native_id: &str, seq: &str, elements: Vec<WrapperElement>| {
            let envelope = WrapperMessageEnvelope {
                binding: binding.clone(),
                wrapper_session: "nt_fixture".into(),
                source: WrapperSource::Recv,
                observed_at_unix_ms: 10,
                record: WrapperMessage {
                    msg_id: native_id.into(), msg_seq: seq.into(), msg_random: "9".into(),
                    msg_time: "1794567891".into(), client_seq: None, guild_id: String::new(),
                    chat_type: 2, msg_type: 2, sub_msg_type: 0, peer_uid: "30003".into(),
                    peer_uin: "30003".into(), sender_uid: "u_member".into(),
                    sender_uin: "20002".into(), send_status: None, elements,
                },
            };
            let event = MsgEvent {
                event_seq: 0, session_generation: 1,
                session: caligo_model::SessionKey::new("10001", SessionKind::Group, "30003"),
                direction: caligo_model::Direction::Incoming, sender: "20002".into(),
                native_id: caligo_model::NativeMessageId(native_id.into()),
                text: envelope.plain_text().unwrap(), platform_time: Some(1_794_567_891),
                wrapper_message: Some(envelope), onebot_projection: None,
                observed_at_unix_ms: 10, source: EventSource::Recv,
            };
            let id = store.insert_event(&event).unwrap().unwrap();
            assert_eq!(store.get_msg(id).unwrap().message, store.get(id).unwrap().message);
            id
        };
        let face_id = insert(&mut store, "9007199254740995", "9", vec![
            WrapperElement { element_type: 1, text_element: Some(text("hi ")), voice: None,
                image: None, video: None, file: None, reply: None, face: None, ark: None, markdown: None, multi_forward: None },
            WrapperElement { element_type: 6, text_element: None, voice: None, image: None,
                video: None,
                file: None,
                reply: None, face: Some(WrapperFace { face_index: 14, face_type: 1 }),
                ark: None, markdown: None, multi_forward: None },
            WrapperElement { element_type: 1, text_element: Some(text("!")), voice: None,
                image: None, video: None, file: None, reply: None, face: None, ark: None, markdown: None, multi_forward: None },
        ]);
        assert_eq!(store.get(face_id).unwrap().message, serde_json::json!([
            {"type":"text","data":{"text":"hi "}},
            {"type":"face","data":{"id":"14"}},
            {"type":"text","data":{"text":"!"}}
        ]));
        let json = r#"{"app":"com.tencent.miniapp_01","prompt":"[card]"}"#;
        let json_id = insert(&mut store, "9007199254740996", "10", vec![
            WrapperElement { element_type: 10, text_element: None, voice: None, image: None,
                video: None,
                file: None,
                reply: None, face: None, ark: Some(WrapperArk { bytes_data: json.into() }),
                markdown: None, multi_forward: None },
        ]);
        assert_eq!(store.get(json_id).unwrap().message, serde_json::json!([
            {"type":"json","data":{"data":json}}
        ]));
        let markdown_id = insert(&mut store, "9007199254740997", "11", vec![
            WrapperElement { element_type: 14, text_element: None, voice: None, image: None,
                video: None,
                file: None,
                reply: None, face: None, ark: None,
                markdown: Some(WrapperMarkdown { content: "# title".into() }), multi_forward: None },
        ]);
        assert_eq!(store.get(markdown_id).unwrap().message, serde_json::json!([
            {"type":"markdown","data":{"content":"# title"}}
        ]));
        let forward_id = insert(&mut store, "9007199254740998", "12", vec![
            WrapperElement { element_type: 16, text_element: None, voice: None, image: None,
                video: None,
                file: None,
                reply: None, face: None, ark: None, markdown: None,
                multi_forward: Some(WrapperMultiForward {
                    res_id: "res-1".into(), file_name: "f".into(), xml_content: String::new(),
                }) },
        ]);
        assert_eq!(store.get(forward_id).unwrap().message, serde_json::json!([
            {"type":"forward","data":{"id":"res-1"}}
        ]));
        let reference = store.forward_reference(face_id).unwrap();
        assert_eq!(reference.native_id, "9007199254740995");
        assert_eq!(reference.peer_chat_type, 2);
        assert_eq!(reference.peer_uin, "30003");
        assert!(store.forward_reference(9999).is_none());
        let by_res = store.forward_reference_by_res_id("res-1").unwrap();
        assert_eq!(by_res.native_id, "9007199254740998");
        assert_eq!(by_res.peer_chat_type, 2);
        assert_eq!(by_res.peer_uin, "30003");
        assert_eq!(by_res.peer_uid, "30003");
        assert_eq!(by_res.native_time, 1_794_567_891);
        assert!(store.forward_reference_by_res_id("missing").is_none());
        assert!(store.forward_reference_by_res_id("res 1").is_none());
    }

    #[test]
    fn reply_id_maps_to_local_message_id_and_resolves_native_reference() {
        use caligo_model::wrapper_message::{
            WrapperBinding, WrapperElement, WrapperMessage, WrapperMessageEnvelope, WrapperReply,
            WrapperSource, WrapperText,
        };
        let mut store = MessageStore::in_memory(10001, None, None, 1);
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let text = |content: &str| WrapperText {
            content: content.into(),
            at_type: 0,
            at_uid: String::new(),
            at_nt_uid: String::new(),
            at_tiny_id: String::new(),
        };
        let event = |native_id: &str, seq: &str, client_seq: Option<&str>, elements: Vec<WrapperElement>, text_body: &str| {
            let envelope = WrapperMessageEnvelope {
                binding: binding.clone(),
                wrapper_session: "nt_fixture".into(),
                source: WrapperSource::Recv,
                observed_at_unix_ms: 10,
                record: WrapperMessage {
                    msg_id: native_id.into(),
                    msg_seq: seq.into(),
                    msg_random: "9".into(),
                    msg_time: "1794567891".into(),
                    client_seq: client_seq.map(str::to_owned),
                    guild_id: String::new(),
                    chat_type: 2,
                    msg_type: 2,
                    sub_msg_type: 0,
                    peer_uid: "30003".into(),
                    peer_uin: "30003".into(),
                    sender_uid: "u_member".into(),
                    sender_uin: "20002".into(),
                    send_status: None,
                    elements,
                },
            };
            MsgEvent {
                event_seq: 0,
                session_generation: 1,
                session: caligo_model::SessionKey::new("10001", SessionKind::Group, "30003"),
                direction: caligo_model::Direction::Incoming,
                sender: "20002".into(),
                native_id: caligo_model::NativeMessageId(native_id.into()),
                text: text_body.into(),
                platform_time: Some(1_794_567_891),
                wrapper_message: Some(envelope),
                onebot_projection: None,
                observed_at_unix_ms: 10,
                source: EventSource::Recv,
            }
        };
        let target_id = store
            .insert_event(&event(
                "9007199254740993",
                "7",
                Some("0"),
                vec![WrapperElement {
                    element_type: 1,
                    text_element: Some(text("target")),
                    voice: None,
                    image: None,
                    video: None,
                    file: None,
                    reply: None,
                    face: None,
                    ark: None,
                    markdown: None,
                    multi_forward: None,
                }],
                "target",
            ))
            .unwrap()
            .unwrap();
        assert_eq!(target_id, 1);
        let reference = store.reply_reference(target_id).unwrap();
        assert_eq!(reference.replay_msg_id, "9007199254740993");
        assert_eq!(reference.replay_msg_seq, "7");
        assert_eq!(reference.sender_uin, "20002");
        assert_eq!(reference.reply_msg_client_seq.as_deref(), Some("0"));
        assert_eq!(reference.peer_chat_type, 2);
        assert_eq!(reference.peer_uid, "30003");
        assert_eq!(reference.peer_uin, "30003");

        let reply_id = store
            .insert_event(&event(
                "9007199254740994",
                "8",
                None,
                vec![
                    WrapperElement {
                        element_type: 7,
                        text_element: None,
                        voice: None,
                        image: None,
                        video: None,
                        file: None,
                        reply: Some(WrapperReply {
                            replay_msg_id: "9007199254740993".into(),
                            replay_msg_seq: "7".into(),
                            source_msg_id_in_records: None,
                            source_msg_text: String::new(),
                        }),
                        face: None,
                        ark: None,
                        markdown: None,
                        multi_forward: None,
                    },
                    WrapperElement {
                        element_type: 1,
                        text_element: Some(text("quoted")),
                        voice: None,
                        image: None,
                        video: None,
                        file: None,
                        reply: None,
                        face: None,
                        ark: None,
                        markdown: None,
                        multi_forward: None,
                    },
                ],
                "quoted",
            ))
            .unwrap()
            .unwrap();
        assert_eq!(reply_id, 2);
        assert_eq!(
            store.get(reply_id).unwrap().message,
            serde_json::json!([
                {"type":"reply","data":{"id":1}},
                {"type":"text","data":{"text":"quoted"}}
            ])
        );
    }

    #[test]
    fn reply_placeholder_zero_resolves_by_native_seq_and_ignores_source_record() {
        use caligo_model::wrapper_message::{
            WrapperBinding, WrapperElement, WrapperMessage, WrapperMessageEnvelope, WrapperReply,
            WrapperSource, WrapperText,
        };
        let mut store = MessageStore::in_memory(10001, None, None, 1);
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let text = |content: &str| WrapperText {
            content: content.into(),
            at_type: 0,
            at_uid: String::new(),
            at_nt_uid: String::new(),
            at_tiny_id: String::new(),
        };
        let element = |element_type: u32, text_element: Option<WrapperText>, reply: Option<WrapperReply>| {
            WrapperElement {
                element_type,
                text_element,
                voice: None,
                image: None,
                video: None,
                file: None,
                reply,
                face: None,
                ark: None,
                markdown: None,
                multi_forward: None,
            }
        };
        let event = |native_id: &str, seq: &str, elements: Vec<WrapperElement>, body: &str| {
            let envelope = WrapperMessageEnvelope {
                binding: binding.clone(),
                wrapper_session: "nt_fixture".into(),
                source: WrapperSource::Recv,
                observed_at_unix_ms: 10,
                record: WrapperMessage {
                    msg_id: native_id.into(),
                    msg_seq: seq.into(),
                    msg_random: "9".into(),
                    msg_time: "1794567891".into(),
                    client_seq: None,
                    guild_id: String::new(),
                    chat_type: 2,
                    msg_type: 2,
                    sub_msg_type: 0,
                    peer_uid: "30003".into(),
                    peer_uin: "30003".into(),
                    sender_uid: "u_member".into(),
                    sender_uin: "20002".into(),
                    send_status: None,
                    elements,
                },
            };
            MsgEvent {
                event_seq: 0,
                session_generation: 1,
                session: caligo_model::SessionKey::new("10001", SessionKind::Group, "30003"),
                direction: caligo_model::Direction::Incoming,
                sender: "20002".into(),
                native_id: caligo_model::NativeMessageId(native_id.into()),
                text: body.into(),
                platform_time: Some(1_794_567_891),
                wrapper_message: Some(envelope),
                onebot_projection: None,
                observed_at_unix_ms: 10,
                source: EventSource::Recv,
            }
        };
        let target = store
            .insert_event(&event(
                "9007199254777999901",
                "7",
                vec![element(1, Some(text("target")), None)],
                "target",
            ))
            .unwrap()
            .unwrap();
        assert_eq!(target, 1);
        let reply = |replay_id: &str, seq: &str, source: Option<&str>| {
            Some(WrapperReply {
                replay_msg_id: replay_id.into(),
                replay_msg_seq: seq.into(),
                source_msg_id_in_records: source.map(str::to_owned),
                source_msg_text: String::new(),
            })
        };
        let by_seq = store
            .insert_event(&event(
                "9007199254777999902",
                "8",
                vec![
                    element(7, None, reply("0", "7", None)),
                    element(1, Some(text("by-seq")), None),
                ],
                "by-seq",
            ))
            .unwrap()
            .unwrap();
        assert_eq!(
            store.get(by_seq).unwrap().message,
            serde_json::json!([
                {"type":"reply","data":{"id":1}},
                {"type":"text","data":{"text":"by-seq"}}
            ])
        );
        let source_ignored = store
            .insert_event(&event(
                "9007199254777999903",
                "9",
                vec![
                    element(7, None, reply("0", "0", Some("9007199254777999901"))),
                    element(1, Some(text("source-ignored")), None),
                ],
                "source-ignored",
            ))
            .unwrap()
            .unwrap();
        assert_eq!(
            store.get(source_ignored).unwrap().message,
            serde_json::json!([{"type":"text","data":{"text":"source-ignored"}}])
        );
        let unresolved = store
            .insert_event(&event(
                "9007199254777999904",
                "10",
                vec![
                    element(7, None, reply("0", "999", None)),
                    element(1, Some(text("no-target")), None),
                ],
                "no-target",
            ))
            .unwrap()
            .unwrap();
        assert_eq!(
            store.get(unresolved).unwrap().message,
            serde_json::json!([{"type":"text","data":{"text":"no-target"}}])
        );
    }

    #[test]
    fn verified_self_sent_video_persists_video_segment_and_keeps_id() {
        use caligo_model::wrapper_message::{
            WrapperBinding, WrapperElement, WrapperMessage, WrapperMessageEnvelope, WrapperSource,
        };
        let path = journal_path();
        let mut store = MessageStore::open(&path, 10001, None).unwrap();
        let video = VideoInfo {
            chat_type: 1,
            peer_uid: "u_friend".into(),
            sender_uin: "10001".into(),
            message_id: "90071992547409931234".into(),
            element_id: "90071992547409931235".into(),
            size: 1024,
            md5: "0123456789abcdef0123456789abcdef".into(),
            width: 320,
            height: 240,
            duration_ms: 2000,
            file_uuid: Some("native-video-id".into()),
        };
        let envelope = WrapperMessageEnvelope {
            binding: WrapperBinding {
                account: "10001".into(),
                session_generation: 1,
                host_nonce: 9,
                wrapper_session: "nt_fixture".into(),
            },
            wrapper_session: "nt_fixture".into(),
            source: WrapperSource::AddSend,
            observed_at_unix_ms: 10,
            record: WrapperMessage {
                msg_id: "90071992547409931234".into(),
                msg_seq: "1".into(),
                msg_random: "2".into(),
                msg_time: "1794567890".into(),
                client_seq: None,
                guild_id: String::new(),
                chat_type: 1,
                msg_type: 2,
                sub_msg_type: 0,
                peer_uid: "u_friend".into(),
                peer_uin: "20002".into(),
                sender_uid: "u_self".into(),
                sender_uin: "10001".into(),
                send_status: Some(2),
                elements: vec![WrapperElement {
                    element_type: 5,
                    text_element: None,
                    voice: None,
                    image: None,
                    video: Some(video.clone()),
                    file: None,
                    reply: None,
                    face: None,
                    ark: None,
                    markdown: None,
                    multi_forward: None,
                }],
            },
        };
        let event = MsgEvent {
            event_seq: 0,
            session_generation: 1,
            session: caligo_model::SessionKey::new(
                "10001",
                SessionKind::Private,
                "20002",
            ),
            direction: caligo_model::Direction::SelfSent,
            sender: "10001".into(),
            native_id: caligo_model::NativeMessageId("90071992547409931234".into()),
            text: String::new(),
            platform_time: Some(1_794_567_890),
            wrapper_message: Some(envelope),
            onebot_projection: None,
            observed_at_unix_ms: 10,
            source: EventSource::Recv,
        };
        let id = store.insert_event(&event).unwrap().unwrap();
        assert_eq!(id, 1);
        let stored = store.get_msg(id).unwrap();
        assert_eq!(stored.message[0]["type"], "video");
        assert_eq!(stored.message[0]["data"]["file"], "caligo-video:10001:1");
        assert_eq!(stored.message[0]["data"]["file_id"], "native-video-id");
        assert_eq!(stored.message[0]["data"]["width"], 320);
        assert_eq!(stored.message[0]["data"]["height"], 240);
        assert_eq!(stored.message[0]["data"]["duration_ms"], 2000);
        assert_eq!(store.get(id).unwrap().video.as_ref(), Some(&video));
        let projection = store.projection_for_event(&event).unwrap();
        assert_eq!(projection.real_id, id);
        assert_eq!(projection.peer_id, 20002);

        drop(store);
        let reopened = MessageStore::open(&path, 10001, None).unwrap();
        assert_eq!(reopened.get_msg(1).unwrap().message, stored.message);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn verified_self_sent_file_persists_file_segment_and_keeps_id() {
        use caligo_model::wrapper_message::{
            WrapperBinding, WrapperElement, WrapperMessage, WrapperMessageEnvelope, WrapperSource,
        };
        let path = journal_path();
        let mut store = MessageStore::open(&path, 10001, None).unwrap();
        let file = FileInfo {
            chat_type: 1,
            peer_uid: "u_friend".into(),
            sender_uin: "10001".into(),
            message_id: "90071992547409931234".into(),
            element_id: "90071992547409931235".into(),
            name: "probe.txt".into(),
            size: 38,
            md5: "0123456789abcdef0123456789abcdef".into(),
            file_uuid: Some("native-file-id".into()),
        };
        let envelope = WrapperMessageEnvelope {
            binding: WrapperBinding {
                account: "10001".into(),
                session_generation: 1,
                host_nonce: 9,
                wrapper_session: "nt_fixture".into(),
            },
            wrapper_session: "nt_fixture".into(),
            source: WrapperSource::AddSend,
            observed_at_unix_ms: 10,
            record: WrapperMessage {
                msg_id: "90071992547409931234".into(),
                msg_seq: "1".into(),
                msg_random: "2".into(),
                msg_time: "1794567890".into(),
                client_seq: None,
                guild_id: String::new(),
                chat_type: 1,
                msg_type: 2,
                sub_msg_type: 0,
                peer_uid: "u_friend".into(),
                peer_uin: "20002".into(),
                sender_uid: "u_self".into(),
                sender_uin: "10001".into(),
                send_status: Some(2),
                elements: vec![WrapperElement {
                    element_type: 3,
                    text_element: None,
                    voice: None,
                    image: None,
                    video: None,
                    file: Some(file.clone()),
                    reply: None,
                    face: None,
                    ark: None,
                    markdown: None,
                    multi_forward: None,
                }],
            },
        };
        let event = MsgEvent {
            event_seq: 0,
            session_generation: 1,
            session: caligo_model::SessionKey::new(
                "10001",
                SessionKind::Private,
                "20002",
            ),
            direction: caligo_model::Direction::SelfSent,
            sender: "10001".into(),
            native_id: caligo_model::NativeMessageId("90071992547409931234".into()),
            text: String::new(),
            platform_time: Some(1_794_567_890),
            wrapper_message: Some(envelope),
            onebot_projection: None,
            observed_at_unix_ms: 10,
            source: EventSource::Recv,
        };
        let id = store.insert_event(&event).unwrap().unwrap();
        assert_eq!(id, 1);
        let stored = store.get_msg(id).unwrap();
        assert_eq!(stored.message[0]["type"], "file");
        assert_eq!(stored.message[0]["data"]["file"], "caligo-file:10001:1");
        assert_eq!(stored.message[0]["data"]["file_id"], "native-file-id");
        assert_eq!(stored.message[0]["data"]["name"], "probe.txt");
        assert_eq!(stored.message[0]["data"]["size"], 38);
        assert_eq!(
            stored.message[0]["data"]["hash"],
            "0123456789abcdef0123456789abcdef"
        );
        assert_eq!(store.get(id).unwrap().file.as_ref(), Some(&file));
        let projection = store.projection_for_event(&event).unwrap();
        assert_eq!(projection.real_id, id);
        assert_eq!(projection.peer_id, 20002);

        drop(store);
        let reopened = MessageStore::open(&path, 10001, None).unwrap();
        assert_eq!(reopened.get_msg(1).unwrap().message, stored.message);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn identity_includes_account_chat_type_peer_and_native_id_not_sequence() {
        let mut store = MessageStore::in_memory(100, None, None, 1);
        let cases = [
            identity(100, ChatType::Group, "g1", "same-native"),
            identity(100, ChatType::Private, "g1", "same-native"),
            identity(100, ChatType::Group, "g2", "same-native"),
        ];
        let mut ids = Vec::new();
        for key in cases {
            ids.push(
                store
                    .insert_confirmed(
                        key,
                        77,
                        serde_json::json!({"user_id": 1, "nickname": "n"}),
                        Value::String("x".into()),
                        1,
                        Some(7),
                    )
                    .unwrap(),
            );
        }
        assert!(store
            .insert_confirmed(
                identity(101, ChatType::Group, "g1", "foreign"),
                77,
                Value::Null,
                Value::Null,
                1,
                None
            )
            .is_err());
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn incomplete_identity_never_allocates_id() {
        let mut store = MessageStore::in_memory(100, None, None, 9);
        assert!(store
            .insert_confirmed(
                identity(100, ChatType::Group, "g", ""),
                77,
                Value::Null,
                Value::Null,
                1,
                Some(1)
            )
            .is_err());
        assert_eq!(
            store
                .insert_confirmed(
                    identity(100, ChatType::Group, "g", "native"),
                    77,
                    Value::Null,
                    Value::Null,
                    1,
                    Some(1)
                )
                .unwrap(),
            9
        );
    }

    #[test]
    fn group_peers_are_learned_from_group_messages_only() {
        let mut store = MessageStore::in_memory(100, None, Some(true), 1);
        store
            .insert_confirmed(
                identity(100, ChatType::Group, "g1", "n1"),
                1,
                serde_json::json!({"user_id": 1}),
                Value::String("a".into()),
                1,
                None,
            )
            .unwrap();
        store
            .insert_confirmed(
                identity(100, ChatType::Group, "g1", "n2"),
                2,
                serde_json::json!({"user_id": 1}),
                Value::String("b".into()),
                1,
                None,
            )
            .unwrap();
        store
            .insert_confirmed(
                identity(100, ChatType::Private, "u_x", "n3"),
                3,
                serde_json::json!({"user_id": 1}),
                Value::String("c".into()),
                1,
                None,
            )
            .unwrap();
        assert_eq!(store.group_peers(), vec!["g1".to_string()]);
    }
}
