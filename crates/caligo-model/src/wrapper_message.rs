//! Owned QQ wrapper text and private voice records. Contract: SnowCat 7cf025f types/msg.ts,
//! NodeIKernelMsgListener and business-message/service-entry.ts:36–40.
//! msgTime is Unix seconds; MSF getServerTime is a different millisecond clock.
//! Neither a native ID nor a wrapper extension `id` proves OneBot real_id/font.

use serde::{Deserialize, Serialize};

pub const MAX_BATCH_BYTES: usize = 512 * 1024;
pub const MAX_RECORD_BYTES: usize = 64 * 1024;
pub const MAX_BATCH_ITEMS: usize = 128;
pub const MAX_TEXT_BYTES: usize = 48 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WrapperSource {
    Recv,
    Update,
    AddSend,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperText {
    pub content: String,
    pub at_type: u32,
    #[serde(default)]
    pub at_uid: String,
    #[serde(default)]
    pub at_nt_uid: String,
    #[serde(default)]
    pub at_tiny_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperElement {
    pub element_type: u32,
    pub text_element: Option<WrapperText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<WrapperVoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<crate::capability::ImageInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<crate::capability::VideoInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<crate::capability::FileInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<WrapperReply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<WrapperFace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ark: Option<WrapperArk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<WrapperMarkdown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_forward: Option<WrapperMultiForward>,
}

/// Native merged-forward card (elementType 16). `resId` identifies the
/// server-side message bundle; `fileName`/`xmlContent` are optional echoes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperMultiForward {
    pub res_id: String,
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub xml_content: String,
}

/// Extract the truthy `resId` from an Ark `com.tencent.multimsg` card. Other
/// Ark cards return None and stay ordinary json segments.
pub fn multimsg_res_id(bytes: &str) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_TEXT_BYTES {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(bytes).ok()?;
    if value.get("app")?.as_str()? != "com.tencent.multimsg" {
        return None;
    }
    let res_id = value.get("meta")?.get("detail")?.get("resid")?.as_str()?;
    if res_id.is_empty() || res_id.len() > 512 || res_id.chars().any(char::is_whitespace) {
        return None;
    }
    Some(res_id.to_string())
}

/// Native `faceElement` fields accepted from the wrapper (elementType 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperFace {
    pub face_index: u32,
    #[serde(default = "default_face_type")]
    pub face_type: u32,
}

fn default_face_type() -> u32 {
    1
}

/// Native Ark card payload (elementType 10). `bytesData` is the exact JSON
/// document the client sends and renders; it is never re-encoded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperArk {
    pub bytes_data: String,
}

/// Native markdown body (elementType 14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperMarkdown {
    pub content: String,
}

/// Reply reference observed on the pinned wrapper. The field names `replay*`
/// are the native spelling (not a typo introduced here); `sourceMsgText` is
/// often empty and must not be treated as required preview text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperReply {
    pub replay_msg_id: String,
    pub replay_msg_seq: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_msg_id_in_records: Option<String>,
    #[serde(default)]
    pub source_msg_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapperMention {
    pub at_type: u32,
    pub at_uid: String,
    pub at_nt_uid: String,
    pub at_tiny_id: String,
}

/// Ordered admitted segment. Text may carry a mention; reply is a separate
/// wrapper element that can coexist with text. Face, Ark and markdown are
/// standalone native elements whose order relative to text is preserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WrapperSegment {
    Text {
        content: String,
        mention: Option<WrapperMention>,
    },
    Reply {
        replay_msg_id: String,
        replay_msg_seq: String,
        source_msg_id_in_records: Option<String>,
        source_msg_text: String,
    },
    Face {
        face_index: u32,
        face_type: u32,
    },
    Ark {
        data: String,
    },
    Markdown {
        content: String,
    },
    Forward {
        res_id: String,
    },
}


#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrapperVoice {
    pub element_id: String,
    pub size: u32,
    pub md5: String,
}

impl WrapperVoice {
    pub fn is_valid(&self) -> bool {
        positive_decimal(&self.element_id)
            && (1..=crate::capability::MAX_VOICE_BYTES).contains(&self.size)
            && self.md5.len() == 32
            && self
                .md5
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperMessage {
    pub msg_id: String,
    pub msg_seq: String,
    pub msg_random: String,
    pub msg_time: String,
    pub client_seq: Option<String>,
    pub guild_id: String,
    pub chat_type: u32,
    pub msg_type: u32,
    pub sub_msg_type: u32,
    pub peer_uid: String,
    pub peer_uin: String,
    pub sender_uid: String,
    pub sender_uin: String,
    pub send_status: Option<u32>,
    pub elements: Vec<WrapperElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrapperBinding {
    pub account: String,
    pub session_generation: u64,
    pub host_nonce: u64,
    pub wrapper_session: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrapperMessageEnvelope {
    pub binding: WrapperBinding,
    pub wrapper_session: String,
    pub source: WrapperSource,
    pub observed_at_unix_ms: u64,
    pub record: WrapperMessage,
}

fn decimal(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_digit())
}
fn positive_decimal(s: &str) -> bool {
    decimal(s) && s.bytes().any(|b| b != b'0')
}
fn uid(s: &str) -> bool {
    s.starts_with("u_")
        && s.len() > 2
        && s.len() <= 130
        && s[2..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn parse_mention(t: &WrapperText) -> Result<Option<WrapperMention>, &'static str> {
    match t.at_type {
        0 => {
            if !t.at_uid.is_empty()
                || !t.at_nt_uid.is_empty()
                || !t.at_tiny_id.is_empty()
            {
                return Err("unsupported_element");
            }
            Ok(None)
        }
        1 => {
            if t.at_uid != "all"
                || t.at_nt_uid != "all"
                || !t.at_tiny_id.is_empty()
            {
                return Err("unsupported_mention");
            }
            Ok(Some(WrapperMention {
                at_type: 1,
                at_uid: "all".into(),
                at_nt_uid: "all".into(),
                at_tiny_id: String::new(),
            }))
        }
        2 => {
            if !positive_decimal(&t.at_uid)
                || !uid(&t.at_nt_uid)
                || !(t.at_tiny_id.is_empty()
                    || t.at_tiny_id == "0"
                    || positive_decimal(&t.at_tiny_id))
            {
                return Err("unsupported_mention");
            }
            Ok(Some(WrapperMention {
                at_type: 2,
                at_uid: t.at_uid.clone(),
                at_nt_uid: t.at_nt_uid.clone(),
                at_tiny_id: t.at_tiny_id.clone(),
            }))
        }
        _ => Err("unsupported_mention"),
    }
}

impl WrapperMessageEnvelope {
    /// Strictly validate a complete record before it can enter resident/IPC.
    pub fn validate(&self) -> Result<(), &'static str> {
        let r = &self.record;
        if !positive_decimal(&self.binding.account)
            || self.binding.session_generation == 0
            || self.binding.host_nonce == 0
            || self.wrapper_session != self.binding.wrapper_session
            || self.wrapper_session.is_empty()
            || self.wrapper_session.len() > 128
            || self.observed_at_unix_ms == 0
        {
            return Err("binding");
        }
        if !positive_decimal(&r.msg_id)
            || !decimal(&r.msg_seq)
            || !decimal(&r.msg_random)
            || !decimal(&r.msg_time)
            || r.msg_time.parse::<u64>().is_err()
            || r.client_seq.as_ref().is_some_and(|s| !decimal(s))
            || r.guild_id.len() > 128
        {
            return Err("identity_or_time");
        }
        if !uid(&r.sender_uid)
            || !positive_decimal(&r.sender_uin)
            || !positive_decimal(&r.peer_uin)
            || !matches!(r.chat_type, 1 | 2)
            || (r.chat_type == 1 && !uid(&r.peer_uid))
            || (r.chat_type == 2 && (!positive_decimal(&r.peer_uid) || r.peer_uid != r.peer_uin))
            || r.send_status.is_some_and(|s| s > 3)
        {
            return Err("peer_or_sender");
        }
        if self.source == WrapperSource::AddSend && r.sender_uin != self.binding.account {
            return Err("add_send_identity");
        }
        if self.voice().is_none()
            && self.image().is_none()
            && self.video().is_none()
            && self.file().is_none()
        {
            self.segments()?;
        }
        if serde_json::to_vec(r).map_err(|_| "record_encoding")?.len() > MAX_RECORD_BYTES {
            return Err("record_size");
        }
        Ok(())
    }

    pub fn text(&self) -> Result<String, &'static str> {
        let mut text = String::new();
        for segment in self.segments()? {
            match segment {
                WrapperSegment::Text { content, mention: None } => text.push_str(&content),
                _ => return Err("unsupported_element"),
            }
        }
        if text.is_empty() {
            return Err("empty_text");
        }
        Ok(text)
    }

    /// Ordered admitted text/mention/reply segments. Voice and image are
    /// handled by their stricter single-element paths above.
    pub fn segments(&self) -> Result<Vec<WrapperSegment>, &'static str> {
        if self.record.elements.is_empty() || self.record.elements.len() > 128 {
            return Err("elements");
        }
        let mut segments = Vec::new();
        let mut text_bytes = 0usize;
        for element in &self.record.elements {
            if element.voice.is_some()
                || element.image.is_some()
                || element.video.is_some()
                || element.file.is_some()
            {
                return Err("unsupported_element");
            }
            match element.element_type {
                1 => {
                    let Some(t) = element.text_element.as_ref() else {
                        return Err("non_text");
                    };
                    text_bytes = text_bytes.saturating_add(t.content.len());
                    if text_bytes > MAX_TEXT_BYTES {
                        return Err("text_size");
                    }
                    let mention = parse_mention(t)?;
                    segments.push(WrapperSegment::Text {
                        content: t.content.clone(),
                        mention,
                    });
                }
                7 => {
                    let Some(reply) = element.reply.as_ref() else {
                        return Err("non_text");
                    };
                    if !decimal(&reply.replay_msg_id)
                        || !decimal(&reply.replay_msg_seq)
                        || reply.source_msg_text.len() > 4096
                        || reply
                            .source_msg_id_in_records
                            .as_deref()
                            .is_some_and(|value| !decimal(value))
                    {
                        return Err("reply_shape");
                    }
                    segments.push(WrapperSegment::Reply {
                        replay_msg_id: reply.replay_msg_id.clone(),
                        replay_msg_seq: reply.replay_msg_seq.clone(),
                        source_msg_id_in_records: reply.source_msg_id_in_records.clone(),
                        source_msg_text: reply.source_msg_text.clone(),
                    });
                    if let Some(t) = element.text_element.as_ref() {
                        let mention = parse_mention(t)?;
                        text_bytes = text_bytes.saturating_add(t.content.len());
                        if text_bytes > MAX_TEXT_BYTES {
                            return Err("text_size");
                        }
                        if mention.is_some() || !t.content.is_empty() {
                            segments.push(WrapperSegment::Text {
                                content: t.content.clone(),
                                mention,
                            });
                        }
                    }
                }
                6 => {
                    let Some(face) = element.face.as_ref() else {
                        return Err("face_shape");
                    };
                    if element.text_element.is_some()
                        || element.reply.is_some()
                        || element.ark.is_some()
                        || element.markdown.is_some()
                        || element.multi_forward.is_some()
                        || face.face_type > 6
                    {
                        return Err("face_shape");
                    }
                    segments.push(WrapperSegment::Face {
                        face_index: face.face_index,
                        face_type: face.face_type,
                    });
                }
                10 => {
                    let Some(ark) = element.ark.as_ref() else {
                        return Err("ark_shape");
                    };
                    if element.text_element.is_some()
                        || element.reply.is_some()
                        || element.face.is_some()
                        || element.markdown.is_some()
                        || element.multi_forward.is_some()
                        || ark.bytes_data.is_empty()
                        || ark.bytes_data.len() > MAX_TEXT_BYTES
                        || !matches!(
                            serde_json::from_str::<serde_json::Value>(&ark.bytes_data),
                            Ok(serde_json::Value::Object(_))
                        )
                    {
                        return Err("ark_shape");
                    }
                    if let Some(res_id) = multimsg_res_id(&ark.bytes_data) {
                        segments.push(WrapperSegment::Forward { res_id });
                    } else {
                        segments.push(WrapperSegment::Ark {
                            data: ark.bytes_data.clone(),
                        });
                    }
                }
                16 => {
                    let Some(forward) = element.multi_forward.as_ref() else {
                        return Err("forward_shape");
                    };
                    if element.text_element.is_some()
                        || element.reply.is_some()
                        || element.face.is_some()
                        || element.ark.is_some()
                        || element.markdown.is_some()
                        || forward.res_id.is_empty()
                        || forward.res_id.len() > 512
                        || forward.res_id.chars().any(char::is_whitespace)
                    {
                        return Err("forward_shape");
                    }
                    segments.push(WrapperSegment::Forward {
                        res_id: forward.res_id.clone(),
                    });
                }
                14 => {
                    let Some(markdown) = element.markdown.as_ref() else {
                        return Err("markdown_shape");
                    };
                    if element.text_element.is_some()
                        || element.reply.is_some()
                        || element.face.is_some()
                        || element.ark.is_some()
                        || element.multi_forward.is_some()
                        || markdown.content.is_empty()
                        || markdown.content.len() > MAX_TEXT_BYTES
                    {
                        return Err("markdown_shape");
                    }
                    segments.push(WrapperSegment::Markdown {
                        content: markdown.content.clone(),
                    });
                }
                _ => return Err("unsupported_element"),
            }
        }
        if segments.is_empty() {
            return Err("empty_text");
        }
        Ok(segments)
    }

    /// Text used for normalized-event dedup/ledger. Reply-only rows return an
    /// empty string; the wrapper segments remain authoritative for rendering.
    pub fn plain_text(&self) -> Result<String, &'static str> {
        let mut text = String::new();
        for segment in self.segments()? {
            if let WrapperSegment::Text { content, .. } = segment {
                text.push_str(&content);
            }
        }
        Ok(text)
    }

    /// Single voice admitted by D8. Self-sent rows come from D9 readback.
    pub fn voice(&self) -> Option<&WrapperVoice> {
        let [element] = self.record.elements.as_slice() else {
            return None;
        };
        let voice = element.voice.as_ref()?;
        (element.element_type == 4
            && element.text_element.is_none()
            && element.image.is_none()
            && match self.source {
                WrapperSource::Recv => self.record.sender_uin != self.binding.account
                    && match self.record.chat_type {
                        1 => self.record.sender_uid == self.record.peer_uid
                            && self.record.sender_uin == self.record.peer_uin,
                        2 => self.record.peer_uid == self.record.peer_uin,
                        _ => false,
                    },
                WrapperSource::AddSend => self.record.sender_uin == self.binding.account
                    && self.record.send_status == Some(2)
                    && match self.record.chat_type {
                        1 => self.record.peer_uin != self.binding.account,
                        2 => self.record.peer_uid == self.record.peer_uin,
                        _ => false,
                    },
                WrapperSource::Update => false,
            }
            && voice.is_valid())
        .then_some(voice)
    }

    /// Ordinary incoming image or a fingerprint verified by D9 self-send readback.
    pub fn image(&self) -> Option<&crate::capability::ImageInfo> {
        use crate::capability::{HostQuery, QueryData, QueryScope};
        let [element] = self.record.elements.as_slice() else { return None; };
        let info = element.image.as_ref()?;
        if element.element_type != 2 || element.text_element.is_some() || element.voice.is_some()
            || match self.source {
                WrapperSource::Recv => {
                    !info.format.accepts_inbound_pic_type(info.pic_type)
                        || self.record.sender_uin == self.binding.account
                        || (self.record.chat_type == 1 && (self.record.sender_uid != self.record.peer_uid
                            || self.record.sender_uin != self.record.peer_uin))
                }
                WrapperSource::AddSend => self.record.sender_uin != self.binding.account
                    || self.record.send_status != Some(2)
                    || !info.format.accepts_self_pic_type(info.pic_type)
                    || (self.record.chat_type == 1 && self.record.peer_uin == self.binding.account),
                WrapperSource::Update => true,
            } { return None; }
        let query = HostQuery::ImageInfo {
            chat_type:self.record.chat_type, peer_uid:self.record.peer_uid.clone(),
            sender_uin:self.record.sender_uin.clone(), message_id:self.record.msg_id.clone(),
            element_id:info.element_id.clone(), format:info.format,
        };
        let scope = QueryScope { account:self.binding.account.clone(), host_nonce:self.binding.host_nonce,
            session_generation:self.binding.session_generation, connection_epoch:1 };
        QueryData::ImageInfo(info.clone()).validate_for(&query, &scope).ok()?;
        Some(info)
    }

    /// Outbound video verified by D9 readback (self-sent add_send only).
    /// Incoming video elements remain explicitly unsupported.
    pub fn video(&self) -> Option<&crate::capability::VideoInfo> {
        let [element] = self.record.elements.as_slice() else {
            return None;
        };
        let info = element.video.as_ref()?;
        if element.element_type != 5
            || element.text_element.is_some()
            || element.voice.is_some()
            || element.image.is_some()
            || element.reply.is_some()
            || self.source != WrapperSource::AddSend
            || self.record.sender_uin != self.binding.account
            || self.record.send_status != Some(2)
            || !matches!(self.record.chat_type, 1 | 2)
            || (self.record.chat_type == 1 && self.record.peer_uin == self.binding.account)
            || (self.record.chat_type == 2 && self.record.peer_uid != self.record.peer_uin)
        {
            return None;
        }
        info.matches_element(
            self.record.chat_type,
            &self.record.peer_uid,
            &self.record.sender_uin,
            &self.record.msg_id,
            &info.element_id,
        )
        .then_some(info)
    }

    /// Outbound file verified by D9 readback (self-sent add_send only).
    /// Incoming file elements remain explicitly unsupported.
    pub fn file(&self) -> Option<&crate::capability::FileInfo> {
        let [element] = self.record.elements.as_slice() else {
            return None;
        };
        let info = element.file.as_ref()?;
        if element.element_type != 3
            || element.text_element.is_some()
            || element.voice.is_some()
            || element.image.is_some()
            || element.video.is_some()
            || element.reply.is_some()
            || self.source != WrapperSource::AddSend
            || self.record.sender_uin != self.binding.account
            || self.record.send_status != Some(2)
            || !matches!(self.record.chat_type, 1 | 2)
            || (self.record.chat_type == 1 && self.record.peer_uin == self.binding.account)
            || (self.record.chat_type == 2 && self.record.peer_uid != self.record.peer_uin)
        {
            return None;
        }
        info.matches_element(
            self.record.chat_type,
            &self.record.peer_uid,
            &self.record.sender_uin,
            &self.record.msg_id,
            &info.element_id,
        )
        .then_some(info)
    }

    pub fn platform_time_seconds(&self) -> Option<u64> {
        // Unit evidence is fixed service-entry.ts:39–40 + RESULTS.md seconds precision.
        self.record.msg_time.parse().ok()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrapperDrainStats {
    pub rejected: u64,
    pub overflow: u64,
}

#[derive(Debug, Clone)]
pub struct WrapperDrain {
    pub events: Vec<WrapperMessageEnvelope>,
    pub stats: WrapperDrainStats,
    // Existing D9 seam remains separate from the typed receive records.
    pub send_results: serde_json::Map<String, serde_json::Value>,
}

/// The production owner hook and offline chain tests use this exact decoder.
/// A bad record is counted and skipped; it cannot poison the next valid record.
pub fn decode_d8_batch(json: &str, binding: &WrapperBinding) -> Result<WrapperDrain, &'static str> {
    if json.len() > MAX_BATCH_BYTES {
        return Err("batch_size");
    }
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| "batch_json")?;
    if v.get("schema").and_then(|v| v.as_u64()) != Some(1) {
        return Err("batch_schema");
    }
    let session = v
        .get("sid")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or("batch_session")?;
    if session != binding.wrapper_session {
        return Err("batch_session_mismatch");
    }
    let items = v
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or("batch_items")?;
    let mut out = WrapperDrain {
        events: Vec::new(),
        stats: WrapperDrainStats {
            rejected: v
                .get("rejected")
                .and_then(|v| v.as_u64())
                .ok_or("batch_stats")?,
            overflow: v
                .get("overflow")
                .and_then(|v| v.as_u64())
                .ok_or("batch_stats")?,
        },
        send_results: v
            .get("sendResults")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default(),
    };
    for (i, item) in items.iter().enumerate() {
        if i >= MAX_BATCH_ITEMS {
            out.stats.overflow = out.stats.overflow.saturating_add(1);
            continue;
        }
        #[derive(Deserialize)]
        struct Item {
            source: WrapperSource,
            observed_at_unix_ms: u64,
            record: WrapperMessage,
        }
        let parsed =
            serde_json::from_value::<Item>(item.clone()).map(|item| WrapperMessageEnvelope {
                binding: binding.clone(),
                wrapper_session: session.to_owned(),
                source: item.source,
                observed_at_unix_ms: item.observed_at_unix_ms,
                record: item.record,
            });
        match parsed {
            Ok(event) if event.validate().is_ok() => out.events.push(event),
            _ => out.stats.rejected = out.stats.rejected.saturating_add(1),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mention_and_reply_segments_are_ordered_and_bounded() {
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let base = serde_json::json!({"msgId":"90071992547409931234","msgSeq":"1","msgRandom":"2",
            "msgTime":"1794567890","guildId":"","chatType":2,"msgType":2,"subMsgType":0,
            "peerUid":"30003","peerUin":"30003","senderUid":"u_member","senderUin":"20002"});
        let row = |elements| {
            let mut record = base.clone();
            record["elements"] = serde_json::Value::from(elements);
            serde_json::json!({"source":"recv","observed_at_unix_ms":1,"record":record})
        };
        let batch = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[
                row(serde_json::json!([
                    {"elementType":7,"reply":{"replayMsgId":"9007199254740993",
                        "replayMsgSeq":"7","sourceMsgText":""}},
                    {"elementType":1,"textElement":{"content":"@Bot hi","atType":2,
                        "atUid":"20002","atNtUid":"u_member","atTinyId":"20002"}}
                ])),
                row(serde_json::json!([
                    {"elementType":1,"textElement":{"content":"hello","atType":0,
                        "atUid":"","atNtUid":"","atTinyId":""}}
                ])),
                row(serde_json::json!([
                    {"elementType":7,"reply":{"replayMsgId":"9007199254740993",
                        "replayMsgSeq":"7","sourceMsgText":""}}
                ])),
                row(serde_json::json!([
                    {"elementType":7,"textElement":{"content":"quoted","atType":0,
                        "atUid":"","atNtUid":"","atTinyId":""},
                     "reply":{"replayMsgId":"9007199254740993","replayMsgSeq":"7",
                        "sourceMsgText":""}},
                    {"elementType":1,"textElement":{"content":" hi","atType":0,
                        "atUid":"","atNtUid":"","atTinyId":""}}
                ])),
                row(serde_json::json!([
                    {"elementType":1,"textElement":{"content":"@全体成员","atType":1,
                        "atUid":"all","atNtUid":"all","atTinyId":""}}
                ])),
                row(serde_json::json!([
                    {"elementType":7,"reply":{"replayMsgId":"0","replayMsgSeq":"7",
                        "sourceMsgIdInRecords":"9007199254740993","sourceMsgText":""}},
                    {"elementType":1,"textElement":{"content":"placeholder","atType":0,
                        "atUid":"","atNtUid":"","atTinyId":""}}
                ])),
                row(serde_json::json!([
                    {"elementType":7,"textElement":{"content":"@Bot","atType":2,
                        "atUid":"20002","atNtUid":"u_member","atTinyId":"20002"},
                     "reply":{"replayMsgId":"0","replayMsgSeq":"0","sourceMsgText":""}},
                    {"elementType":1,"textElement":{"content":" hi","atType":0,
                        "atUid":"","atNtUid":"","atTinyId":""}}
                ]))
            ]});
        let out = decode_d8_batch(&batch.to_string(), &binding).unwrap();
        assert_eq!(out.events.len(), 7);
        assert_eq!(out.stats.rejected, 0);
        assert_eq!(out.events[0].plain_text().unwrap(), "@Bot hi");
        assert_eq!(out.events[0].text(), Err("unsupported_element"));
        let segments = out.events[0].segments().unwrap();
        assert_eq!(segments.len(), 2);
        assert!(matches!(&segments[0], WrapperSegment::Reply { replay_msg_id, .. }
            if replay_msg_id == "9007199254740993"));
        assert!(matches!(&segments[1], WrapperSegment::Text { content, mention: Some(m) }
            if content == "@Bot hi" && m.at_uid == "20002" && m.at_type == 2));
        assert_eq!(out.events[1].text().unwrap(), "hello");
        assert!(!out.events[1].segments().unwrap().iter()
            .any(|segment| matches!(segment, WrapperSegment::Reply { .. })));
        assert_eq!(out.events[2].plain_text().unwrap(), "");
        assert!(out.events[2].text().is_err());
        assert_eq!(out.events[3].plain_text().unwrap(), "quoted hi");
        let segments = out.events[3].segments().unwrap();
        assert_eq!(segments.len(), 3);
        assert!(matches!(&segments[0], WrapperSegment::Reply { .. }));
        assert!(matches!(&segments[1], WrapperSegment::Text { content, .. } if content == "quoted"));
        assert!(matches!(&segments[2], WrapperSegment::Text { content, .. } if content == " hi"));
        let segments = out.events[4].segments().unwrap();
        assert_eq!(segments.len(), 1);
        assert!(matches!(&segments[0], WrapperSegment::Text { mention: Some(m), .. }
            if m.at_type == 1 && m.at_uid == "all" && m.at_nt_uid == "all"));
        let segments = out.events[5].segments().unwrap();
        assert_eq!(segments.len(), 2);
        assert!(matches!(&segments[0], WrapperSegment::Reply {
            replay_msg_id,
            replay_msg_seq,
            source_msg_id_in_records,
            ..
        } if replay_msg_id == "0"
            && replay_msg_seq == "7"
            && source_msg_id_in_records.as_deref() == Some("9007199254740993")));
        assert!(matches!(&segments[1], WrapperSegment::Text { content, mention: None }
            if content == "placeholder"));
        assert_eq!(out.events[6].plain_text().unwrap(), "@Bot hi");
        let segments = out.events[6].segments().unwrap();
        assert_eq!(segments.len(), 3);
        assert!(matches!(&segments[0], WrapperSegment::Reply {
            replay_msg_id, replay_msg_seq, ..
        } if replay_msg_id == "0" && replay_msg_seq == "0"));
        assert!(matches!(&segments[1], WrapperSegment::Text {
            content, mention: Some(m)
        } if content == "@Bot" && m.at_uid == "20002" && m.at_type == 2));
        assert!(matches!(&segments[2], WrapperSegment::Text { content, mention: None }
            if content == " hi"));
    }

    #[test]
    fn face_ark_and_markdown_segments_are_ordered_and_bounded() {
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let base = serde_json::json!({"msgId":"90071992547409931234","msgSeq":"1","msgRandom":"2",
            "msgTime":"1794567890","guildId":"","chatType":2,"msgType":2,"subMsgType":0,
            "peerUid":"30003","peerUin":"30003","senderUid":"u_member","senderUin":"20002"});
        let row = |elements| {
            let mut record = base.clone();
            record["elements"] = serde_json::Value::from(elements);
            serde_json::json!({"source":"recv","observed_at_unix_ms":1,"record":record})
        };
        let batch = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[
                row(serde_json::json!([
                    {"elementType":1,"textElement":{"content":"hi ","atType":0,
                        "atUid":"","atNtUid":"","atTinyId":""}},
                    {"elementType":6,"face":{"faceIndex":14,"faceType":1}},
                    {"elementType":10,"ark":{"bytesData":"{\"app\":\"com.tencent.miniapp_01\"}"}},
                    {"elementType":14,"markdown":{"content":"# title"}}
                ])),
                row(serde_json::json!([{"elementType":6,"face":{"faceIndex":255,"faceType":2}}])),
                row(serde_json::json!([{"elementType":10,"ark":{"bytesData":"[]"}}])),
                row(serde_json::json!([{"elementType":10,"ark":{"bytesData":"not json"}}])),
                row(serde_json::json!([{"elementType":14,"markdown":{"content":""}}])),
                row(serde_json::json!([{"elementType":6,"face":{"faceIndex":1}}])),
                row(serde_json::json!([{"elementType":6,"face":{"faceIndex":1,"faceType":1},
                    "textElement":{"content":"x","atType":0,"atUid":"","atNtUid":"","atTinyId":""}}]))
            ]});
        let out = decode_d8_batch(&batch.to_string(), &binding).unwrap();
        assert_eq!(out.events.len(), 3);
        assert_eq!(out.stats.rejected, 4);
        let segments = out.events[0].segments().unwrap();
        assert_eq!(segments.len(), 4);
        assert!(matches!(&segments[0], WrapperSegment::Text { content, .. } if content == "hi "));
        assert!(matches!(&segments[1], WrapperSegment::Face { face_index: 14, face_type: 1 }));
        assert!(matches!(&segments[2], WrapperSegment::Ark { data }
            if data == "{\"app\":\"com.tencent.miniapp_01\"}"));
        assert!(matches!(&segments[3], WrapperSegment::Markdown { content } if content == "# title"));
        assert_eq!(out.events[0].plain_text().unwrap(), "hi ");
        assert_eq!(out.events[1].segments().unwrap(),
            vec![WrapperSegment::Face { face_index: 255, face_type: 2 }]);
        assert_eq!(out.events[2].segments().unwrap(),
            vec![WrapperSegment::Face { face_index: 1, face_type: 1 }]);
    }

    #[test]
    fn forward_elements_and_multimsg_ark_normalize_to_forward() {
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let base = serde_json::json!({"msgId":"90071992547409931234","msgSeq":"1","msgRandom":"2",
            "msgTime":"1794567890","guildId":"","chatType":2,"msgType":2,"subMsgType":0,
            "peerUid":"30003","peerUin":"30003","senderUid":"u_member","senderUin":"20002"});
        let row = |elements| {
            let mut record = base.clone();
            record["elements"] = serde_json::Value::from(elements);
            serde_json::json!({"source":"recv","observed_at_unix_ms":1,"record":record})
        };
        let multimsg = serde_json::json!({
            "app":"com.tencent.multimsg",
            "meta":{"detail":{"resid":"res-abc","uniseq":"u1"}},
            "extra":{"filename":"u1"}
        }).to_string();
        let batch = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[
                row(serde_json::json!([
                    {"elementType":16,"multiForward":{"resId":"res-16","fileName":"f","xmlContent":"<x/>"}},
                    {"elementType":10,"ark":{"bytesData":multimsg}}
                ])),
                row(serde_json::json!([{"elementType":16,"multiForward":{"resId":"","fileName":"","xmlContent":""}}])),
                row(serde_json::json!([{"elementType":16,"multiForward":{"resId":"res-x"},"textElement":{"content":"x","atType":0,"atUid":"","atNtUid":"","atTinyId":""}}]))
            ]});
        let out = decode_d8_batch(&batch.to_string(), &binding).unwrap();
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.stats.rejected, 2);
        assert_eq!(out.events[0].segments().unwrap(), vec![
            WrapperSegment::Forward { res_id: "res-16".into() },
            WrapperSegment::Forward { res_id: "res-abc".into() },
        ]);
        assert_eq!(out.events[0].plain_text().unwrap(), "");
    }

    #[test]
    fn invalid_mention_and_reply_shapes_are_rejected() {
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let base = serde_json::json!({"msgId":"90071992547409931234","msgSeq":"1","msgRandom":"2",
            "msgTime":"1794567890","guildId":"","chatType":2,"msgType":2,"subMsgType":0,
            "peerUid":"30003","peerUin":"30003","senderUid":"u_member","senderUin":"20002"});
        let row = |elements| {
            let mut record = base.clone();
            record["elements"] = serde_json::Value::from(elements);
            serde_json::json!({"source":"recv","observed_at_unix_ms":1,"record":record})
        };
        let batch = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[
                row(serde_json::json!([{"elementType":1,
                    "textElement":{"content":"x","atType":3,"atUid":"20002",
                        "atNtUid":"u_member","atTinyId":"0"}}])),
                row(serde_json::json!([{"elementType":1,
                    "textElement":{"content":"x","atType":2,"atUid":"not-a-uin",
                        "atNtUid":"u_member","atTinyId":"0"}}])),
                row(serde_json::json!([{"elementType":1,
                    "textElement":{"content":"x","atType":1,"atUid":"20002",
                        "atNtUid":"u_member","atTinyId":"0"}}])),
                row(serde_json::json!([{"elementType":7,
                    "reply":{"replayMsgId":"9007199254740993","replayMsgSeq":"bad"}}])),
                row(serde_json::json!([{"elementType":7,
                    "reply":{"replayMsgId":"9007199254740993","replayMsgSeq":"7"}},
                    {"elementType":1,"textElement":{"content":"x","atType":0,
                        "atUid":"","atNtUid":"","atTinyId":""}}])),
                row(serde_json::json!([{"elementType":7,
                    "textElement":{"content":"@x","atType":2,"atUid":"bad",
                        "atNtUid":"u_member","atTinyId":"0"},
                    "reply":{"replayMsgId":"0","replayMsgSeq":"7"}}]))
            ]});
        let out = decode_d8_batch(&batch.to_string(), &binding).unwrap();
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.stats.rejected, 5);
    }

    #[test]
    fn string_ids_and_seconds_are_lossless_and_bad_records_do_not_block_batch() {
        let r = serde_json::json!({"msgId":"90071992547409931234","msgSeq":"1","msgRandom":"2",
            "msgTime":"1794567890","guildId":"","chatType":1,"msgType":2,"subMsgType":0,"peerUid":"u_friend","peerUin":"20002",
            "senderUid":"u_friend","senderUin":"20002","elements":[{"elementType":1,
            "textElement":{"content":"hello","atType":0}}]});
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let batch = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[{"source":"recv","observed_at_unix_ms":1,"record":{}},
                {"source":"recv","observed_at_unix_ms":1,"record":r}]});
        let out = decode_d8_batch(&batch.to_string(), &binding).unwrap();
        assert_eq!(out.stats.rejected, 1);
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.events[0].record.msg_id, "90071992547409931234");
        assert_eq!(out.events[0].platform_time_seconds(), Some(1794567890));
        let mut bad = out.events[0].clone();
        bad.record.msg_time = "90071992547409931234".into();
        assert!(bad.validate().is_err());
        bad = out.events[0].clone();
        bad.record.elements[0].element_type = 2;
        assert!(bad.validate().is_err());
        assert!(decode_d8_batch(&"x".repeat(MAX_BATCH_BYTES + 1), &binding).is_err());
    }

    #[test]
    fn verified_self_sent_file_requires_add_send_and_bounded_fields() {
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let record = |source: &str| {
            serde_json::json!({
                "source": source, "observed_at_unix_ms": 1,
                "record": {
                    "msgId": "90071992547409931244", "msgSeq": "1", "msgRandom": "2",
                    "msgTime": "1794567890", "guildId": "", "chatType": 1, "msgType": 2,
                    "subMsgType": 0, "peerUid": "u_friend", "peerUin": "20002",
                    "senderUid": "u_self", "senderUin": "10001", "sendStatus": 2,
                    "elements": [{"elementType": 3, "elementId": "90071992547409931245",
                        "file": {"chat_type": 1, "peer_uid": "u_friend",
                            "sender_uin": "10001", "message_id": "90071992547409931244",
                            "element_id": "90071992547409931245", "name": "probe.txt",
                            "size": 38, "md5": "0123456789abcdef0123456789abcdef",
                            "file_uuid": "native-file-id"}}]
                }
            })
        };
        let batch = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[record("add_send")]});
        let out = decode_d8_batch(&batch.to_string(), &binding).unwrap();
        assert_eq!(out.events.len(), 1);
        let file = out.events[0].file().unwrap();
        assert_eq!(file.name, "probe.txt");
        assert_eq!(file.size, 38);
        assert_eq!(file.file_uuid.as_deref(), Some("native-file-id"));
        assert!(out.events[0].video().is_none());

        let inbound = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[record("recv")]});
        let rejected = decode_d8_batch(&inbound.to_string(), &binding).unwrap();
        assert_eq!(rejected.events.len(), 0);
        assert_eq!(rejected.stats.rejected, 1);

        let mut bad = record("add_send");
        bad["record"]["elements"][0]["file"]["name"] = serde_json::json!("../escape.txt");
        let rejected = decode_d8_batch(&serde_json::json!({"schema":1,"sid":"nt_fixture",
            "rejected":0,"overflow":0,"items":[bad]}).to_string(), &binding).unwrap();
        assert_eq!(rejected.events.len(), 0);
        assert_eq!(rejected.stats.rejected, 1);
    }

    #[test]
    fn verified_self_sent_video_requires_add_send_and_bounded_fields() {
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let record = |source: &str| {
            serde_json::json!({
                "source": source, "observed_at_unix_ms": 1,
                "record": {
                    "msgId": "90071992547409931234", "msgSeq": "1", "msgRandom": "2",
                    "msgTime": "1794567890", "guildId": "", "chatType": 1, "msgType": 2,
                    "subMsgType": 0, "peerUid": "u_friend", "peerUin": "20002",
                    "senderUid": "u_self", "senderUin": "10001", "sendStatus": 2,
                    "elements": [{"elementType": 5, "elementId": "90071992547409931235",
                        "video": {"chat_type": 1, "peer_uid": "u_friend",
                            "sender_uin": "10001", "message_id": "90071992547409931234",
                            "element_id": "90071992547409931235", "size": 1024,
                            "md5": "0123456789abcdef0123456789abcdef",
                            "width": 320, "height": 240, "duration_ms": 2000,
                            "file_uuid": "native-video-id"}}]
                }
            })
        };
        let batch = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[record("add_send")]});
        let out = decode_d8_batch(&batch.to_string(), &binding).unwrap();
        assert_eq!(out.events.len(), 1);
        let video = out.events[0].video().unwrap();
        assert_eq!(video.size, 1024);
        assert_eq!(video.file_uuid.as_deref(), Some("native-video-id"));
        assert!(out.events[0].image().is_none());

        let inbound = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[record("recv")]});
        let rejected = decode_d8_batch(&inbound.to_string(), &binding).unwrap();
        assert_eq!(rejected.events.len(), 0);
        assert_eq!(rejected.stats.rejected, 1);

        let mut bad = record("add_send");
        bad["record"]["elements"][0]["video"]["md5"] = serde_json::json!("not-hex");
        let rejected = decode_d8_batch(&serde_json::json!({"schema":1,"sid":"nt_fixture",
            "rejected":0,"overflow":0,"items":[bad]}).to_string(), &binding).unwrap();
        assert_eq!(rejected.events.len(), 0);
        assert_eq!(rejected.stats.rejected, 1);
    }
}
