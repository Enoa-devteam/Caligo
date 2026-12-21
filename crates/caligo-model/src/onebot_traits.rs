//! OneBot 动作层共用类型(N4 下沉;core 与 bridge 共用,防依赖环)。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// OneBot send target. Private `user_id` is a UIN and must not be treated as a
/// resolved QQ UID by the native encoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendTarget {
    Group { group_id: u64 },
    Private { user_id: u64 },
}

/// One bounded ordered segment accepted by the rich send path. Mention and
/// reply are separate native elements; text stays byte-for-byte as given.
/// `face` is the native `faceElement` shape (elementType 6). `json` is one
/// bounded Ark card payload stored verbatim in `arkElement.bytesData`
/// (elementType 10). `markdown` is one bounded `markdownElement.content`
/// (elementType 14). The latter two are native element privileges: a host
/// that does not advertise them rejects before dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SendSegment {
    Text { text: String },
    /// Group-only. `qq` is `all` or a positive decimal UIN. `uid`/`name` are
    /// filled by the bounded member query before dispatch; input leaves them
    /// empty.
    Mention {
        qq: String,
        #[serde(default)]
        uid: String,
        #[serde(default)]
        name: String,
    },
    Reply { target: ReplyReference },
    /// Native face index. Outbound uses `faceType=1`; the native wrapper may
    /// normalize different inbound face types, which the exact readback check
    /// accepts only when it matches.
    Face { id: u32 },
    /// One Ark card JSON document. Must parse as a JSON object and stay within
    /// `MAX_RICH_TEXT_BYTES`; sent alone, never mixed with other segments.
    Json { data: String },
    /// One markdown card body. Sent alone, never mixed with other segments.
    Markdown { content: String },
    /// Forward nodes in input order. Existing nodes reference persisted
    /// messages; custom nodes are self-sent before forwarding and preserve
    /// their ordered text/face/json segments. The bridge uses the wrapper
    /// forward path and verifies every expanded node before returning a
    /// receipt.
    Forward { nodes: Vec<ForwardNode> },
}

/// One bounded segment allowed inside a custom forward node. Media, cards
/// other than one standalone Ark json document, markdown and reply/mention
/// targets are rejected explicitly by the action layer instead of being
/// dropped or degraded to text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ForwardCustomSegment {
    Text { text: String },
    Face { id: u32 },
    Json { data: String },
}

/// One merged-forward node. `Existing` keeps the native message reference and
/// sender identity; `Custom` carries bounded segments that are self-sent
/// first. A custom nickname is forwarded as the native display name; arbitrary
/// sender UINs require a packet-level path and are rejected explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ForwardNode {
    Existing {
        native_id: String,
        chat_type: u32,
        peer_uid: String,
    },
    Custom {
        segments: Vec<ForwardCustomSegment>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nickname: Option<String>,
    },
}

pub const MAX_FACE_INDEX: u32 = i32::MAX as u32;
pub const MAX_FORWARD_MESSAGES: usize = 100;
pub const MAX_FORWARD_NODE_SEGMENTS: usize = 32;
pub const MAX_FORWARD_NICKNAME_BYTES: usize = 256;
/// Total expanded nodes admitted by one bounded forward expansion.
pub const MAX_FORWARD_EXPAND_NODES: usize = 500;

fn valid_forward_nickname(nickname: &str) -> bool {
    !nickname.is_empty()
        && nickname.len() <= MAX_FORWARD_NICKNAME_BYTES
        && !nickname.chars().any(char::is_control)
}

/// Validate an ordered forward node list. Existing nodes must carry a positive
/// native id and a bounded source peer; custom nodes must carry ordered
/// non-empty text/face/json segments (json alone), bounded text/json bytes and
/// an optional bounded nickname.
pub fn validate_forward_nodes(nodes: &[ForwardNode]) -> bool {
    if nodes.is_empty() || nodes.len() > MAX_FORWARD_MESSAGES {
        return false;
    }
    let mut total_text = 0usize;
    for node in nodes {
        match node {
            ForwardNode::Existing {
                native_id,
                chat_type,
                peer_uid,
            } => {
                if native_id.is_empty()
                    || native_id.len() > 128
                    || native_id.starts_with('0')
                    || !native_id.bytes().all(|byte| byte.is_ascii_digit())
                    || !matches!(chat_type, 1 | 2)
                    || peer_uid.is_empty()
                    || peer_uid.len() > 128
                {
                    return false;
                }
            }
            ForwardNode::Custom { segments, nickname } => {
                if segments.is_empty() || segments.len() > MAX_FORWARD_NODE_SEGMENTS {
                    return false;
                }
                if let Some(nickname) = nickname {
                    if !valid_forward_nickname(nickname) {
                        return false;
                    }
                }
                let mut meaningful = false;
                for segment in segments {
                    match segment {
                        ForwardCustomSegment::Text { text } => {
                            if text.len() > MAX_RICH_TEXT_BYTES {
                                return false;
                            }
                            if !text.is_empty() {
                                meaningful = true;
                            }
                            total_text = total_text.saturating_add(text.len());
                        }
                        ForwardCustomSegment::Face { id } => {
                            if *id > MAX_FACE_INDEX {
                                return false;
                            }
                            meaningful = true;
                        }
                        ForwardCustomSegment::Json { data } => {
                            if segments.len() != 1
                                || data.is_empty()
                                || data.len() > MAX_RICH_TEXT_BYTES
                                || !matches!(
                                    serde_json::from_str::<serde_json::Value>(data),
                                    Ok(serde_json::Value::Object(_))
                                )
                            {
                                return false;
                            }
                            meaningful = true;
                            total_text = total_text.saturating_add(data.len());
                        }
                    }
                }
                if !meaningful {
                    return false;
                }
            }
        }
    }
    total_text <= MAX_RICH_TEXT_BYTES
}

/// Native identity of one persisted message referenced by a merged forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardReference {
    pub native_id: String,
    pub peer_chat_type: u32,
    pub peer_uin: String,
    pub peer_uid: String,
    /// Native platform time in Unix seconds, used to keep direct forwards in
    /// the same ascending order that native multiForwardMsgWithComment emits.
    pub native_time: i64,
}

/// Native identity of one persisted message that can be quoted. The pinned
/// reference constructs `replyElement` from these fields; no preview text is
/// invented when the source body is unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyReference {
    pub replay_msg_id: String,
    pub replay_msg_seq: String,
    pub sender_uin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_msg_client_seq: Option<String>,
    pub peer_chat_type: u32,
    /// Native peer identity used by the reply element (`u_...` or group UIN).
    pub peer_uid: String,
    /// Public OneBot peer (UIN) used only for same-conversation validation.
    pub peer_uin: String,
}

/// 发送载荷(已通过参数校验;wire 编码与原生派发由实现方承担)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendPayload {
    pub target: SendTarget,
    pub text: String,
}

/// Bound for one rich message. Kept independent of media byte limits so a
/// mention/reply message can never exhaust the ledger or native call budget.
pub const MAX_SEND_SEGMENTS: usize = 64;
pub const MAX_RICH_TEXT_BYTES: usize = 48 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendDisposition {
    /// Durable queue acceptance only; no OneBot message ID is known.
    AcceptedUnconfirmed,
    /// A single dispatch ended without a stable public message identity.
    /// Callers must report an unknown result and must not retry automatically.
    DeliveryUnknown { reason: String },
    /// This transport/target pair has no proven implementation path.
    Unsupported { reason: String },
    /// Terminal receipt and persistent OneBot message ID are available.
    Confirmed { message_id: i32 },
}

/// 发送汇(N3 NativeSession 实现;此处解耦以便测试)。
pub trait SendSink {
    /// Dispatch once. A queued result is not a successful standard OneBot send.
    fn send(&mut self, payload: &SendPayload) -> Result<SendDisposition, String>;
    fn send_image(&mut self, _target: SendTarget, _png: Vec<u8>) -> Result<SendDisposition, String> {
        Ok(SendDisposition::Unsupported {reason:"当前宿主未支持图片发送".into()})
    }
    /// Upload a bounded ordinary image into the daemon resource store. Separate
    /// from send; the returned id can be referenced by a later image message.
    fn upload_image(
        &mut self,
        _image: Vec<u8>,
    ) -> Result<crate::capability::ImageUpload, crate::capability::ImageUploadError> {
        Err(crate::capability::ImageUploadError::Unsupported)
    }
    fn resolve_image_upload(&mut self, _upload_id: &str) -> Result<Vec<u8>, String> {
        Err("当前宿主未支持图片上传资源".into())
    }
    fn delete_image_upload(&mut self, _upload_id: &str) -> Result<(), String> {
        Err("当前宿主未支持图片上传资源".into())
    }
    /// Validate/probe and spool a bounded MP4 plus its generated PNG thumbnail.
    /// Upload and message send remain separate phases; no native call happens.
    fn upload_video(
        &mut self,
        _mp4: Vec<u8>,
    ) -> Result<crate::capability::VideoUpload, crate::capability::VideoUploadError> {
        Err(crate::capability::VideoUploadError::Unsupported)
    }
    fn resolve_video_upload(
        &mut self,
        _upload_id: &str,
    ) -> Result<crate::capability::VideoSendResource, String> {
        Err("当前宿主未支持视频上传资源".into())
    }
    fn delete_video_upload(&mut self, _upload_id: &str) -> Result<(), String> {
        Err("当前宿主未支持视频上传资源".into())
    }
    fn send_video(
        &mut self,
        _target: SendTarget,
        _resource: crate::capability::VideoSendResource,
    ) -> Result<SendDisposition, String> {
        Ok(SendDisposition::Unsupported {
            reason: "当前宿主未支持视频发送".into(),
        })
    }
    /// Validate and spool a bounded ordinary file. Upload and message send
    /// remain separate phases; the native file upload happens inside sendMsg.
    fn upload_file(
        &mut self,
        _name: String,
        _bytes: Vec<u8>,
    ) -> Result<crate::capability::FileUpload, crate::capability::FileUploadError> {
        Err(crate::capability::FileUploadError::Unsupported)
    }
    fn resolve_file_upload(
        &mut self,
        _upload_id: &str,
    ) -> Result<crate::capability::FileSendResource, String> {
        Err("当前宿主未支持文件上传资源".into())
    }
    fn delete_file_upload(&mut self, _upload_id: &str) -> Result<(), String> {
        Err("当前宿主未支持文件上传资源".into())
    }
    fn send_file(
        &mut self,
        _target: SendTarget,
        _resource: crate::capability::FileSendResource,
    ) -> Result<SendDisposition, String> {
        Ok(SendDisposition::Unsupported {
            reason: "当前宿主未支持文件发送".into(),
        })
    }
    fn send_private_voice(&mut self, _user_id: u64, _silk: Vec<u8>) -> Result<SendDisposition, String> {
        Ok(SendDisposition::Unsupported {
            reason: "当前宿主未支持私聊语音发送".into(),
        })
    }
    fn send_group_voice(&mut self, _group_id: u64, _silk: Vec<u8>) -> Result<SendDisposition, String> {
        Ok(SendDisposition::Unsupported {
            reason: "当前宿主未支持群语音发送".into(),
        })
    }
    /// Ordered text/mention/reply segments. Callers must reject unsupported
    /// segment shapes before reaching the sink; the default stays closed.
    fn send_rich(
        &mut self,
        _target: SendTarget,
        _segments: Vec<SendSegment>,
    ) -> Result<SendDisposition, String> {
        Ok(SendDisposition::Unsupported {
            reason: "当前宿主未支持 @/回复发送".into(),
        })
    }
}

/// Complete message fields required by OneBot get_msg.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMessageView {
    pub message_id: i32,
    pub message_type: String,
    pub real_id: i32,
    pub sender: Value,
    pub message: Value,
    pub time: i32,
}

/// 消息查询源(消息存储实现)。
pub trait StoreReader {
    /// 按已持久化的 OneBot int32 message_id 查询完整标准消息。
    fn get_msg(&self, message_id: i32) -> Option<StoredMessageView>;
    /// Resolve a local voice file token within this reader's account.
    fn voice_info(&self, _file: &str) -> Option<crate::capability::VoiceInfo> {
        None
    }
    fn voice_record(&self, file: &str) -> Option<(crate::capability::VoiceInfo, crate::capability::HostQuery)> {
        let info = self.voice_info(file)?;
        let query = crate::capability::HostQuery::VoiceDownload {
            peer_uid: info.peer_uid.clone(),
            message_id: info.message_id.clone(),
            element_id: info.element_id.clone(),
        };
        Some((info, query))
    }
    fn image_info(&self, _file: &str) -> Option<crate::capability::ImageInfo> { None }
    /// Login identity is absent until the host provides both account and nickname.
    fn login_info(&self) -> Option<(u64, String)>;
    /// Actual daemon/session state, absent until wired to the live actor.
    fn online_status(&self) -> Option<bool>;
    /// Group ids learned from persisted group messages; absent until observed.
    /// Empty by default so readers without a message store stay truthful.
    fn group_peers(&self) -> Vec<String> {
        Vec::new()
    }
    /// Native identity of a persisted message for an outbound reply. Absent
    /// when the ID is unknown or its wrapper record lacked the required fields.
    fn reply_reference(&self, _message_id: i32) -> Option<ReplyReference> {
        None
    }
    /// Native identity of a persisted message for a merged forward. Absent
    /// when the local ID is unknown.
    fn forward_reference(&self, _message_id: i32) -> Option<ForwardReference> {
        None
    }
    /// Native identity of a persisted message whose inbound forward segment
    /// carries this exact `resId`. Absent for unknown or unsupported ids.
    fn forward_reference_by_res_id(&self, res_id: &str) -> Option<ForwardReference>;
}

pub fn voice_file_token(account_id: u64, message_id: i32) -> String {
    format!("caligo-voice:{account_id}:{message_id}")
}

pub fn image_file_token(account_id: u64, message_id: i32) -> String {
    format!("caligo-image:{account_id}:{message_id}")
}

pub fn video_file_token(account_id: u64, message_id: i32) -> String {
    format!("caligo-video:{account_id}:{message_id}")
}

pub fn file_file_token(account_id: u64, message_id: i32) -> String {
    format!("caligo-file:{account_id}:{message_id}")
}

/// 解析 message 段:字符串或标准数组,提取纯文本;未支持段显式失败。
pub fn extract_text(message: &Value) -> Result<String, String> {
    match message {
        Value::String(s) => Ok(s.clone()),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match ty {
                    "text" => {
                        out.push_str(
                            item.get("data")
                                .and_then(|d| d.get("text"))
                                .and_then(|v| v.as_str())
                                .unwrap_or(""),
                        );
                    }
                    "" => return Err("message 段缺少 type".into()),
                    other => {
                        return Err(format!("未支持消息段 {other}(N6 后续;显式拒绝不静默)"));
                    }
                }
            }
            if out.is_empty() {
                return Err("message 为空".into());
            }
            Ok(out)
        }
        _ => Err("message 须为字符串或段数组".into()),
    }
}
