//! OneBot V11 action layer. All transports share this action registry and
//! dispatch exactly once through `SendSink`.

use crate::media_tool::{
    detect_audio_container, ContainerFormat, MediaError, MediaTool, StopToken,
    MAX_RECORD_INPUT_BYTES, MAX_RECORD_OUTPUT_BYTES,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use caligo_model::capability::{positive_decimal, ForwardMessageRecord, GroupInfo, HostQuery, QueryData, QueryOutcome, VoiceDownload, VoiceInfo, MAX_VOICE_DOWNLOAD_BYTES};
use caligo_model::onebot_traits::{
    ForwardCustomSegment, SendDisposition, SendPayload, SendSegment,
    SendSink, SendTarget, MAX_FORWARD_EXPAND_NODES, MAX_FORWARD_NICKNAME_BYTES,
    MAX_FORWARD_NODE_SEGMENTS, MAX_RICH_TEXT_BYTES, MAX_SEND_SEGMENTS,
};
pub use caligo_model::onebot_traits::{StoreReader, StoredMessageView};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ActionResponse {
    pub status: &'static str,
    pub retcode: i32,
    /// OneBot responses carry `data:null` when there is no data, including async.
    pub data: Value,
    /// A present echo is returned without changing its JSON type; absent echo is null.
    pub echo: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wording: Option<String>,
}

impl ActionResponse {
    pub fn ok(data: Value, echo: Value) -> Self {
        Self {
            status: "ok",
            retcode: 0,
            data,
            echo,
            wording: None,
        }
    }
    pub fn async_accepted(echo: Value) -> Self {
        // `*_async` names are a Caligo extension; OneBot V11 does not define
        // these action names as part of its public send API.
        Self {
            status: "async",
            retcode: 1,
            data: Value::Null,
            echo,
            wording: None,
        }
    }
    pub fn failed(retcode: i32, wording: &str, echo: Value) -> Self {
        Self {
            status: "failed",
            retcode,
            data: Value::Null,
            echo,
            wording: Some(wording.to_owned()),
        }
    }
}

pub const RET_UNSUPPORTED: i32 = 1404;
pub const RET_PERMISSION_DENIED: i32 = 1403;
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

/// Fixed read-only operations shared by every public transport.
/// Implementations enforce account, connection and session scope before success.
pub trait QueryBackend {
    fn query_host(&self, query: HostQuery, timeout: Duration) -> QueryOutcome;

    fn voice_media(&self) -> Option<(&MediaTool, StopToken)> {
        None
    }

    /// Configured encoder-backed media tool for WAV/OGG `record` input.
    fn voice_encoder(&self) -> Option<(&MediaTool, StopToken)> {
        None
    }
}

struct UnsupportedQueries;
impl QueryBackend for UnsupportedQueries {
    fn query_host(&self, _: HostQuery, _: Duration) -> QueryOutcome {
        QueryOutcome::Unsupported
    }
}
pub const RET_BAD_PARAMS: i32 = 1400;
pub const RET_BAD_REQUEST: i32 = 1440;
pub const RET_NOT_CONFIRMED: i32 = 1501;
pub const RET_NOT_READY: i32 = 1502;

/// Capability metadata, not an authorization check. Frontends enforce access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionPermission {
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SendTargetKind {
    Group,
    Private,
    Inferred,
}

/// Exhaustive dispatch key shared by discovery and execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionHandlerKind {
    Send {
        target: SendTargetKind,
        allow_async: bool,
    },
    GetMessage,
    GetForwardMsg,
    GetRecord,
    GetImage,
    UploadImage,
    DeleteImageUpload,
    UploadVideo,
    DeleteVideoUpload,
    UploadFile,
    DeleteFileUpload,
    GetLoginInfo,
    GetFriendList,
    GetGroupList,
    GetGroupInfo,
    GetGroupMemberList,
    GetGroupMemberInfo,
    GetStatus,
    GetVersionInfo,
}

/// Input contracts for normal requests. Serializes as JSON Schema for tool
/// discovery; existing handlers remain responsible for runtime validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionInputSchema {
    Empty,
    GroupMessage,
    PrivateMessage,
    Message,
    MessageId,
    ForwardMessage,
    Record,
    Image,
    ImageUpload,
    ImageUploadId,
    VideoUpload,
    VideoUploadId,
    FileUpload,
    FileUploadId,
    GroupInfo,
    GroupMemberList,
    GroupMemberInfo,
}

impl ActionInputSchema {
    pub fn to_json_schema(self) -> Value {
        let id = serde_json::json!({"type":"integer", "minimum":0, "maximum":u64::MAX});
        let mut message = serde_json::json!({
            "description":"Literal text or text segments; other segment types are unsupported",
            "anyOf":[
                {"type":"string"},
                {"type":"array", "minItems":1, "items":{
                    "type":"object", "required":["type", "data"],
                    "properties":{
                        "type":{"const":"text"},
                        "data":{"type":"object", "required":["text"],
                            "properties":{"text":{"type":"string"}}}
                    }
                }}
            ]
        });
        if matches!(self, Self::GroupMessage | Self::PrivateMessage | Self::Message) {
            message["description"] = Value::from("Literal text, text segments, face segments, one mention/reply segment set, one Ark json card, one markdown card, one merged-forward node set, one Tencent SILK v3/WAV/OGG record, one ordinary PNG/JPEG/GIF/WebP image, one bounded MP4 video, or one bounded ordinary file");
            message["anyOf"].as_array_mut().unwrap().push(serde_json::json!({
                "type":"array", "minItems":1, "maxItems":64, "items":{
                    "type":"object", "required":["type","data"],
                    "properties":{"type":{"enum":["at","reply"]},
                        "data":{"type":"object"}}
                }
            }));
            message["anyOf"].as_array_mut().unwrap().push(serde_json::json!({
                "type":"array", "minItems":1, "maxItems":1, "items":{
                    "type":"object","required":["type","data"],
                    "properties":{"type":{"const":"record"}, "data":{
                        "type":"object","required":["file"],
                        "properties":{"file":{"type":"string","pattern":"^base64://",
                            "maxLength":9+4*(MAX_RECORD_INPUT_BYTES as usize).div_ceil(3),
                            "description":"Bounded Tencent SILK v3, WAV, or OGG Base64; WAV/OGG require a configured SILK encoder"}}
                    }}
                }
            }));
        }
        if matches!(self, Self::GroupMessage | Self::PrivateMessage | Self::Message) {
            let mut image = message["anyOf"][3].clone();
            image["items"]["properties"]["type"]["const"] = Value::from("image");
            image["items"]["properties"]["data"]["properties"]["file"]["maxLength"] =
                Value::from(9 + 4*caligo_model::image::MAX_SEND_BYTES.div_ceil(3));
            message["anyOf"].as_array_mut().unwrap().push(image);
            let mut video = message["anyOf"][3].clone();
            video["items"]["properties"]["type"]["const"] = Value::from("video");
            video["items"]["properties"]["data"]["properties"]["file"]["maxLength"] =
                Value::from(9 + 4*caligo_model::video::MAX_SEND_BYTES.div_ceil(3));
            video["items"]["properties"]["data"]["properties"]["file"]["pattern"] =
                Value::from("^(base64://|caligo-video-upload:)");
            message["anyOf"].as_array_mut().unwrap().push(video);
            let mut file = message["anyOf"][3].clone();
            file["items"]["properties"]["type"]["const"] = Value::from("file");
            file["items"]["properties"]["data"]["properties"]["file"]["maxLength"] =
                Value::from(9 + 4*caligo_model::file::MAX_SEND_BYTES.div_ceil(3));
            file["items"]["properties"]["data"]["properties"]["file"]["pattern"] =
                Value::from("^(base64://|caligo-file-upload:)");
            file["items"]["properties"]["data"]["properties"]["name"] = serde_json::json!({
                "type":"string", "maxLength":caligo_model::file::MAX_NAME_BYTES
            });
            message["anyOf"].as_array_mut().unwrap().push(file);
            message["anyOf"].as_array_mut().unwrap().push(serde_json::json!({
                "type":"array", "minItems":1, "maxItems":64, "items":{
                    "type":"object", "required":["type","data"],
                    "properties":{"type":{"const":"face"}, "data":{
                        "type":"object", "required":["id"], "properties":{
                            "id":{"type":"integer", "minimum":0,
                                "maximum":caligo_model::onebot_traits::MAX_FACE_INDEX}
                        }
                    }}
                }
            }));
            message["anyOf"].as_array_mut().unwrap().push(serde_json::json!({
                "type":"array", "minItems":1,
                "maxItems":caligo_model::onebot_traits::MAX_FORWARD_MESSAGES,
                "items":{"type":"object", "required":["type","data"],
                    "properties":{"type":{"const":"node"}, "data":{
                        "type":"object",
                        "anyOf":[{"required":["id"]},{"required":["content"]}],
                        "properties":{
                            "id":{"type":"integer", "minimum":1, "maximum":i32::MAX},
                            "content":{"anyOf":[{"type":"string"},{"type":"array"}]}
                        }
                    }}
                },
                "description":"Merged forward of persisted messages or custom text/face/Ark-json nodes; order preserved"
            }));
            for (kind, field) in [("json", "data"), ("markdown", "content")] {
                message["anyOf"].as_array_mut().unwrap().push(serde_json::json!({
                    "type":"array", "minItems":1, "maxItems":1, "items":{
                        "type":"object", "required":["type","data"],
                        "properties":{"type":{"const":kind}, "data":{
                            "type":"object", "required":[field], "properties":{
                                field:{"type":"string","minLength":1,
                                    "maxLength":caligo_model::onebot_traits::MAX_RICH_TEXT_BYTES}
                            }
                        }}
                    }
                }));
            }
        }
        let mut schema = serde_json::json!({"type":"object", "properties":{}});
        match self {
            Self::Empty => {}
            Self::GroupMessage | Self::PrivateMessage => {
                let key = if self == Self::GroupMessage {
                    "group_id"
                } else {
                    "user_id"
                };
                schema["properties"][key] = id;
                schema["properties"]["message"] = message;
                schema["required"] = serde_json::json!([key, "message"]);
            }
            Self::Message => {
                schema["properties"] = serde_json::json!({
                    "group_id":id, "user_id":id, "message":message,
                    "message_type":{"type":"string", "enum":["group", "private"],
                        "description":"Optional; inferred from group_id first, then user_id"}
                });
                schema["required"] = serde_json::json!(["message"]);
                schema["anyOf"] = serde_json::json!([
                    {"required":["group_id"], "properties":{"message_type":{"const":"group"}}},
                    {"required":["user_id"], "properties":{"message_type":{"const":"private"}}}
                ]);
            }
            Self::GroupInfo | Self::GroupMemberList | Self::GroupMemberInfo => {
                schema["properties"]["group_id"] = serde_json::json!({
                    "type":"integer", "minimum":1, "maximum":u64::MAX
                });
                schema["properties"]["no_cache"] = serde_json::json!({
                    "type":"boolean", "default":false,
                    "description":"Queries always read the host; no fabricated cache is used"
                });
                schema["required"] = serde_json::json!(["group_id"]);
                if self == Self::GroupMemberInfo {
                    schema["properties"]["no_cache"]["default"] = Value::from(true);
                    schema["properties"]["user_id"] = serde_json::json!({"type":"integer","minimum":1,"maximum":u64::MAX});
                    schema["required"] = serde_json::json!(["group_id","user_id"]);
                }
            }
            Self::MessageId => {
                schema["properties"]["message_id"] = serde_json::json!({
                    "type":"integer", "minimum":i32::MIN, "maximum":i32::MAX
                });
                schema["required"] = serde_json::json!(["message_id"]);
            }
            Self::ForwardMessage => {
                schema["properties"] = serde_json::json!({
                    "message_id":{"anyOf":[
                        {"type":"integer", "minimum":1, "maximum":i32::MAX},
                        {"type":"string", "pattern":"^[1-9][0-9]{0,9}$"}
                    ]},
                    "id":{"type":"string", "minLength":1, "maxLength":512},
                });
                schema["anyOf"] = serde_json::json!([
                    {"required":["message_id"]},
                    {"required":["id"]}
                ]);
            }
            Self::Record => {
                schema["properties"] = serde_json::json!({
                    "file":{"type":"string", "maxLength":64, "description":"Caligo record file token"},
                    "file_id":{"type":"string", "maxLength":64, "description":"Alternate Caligo record file token"},
                    "out_format":{"type":"string", "enum":["silk","wav","ogg"], "default":"silk",
                        "description":"WAV and OGG require a configured SILK decoder"}
                });
                schema["oneOf"] = serde_json::json!([{"required":["file"]},{"required":["file_id"]}]);
            }
            Self::Image => {
                schema["properties"] = serde_json::json!({
                    "file":{"type":"string","maxLength":128,"description":"Caligo image file token or live local caligo-upload id; deleted or expired uploads fail explicitly"},
                    "file_id":{"type":"string","maxLength":128,"description":"Alternate Caligo image file token or live local caligo-upload id"}
                });
                schema["oneOf"] = serde_json::json!([{"required":["file"]},{"required":["file_id"]}]);
            }
            Self::ImageUpload => {
                schema["properties"] = serde_json::json!({
                    "file":{"type":"string", "pattern":"^base64://",
                        "maxLength":9 + 4*caligo_model::image::MAX_SEND_BYTES.div_ceil(3),
                        "description":"Bounded ordinary PNG/JPEG/GIF/WebP in Base64; unsupported formats are rejected explicitly. The returned id is a local daemon resource with a 10 minute TTL, not a native QQ media id or lifetime."}
                });
                schema["required"] = serde_json::json!(["file"]);
            }
            Self::ImageUploadId => {
                schema["properties"] = serde_json::json!({
                    "upload_id":{"type":"string","maxLength":128,"pattern":"^caligo-upload:",
                        "description":"Local Caligo upload resource id; deletion only releases local daemon bytes and does not claim native QQ media was deleted"}
                });
                schema["required"] = serde_json::json!(["upload_id"]);
            }
            Self::VideoUpload => {
                schema["properties"] = serde_json::json!({
                    "file":{"type":"string", "pattern":"^base64://",
                        "maxLength":9 + 4*caligo_model::video::MAX_SEND_BYTES.div_ceil(3),
                        "description":"Bounded ordinary MP4 in Base64; upload is separate from send"}
                });
                schema["required"] = serde_json::json!(["file"]);
            }
            Self::VideoUploadId => {
                schema["properties"] = serde_json::json!({
                    "upload_id":{"type":"string","maxLength":160,"pattern":"^caligo-video-upload:",
                        "description":"Caligo video upload resource id"}
                });
                schema["required"] = serde_json::json!(["upload_id"]);
            }
            Self::FileUpload => {
                schema["properties"] = serde_json::json!({
                    "file":{"type":"string", "pattern":"^base64://",
                        "maxLength":9 + 4*caligo_model::file::MAX_SEND_BYTES.div_ceil(3),
                        "description":"Bounded ordinary file in Base64; upload is separate from send"},
                    "name":{"type":"string", "minLength":1,
                        "maxLength":caligo_model::file::MAX_NAME_BYTES,
                        "description":"Bounded ordinary file name; executable/script formats are unsupported"}
                });
                schema["required"] = serde_json::json!(["file", "name"]);
            }
            Self::FileUploadId => {
                schema["properties"] = serde_json::json!({
                    "upload_id":{"type":"string","maxLength":160,"pattern":"^caligo-file-upload:",
                        "description":"Caligo file upload resource id"}
                });
                schema["required"] = serde_json::json!(["upload_id"]);
            }
        }
        schema
    }
}

impl Serialize for ActionInputSchema {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_schema().serialize(serializer)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ActionDefinition {
    pub name: &'static str,
    /// Shared capability name. Async aliases retain their distinct acceptance
    /// response policy in `handler.allow_async`; they are not confirmed sends.
    pub canonical: &'static str,
    pub permission: ActionPermission,
    pub handler: ActionHandlerKind,
    pub input_schema: ActionInputSchema,
}

/// Implemented action names only. Availability still depends on the actual
/// sink/store; registration does not claim native or live QQ acceptance.
pub static ACTION_REGISTRY: &[ActionDefinition] = &[
    ActionDefinition {
        name: "send_group_msg",
        canonical: "send_group_msg",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::Send {
            target: SendTargetKind::Group,
            allow_async: false,
        },
        input_schema: ActionInputSchema::GroupMessage,
    },
    ActionDefinition {
        name: "send_private_msg",
        canonical: "send_private_msg",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::Send {
            target: SendTargetKind::Private,
            allow_async: false,
        },
        input_schema: ActionInputSchema::PrivateMessage,
    },
    ActionDefinition {
        name: "send_msg",
        canonical: "send_msg",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::Send {
            target: SendTargetKind::Inferred,
            allow_async: false,
        },
        input_schema: ActionInputSchema::Message,
    },
    ActionDefinition {
        name: "send_group_msg_async",
        canonical: "send_group_msg",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::Send {
            target: SendTargetKind::Group,
            allow_async: true,
        },
        input_schema: ActionInputSchema::GroupMessage,
    },
    ActionDefinition {
        name: "send_private_msg_async",
        canonical: "send_private_msg",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::Send {
            target: SendTargetKind::Private,
            allow_async: true,
        },
        input_schema: ActionInputSchema::PrivateMessage,
    },
    ActionDefinition {
        name: "send_msg_async",
        canonical: "send_msg",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::Send {
            target: SendTargetKind::Inferred,
            allow_async: true,
        },
        input_schema: ActionInputSchema::Message,
    },
    ActionDefinition {
        name: "get_msg",
        canonical: "get_msg",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetMessage,
        input_schema: ActionInputSchema::MessageId,
    },
    ActionDefinition {
        name: "get_forward_msg",
        canonical: "get_forward_msg",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetForwardMsg,
        input_schema: ActionInputSchema::ForwardMessage,
    },
    ActionDefinition {
        name: "get_login_info",
        canonical: "get_login_info",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetLoginInfo,
        input_schema: ActionInputSchema::Empty,
    },
    ActionDefinition {
        name: "get_record",
        canonical: "get_record",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetRecord,
        input_schema: ActionInputSchema::Record,
    },
    ActionDefinition {
        name: "get_image", canonical: "get_image", permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetImage, input_schema: ActionInputSchema::Image,
    },
    ActionDefinition {
        name: "upload_image",
        canonical: "upload_image",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::UploadImage,
        input_schema: ActionInputSchema::ImageUpload,
    },
    ActionDefinition {
        name: "delete_image_upload",
        canonical: "delete_image_upload",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::DeleteImageUpload,
        input_schema: ActionInputSchema::ImageUploadId,
    },
    ActionDefinition {
        name: "upload_video",
        canonical: "upload_video",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::UploadVideo,
        input_schema: ActionInputSchema::VideoUpload,
    },
    ActionDefinition {
        name: "delete_video_upload",
        canonical: "delete_video_upload",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::DeleteVideoUpload,
        input_schema: ActionInputSchema::VideoUploadId,
    },
    ActionDefinition {
        name: "upload_file",
        canonical: "upload_file",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::UploadFile,
        input_schema: ActionInputSchema::FileUpload,
    },
    ActionDefinition {
        name: "delete_file_upload",
        canonical: "delete_file_upload",
        permission: ActionPermission::Write,
        handler: ActionHandlerKind::DeleteFileUpload,
        input_schema: ActionInputSchema::FileUploadId,
    },
    ActionDefinition {
        name: "get_friend_list",
        canonical: "get_friend_list",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetFriendList,
        input_schema: ActionInputSchema::Empty,
    },
    ActionDefinition {
        name: "get_group_list",
        canonical: "get_group_list",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetGroupList,
        input_schema: ActionInputSchema::Empty,
    },
    ActionDefinition {
        name: "get_group_info",
        canonical: "get_group_info",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetGroupInfo,
        input_schema: ActionInputSchema::GroupInfo,
    },
    ActionDefinition {
        name: "get_group_member_list",
        canonical: "get_group_member_list",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetGroupMemberList,
        input_schema: ActionInputSchema::GroupMemberList,
    },
    ActionDefinition {
        name: "get_group_member_info",
        canonical: "get_group_member_info",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetGroupMemberInfo,
        input_schema: ActionInputSchema::GroupMemberInfo,
    },
    ActionDefinition {
        name: "get_status",
        canonical: "get_status",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetStatus,
        input_schema: ActionInputSchema::Empty,
    },
    ActionDefinition {
        name: "get_version_info",
        canonical: "get_version_info",
        permission: ActionPermission::Read,
        handler: ActionHandlerKind::GetVersionInfo,
        input_schema: ActionInputSchema::Empty,
    },
];

pub fn resolve_action(name: &str) -> Option<&'static ActionDefinition> {
    ACTION_REGISTRY.iter().find(|entry| entry.name == name)
}

fn get_u64(params: &Value, key: &str) -> Result<u64, ActionResponse> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| ActionResponse::failed(RET_BAD_PARAMS, &format!("{key} 必填"), Value::Null))
}

enum ParsedSend {
    Plain(String),
    Rich(Vec<SendSegment>),
}

/// Parse text/at/reply into either the legacy plain-text path or the ordered
/// rich path. Media is handled by the caller. Unknown or inapplicable segments
/// fail explicitly instead of being silently dropped.
fn parse_send(
    params: &Value,
    target: &SendTarget,
    store: &dyn StoreReader,
) -> Result<ParsedSend, (i32, String)> {
    let message = params
        .get("message")
        .ok_or((RET_BAD_PARAMS, "message 必填".to_string()))?;
    if let Value::String(text) = message {
        return Ok(ParsedSend::Plain(text.clone()));
    }
    let items = message
        .as_array()
        .ok_or((RET_BAD_PARAMS, "message 须为字符串或段数组".to_string()))?;
    if items.is_empty() {
        return Err((RET_BAD_PARAMS, "message 为空".to_string()));
    }
    if items.len() > MAX_SEND_SEGMENTS {
        return Err((RET_BAD_PARAMS, "message 段数超过上限".to_string()));
    }
    if items.iter().any(|item| {
        item.get("type").and_then(Value::as_str) == Some("node")
    }) {
        if items.iter().any(|item| {
            item.get("type").and_then(Value::as_str) != Some("node")
        }) {
            return Err((RET_BAD_PARAMS, "合并转发节点不能与其它消息段混用".to_string()));
        }
        if items.len() > caligo_model::onebot_traits::MAX_FORWARD_MESSAGES {
            return Err((RET_BAD_PARAMS, "合并转发节点数超过上限".to_string()));
        }
        let mut nodes = Vec::with_capacity(items.len());
        let mut total_text = 0usize;
        let mut last_existing_time: Option<i64> = None;
        for item in items {
            let data = item
                .get("data")
                .ok_or((RET_BAD_PARAMS, "node 段缺少 data".to_string()))?;
            let data_obj = data
                .as_object()
                .ok_or((RET_BAD_PARAMS, "node.data 必须是对象".to_string()))?;
            let has_id = data_obj.contains_key("id");
            let has_content = data_obj.contains_key("content");
            if has_id == has_content {
                return Err((
                    RET_BAD_PARAMS,
                    "node.data 必须且只能提供 id 或 content".to_string(),
                ));
            }
            if has_id {
                if data_obj.keys().any(|key| key != "id") {
                    return Err((
                        RET_BAD_PARAMS,
                        "node.data.id 不接受其它字段".to_string(),
                    ));
                }
                let local_id = match data.get("id") {
                    Some(Value::Number(value)) => value.as_i64(),
                    Some(Value::String(value)) => value.parse::<i64>().ok(),
                    _ => None,
                }
                .and_then(|value| i32::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or((RET_BAD_PARAMS, "node.data.id 必须是正整数消息 ID".to_string()))?;
                let reference = store.forward_reference(local_id).ok_or((
                    RET_BAD_PARAMS,
                    "转发目标不存在或缺少原生身份，禁止编造引用".to_string(),
                ))?;
                if last_existing_time.is_some_and(|previous| reference.native_time < previous) {
                    return Err((
                        RET_BAD_PARAMS,
                        "合并转发中已有消息节点必须按原生时间非降序；非时间序节点不支持直转"
                            .to_string(),
                    ));
                }
                last_existing_time = Some(reference.native_time);
                if !positive_decimal(&reference.native_id)
                    || nodes.iter().any(|node| matches!(
                        node,
                        caligo_model::onebot_traits::ForwardNode::Existing { native_id, .. }
                            if native_id == &reference.native_id
                    ))
                {
                    return Err((RET_BAD_PARAMS, "合并转发引用无效或重复".to_string()));
                }
                nodes.push(caligo_model::onebot_traits::ForwardNode::Existing {
                    native_id: reference.native_id,
                    chat_type: reference.peer_chat_type,
                    peer_uid: reference.peer_uid,
                });
            } else {
                let mut nickname: Option<String> = None;
                for (key, value) in data_obj {
                    match key.as_str() {
                        "content" => {}
                        "nickname" | "name" => {
                            let text = value.as_str().ok_or((
                                RET_BAD_PARAMS,
                                format!("node.data.{key} 必须是字符串"),
                            ))?;
                            if text.is_empty()
                                || text.len() > MAX_FORWARD_NICKNAME_BYTES
                                || text.chars().any(char::is_control)
                            {
                                return Err((
                                    RET_BAD_PARAMS,
                                    format!("node.data.{key} 无效或超过上限"),
                                ));
                            }
                            if let Some(existing) = nickname.as_ref() {
                                if existing != text {
                                    return Err((
                                        RET_BAD_PARAMS,
                                        "node.data 的 nickname 与 name 不一致".to_string(),
                                    ));
                                }
                            } else {
                                nickname = Some(text.to_string());
                            }
                        }
                        "user_id" | "uin" => {
                            let sender = match value {
                                Value::Number(number) => number.as_u64(),
                                Value::String(text) => text.parse::<u64>().ok(),
                                _ => None,
                            }
                            .filter(|value| *value > 0)
                            .ok_or((
                                RET_BAD_PARAMS,
                                format!("node.data.{key} 必须是正整数 QQ 号"),
                            ))?;
                            let self_id = store.login_info().map(|(id, _)| id).ok_or((
                                RET_NOT_READY,
                                "当前账号未确认，无法校验自定义 node 发送者".to_string(),
                            ))?;
                            if sender != self_id {
                                return Err((
                                    RET_UNSUPPORTED,
                                    "自定义 node 暂不支持改写发送者 user_id；直转已有消息保留原生发送者，自定义节点仅以自身发送".to_string(),
                                ));
                            }
                        }
                        "time" | "source" | "news" | "summary" | "prompt" => {
                            return Err((
                                RET_UNSUPPORTED,
                                format!("自定义 node 暂不支持 {key} 字段"),
                            ));
                        }
                        other => {
                            return Err((
                                RET_BAD_PARAMS,
                                format!("node.data 含未知字段 {other}"),
                            ));
                        }
                    }
                }
                let content = data.get("content").expect("checked above");
                let mut segments = Vec::new();
                let mut node_bytes = 0usize;
                match content {
                    Value::String(value) => {
                        if value.is_empty() || value.len() > MAX_RICH_TEXT_BYTES {
                            return Err((
                                RET_BAD_PARAMS,
                                "自定义 node 文本为空或超过上限".to_string(),
                            ));
                        }
                        node_bytes = value.len();
                        segments.push(ForwardCustomSegment::Text { text: value.clone() });
                    }
                    Value::Array(items) => {
                        if items.is_empty() || items.len() > MAX_FORWARD_NODE_SEGMENTS {
                            return Err((
                                RET_BAD_PARAMS,
                                "自定义 node content 段数为空或超过上限".to_string(),
                            ));
                        }
                        for segment in items {
                            let kind = segment
                                .get("type")
                                .and_then(Value::as_str)
                                .ok_or((RET_BAD_PARAMS, "node content 段缺少 type".to_string()))?;
                            let seg_data = segment
                                .get("data")
                                .ok_or((RET_BAD_PARAMS, "node content 段缺少 data 对象".to_string()))?;
                            match kind {
                                "text" => {
                                    let value = seg_data
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .ok_or((RET_BAD_PARAMS, "node text 段缺少 text".to_string()))?;
                                    if value.is_empty() || value.len() > MAX_RICH_TEXT_BYTES {
                                        return Err((
                                            RET_BAD_PARAMS,
                                            "自定义 node 文本段为空或超过上限".to_string(),
                                        ));
                                    }
                                    node_bytes = node_bytes.saturating_add(value.len());
                                    segments.push(ForwardCustomSegment::Text {
                                        text: value.to_string(),
                                    });
                                }
                                "face" => {
                                    let id = match seg_data.get("id") {
                                        Some(Value::Number(value)) => value.as_u64(),
                                        Some(Value::String(value)) => value.parse::<u64>().ok(),
                                        _ => None,
                                    }
                                    .and_then(|value| u32::try_from(value).ok())
                                    .filter(|value| {
                                        *value <= caligo_model::onebot_traits::MAX_FACE_INDEX
                                    })
                                    .ok_or((
                                        RET_BAD_PARAMS,
                                        "node face 段 id 必须是 0..=2147483647 的整数或十进制字符串"
                                            .to_string(),
                                    ))?;
                                    segments.push(ForwardCustomSegment::Face { id });
                                }
                                "json" => {
                                    let raw = seg_data
                                        .get("data")
                                        .and_then(Value::as_str)
                                        .ok_or((
                                            RET_BAD_PARAMS,
                                            "node json 段 data.data 必须是 JSON 字符串".to_string(),
                                        ))?;
                                    if raw.is_empty()
                                        || raw.len() > MAX_RICH_TEXT_BYTES
                                        || !matches!(
                                            serde_json::from_str::<Value>(raw),
                                            Ok(Value::Object(_))
                                        )
                                    {
                                        return Err((
                                            RET_BAD_PARAMS,
                                            "node json 段必须是 ≤48 KiB 的 JSON 对象".to_string(),
                                        ));
                                    }
                                    if items.len() != 1 {
                                        return Err((
                                            RET_BAD_PARAMS,
                                            "自定义 node 中 json 段必须单独存在".to_string(),
                                        ));
                                    }
                                    node_bytes = node_bytes.saturating_add(raw.len());
                                    segments.push(ForwardCustomSegment::Json {
                                        data: raw.to_string(),
                                    });
                                }
                                "markdown" | "image" | "record" | "video" | "file"
                                | "at" | "reply" | "forward" | "node" => {
                                    return Err((
                                        RET_UNSUPPORTED,
                                        format!("自定义 node 暂不支持 {kind} 段"),
                                    ));
                                }
                                other => {
                                    return Err((
                                        RET_UNSUPPORTED,
                                        format!("未支持消息段 {other}(显式拒绝不静默)"),
                                    ));
                                }
                            }
                        }
                    }
                    _ => {
                        return Err((
                            RET_BAD_PARAMS,
                            "node.data.content 须为字符串或段数组".to_string(),
                        ))
                    }
                }
                if segments.is_empty() || node_bytes > MAX_RICH_TEXT_BYTES {
                    return Err((
                        RET_BAD_PARAMS,
                        "自定义 node 内容为空或超过上限".to_string(),
                    ));
                }
                total_text = total_text.saturating_add(node_bytes);
                if total_text > MAX_RICH_TEXT_BYTES {
                    return Err((RET_BAD_PARAMS, "合并转发文本超过上限".to_string()));
                }
                nodes.push(caligo_model::onebot_traits::ForwardNode::Custom {
                    segments,
                    nickname,
                });
            }
        }
        if !caligo_model::onebot_traits::validate_forward_nodes(&nodes) {
            return Err((RET_BAD_PARAMS, "合并转发节点无效".to_string()));
        }
        return Ok(ParsedSend::Rich(vec![SendSegment::Forward { nodes }]));
    }
    let mut plain = String::new();
    let mut segments = Vec::new();
    let mut rich_mode = false;
    let mut text_bytes = 0usize;
    for item in items {
        let ty = item
            .get("type")
            .and_then(Value::as_str)
            .ok_or((RET_BAD_PARAMS, "message 段缺少 type".to_string()))?;
        let data = item
            .get("data")
            .ok_or((RET_BAD_PARAMS, "message 段缺少 data".to_string()))?;
        match ty {
            "text" => {
                let text = data
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or((RET_BAD_PARAMS, "text.data.text 必须是字符串".to_string()))?;
                text_bytes += text.len();
                if text_bytes > MAX_RICH_TEXT_BYTES {
                    return Err((RET_BAD_PARAMS, "message 文本超过上限".to_string()));
                }
                plain.push_str(text);
                if !text.is_empty() {
                    segments.push(SendSegment::Text { text: text.to_string() });
                }
            }
            "at" => {
                if matches!(target, SendTarget::Private { .. }) {
                    return Err((RET_UNSUPPORTED, "@ 段仅支持群聊".to_string()));
                }
                let qq = match data.get("qq") {
                    Some(Value::String(value)) => value.clone(),
                    Some(Value::Number(value)) => value.to_string(),
                    _ => return Err((RET_BAD_PARAMS, "at.data.qq 必须是字符串或整数".to_string())),
                };
                if qq != "all" && !positive_decimal(&qq) {
                    return Err((RET_BAD_PARAMS, "at.data.qq 必须是 all 或正整数".to_string()));
                }
                rich_mode = true;
                segments.push(SendSegment::Mention { qq, uid: String::new(), name: String::new() });
            }
            "reply" => {
                let id = match data.get("id") {
                    Some(Value::Number(value)) => value.as_i64(),
                    Some(Value::String(value)) => value.parse::<i64>().ok(),
                    _ => None,
                }
                .and_then(|value| i32::try_from(value).ok())
                .ok_or((RET_BAD_PARAMS, "reply.data.id 必须是 int32 消息 ID".to_string()))?;
                let reference = store.reply_reference(id).ok_or((
                    RET_BAD_PARAMS,
                    "回复目标不存在或缺少原生身份，禁止编造引用".to_string(),
                ))?;
                let same_chat = match target {
                    SendTarget::Group { group_id } => {
                        reference.peer_chat_type == 2 && reference.peer_uin == group_id.to_string()
                    }
                    SendTarget::Private { user_id } => {
                        reference.peer_chat_type == 1 && reference.peer_uin == user_id.to_string()
                    }
                };
                if !same_chat {
                    return Err((RET_BAD_PARAMS, "回复目标不属于当前会话".to_string()));
                }
                rich_mode = true;
                segments.push(SendSegment::Reply { target: reference });
            }
            "face" => {
                let id = match data.get("id") {
                    Some(Value::Number(value)) => value.as_u64(),
                    Some(Value::String(value)) => value.parse::<u64>().ok(),
                    _ => None,
                }
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value <= caligo_model::onebot_traits::MAX_FACE_INDEX)
                .ok_or((
                    RET_BAD_PARAMS,
                    "face.data.id 必须是 0..=2147483647 的整数或十进制字符串".to_string(),
                ))?;
                rich_mode = true;
                segments.push(SendSegment::Face { id });
            }
            "json" => {
                let raw = data.get("data").and_then(Value::as_str).ok_or((
                    RET_BAD_PARAMS,
                    "json.data.data 必须是 JSON 字符串".to_string(),
                ))?;
                if raw.is_empty() || raw.len() > MAX_RICH_TEXT_BYTES {
                    return Err((RET_BAD_PARAMS, "json.data.data 长度超出上限".to_string()));
                }
                if !matches!(serde_json::from_str::<Value>(raw), Ok(Value::Object(_))) {
                    return Err((RET_BAD_PARAMS, "json.data.data 必须是一个 JSON 对象".to_string()));
                }
                if items.len() != 1 {
                    return Err((RET_BAD_PARAMS, "json 段必须单独发送，不能与其它段混用".to_string()));
                }
                rich_mode = true;
                segments.push(SendSegment::Json { data: raw.to_string() });
            }
            "markdown" => {
                let content = data.get("content").and_then(Value::as_str).ok_or((
                    RET_BAD_PARAMS,
                    "markdown.data.content 必须是字符串".to_string(),
                ))?;
                if content.is_empty() || content.len() > MAX_RICH_TEXT_BYTES {
                    return Err((RET_BAD_PARAMS, "markdown.data.content 长度超出上限".to_string()));
                }
                if items.len() != 1 {
                    return Err((
                        RET_BAD_PARAMS,
                        "markdown 段必须单独发送，不能与其它段混用".to_string(),
                    ));
                }
                rich_mode = true;
                segments.push(SendSegment::Markdown { content: content.to_string() });
            }
            "image" | "record" | "video" | "file" => {
                return Err((
                    RET_BAD_PARAMS,
                    "媒体段必须单独发送，不能与文本或其它段混用".to_string(),
                ))
            }
            other => {
                return Err((
                    RET_UNSUPPORTED,
                    format!("未支持消息段 {other}(显式拒绝不静默)"),
                ))
            }
        }
    }
    if !rich_mode {
        if plain.is_empty() {
            return Err((RET_BAD_PARAMS, "message 为空".to_string()));
        }
        return Ok(ParsedSend::Plain(plain));
    }
    if segments.is_empty() {
        return Err((RET_BAD_PARAMS, "message 为空".to_string()));
    }
    Ok(ParsedSend::Rich(segments))
}

fn dispatch_send(
    echo: Value,
    outcome: Result<SendDisposition, String>,
    allow_async: bool,
) -> ActionResponse {
    match outcome {
        Ok(SendDisposition::Confirmed { message_id }) => {
            ActionResponse::ok(serde_json::json!({"message_id": message_id}), echo)
        }
        Ok(SendDisposition::AcceptedUnconfirmed) if allow_async => {
            ActionResponse::async_accepted(echo)
        }
        Ok(SendDisposition::AcceptedUnconfirmed) => ActionResponse::failed(
            RET_NOT_CONFIRMED,
            "请求已受理但尚无稳定消息身份；结果未知，禁止自动重发",
            echo,
        ),
        Ok(SendDisposition::DeliveryUnknown { reason }) => {
            ActionResponse::failed(RET_NOT_CONFIRMED, &reason, echo)
        }
        Ok(SendDisposition::Unsupported { reason }) => {
            ActionResponse::failed(RET_UNSUPPORTED, &reason, echo)
        }
        Err(e) => ActionResponse::failed(RET_NOT_READY, &e, echo),
    }
}

fn resolve_mentions(
    segments: &mut [SendSegment],
    target: &SendTarget,
    queries: &dyn QueryBackend,
) -> Result<(), (i32, String)> {
    let SendTarget::Group { group_id } = target else {
        return Ok(());
    };
    for segment in segments {
        let SendSegment::Mention { qq, uid, name } = segment else {
            continue;
        };
        if qq == "all" {
            *uid = "all".into();
            *name = "全体成员".into();
            continue;
        }
        let outcome = queries.query_host(
            HostQuery::GroupMemberUid {
                group_id: group_id.to_string(),
                user_id: qq.clone(),
            },
            QUERY_TIMEOUT,
        );
        match outcome {
            QueryOutcome::Success(QueryData::GroupMemberUid(info))
                if info.group_id == group_id.to_string()
                    && info.user_id == *qq
                    && info.uid.len() > 2
                    && info.uid.starts_with("u_") =>
            {
                *uid = info.uid;
                *name = if info.name.is_empty() { qq.clone() } else { info.name };
            }
            QueryOutcome::Unsupported => {
                return Err((RET_UNSUPPORTED, "宿主未支持群成员 UID 查询，@ 不可用".into()))
            }
            QueryOutcome::NotReady | QueryOutcome::Timeout | QueryOutcome::Disconnected => {
                return Err((RET_NOT_READY, "群成员 UID 查询未完成".into()))
            }
            QueryOutcome::PermissionDenied => {
                return Err((RET_PERMISSION_DENIED, "宿主拒绝群成员 UID 查询".into()))
            }
            QueryOutcome::Rejected { code, reason } => {
                return Err((
                    RET_BAD_REQUEST,
                    format!("群成员 UID 查询被拒绝 (code={code}): {reason}"),
                ))
            }
            _ => return Err((RET_BAD_REQUEST, "群成员 UID 响应不符合合同".into())),
        }
    }
    Ok(())
}

enum RecordInput {
    Silk(Vec<u8>),
    Container(Vec<u8>),
}

fn decode_record_base64(file: &str) -> Result<RecordInput, (i32, &'static str)> {
    let encoded = file
        .strip_prefix("base64://")
        .ok_or((RET_BAD_PARAMS, "语音 file 须为 base64:// 的腾讯 SILK v3、WAV 或 OGG"))?;
    if encoded.len() > 4 * (MAX_RECORD_INPUT_BYTES as usize).div_ceil(3) {
        return Err((RET_BAD_PARAMS, "语音 Base64 超出大小上限"));
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| (RET_BAD_PARAMS, "语音 Base64 无效"))?;
    if bytes.is_empty() {
        return Err((RET_BAD_PARAMS, "语音内容为空"));
    }
    if caligo_model::voice::validate_short_tencent_silk(&bytes) {
        return Ok(RecordInput::Silk(bytes));
    }
    if detect_audio_container(&bytes).is_some() {
        if bytes.len() as u64 > MAX_RECORD_INPUT_BYTES {
            return Err((RET_BAD_PARAMS, "语音文件超过大小上限"));
        }
        return Ok(RecordInput::Container(bytes));
    }
    Err((RET_BAD_PARAMS, "语音 file 须为有界的腾讯 SILK v3、WAV 或 OGG Base64"))
}

fn record_transcode_response(error: MediaError, echo: Value) -> ActionResponse {
    match error {
        MediaError::TimedOut | MediaError::Stopped => {
            ActionResponse::failed(RET_NOT_CONFIRMED, "语音转码超时或已停止", echo)
        }
        MediaError::FileTooLarge { .. } => {
            ActionResponse::failed(RET_UNSUPPORTED, "语音超过转码大小上限", echo)
        }
        MediaError::InvalidInput(_) => {
            ActionResponse::failed(RET_BAD_PARAMS, "语音文件无效或不受支持", echo)
        }
        MediaError::ToolUnavailable(_) | MediaError::InvalidConfig(_) => {
            ActionResponse::failed(RET_UNSUPPORTED, "未配置或不可用语音编码器", echo)
        }
        _ => ActionResponse::failed(RET_NOT_READY, "语音转码失败", echo),
    }
}

fn encode_record(
    bytes: &[u8],
    queries: &dyn QueryBackend,
    echo: &Value,
) -> Result<Vec<u8>, ActionResponse> {
    let Some((tool, stop)) = queries.voice_encoder() else {
        return Err(ActionResponse::failed(RET_UNSUPPORTED, "未配置语音编码器", echo.clone()));
    };
    if bytes.len() as u64 > tool.config().max_input_bytes {
        return Err(ActionResponse::failed(RET_BAD_PARAMS, "语音文件超过大小上限", echo.clone()));
    }
    let artifact = tool
        .container_bytes_to_silk(bytes, &stop)
        .map_err(|error| record_transcode_response(error, echo.clone()))?;
    if artifact.bytes.len() > caligo_model::voice::MAX_SEND_BYTES {
        return Err(ActionResponse::failed(
            RET_UNSUPPORTED,
            "语音编码输出超过发送大小上限",
            echo.clone(),
        ));
    }
    if !caligo_model::voice::validate_short_tencent_silk(&artifact.bytes) {
        return Err(ActionResponse::failed(
            RET_NOT_READY,
            "语音编码输出不是有界的腾讯 SILK v3",
            echo.clone(),
        ));
    }
    Ok(artifact.bytes)
}

fn send_payload(
    target_kind: SendTargetKind,
    params: &Value,
    sink: &mut dyn SendSink,
    store: &dyn StoreReader,
    queries: &dyn QueryBackend,
    echo: Value,
    allow_async: bool,
) -> ActionResponse {
    let target = match target_kind {
        SendTargetKind::Group => {
            let group_id = match get_u64(params, "group_id") {
                Ok(v) => v,
                Err(mut r) => {
                    r.echo = echo;
                    return r;
                }
            };
            SendTarget::Group { group_id }
        }
        SendTargetKind::Private => {
            let user_id = match get_u64(params, "user_id") {
                Ok(v) => v,
                Err(mut r) => {
                    r.echo = echo;
                    return r;
                }
            };
            SendTarget::Private { user_id }
        }
        SendTargetKind::Inferred => {
            let inferred_type = if params.get("group_id").is_some() {
                "group"
            } else if params.get("user_id").is_some() {
                "private"
            } else {
                ""
            };
            let message_type = params
                .get("message_type")
                .and_then(Value::as_str)
                .unwrap_or(inferred_type);
            match message_type {
                "group" => match get_u64(params, "group_id") {
                    Ok(id) => SendTarget::Group { group_id: id },
                    Err(mut r) => {
                        r.echo = echo;
                        return r;
                    }
                },
                "private" => match get_u64(params, "user_id") {
                    Ok(id) => SendTarget::Private { user_id: id },
                    Err(mut r) => {
                        r.echo = echo;
                        return r;
                    }
                },
                _ => {
                    return ActionResponse::failed(
                        RET_BAD_PARAMS,
                        "message_type 须为 private 或 group",
                        echo,
                    )
                }
            }
        }
    };
    if let Some([item]) = params.get("message").and_then(Value::as_array).map(Vec::as_slice) {
        if item.get("type").and_then(Value::as_str) == Some("image") {
            let Some(file) = item.get("data").and_then(|data| data.get("file")).and_then(Value::as_str) else {
                return ActionResponse::failed(RET_BAD_PARAMS, "图片 file 须为 base64:// 或 caligo-upload 标识", echo);
            };
            let bytes = if file.starts_with("base64://") {
                match decode_image_base64(file) {
                    Ok(bytes) => bytes,
                    Err((retcode, wording)) => return ActionResponse::failed(retcode, wording, echo),
                }
            } else if caligo_model::capability::image_upload_id(file) {
                match sink.resolve_image_upload(file) {
                    Ok(bytes) => match caligo_model::image::inspect(&bytes) {
                        Ok(_) => bytes,
                        Err(caligo_model::image::ImageError::UnsupportedFormat) => {
                            return ActionResponse::failed(RET_UNSUPPORTED, "图片格式不受支持", echo)
                        }
                        Err(_) => {
                            return ActionResponse::failed(RET_BAD_PARAMS, "图片内容无效或超出大小上限", echo)
                        }
                    },
                    Err(reason) => return ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
                }
            } else {
                return ActionResponse::failed(RET_BAD_PARAMS, "图片 file 须为 base64:// 或 caligo-upload 标识", echo);
            };
            return dispatch_send(echo, sink.send_image(target, bytes), allow_async);
        }
        if item.get("type").and_then(Value::as_str) == Some("video") {
            let Some(data) = item.get("data").and_then(Value::as_object) else {
                return ActionResponse::failed(RET_BAD_PARAMS, "video 段缺少 data 对象", echo);
            };
            if data.len() != 1 || !data.contains_key("file") {
                return ActionResponse::failed(RET_BAD_PARAMS, "video.data 仅支持受证的 file 字段", echo);
            }
            let Some(file) = data.get("file").and_then(Value::as_str) else {
                return ActionResponse::failed(RET_BAD_PARAMS, "video.data.file 必须是字符串", echo);
            };
            let resource = if file.starts_with("base64://") {
                let mp4 = match decode_video_base64(file) {
                    Ok(mp4) => mp4,
                    Err(wording) => return ActionResponse::failed(RET_BAD_PARAMS, wording, echo),
                };
                let info = match sink.upload_video(mp4) {
                    Ok(info) => info,
                    Err(error) => {
                        return video_upload_response(Err(error), echo);
                    }
                };
                match sink.resolve_video_upload(&info.upload_id) {
                    Ok(resource) => resource,
                    Err(reason) => return ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
                }
            } else if caligo_model::capability::video_upload_id(file) {
                match sink.resolve_video_upload(file) {
                    Ok(resource) => resource,
                    Err(reason) => return ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
                }
            } else {
                return ActionResponse::failed(
                    RET_BAD_PARAMS,
                    "视频 file 须为 base64:// 或 caligo-video-upload 标识",
                    echo,
                );
            };
            return dispatch_send(echo, sink.send_video(target, resource), allow_async);
        }
        if item.get("type").and_then(Value::as_str) == Some("file") {
            let Some(data) = item.get("data").and_then(Value::as_object) else {
                return ActionResponse::failed(RET_BAD_PARAMS, "file 段缺少 data 对象", echo);
            };
            if data.keys().any(|key| key != "file" && key != "name") {
                return ActionResponse::failed(RET_BAD_PARAMS, "file.data 仅支持 file 和可选 name 字段", echo);
            }
            let Some(file) = data.get("file").and_then(Value::as_str) else {
                return ActionResponse::failed(RET_BAD_PARAMS, "file.data.file 必须是字符串", echo);
            };
            let name = match data.get("name") {
                None => None,
                Some(Value::String(name)) => {
                    if !caligo_model::file::valid_name(name)
                        || !caligo_model::file::supported_format(name)
                    {
                        return ActionResponse::failed(
                            RET_BAD_PARAMS,
                            "文件名称无效或该文件格式不受支持",
                            echo,
                        );
                    }
                    Some(name.clone())
                }
                Some(_) => {
                    return ActionResponse::failed(RET_BAD_PARAMS, "file.data.name 必须是字符串", echo)
                }
            };
            let resource = if file.starts_with("base64://") {
                let bytes = match decode_file_base64(file) {
                    Ok(bytes) => bytes,
                    Err(wording) => return ActionResponse::failed(RET_BAD_PARAMS, wording, echo),
                };
                let name = name.unwrap_or_else(|| "file.bin".to_string());
                let info = match sink.upload_file(name, bytes) {
                    Ok(info) => info,
                    Err(error) => return file_upload_response(Err(error), echo),
                };
                match sink.resolve_file_upload(&info.upload_id) {
                    Ok(resource) => resource,
                    Err(reason) => return ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
                }
            } else if caligo_model::capability::file_upload_id(file) {
                let mut resource = match sink.resolve_file_upload(file) {
                    Ok(resource) => resource,
                    Err(reason) => return ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
                };
                if let Some(name) = name {
                    resource.info.name = name;
                }
                resource
            } else {
                return ActionResponse::failed(
                    RET_BAD_PARAMS,
                    "文件 file 须为 base64:// 或 caligo-file-upload 标识",
                    echo,
                );
            };
            return dispatch_send(echo, sink.send_file(target, resource), allow_async);
        }
        if item.get("type").and_then(Value::as_str) == Some("record") {
            let Some(file) = item.get("data").and_then(|data| data.get("file"))
                .and_then(Value::as_str)
            else {
                return ActionResponse::failed(
                    RET_BAD_PARAMS,
                    "语音 file 须为有界的腾讯 SILK v3、WAV 或 OGG Base64",
                    echo,
                );
            };
            let input = match decode_record_base64(file) {
                Ok(input) => input,
                Err((retcode, wording)) => return ActionResponse::failed(retcode, wording, echo),
            };
            let valid_target = match &target {
                SendTarget::Private { user_id } if *user_id > 0 => true,
                SendTarget::Group { group_id } if *group_id > 0 => true,
                _ => false,
            };
            if !valid_target {
                return ActionResponse::failed(RET_BAD_PARAMS, "语音目标须为正整数", echo);
            }
            let silk = match input {
                RecordInput::Silk(silk) => silk,
                RecordInput::Container(bytes) => match encode_record(&bytes, queries, &echo) {
                    Ok(silk) => silk,
                    Err(response) => return response,
                },
            };
            let outcome = match target {
                SendTarget::Private { user_id } if user_id > 0 => sink.send_private_voice(user_id, silk),
                SendTarget::Group { group_id } if group_id > 0 => sink.send_group_voice(group_id, silk),
                _ => return ActionResponse::failed(RET_BAD_PARAMS, "语音目标须为正整数", echo),
            };
            return dispatch_send(echo, outcome, allow_async);
        }
    }
    match parse_send(params, &target, store) {
        Ok(ParsedSend::Plain(text)) => {
            dispatch_send(echo, sink.send(&SendPayload { target, text }), allow_async)
        }
        Ok(ParsedSend::Rich(mut segments)) => {
            if let Err((retcode, wording)) = resolve_mentions(&mut segments, &target, queries) {
                return ActionResponse::failed(retcode, &wording, echo);
            }
            dispatch_send(echo, sink.send_rich(target, segments), allow_async)
        }
        Err((retcode, wording)) => ActionResponse::failed(retcode, &wording, echo),
    }
}

/// Whether an action name belongs to the implemented public API surface.
pub fn is_supported_action(action: &str) -> bool {
    resolve_action(action).is_some()
}

fn public_id(id: &str) -> Option<u64> {
    positive_decimal(id)
        .then(|| id.parse::<u64>().ok())
        .flatten()
}

fn group_data(info: GroupInfo) -> Option<Value> {
    Some(serde_json::json!({
        "group_id":public_id(&info.group_id)?, "group_name":info.group_name,
        "member_count":info.member_count, "max_member_count":info.max_member_count
    }))
}

fn member_data(group_id: &str, member: caligo_model::capability::GroupMember) -> Option<Value> {
    let mut data = serde_json::to_value(&member).ok()?;
    data["group_id"] = Value::from(public_id(group_id)?);
    data["user_id"] = Value::from(public_id(&member.user_id)?);
    data["join_time"] = Value::from(member.join_time.parse::<u64>().ok()?);
    data["last_sent_time"] = Value::from(member.last_sent_time.parse::<u64>().ok()?);
    data["area"] = Value::from("");
    data["title_expire_time"] = Value::from(0);
    data["unfriendly"] = Value::from(false);
    data["card_changeable"] = Value::from(true);
    Some(data)
}

fn query_response(query: HostQuery, backend: &dyn QueryBackend, echo: Value) -> ActionResponse {
    query_response_with_voice(query, backend, echo, None, None)
}

fn query_response_with_voice(
    query: HostQuery,
    backend: &dyn QueryBackend,
    echo: Value,
    record: Option<(&VoiceInfo, RecordFormat<'_>)>,
    image: Option<&caligo_model::capability::ImageInfo>,
) -> ActionResponse {
    let invalid =
        || ActionResponse::failed(RET_BAD_REQUEST, "宿主查询响应不符合合同", echo.clone());
    let image_query = matches!(
        query,
        HostQuery::ImageInfo { .. } | HostQuery::ImageDownload { .. }
    );
    let outcome = backend.query_host(query.clone(), QUERY_TIMEOUT);
    let data = match outcome {
        QueryOutcome::Success(data) => match (query, data) {
            (HostQuery::LoginInfo, QueryData::LoginInfo(info)) => public_id(&info.user_id)
                .map(|user_id| serde_json::json!({"user_id":user_id, "nickname":info.nickname})),
            (HostQuery::SelfProfile, QueryData::SelfProfile(info))
                if info.online && !info.nickname.trim().is_empty() && info.nickname.len() <= 4096 => public_id(&info.user_id)
                .map(|user_id| serde_json::json!({"user_id":user_id, "nickname":info.nickname})),
            (HostQuery::FriendList, QueryData::FriendList(list)) => list.into_iter()
                .map(|info| Some(serde_json::json!({
                    "user_id":public_id(&info.user_id)?, "nickname":info.nickname, "remark":info.remark
                })))
                .collect::<Option<Vec<Value>>>().map(Value::Array),
            (HostQuery::GroupMembers { group_id, .. }, QueryData::GroupMembers(list)) if list.matches(&group_id) =>
                list.members.into_iter().map(|m|member_data(&group_id,m)).collect::<Option<Vec<Value>>>().map(Value::Array),
            (HostQuery::GroupList, QueryData::GroupList(list)) => list.into_iter()
                .map(|info| (info.max_member_count != 0 || info.member_count == 0).then(|| group_data(info)).flatten())
                .collect::<Option<Vec<Value>>>().map(Value::Array),
            (HostQuery::GroupInfo { group_id }, QueryData::GroupInfo(info))
                if info.group_id == group_id && info.member_count <= info.max_member_count => group_data(info),
            (HostQuery::VoiceDownload { .. } | HostQuery::ExactVoiceDownload { .. }, QueryData::VoiceDownload(download)) => {
                if let Some((expected, format)) = record {
                    if let Some(bytes) = voice_bytes(expected, download) {
                        return record_response(bytes, format, echo);
                    }
                }
                None
            }
            (HostQuery::ImageDownload { .. }, QueryData::ImageDownload(download)) => {
                if let Some(expected) = image {
                    if let Some(bytes) = image_bytes(expected, download) {
                        return ActionResponse::ok(serde_json::json!({
                            "file_size":bytes.len().to_string(),
                            "file_name":format!("image.{}", expected.format.extension()),
                            "base64":STANDARD.encode(bytes)
                        }), echo);
                    }
                }
                None
            }
            _ => None,
        },
        QueryOutcome::Unsupported => return ActionResponse::failed(RET_UNSUPPORTED, "宿主未支持此查询", echo),
        QueryOutcome::NotReady => return ActionResponse::failed(RET_NOT_READY, "宿主查询尚未就绪", echo),
        QueryOutcome::PermissionDenied => return ActionResponse::failed(RET_PERMISSION_DENIED, "宿主拒绝查询权限", echo),
        QueryOutcome::Rejected { code, reason } => {
            if image_query && code == 404 && reason == "image message unavailable" {
                return ActionResponse::failed(RET_BAD_REQUEST, "图片资源不可用或已失效", echo);
            }
            return ActionResponse::failed(
                RET_BAD_REQUEST, &format!("宿主查询拒绝 (code={code}): {reason}"), echo);
        }
        QueryOutcome::Timeout => return ActionResponse::failed(RET_NOT_CONFIRMED, "宿主查询超时", echo),
        QueryOutcome::Disconnected => return ActionResponse::failed(RET_NOT_CONFIRMED, "宿主查询连接已断开", echo),
        QueryOutcome::InvalidResponse if image_query => {
            return ActionResponse::failed(RET_BAD_REQUEST, "图片资源不可用或已失效", echo)
        }
        QueryOutcome::InvalidResponse => return invalid(),
    };
    match data {
        Some(data) => ActionResponse::ok(data, echo),
        None => invalid(),
    }
}

fn voice_bytes(expected: &VoiceInfo, download: VoiceDownload) -> Option<Vec<u8>> {
    let size = expected.size;
    if &download.info != expected || !(1..=MAX_VOICE_DOWNLOAD_BYTES).contains(&size)
        || download.silk_hex.len() != size as usize * 2
        || !download.silk_hex.is_ascii()
    {
        return None;
    }
    let bytes = (0..download.silk_hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&download.silk_hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    if !bytes.starts_with(b"#!SILK_V3") && !bytes.starts_with(b"\x02#!SILK_V3") {
        return None;
    }
    Some(bytes)
}

enum RecordFormat<'a> {
    Silk,
    Converted {
        format: ContainerFormat,
        tool: &'a MediaTool,
        stop: StopToken,
    },
}

fn record_response(bytes: Vec<u8>, format: RecordFormat<'_>, echo: Value) -> ActionResponse {
    let (bytes, file_name) = match format {
        RecordFormat::Silk => (bytes, "voice.silk"),
        RecordFormat::Converted { format, tool, stop } => {
            let artifact = match tool.silk_to_container(&bytes, format, &stop) {
                Ok(artifact) => artifact,
                Err(MediaError::TimedOut | MediaError::Stopped) => {
                    return ActionResponse::failed(RET_NOT_CONFIRMED, "语音转码超时或已停止", echo);
                }
                Err(MediaError::FileTooLarge { .. }) => {
                    return ActionResponse::failed(RET_UNSUPPORTED, "语音超过转码大小上限", echo);
                }
                Err(_) => return ActionResponse::failed(RET_NOT_READY, "语音转码失败", echo),
            };
            if artifact.bytes.len() as u64 > MAX_RECORD_OUTPUT_BYTES {
                return ActionResponse::failed(RET_UNSUPPORTED, "语音超过转码大小上限", echo);
            }
            let file_name = match format {
                ContainerFormat::Wav => "voice.wav",
                ContainerFormat::Ogg => "voice.ogg",
            };
            (artifact.bytes, file_name)
        }
    };
    ActionResponse::ok(serde_json::json!({
        "file_size":bytes.len().to_string(), "base64":STANDARD.encode(bytes), "file_name":file_name
    }), echo)
}

fn has_forward_segment(message: &Value) -> bool {
    message.as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item.get("type").and_then(Value::as_str) == Some("forward")
                && item
                    .get("data")
                    .and_then(|data| data.get("id"))
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty())
        })
    })
}

fn resolve_forward_target(
    params: &Value,
    store: &dyn StoreReader,
) -> Result<caligo_model::onebot_traits::ForwardReference, (i32, String)> {
    let message_id = params.get("message_id");
    let id = params.get("id");
    if message_id.is_some() == id.is_some() {
        return Err((
            RET_BAD_PARAMS,
            "message_id 与 id 必须且只能提供一个".to_string(),
        ));
    }
    let local_target = |local_id: i32| -> Result<
        caligo_model::onebot_traits::ForwardReference,
        (i32, String),
    > {
        let view = store
            .get_msg(local_id)
            .ok_or((RET_BAD_REQUEST, "message 不存在".to_string()))?;
        if !has_forward_segment(&view.message) {
            return Err((RET_BAD_REQUEST, "消息不是合并转发".to_string()));
        }
        store.forward_reference(local_id).ok_or((
            RET_UNSUPPORTED,
            "该消息缺少原生合并转发身份".to_string(),
        ))
    };
    if let Some(value) = message_id {
        let local_id = match value {
            Value::Number(number) => number
                .as_i64()
                .and_then(|value| i32::try_from(value).ok())
                .filter(|value| *value > 0),
            Value::String(text) => text.parse::<i32>().ok().filter(|value| *value > 0),
            _ => None,
        }
        .ok_or((RET_BAD_PARAMS, "message_id 必须是正整数消息 ID".to_string()))?;
        return local_target(local_id);
    }
    let Some(id_str) = id.and_then(Value::as_str) else {
        return Err((RET_BAD_PARAMS, "id 必须是字符串".to_string()));
    };
    if id_str.is_empty() || id_str.len() > 512 || id_str.chars().any(char::is_whitespace) {
        return Err((RET_BAD_PARAMS, "id 形状无效".to_string()));
    }
    if let Ok(local_id) = id_str.parse::<i32>() {
        if local_id > 0 {
            if store.get_msg(local_id).is_some() {
                return local_target(local_id);
            }
        }
    }
    store
        .forward_reference_by_res_id(id_str)
        .ok_or((RET_BAD_REQUEST, "合并转发消息不存在".to_string()))
}

fn forward_query_failure(outcome: QueryOutcome) -> (i32, String) {
    match outcome {
        QueryOutcome::Unsupported => (
            RET_UNSUPPORTED,
            "宿主未支持合并转发内容展开".to_string(),
        ),
        QueryOutcome::NotReady => (
            RET_NOT_READY,
            "宿主合并转发查询尚未就绪".to_string(),
        ),
        QueryOutcome::PermissionDenied => (
            RET_PERMISSION_DENIED,
            "宿主拒绝合并转发查询权限".to_string(),
        ),
        QueryOutcome::Rejected { code, reason } => match code {
            404 => (
                RET_BAD_REQUEST,
                "合并转发消息不存在或已失效".to_string(),
            ),
            422 => (
                RET_UNSUPPORTED,
                "合并转发包含未支持的消息段".to_string(),
            ),
            _ => (
                RET_BAD_REQUEST,
                format!("宿主拒绝合并转发查询 (code={code}): {reason}"),
            ),
        },
        QueryOutcome::Timeout => (
            RET_NOT_CONFIRMED,
            "合并转发内容展开超时".to_string(),
        ),
        QueryOutcome::Disconnected => (
            RET_NOT_CONFIRMED,
            "宿主查询连接已断开".to_string(),
        ),
        QueryOutcome::InvalidResponse => (
            RET_BAD_REQUEST,
            "合并转发查询响应不符合合同".to_string(),
        ),
        QueryOutcome::Success(_) => (
            RET_BAD_REQUEST,
            "合并转发查询响应类型不匹配".to_string(),
        ),
    }
}

const MAX_FORWARD_EXPAND_DEPTH: usize = 3;
const MAX_FORWARD_QUERIES: usize = 16;

struct ForwardExpansion<'a> {
    queries: &'a dyn QueryBackend,
    root_chat_type: u32,
    root_peer_uid: String,
    root_message_id: String,
    deadline: Instant,
    remaining_nodes: usize,
    queries_used: usize,
}

fn forward_mention_remainder(content: &str) -> &str {
    let Some(rest) = content.strip_prefix('@') else {
        return content;
    };
    match rest.char_indices().find(|(_, value)| value.is_whitespace()) {
        Some((index, _)) => &rest[index..],
        None => "",
    }
}

fn expand_forward_messages(
    expansion: &mut ForwardExpansion<'_>,
    parent_message_id: &str,
    depth: usize,
) -> Result<Vec<Value>, (i32, String)> {
    if expansion.queries_used >= MAX_FORWARD_QUERIES {
        return Err((
            RET_UNSUPPORTED,
            "合并转发嵌套查询数量超过上限".to_string(),
        ));
    }
    expansion.queries_used += 1;
    let remaining = expansion.deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err((RET_NOT_CONFIRMED, "合并转发内容展开超时".to_string()));
    }
    let query = HostQuery::ForwardMessages {
        chat_type: expansion.root_chat_type,
        peer_uid: expansion.root_peer_uid.clone(),
        root_message_id: expansion.root_message_id.clone(),
        parent_message_id: parent_message_id.to_string(),
    };
    let records = match expansion.queries.query_host(query, QUERY_TIMEOUT.min(remaining)) {
        QueryOutcome::Success(QueryData::ForwardMessages(records)) => records,
        other => return Err(forward_query_failure(other)),
    };
    let mut nodes = Vec::with_capacity(records.len());
    for record in records {
        if expansion.remaining_nodes == 0 {
            return Err((
                RET_UNSUPPORTED,
                "合并转发展开节点数超过上限".to_string(),
            ));
        }
        expansion.remaining_nodes -= 1;
        let ForwardMessageRecord {
            message,
            sender_nickname,
        } = record;
        let msg_id = message.msg_id.clone();
        let sender_uin = message
            .sender_uin
            .parse::<u64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or((RET_BAD_REQUEST, "合并转发节点发送者身份无效".to_string()))?;
        let envelope = caligo_model::wrapper_message::WrapperMessageEnvelope {
            binding: caligo_model::wrapper_message::WrapperBinding {
                account: String::new(),
                session_generation: 0,
                host_nonce: 0,
                wrapper_session: String::new(),
            },
            wrapper_session: String::new(),
            source: caligo_model::wrapper_message::WrapperSource::Update,
            observed_at_unix_ms: 1,
            record: message,
        };
        let segments = envelope.segments().map_err(|_| {
            (
                RET_UNSUPPORTED,
                "合并转发节点包含未支持的消息段".to_string(),
            )
        })?;
        let mut content = Vec::new();
        for segment in segments {
            match segment {
                caligo_model::wrapper_message::WrapperSegment::Text {
                    content: text,
                    mention,
                } => {
                    if let Some(mention) = mention {
                        content.push(serde_json::json!({"type":"at","data":{"qq":mention.at_uid}}));
                        let remainder = forward_mention_remainder(&text);
                        if !remainder.is_empty() {
                            content.push(serde_json::json!({"type":"text","data":{"text":remainder}}));
                        }
                    } else if !text.is_empty() {
                        content.push(serde_json::json!({"type":"text","data":{"text":text}}));
                    }
                }
                caligo_model::wrapper_message::WrapperSegment::Reply { replay_msg_id, .. } => {
                    content.push(serde_json::json!({"type":"reply","data":{"id":replay_msg_id}}));
                }
                caligo_model::wrapper_message::WrapperSegment::Face { face_index, .. } => {
                    content.push(serde_json::json!({"type":"face","data":{"id":face_index.to_string()}}));
                }
                caligo_model::wrapper_message::WrapperSegment::Ark { data } => {
                    content.push(serde_json::json!({"type":"json","data":{"data":data}}));
                }
                caligo_model::wrapper_message::WrapperSegment::Markdown { content: body } => {
                    content.push(serde_json::json!({"type":"markdown","data":{"content":body}}));
                }
                caligo_model::wrapper_message::WrapperSegment::Forward { res_id } => {
                    if depth + 1 >= MAX_FORWARD_EXPAND_DEPTH {
                        return Err((
                            RET_UNSUPPORTED,
                            "合并转发嵌套层数超过上限".to_string(),
                        ));
                    }
                    let nested =
                        expand_forward_messages(expansion, &msg_id, depth + 1)?;
                    content.push(serde_json::json!({
                        "type":"forward",
                        "data":{"id":res_id,"content":nested}
                    }));
                }
            }
        }
        if content.is_empty() {
            return Err((RET_BAD_REQUEST, "合并转发节点内容为空".to_string()));
        }
        nodes.push(serde_json::json!({
            "type":"node",
            "data":{"user_id":sender_uin,"nickname":sender_nickname,"content":content}
        }));
    }
    Ok(nodes)
}

fn get_forward_msg(
    params: &Value,
    store: &dyn StoreReader,
    queries: &dyn QueryBackend,
    echo: Value,
) -> ActionResponse {
    let reference = match resolve_forward_target(params, store) {
        Ok(reference) => reference,
        Err((code, wording)) => return ActionResponse::failed(code, &wording, echo),
    };
    let mut expansion = ForwardExpansion {
        queries,
        root_chat_type: reference.peer_chat_type,
        root_peer_uid: reference.peer_uid,
        root_message_id: reference.native_id,
        deadline: Instant::now() + Duration::from_secs(15),
        remaining_nodes: MAX_FORWARD_EXPAND_NODES,
        queries_used: 0,
    };
    let parent = expansion.root_message_id.clone();
    match expand_forward_messages(&mut expansion, &parent, 0) {
        Ok(nodes) => ActionResponse::ok(serde_json::json!({"messages": nodes}), echo),
        Err((code, wording)) => ActionResponse::failed(code, &wording, echo),
    }
}

fn get_record(params: &Value, store: &dyn StoreReader, queries: &dyn QueryBackend, echo: Value) -> ActionResponse {
    let file = match (params.get("file"), params.get("file_id")) {
        (Some(value), None) | (None, Some(value)) => value.as_str(),
        _ => None,
    };
    let Some(file) = file.filter(|file| !file.is_empty() && file.len() <= 64) else {
        return ActionResponse::failed(RET_BAD_PARAMS, "必须提供一个语音文件标识", echo);
    };
    let conversion = match params.get("out_format") {
        None => None,
        Some(Value::String(format)) => match format.as_str() {
            "silk" => None,
            "wav" => Some(ContainerFormat::Wav),
            "ogg" => Some(ContainerFormat::Ogg),
            _ => return ActionResponse::failed(RET_UNSUPPORTED, "语音输出格式未支持", echo),
        },
        Some(_) => return ActionResponse::failed(RET_BAD_PARAMS, "out_format 必须是字符串", echo),
    };
    let format = if let Some(format) = conversion {
        let Some((tool, stop)) = queries.voice_media() else {
            return ActionResponse::failed(RET_UNSUPPORTED, "未配置语音转码", echo);
        };
        RecordFormat::Converted { format, tool, stop }
    } else {
        RecordFormat::Silk
    };
    let Some((info, query)) = store.voice_record(file) else {
        return ActionResponse::failed(RET_BAD_REQUEST, "语音文件标识不存在", echo);
    };
    if info.size > MAX_VOICE_DOWNLOAD_BYTES {
        return ActionResponse::failed(RET_UNSUPPORTED, "语音超过当前下载上限", echo);
    }
    query_response_with_voice(query, queries, echo, Some((&info, format)), None)
}

fn image_bytes(
    expected: &caligo_model::capability::ImageInfo,
    download: caligo_model::capability::ImageDownload,
) -> Option<Vec<u8>> {
    if !download.info.same_media(expected)
        || expected.size > caligo_model::capability::MAX_IMAGE_DOWNLOAD_BYTES
        || download.image_hex.len() != expected.size as usize * 2
        || !download.image_hex.is_ascii()
    {
        return None;
    }
    let bytes = (0..download.image_hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&download.image_hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    let metadata = caligo_model::image::inspect(&bytes).ok()?;
    if metadata.format != expected.format
        || metadata.width != expected.width
        || metadata.height != expected.height
    {
        return None;
    }
    Some(bytes)
}

fn get_image(
    params: &Value,
    sink: &mut dyn SendSink,
    store: &dyn StoreReader,
    queries: &dyn QueryBackend,
    echo: Value,
) -> ActionResponse {
    let file = match (params.get("file"),params.get("file_id")) {
        (Some(v),None) | (None,Some(v)) => v.as_str(), _ => None,
    };
    let Some(file) = file.filter(|v| !v.is_empty() && v.len() <= 128) else {
        return ActionResponse::failed(RET_BAD_PARAMS,"必须提供一个图片文件标识",echo);
    };
    if caligo_model::capability::image_upload_id(file) {
        // Local upload resources are read from the daemon store with their own
        // TTL/delete lifecycle; this does not query or claim native QQ media.
        let bytes = match sink.resolve_image_upload(file) {
            Ok(bytes) => bytes,
            Err(reason) => return ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
        };
        if bytes.len() > caligo_model::capability::MAX_IMAGE_DOWNLOAD_BYTES as usize {
            return ActionResponse::failed(RET_UNSUPPORTED, "图片超过当前下载上限", echo);
        }
        let metadata = match caligo_model::image::inspect(&bytes) {
            Ok(metadata) => metadata,
            Err(caligo_model::image::ImageError::UnsupportedFormat) => {
                return ActionResponse::failed(RET_UNSUPPORTED, "图片格式不受支持", echo)
            }
            Err(_) => {
                return ActionResponse::failed(RET_BAD_PARAMS, "图片内容无效或超出大小上限", echo)
            }
        };
        return ActionResponse::ok(serde_json::json!({
            "file_size": bytes.len().to_string(),
            "file_name": format!("image.{}", metadata.format.extension()),
            "base64": STANDARD.encode(bytes),
        }), echo);
    }
    let Some(info) = store.image_info(file) else {
        return ActionResponse::failed(RET_BAD_REQUEST,"图片文件标识不存在",echo);
    };
    if info.size > caligo_model::capability::MAX_IMAGE_DOWNLOAD_BYTES {
        return ActionResponse::failed(RET_UNSUPPORTED,"图片超过当前下载上限",echo);
    }
    let query = HostQuery::ImageDownload {
        chat_type: info.chat_type,
        peer_uid: info.peer_uid.clone(),
        sender_uin: info.sender_uin.clone(),
        message_id: info.message_id.clone(),
        element_id: info.element_id.clone(),
        format: info.format,
    };
    query_response_with_voice(query,queries,echo,None,Some(&info))
}

fn decode_image_base64(file: &str) -> Result<Vec<u8>, (i32, &'static str)> {
    let encoded = file
        .strip_prefix("base64://")
        .ok_or((RET_BAD_PARAMS, "图片 file 须为 base64:// 或 caligo-upload 标识"))?;
    if encoded.len() > 4 * caligo_model::image::MAX_SEND_BYTES.div_ceil(3) {
        return Err((RET_BAD_PARAMS, "图片 Base64 超出大小上限"));
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| (RET_BAD_PARAMS, "图片 Base64 无效"))?;
    if bytes.len() > caligo_model::image::MAX_SEND_BYTES {
        return Err((RET_BAD_PARAMS, "图片超过大小上限"));
    }
    match caligo_model::image::inspect(&bytes) {
        Ok(_) => Ok(bytes),
        Err(caligo_model::image::ImageError::UnsupportedFormat) => {
            Err((RET_UNSUPPORTED, "图片格式不受支持"))
        }
        Err(caligo_model::image::ImageError::TooLarge) => {
            Err((RET_BAD_PARAMS, "图片超过大小上限"))
        }
        Err(caligo_model::image::ImageError::Invalid) => {
            Err((RET_BAD_PARAMS, "图片内容无效或已损坏"))
        }
    }
}

fn image_upload_response(
    result: Result<
        caligo_model::capability::ImageUpload,
        caligo_model::capability::ImageUploadError,
    >,
    echo: Value,
) -> ActionResponse {
    use caligo_model::capability::ImageUploadError as Error;
    match result {
        Ok(upload) => ActionResponse::ok(serde_json::to_value(upload).unwrap_or(Value::Null), echo),
        Err(Error::Invalid) => {
            ActionResponse::failed(RET_BAD_PARAMS, "上传图片内容无效或已损坏", echo)
        }
        Err(Error::UnsupportedFormat) => {
            ActionResponse::failed(RET_UNSUPPORTED, "上传图片格式不受支持", echo)
        }
        Err(Error::TooLarge) => {
            ActionResponse::failed(RET_BAD_PARAMS, "上传图片超出大小上限", echo)
        }
        Err(Error::Unsupported) => {
            ActionResponse::failed(RET_UNSUPPORTED, "当前宿主未支持图片上传", echo)
        }
        Err(Error::Capacity) => {
            ActionResponse::failed(RET_BAD_REQUEST, "图片上传资源容量已满", echo)
        }
        Err(Error::Storage) => {
            ActionResponse::failed(RET_BAD_REQUEST, "图片上传资源不可用", echo)
        }
    }
}

fn upload_image(params: &Value, sink: &mut dyn SendSink, echo: Value) -> ActionResponse {
    let Some(file) = params.get("file").and_then(Value::as_str) else {
        return ActionResponse::failed(RET_BAD_PARAMS, "上传 file 必须是 base64:// 普通图片", echo);
    };
    let bytes = match decode_image_base64(file) {
        Ok(bytes) => bytes,
        Err((retcode, wording)) => return ActionResponse::failed(retcode, wording, echo),
    };
    image_upload_response(sink.upload_image(bytes), echo)
}

fn delete_image_upload(params: &Value, sink: &mut dyn SendSink, echo: Value) -> ActionResponse {
    let Some(upload_id) = params.get("upload_id").and_then(Value::as_str) else {
        return ActionResponse::failed(RET_BAD_PARAMS, "upload_id 必须是 caligo-upload 标识", echo);
    };
    if !caligo_model::capability::image_upload_id(upload_id) {
        return ActionResponse::failed(RET_BAD_PARAMS, "upload_id 必须是 caligo-upload 标识", echo);
    }
    match sink.delete_image_upload(upload_id) {
        Ok(()) => ActionResponse::ok(serde_json::json!({}), echo),
        Err(reason) => ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
    }
}

fn decode_video_base64(file: &str) -> Result<Vec<u8>, &'static str> {
    let encoded = file
        .strip_prefix("base64://")
        .ok_or("视频 file 须为 base64:// 或 caligo-video-upload 标识")?;
    if encoded.len() > 4 * caligo_model::video::MAX_SEND_BYTES.div_ceil(3) {
        return Err("视频 Base64 超出大小上限");
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| "视频 Base64 无效")?;
    if bytes.len() > caligo_model::video::MAX_SEND_BYTES {
        return Err("视频超过大小上限");
    }
    if !caligo_model::video::validate_mp4(&bytes) {
        return Err("视频文件不是受支持的有界 MP4");
    }
    Ok(bytes)
}

fn video_upload_response(
    result: Result<caligo_model::capability::VideoUpload, caligo_model::capability::VideoUploadError>,
    echo: Value,
) -> ActionResponse {
    use caligo_model::capability::VideoUploadError as Error;
    match result {
        Ok(info) => ActionResponse::ok(serde_json::to_value(info).unwrap_or(Value::Null), echo),
        Err(Error::Invalid) => ActionResponse::failed(
            RET_BAD_PARAMS,
            "视频文件无效、缺少有效视频流或元数据超出范围",
            echo,
        ),
        Err(Error::TooLarge) => ActionResponse::failed(RET_BAD_PARAMS, "视频超过大小上限", echo),
        Err(Error::Unsupported) => ActionResponse::failed(RET_UNSUPPORTED, "未配置视频媒体工具", echo),
        Err(Error::Timeout) => ActionResponse::failed(
            RET_NOT_CONFIRMED,
            "视频媒体处理超时或已停止",
            echo,
        ),
        Err(Error::Tool) => ActionResponse::failed(RET_NOT_READY, "视频媒体工具处理失败", echo),
        Err(Error::Capacity) => {
            ActionResponse::failed(RET_BAD_REQUEST, "视频上传资源容量已满", echo)
        }
        Err(Error::Storage) => {
            ActionResponse::failed(RET_BAD_REQUEST, "视频上传资源存储失败", echo)
        }
    }
}

fn upload_video(params: &Value, sink: &mut dyn SendSink, echo: Value) -> ActionResponse {
    let Some(file) = params.get("file").and_then(Value::as_str) else {
        return ActionResponse::failed(RET_BAD_PARAMS, "上传 file 必须是 base64:// MP4", echo);
    };
    let mp4 = match decode_video_base64(file) {
        Ok(mp4) => mp4,
        Err(wording) => return ActionResponse::failed(RET_BAD_PARAMS, wording, echo),
    };
    video_upload_response(sink.upload_video(mp4), echo)
}

fn delete_video_upload(params: &Value, sink: &mut dyn SendSink, echo: Value) -> ActionResponse {
    let Some(upload_id) = params.get("upload_id").and_then(Value::as_str) else {
        return ActionResponse::failed(RET_BAD_PARAMS, "upload_id 必须是 caligo-video-upload 标识", echo);
    };
    if !caligo_model::capability::video_upload_id(upload_id) {
        return ActionResponse::failed(RET_BAD_PARAMS, "upload_id 必须是 caligo-video-upload 标识", echo);
    }
    match sink.delete_video_upload(upload_id) {
        Ok(()) => ActionResponse::ok(serde_json::json!({}), echo),
        Err(reason) => ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
    }
}

fn decode_file_base64(file: &str) -> Result<Vec<u8>, &'static str> {
    let encoded = file
        .strip_prefix("base64://")
        .ok_or("文件 file 须为 base64:// 或 caligo-file-upload 标识")?;
    if encoded.len() > 4 * caligo_model::file::MAX_SEND_BYTES.div_ceil(3) {
        return Err("文件 Base64 超出大小上限");
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| "文件 Base64 无效")?;
    if bytes.len() > caligo_model::file::MAX_SEND_BYTES {
        return Err("文件超过大小上限");
    }
    if bytes.is_empty() {
        return Err("文件内容为空");
    }
    Ok(bytes)
}

fn file_upload_response(
    result: Result<caligo_model::capability::FileUpload, caligo_model::capability::FileUploadError>,
    echo: Value,
) -> ActionResponse {
    use caligo_model::capability::FileUploadError as Error;
    match result {
        Ok(info) => ActionResponse::ok(serde_json::to_value(info).unwrap_or(Value::Null), echo),
        Err(Error::Invalid) => ActionResponse::failed(
            RET_BAD_PARAMS,
            "文件无效、名称为空或格式不受支持",
            echo,
        ),
        Err(Error::TooLarge) => ActionResponse::failed(RET_BAD_PARAMS, "文件超过大小上限", echo),
        Err(Error::Unsupported) => ActionResponse::failed(RET_UNSUPPORTED, "当前宿主未支持文件上传", echo),
        Err(Error::Capacity) => {
            ActionResponse::failed(RET_BAD_REQUEST, "文件上传资源容量已满", echo)
        }
        Err(Error::Storage) => {
            ActionResponse::failed(RET_BAD_REQUEST, "文件上传资源存储失败", echo)
        }
    }
}

fn upload_file(params: &Value, sink: &mut dyn SendSink, echo: Value) -> ActionResponse {
    if params
        .as_object()
        .is_some_and(|object| object.keys().any(|key| key != "file" && key != "name"))
    {
        return ActionResponse::failed(RET_BAD_PARAMS, "上传仅支持 file 和 name 字段", echo);
    }
    let Some(file) = params.get("file").and_then(Value::as_str) else {
        return ActionResponse::failed(RET_BAD_PARAMS, "上传 file 必须是 base64:// 普通文件", echo);
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return ActionResponse::failed(RET_BAD_PARAMS, "上传 name 必须是非空文件名", echo);
    };
    if !caligo_model::file::valid_name(name) || !caligo_model::file::supported_format(name) {
        return ActionResponse::failed(RET_BAD_PARAMS, "文件名称无效或该文件格式不受支持", echo);
    }
    let bytes = match decode_file_base64(file) {
        Ok(bytes) => bytes,
        Err(wording) => return ActionResponse::failed(RET_BAD_PARAMS, wording, echo),
    };
    file_upload_response(sink.upload_file(name.to_string(), bytes), echo)
}

fn delete_file_upload(params: &Value, sink: &mut dyn SendSink, echo: Value) -> ActionResponse {
    let Some(upload_id) = params.get("upload_id").and_then(Value::as_str) else {
        return ActionResponse::failed(RET_BAD_PARAMS, "upload_id 必须是 caligo-file-upload 标识", echo);
    };
    if !caligo_model::capability::file_upload_id(upload_id) {
        return ActionResponse::failed(RET_BAD_PARAMS, "upload_id 必须是 caligo-file-upload 标识", echo);
    }
    match sink.delete_file_upload(upload_id) {
        Ok(()) => ActionResponse::ok(serde_json::json!({}), echo),
        Err(reason) => ActionResponse::failed(RET_UNSUPPORTED, &reason, echo),
    }
}

/// Compatibility entry for callers without a host query backend. Directory
/// actions remain explicitly unsupported; legacy login readers retain their data.
pub fn handle_action(
    action: &str,
    params: &Value,
    echo: Value,
    sink: &mut dyn SendSink,
    store: &dyn StoreReader,
) -> ActionResponse {
    if action == "get_login_info" {
        return match store.login_info() {
            Some((user_id, nickname)) => ActionResponse::ok(
                serde_json::json!({"user_id":user_id, "nickname":nickname}),
                echo,
            ),
            None => ActionResponse::failed(RET_NOT_READY, "账号身份尚未就绪", echo),
        };
    }
    handle_action_with_queries(action, params, echo, sink, store, &UnsupportedQueries)
}

/// Process one action through the shared registry and actual host query backend.
pub fn handle_action_with_queries(
    action: &str,
    params: &Value,
    echo: Value,
    sink: &mut dyn SendSink,
    store: &dyn StoreReader,
    queries: &dyn QueryBackend,
) -> ActionResponse {
    let Some(definition) = resolve_action(action) else {
        return ActionResponse::failed(RET_UNSUPPORTED, "未支持动作", echo);
    };
    match definition.handler {
        ActionHandlerKind::Send {
            target,
            allow_async,
        } => send_payload(target, params, sink, store, queries, echo, allow_async),
        ActionHandlerKind::GetMessage => {
            let Some(mid) = params
                .get("message_id")
                .and_then(Value::as_i64)
                .and_then(|n| i32::try_from(n).ok())
            else {
                return ActionResponse::failed(RET_BAD_PARAMS, "message_id 必须是 int32", echo);
            };
            match store.get_msg(mid) {
                Some(msg) => ActionResponse::ok(
                    serde_json::json!({
                        "message_type": msg.message_type,
                        "message_id": msg.message_id,
                        "real_id": msg.real_id,
                        "sender": msg.sender,
                        "message": msg.message,
                        "time": msg.time,
                    }),
                    echo,
                ),
                None => ActionResponse::failed(RET_BAD_REQUEST, "message 不存在", echo),
            }
        }
        ActionHandlerKind::GetForwardMsg => get_forward_msg(params, store, queries, echo),
        ActionHandlerKind::GetLoginInfo => {
            if params.get("no_cache").is_some_and(|value| !value.is_boolean()) {
                return ActionResponse::failed(RET_BAD_PARAMS, "no_cache 必须是布尔值", echo);
            }
            let refresh = params.get("no_cache").and_then(Value::as_bool).unwrap_or(false);
            query_response(if refresh { HostQuery::SelfProfile } else { HostQuery::LoginInfo }, queries, echo)
        }
        ActionHandlerKind::GetRecord => get_record(params, store, queries, echo),
        ActionHandlerKind::GetImage => get_image(params, sink, store, queries, echo),
        ActionHandlerKind::UploadImage => upload_image(params, sink, echo),
        ActionHandlerKind::DeleteImageUpload => delete_image_upload(params, sink, echo),
        ActionHandlerKind::UploadVideo => upload_video(params, sink, echo),
        ActionHandlerKind::DeleteVideoUpload => delete_video_upload(params, sink, echo),
        ActionHandlerKind::UploadFile => upload_file(params, sink, echo),
        ActionHandlerKind::DeleteFileUpload => delete_file_upload(params, sink, echo),
        ActionHandlerKind::GetFriendList => query_response(HostQuery::FriendList, queries, echo),
        ActionHandlerKind::GetGroupList => query_response(HostQuery::GroupList, queries, echo),
        ActionHandlerKind::GetGroupInfo => {
            let Some(group_id) = params
                .get("group_id")
                .and_then(Value::as_u64)
                .filter(|id| *id > 0)
            else {
                return ActionResponse::failed(RET_BAD_PARAMS, "group_id 必须是正整数", echo);
            };
            if params
                .get("no_cache")
                .is_some_and(|value| !value.is_boolean())
            {
                return ActionResponse::failed(RET_BAD_PARAMS, "no_cache 必须是布尔值", echo);
            }
            query_response(
                HostQuery::GroupInfo {
                    group_id: group_id.to_string(),
                },
                queries,
                echo,
            )
        }
        ActionHandlerKind::GetGroupMemberList | ActionHandlerKind::GetGroupMemberInfo => {
            let Some(group_id) = params
                .get("group_id")
                .and_then(Value::as_u64)
                .filter(|n| *n > 0)
            else {
                return ActionResponse::failed(RET_BAD_PARAMS, "group_id 必须是正整数", echo);
            };
            let no_cache = match params.get("no_cache") {
                None => definition.handler == ActionHandlerKind::GetGroupMemberInfo,
                Some(Value::Bool(v)) => *v,
                _ => return ActionResponse::failed(RET_BAD_PARAMS, "no_cache 必须是布尔值", echo),
            };
            let user_id = if definition.handler == ActionHandlerKind::GetGroupMemberInfo {
                match params
                    .get("user_id")
                    .and_then(Value::as_u64)
                    .filter(|n| *n > 0)
                {
                    Some(v) => Some(v),
                    None => {
                        return ActionResponse::failed(RET_BAD_PARAMS, "user_id 必须是正整数", echo)
                    }
                }
            } else {
                None
            };
            let mut response = query_response(
                HostQuery::GroupMembers {
                    group_id: group_id.to_string(),
                    force_refresh: no_cache,
                },
                queries,
                echo.clone(),
            );
            if response.retcode == 0 {
                if let Some(user_id) = user_id {
                    let member = response
                        .data
                        .as_array()
                        .and_then(|list| {
                            list.iter().find(|m| m["user_id"].as_u64() == Some(user_id))
                        })
                        .cloned();
                    response = match member {
                        Some(m) => ActionResponse::ok(m, echo),
                        None => ActionResponse::failed(RET_BAD_REQUEST, "群成员不存在", echo),
                    };
                }
            }
            response
        }
        ActionHandlerKind::GetVersionInfo => ActionResponse::ok(
            serde_json::json!({
                "app_name": "Caligo",
                "app_version": env!("CARGO_PKG_VERSION"),
                "protocol_version": "v11",
                "impl": "Caligo",
                "os": if cfg!(target_os = "linux") { "Linux" } else { "Windows" }
            }),
            echo,
        ),
        ActionHandlerKind::GetStatus => match store.online_status() {
            Some(online) => {
                ActionResponse::ok(serde_json::json!({"online": online, "good": online}), echo)
            }
            None => ActionResponse::failed(RET_NOT_READY, "daemon/session 状态尚未就绪", echo),
        },
    }
}

#[derive(Debug, Deserialize)]
struct RawAction {
    action: String,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    echo: Value,
}

/// Parse one action envelope shared by HTTP and future WS transports.
pub fn parse_action(raw: &str) -> Result<(String, Value, Value), String> {
    let ra: RawAction =
        serde_json::from_str(raw).map_err(|e| format!("动作 JSON 解析失败: {e}"))?;
    Ok((ra.action, ra.params, ra.echo))
}

#[cfg(test)]
mod tests {
    use super::*;
    use caligo_model::onebot_traits::StoredMessageView;

    #[derive(Default)]
    struct FakeSink {
        ready: bool,
        last: Vec<SendPayload>,
    }
    impl SendSink for FakeSink {
        fn send(&mut self, payload: &SendPayload) -> Result<SendDisposition, String> {
            if !self.ready {
                return Err("session not ready".into());
            }
            self.last.push(payload.clone());
            Ok(SendDisposition::AcceptedUnconfirmed)
        }
    }
    struct FakeStore;
    impl StoreReader for FakeStore {
        fn image_info(&self, file: &str) -> Option<caligo_model::capability::ImageInfo> {
            (file == "caligo-image:10001:42").then(|| caligo_model::capability::ImageInfo {
                chat_type:1, peer_uid:"u_friend".into(),sender_uin:"20002".into(),message_id:"100".into(),
                element_id:"200".into(),size:70,md5:"e605ef58c3bb5f33463782ab90d58295".into(),width:1,height:1,pic_type:1001,
                format:caligo_model::image::ImageFormat::Png,file_uuid:None,
            })
        }
        fn voice_info(&self, file: &str) -> Option<VoiceInfo> {
            (file == "caligo-voice:10001:42").then(|| VoiceInfo {
                peer_uid: "u_friend".into(),
                message_id: "100".into(),
                element_id: "200".into(),
                size: 10,
                md5: "0123456789abcdef0123456789abcdef".into(),
            })
        }
        fn get_msg(&self, id: i32) -> Option<StoredMessageView> {
            (id == 42).then(|| StoredMessageView {
                message_id: 42,
                message_type: "group".into(),
                real_id: 398263,
                sender: serde_json::json!({"user_id": 123, "nickname": "other", "sex": "unknown", "age": 0}),
                message: serde_json::json!([{"type":"text","data":{"text":"hello"}}]),
                time: 1791621805,
            }).or_else(|| (id == 43).then(|| StoredMessageView {
                message_id: 43,
                message_type: "group".into(),
                real_id: 43,
                sender: serde_json::json!({"user_id": 10001}),
                message: serde_json::json!([{"type":"forward","data":{"id":"res-1"}}]),
                time: 1791621806,
            }))
        }
        fn forward_reference(&self, message_id: i32) -> Option<caligo_model::onebot_traits::ForwardReference> {
            (message_id == 43).then(|| caligo_model::onebot_traits::ForwardReference {
                native_id: "9009".into(),
                peer_chat_type: 2,
                peer_uin: "30003".into(),
                peer_uid: "30003".into(),
                native_time: 10,
            })
        }
        fn forward_reference_by_res_id(&self, res_id: &str) -> Option<caligo_model::onebot_traits::ForwardReference> {
            (res_id == "res-1").then(|| self.forward_reference(43)).flatten()
        }
        fn login_info(&self) -> Option<(u64, String)> {
            Some((1694717255, "caligo".into()))
        }
        fn online_status(&self) -> Option<bool> {
            Some(false)
        }
    }

    #[test]
    fn registry_has_unique_names_and_resolvable_canonical_actions() {
        let names: std::collections::HashSet<_> =
            ACTION_REGISTRY.iter().map(|entry| entry.name).collect();
        assert_eq!(names.len(), ACTION_REGISTRY.len());
        assert_eq!(
            names,
            std::collections::HashSet::from([
                "send_group_msg",
                "send_private_msg",
                "send_msg",
                "send_group_msg_async",
                "send_private_msg_async",
                "send_msg_async",
                "get_msg",
                "get_forward_msg",
                "get_record",
                "get_image",
                "upload_image",
                "delete_image_upload",
                "upload_video",
                "delete_video_upload",
                "upload_file",
                "delete_file_upload",
                "get_login_info",
                "get_friend_list",
                "get_group_list",
                "get_group_info",
            "get_group_member_list",
            "get_group_member_info",
                "get_status",
                "get_version_info",
            ])
        );
        for entry in ACTION_REGISTRY {
            assert!(is_supported_action(entry.name));
            assert_eq!(resolve_action(entry.name), Some(entry));
            let canonical = resolve_action(entry.canonical).unwrap();
            assert_eq!(canonical.name, canonical.canonical);
            assert_eq!(entry.permission, canonical.permission);
            assert_eq!(entry.input_schema, canonical.input_schema);
        }
        for name in ["", "GET_MSG", "delete_msg"] {
            assert!(!is_supported_action(name));
            let mut sink = FakeSink {
                ready: true,
                ..Default::default()
            };
            let echo = serde_json::json!({"unsupported":name});
            let response = handle_action(name, &Value::Null, echo.clone(), &mut sink, &FakeStore);
            assert_eq!(response.retcode, RET_UNSUPPORTED);
            assert_eq!(response.echo, echo);
            assert!(sink.last.is_empty());
        }
    }

    const TEST_MP4_BASE64: &str = "AAAAGGZ0eXBpc29tAAAAAGlzb21tcDQxAAAACG1vb3YAAAAJbWRhdAA=";
    const TEST_VIDEO_UPLOAD_ID: &str =
        "caligo-video-upload:10001:0123456789abcdef0123456789abcdef";
    const TEST_FILE_BASE64: &str = "aGVsbG8=";
    const TEST_FILE_UPLOAD_ID: &str =
        "caligo-file-upload:10001:0123456789abcdef0123456789abcdef";

    #[derive(Default)]
    struct ConfirmedSink(Vec<SendPayload>);
    impl SendSink for ConfirmedSink {
        fn send(&mut self, payload: &SendPayload) -> Result<SendDisposition, String> {
            self.0.push(payload.clone());
            Ok(SendDisposition::Confirmed { message_id: 42 })
        }
        fn upload_image(
            &mut self,
            png: Vec<u8>,
        ) -> Result<caligo_model::capability::ImageUpload, caligo_model::capability::ImageUploadError> {
            Ok(caligo_model::capability::ImageUpload {
                upload_id: "caligo-upload:10001:0123456789abcdef0123456789abcdef".into(),
                size: png.len() as u32,
                sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
                width: 1,
                height: 1,
                format: caligo_model::image::ImageFormat::Png,
                created_at_unix_ms: 1,
                expires_at_unix_ms: 2,
            })
        }
        fn delete_image_upload(&mut self, _upload_id: &str) -> Result<(), String> { Ok(()) }
        fn upload_video(
            &mut self,
            mp4: Vec<u8>,
        ) -> Result<caligo_model::capability::VideoUpload, caligo_model::capability::VideoUploadError> {
            if !caligo_model::video::validate_mp4(&mp4) {
                return Err(caligo_model::capability::VideoUploadError::Invalid);
            }
            Ok(test_video_upload())
        }
        fn resolve_video_upload(
            &mut self,
            upload_id: &str,
        ) -> Result<caligo_model::capability::VideoSendResource, String> {
            if upload_id != TEST_VIDEO_UPLOAD_ID {
                return Err("视频上传资源不存在或已失效".into());
            }
            Ok(caligo_model::capability::VideoSendResource {
                info: test_video_upload(),
                video_path: "C:/spool/video.mp4".into(),
                thumb_path: "C:/spool/video.png".into(),
                thumb_sha256: "b".repeat(64),
                thumb_size: 70,
            })
        }
        fn delete_video_upload(&mut self, _upload_id: &str) -> Result<(), String> { Ok(()) }
        fn send_video(
            &mut self,
            _target: SendTarget,
            _resource: caligo_model::capability::VideoSendResource,
        ) -> Result<SendDisposition, String> {
            Ok(SendDisposition::Confirmed { message_id: 42 })
        }
        fn upload_file(
            &mut self,
            name: String,
            bytes: Vec<u8>,
        ) -> Result<caligo_model::capability::FileUpload, caligo_model::capability::FileUploadError> {
            if !caligo_model::file::validate_upload(&name, &bytes) {
                return Err(caligo_model::capability::FileUploadError::Invalid);
            }
            Ok(test_file_upload(name, bytes.len() as u32))
        }
        fn resolve_file_upload(
            &mut self,
            upload_id: &str,
        ) -> Result<caligo_model::capability::FileSendResource, String> {
            if upload_id != TEST_FILE_UPLOAD_ID {
                return Err("文件上传资源不存在或已失效".into());
            }
            Ok(caligo_model::capability::FileSendResource {
                info: test_file_upload("probe.txt".into(), 5),
                file_path: "C:/spool/file.bin".into(),
            })
        }
        fn delete_file_upload(&mut self, _upload_id: &str) -> Result<(), String> { Ok(()) }
        fn send_file(
            &mut self,
            _target: SendTarget,
            _resource: caligo_model::capability::FileSendResource,
        ) -> Result<SendDisposition, String> {
            Ok(SendDisposition::Confirmed { message_id: 42 })
        }
    }
    fn test_file_upload(name: String, size: u32) -> caligo_model::capability::FileUpload {
        caligo_model::capability::FileUpload {
            upload_id: TEST_FILE_UPLOAD_ID.into(),
            name,
            size,
            sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824".into(),
            created_at_unix_ms: 1,
            expires_at_unix_ms: 2,
        }
    }
    fn test_video_upload() -> caligo_model::capability::VideoUpload {
        caligo_model::capability::VideoUpload {
            upload_id: TEST_VIDEO_UPLOAD_ID.into(),
            size: 41,
            sha256: "a".repeat(64),
            width: 320,
            height: 240,
            duration_ms: 2000,
            created_at_unix_ms: 1,
            expires_at_unix_ms: 2,
        }
    }

    struct FakeQueries;
    impl QueryBackend for FakeQueries {
        fn query_host(&self, query: HostQuery, _: Duration) -> QueryOutcome {
            QueryOutcome::Success(match query {
                HostQuery::LoginInfo => QueryData::LoginInfo(caligo_model::capability::LoginInfo {
                    user_id: "1694717255".into(),
                    nickname: "caligo".into(),
                    online: true,
                }),
                HostQuery::SelfProfile => QueryData::SelfProfile(caligo_model::capability::LoginInfo {
                    user_id: "10001".into(), nickname: "refreshed synthetic self".into(), online: true,
                }),
                HostQuery::FriendList => QueryData::FriendList(vec![]),
                HostQuery::GroupList => QueryData::GroupList(vec![]),
                HostQuery::GroupMembers {group_id,..} => QueryData::GroupMembers(caligo_model::capability::GroupMembers {group_id,members:vec![caligo_model::capability::GroupMember {
                    user_id:"8".into(),nickname:"member".into(),card:"card".into(),sex:caligo_model::capability::MemberSex::Unknown,
                    age:0,level:"0".into(),qq_level:0,join_time:"0".into(),last_sent_time:"0".into(),
                    role:caligo_model::capability::MemberRole::Member,title:"".into(),is_robot:false,shut_up_timestamp:0,
                }]}),
                HostQuery::GroupMemberUid { group_id, user_id } => QueryData::GroupMemberUid(caligo_model::capability::GroupMemberUid {
                    group_id, user_id, uid: "u_member".into(), name: "member".into(),
                }),
                HostQuery::GroupInfo { group_id } => QueryData::GroupInfo(GroupInfo {
                    group_id,
                    group_name: "Lab group".into(),
                    member_count: 3,
                    max_member_count: 50,
                }),
                HostQuery::VoiceDownload { peer_uid, message_id, element_id } => {
                    QueryData::VoiceDownload(VoiceDownload {
                        info: VoiceInfo { peer_uid, message_id, element_id, ..FakeStore.voice_info("caligo-voice:10001:42").unwrap() },
                        silk_hex: "02232153494c4b5f5633".into(),
                    })
                }
                HostQuery::ExactVoiceDownload { .. } => return QueryOutcome::Unsupported,
                HostQuery::ImageDownload { .. } => QueryData::ImageDownload(caligo_model::capability::ImageDownload {
                    info:FakeStore.image_info("caligo-image:10001:42").unwrap(),
                    image_hex:"89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63105432fe0f000214016604e0de7f0000000049454e44ae426082".into(),
                }),
                HostQuery::ForwardMessages { root_message_id, parent_message_id, .. } => {
                    assert_eq!(root_message_id, "9009");
                    assert_eq!(parent_message_id, "9009");
                    QueryData::ForwardMessages(vec![ForwardMessageRecord {
                        message: caligo_model::wrapper_message::WrapperMessage {
                            msg_id: "9009".into(), msg_seq: "1".into(), msg_random: "2".into(),
                            msg_time: "1791621806".into(), client_seq: None, guild_id: "".into(),
                            chat_type: 2, msg_type: 2, sub_msg_type: 0, peer_uid: "30003".into(),
                            peer_uin: "30003".into(), sender_uid: "u_member".into(),
                            sender_uin: "20002".into(), send_status: None,
                            elements: vec![caligo_model::wrapper_message::WrapperElement {
                                element_type: 1, text_element: Some(caligo_model::wrapper_message::WrapperText {
                                    content: "hello".into(), at_type: 0, at_uid: "".into(),
                                    at_nt_uid: "".into(), at_tiny_id: "".into(),
                                }), voice: None, image: None, video: None, file: None,
                                reply: None, face: None, ark: None, markdown: None,
                                multi_forward: None,
                            }],
                        },
                        sender_nickname: "Member".into(),
                    }])
                }
                _ => panic!("unexpected public query"),
            })
        }
    }

    #[test]
    fn every_registered_action_reaches_its_normal_handler() {
        for entry in ACTION_REGISTRY {
            let mut sink = ConfirmedSink::default();
            let params = match entry.input_schema {
                ActionInputSchema::GroupMessage | ActionInputSchema::Message => {
                    serde_json::json!({"group_id":7,"message":"hello"})
                }
                ActionInputSchema::PrivateMessage => {
                    serde_json::json!({"user_id":8,"message":"hello"})
                }
                ActionInputSchema::MessageId => serde_json::json!({"message_id":42}),
                ActionInputSchema::ForwardMessage => serde_json::json!({"message_id":43}),
                ActionInputSchema::Record => serde_json::json!({"file":"caligo-voice:10001:42"}),
                ActionInputSchema::Image => serde_json::json!({"file":"caligo-image:10001:42"}),
                ActionInputSchema::ImageUpload => serde_json::json!({"file":"base64://iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg=="}),
                ActionInputSchema::ImageUploadId => serde_json::json!({"upload_id":"caligo-upload:10001:0123456789abcdef0123456789abcdef"}),
                ActionInputSchema::VideoUpload => serde_json::json!({"file": format!("base64://{TEST_MP4_BASE64}")}),
                ActionInputSchema::VideoUploadId => serde_json::json!({"upload_id": TEST_VIDEO_UPLOAD_ID}),
                ActionInputSchema::FileUpload => serde_json::json!({"file": format!("base64://{TEST_FILE_BASE64}"), "name": "probe.txt"}),
                ActionInputSchema::FileUploadId => serde_json::json!({"upload_id": TEST_FILE_UPLOAD_ID}),
                ActionInputSchema::GroupInfo | ActionInputSchema::GroupMemberList => serde_json::json!({"group_id":7,"no_cache":true}),
                ActionInputSchema::GroupMemberInfo => serde_json::json!({"group_id":7,"user_id":8}),
                ActionInputSchema::Empty => serde_json::json!({}),
            };
            let echo = serde_json::json!([entry.name, {"seq":1}]);
            let response = handle_action_with_queries(
                entry.name,
                &params,
                echo.clone(),
                &mut sink,
                &FakeStore,
                &FakeQueries,
            );
            assert_eq!(response.status, "ok", "{}: {response:?}", entry.name);
            assert_eq!(response.retcode, 0, "{}", entry.name);
            assert_eq!(response.echo, echo);
            match entry.handler {
                ActionHandlerKind::Send { target, .. } => {
                    let target = match target {
                        SendTargetKind::Group | SendTargetKind::Inferred => {
                            SendTarget::Group { group_id: 7 }
                        }
                        SendTargetKind::Private => SendTarget::Private { user_id: 8 },
                    };
                    assert_eq!(
                        sink.0,
                        [SendPayload {
                            target,
                            text: "hello".into()
                        }]
                    );
                    assert_eq!(response.data, serde_json::json!({"message_id":42}));
                }
                ActionHandlerKind::GetMessage => {
                    assert_eq!(response.data["message_id"], 42);
                    assert_eq!(response.data["real_id"], 398263);
                }
                ActionHandlerKind::GetForwardMsg => {
                    assert_eq!(response.data["messages"][0]["type"], "node");
                    assert_eq!(response.data["messages"][0]["data"]["user_id"], 20002);
                    assert_eq!(response.data["messages"][0]["data"]["nickname"], "Member");
                    assert_eq!(response.data["messages"][0]["data"]["content"][0]["data"]["text"], "hello");
                }
                ActionHandlerKind::GetImage => { assert_eq!(response.data["file_name"],"image.png"); },
                ActionHandlerKind::UploadImage => {
                    assert_eq!(response.data["upload_id"], "caligo-upload:10001:0123456789abcdef0123456789abcdef");
                }
                ActionHandlerKind::DeleteImageUpload => assert_eq!(response.data, serde_json::json!({})),
                ActionHandlerKind::UploadVideo => {
                    assert_eq!(response.data["upload_id"], TEST_VIDEO_UPLOAD_ID);
                    assert_eq!(response.data["size"], 41);
                    assert_eq!(response.data["width"], 320);
                    assert_eq!(response.data["height"], 240);
                    assert_eq!(response.data["duration_ms"], 2000);
                }
                ActionHandlerKind::DeleteVideoUpload => assert_eq!(response.data, serde_json::json!({})),
                ActionHandlerKind::UploadFile => {
                    assert_eq!(response.data["upload_id"], TEST_FILE_UPLOAD_ID);
                    assert_eq!(response.data["name"], "probe.txt");
                    assert_eq!(response.data["size"], 5);
                }
                ActionHandlerKind::DeleteFileUpload => assert_eq!(response.data, serde_json::json!({})),
                ActionHandlerKind::GetRecord => {
                    assert_eq!(response.data["base64"], "AiMhU0lMS19WMw==");
                }
                ActionHandlerKind::GetLoginInfo => assert_eq!(
                    response.data,
                    serde_json::json!({"user_id":1694717255u64,"nickname":"caligo"})
                ),
                ActionHandlerKind::GetGroupMemberInfo => assert_eq!(response.data["user_id"],8),
                ActionHandlerKind::GetGroupMemberList => assert_eq!(response.data[0]["user_id"],8),
                ActionHandlerKind::GetFriendList | ActionHandlerKind::GetGroupList => {
                    assert_eq!(response.data, serde_json::json!([]))
                }
                ActionHandlerKind::GetGroupInfo => assert_eq!(
                    response.data,
                    serde_json::json!({
                        "group_id":7,"group_name":"Lab group","member_count":3,"max_member_count":50
                    })
                ),
                ActionHandlerKind::GetStatus => assert_eq!(
                    response.data,
                    serde_json::json!({"online":false,"good":false})
                ),
                ActionHandlerKind::GetVersionInfo => {
                    assert_eq!(response.data["app_name"], "Caligo");
                    assert_eq!(response.data["protocol_version"], "v11");
                }
            }
            if entry.permission == ActionPermission::Read {
                assert!(sink.0.is_empty());
            }
            if entry.handler == ActionHandlerKind::GetRecord {
                for format in ["wav", "ogg"] {
                    let response = handle_action_with_queries(
                        entry.name,
                        &serde_json::json!({"file":"caligo-voice:10001:42","out_format":format}),
                        echo.clone(),
                        &mut sink,
                        &FakeStore,
                        &FakeQueries,
                    );
                    assert_eq!(response.retcode, RET_UNSUPPORTED);
                    assert!(response.data.is_null());
                }
            }
        }
    }

    struct RichStore;
    impl StoreReader for RichStore {
        fn get_msg(&self, _: i32) -> Option<StoredMessageView> {
            None
        }
        fn login_info(&self) -> Option<(u64, String)> {
            Some((10001, "caligo".into()))
        }
        fn online_status(&self) -> Option<bool> {
            Some(true)
        }
        fn forward_reference(
            &self,
            message_id: i32,
        ) -> Option<caligo_model::onebot_traits::ForwardReference> {
            let group = |native_id: &str, time: i64| {
                caligo_model::onebot_traits::ForwardReference {
                    native_id: native_id.into(),
                    peer_chat_type: 2,
                    peer_uin: "30003".into(),
                    peer_uid: "30003".into(),
                    native_time: time,
                }
            };
            match message_id {
                11 => Some(group("9001", 100)),
                12 => Some(group("9002", 200)),
                13 => Some(group("9003", 300)),
                21 => Some(caligo_model::onebot_traits::ForwardReference {
                    native_id: "9101".into(),
                    peer_chat_type: 1,
                    peer_uin: "20002".into(),
                    peer_uid: "u_peer".into(),
                    native_time: 100,
                }),
                _ => None,
            }
        }
        fn forward_reference_by_res_id(
            &self,
            _: &str,
        ) -> Option<caligo_model::onebot_traits::ForwardReference> {
            None
        }
        fn reply_reference(&self, message_id: i32) -> Option<caligo_model::onebot_traits::ReplyReference> {
            (message_id == 42).then(|| caligo_model::onebot_traits::ReplyReference {
                replay_msg_id: "9007199254740993".into(),
                replay_msg_seq: "7".into(),
                sender_uin: "20002".into(),
                reply_msg_client_seq: None,
                peer_chat_type: 2,
                peer_uid: "30003".into(),
                peer_uin: "30003".into(),
            })
        }
    }

    #[derive(Default)]
    struct RichSink {
        rich: Vec<Vec<SendSegment>>,
    }
    impl SendSink for RichSink {
        fn send(&mut self, _: &SendPayload) -> Result<SendDisposition, String> {
            panic!("plain text must not be used for rich segments")
        }
        fn send_rich(
            &mut self,
            _: SendTarget,
            segments: Vec<SendSegment>,
        ) -> Result<SendDisposition, String> {
            self.rich.push(segments);
            Ok(SendDisposition::Confirmed { message_id: 7 })
        }
    }

    #[test]
    fn group_reply_and_mention_are_ordered_resolved_and_explicitly_rejected() {
        let mut sink = RichSink::default();
        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[
                {"type":"reply","data":{"id":42}},
                {"type":"at","data":{"qq":"20002"}},
                {"type":"text","data":{"text":" hi"}}
            ]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, 0, "{response:?}");
        assert_eq!(sink.rich.len(), 1);
        assert_eq!(sink.rich[0].len(), 3);
        assert_eq!(
            sink.rich[0][0],
            SendSegment::Reply {
                target: caligo_model::onebot_traits::ReplyReference {
                    replay_msg_id: "9007199254740993".into(),
                    replay_msg_seq: "7".into(),
                    sender_uin: "20002".into(),
                    reply_msg_client_seq: None,
                    peer_chat_type: 2,
                    peer_uid: "30003".into(),
                    peer_uin: "30003".into(),
                }
            }
        );
        assert_eq!(
            sink.rich[0][1],
            SendSegment::Mention { qq: "20002".into(), uid: "u_member".into(), name: "member".into() }
        );
        assert_eq!(sink.rich[0][2], SendSegment::Text { text: " hi".into() });

        let mut sink = RichSink::default();
        let response = handle_action_with_queries(
            "send_private_msg",
            &serde_json::json!({"user_id":20002,"message":[{"type":"at","data":{"qq":"20002"}}]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, RET_UNSUPPORTED);
        assert!(sink.rich.is_empty());

        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[{"type":"reply","data":{"id":99}}]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, RET_BAD_PARAMS);
        assert!(sink.rich.is_empty());

        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[{"type":"face","data":{"id":1}}]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, 0, "{response:?}");
        assert_eq!(sink.rich.last().unwrap(), &vec![SendSegment::Face { id: 1 }]);
    }

    #[test]
    fn face_json_markdown_are_bounded_and_explicitly_rejected() {
        let send = |message: Value| {
            let mut sink = RichSink::default();
            let response = handle_action_with_queries(
                "send_group_msg",
                &serde_json::json!({"group_id":30003,"message":message}),
                Value::Null,
                &mut sink,
                &RichStore,
                &FakeQueries,
            );
            (response, sink.rich)
        };

        for id in [0u32, 1, 14, 255, caligo_model::onebot_traits::MAX_FACE_INDEX] {
            let (response, rich) = send(serde_json::json!([{"type":"face","data":{"id":id}}]));
            assert_eq!(response.retcode, 0, "face {id}: {response:?}");
            assert_eq!(rich, vec![vec![SendSegment::Face { id }]]);
        }
        let (response, rich) = send(serde_json::json!([
            {"type":"text","data":{"text":"a"}},
            {"type":"face","data":{"id":"2"}},
            {"type":"text","data":{"text":"b"}}
        ]));
        assert_eq!(response.retcode, 0);
        assert_eq!(rich, vec![vec![
            SendSegment::Text { text: "a".into() },
            SendSegment::Face { id: 2 },
            SendSegment::Text { text: "b".into() },
        ]]);

        for data in [
            r#"{"app":"com.tencent.miniapp_01"}"#.to_string(),
            r#"{"app":"com.tencent.structmsg","prompt":"[x]"}"#.to_string(),
            r#"{"app":"a","config":{}}"#.to_string(),
            r#"{"app":"b","meta":{}}"#.to_string(),
            r#"{"app":"c","ver":"1.0.0.0"}"#.to_string(),
        ] {
            let (response, rich) = send(serde_json::json!([{"type":"json","data":{"data":data}}]));
            assert_eq!(response.retcode, 0, "{response:?}");
            assert_eq!(rich, vec![vec![SendSegment::Json { data }]]);
        }

        for content in ["# title", "**bold**", "a\nb", "| a | b |", "```rust\nx\n```"] {
            let (response, rich) =
                send(serde_json::json!([{"type":"markdown","data":{"content":content}}]));
            assert_eq!(response.retcode, 0, "{response:?}");
            assert_eq!(rich, vec![vec![SendSegment::Markdown { content: content.into() }]]);
        }

        for bad in [
            serde_json::json!([{"type":"face","data":{"id":-1}}]),
            serde_json::json!([{"type":"face","data":{"id":2147483648u32}}]),
            serde_json::json!([{"type":"face","data":{"id":"1x"}}]),
            serde_json::json!([{"type":"face","data":{}}]),
            serde_json::json!([{"type":"json","data":{"data":{}}}]),
            serde_json::json!([{"type":"json","data":{"data":"not json"}}]),
            serde_json::json!([{"type":"json","data":{"data":""}}]),
            serde_json::json!([{"type":"json","data":{"data":"[]"}}]),
            serde_json::json!([{"type":"json","data":{"data":format!("{{\"x\":\"{}\"}}", "z".repeat(48*1024))}}]),
            serde_json::json!([{"type":"markdown","data":{"content":""}}]),
            serde_json::json!([{"type":"markdown","data":{"content":1}}]),
            serde_json::json!([{"type":"markdown","data":{"content":"z".repeat(48*1024+1)}}]),
            serde_json::json!([
                {"type":"json","data":{"data":"{\"app\":\"x\"}"}},
                {"type":"text","data":{"text":"tail"}}
            ]),
            serde_json::json!([
                {"type":"markdown","data":{"content":"# x"}},
                {"type":"face","data":{"id":1}}
            ]),
        ] {
            let (response, rich) = send(bad.clone());
            assert_eq!(response.retcode, RET_BAD_PARAMS, "{bad}: {response:?}");
            assert!(rich.is_empty(), "{bad} must not reach the sink");
        }

        struct UnsupportedRich;
        impl SendSink for UnsupportedRich {
            fn send(&mut self, _: &SendPayload) -> Result<SendDisposition, String> {
                panic!("rich segments must not fall back to plain text")
            }
            fn send_rich(&mut self, _: SendTarget, _: Vec<SendSegment>) -> Result<SendDisposition, String> {
                Ok(SendDisposition::Unsupported { reason: "not advertised".into() })
            }
        }
        for message in [
            serde_json::json!([{"type":"face","data":{"id":1}}]),
            serde_json::json!([{"type":"json","data":{"data":"{\"app\":\"x\"}"}}]),
            serde_json::json!([{"type":"markdown","data":{"content":"# x"}}]),
        ] {
            let mut sink = UnsupportedRich;
            let response = handle_action_with_queries(
                "send_private_msg",
                &serde_json::json!({"user_id":20002,"message":message}),
                Value::Null,
                &mut sink,
                &RichStore,
                &FakeQueries,
            );
            assert_eq!(response.retcode, RET_UNSUPPORTED, "{response:?}");
        }

        struct UnknownRich;
        impl SendSink for UnknownRich {
            fn send(&mut self, _: &SendPayload) -> Result<SendDisposition, String> {
                panic!("rich segments must not fall back to plain text")
            }
            fn send_rich(&mut self, _: SendTarget, _: Vec<SendSegment>) -> Result<SendDisposition, String> {
                Ok(SendDisposition::DeliveryUnknown { reason: "receipt deadline elapsed".into() })
            }
        }
        for message in [
            serde_json::json!([{"type":"face","data":{"id":1}}]),
            serde_json::json!([{"type":"json","data":{"data":"{\"app\":\"x\"}"}}]),
            serde_json::json!([{"type":"markdown","data":{"content":"# x"}}]),
        ] {
            let mut sink = UnknownRich;
            let response = handle_action_with_queries(
                "send_group_msg",
                &serde_json::json!({"group_id":30003,"message":message}),
                Value::Null,
                &mut sink,
                &RichStore,
                &FakeQueries,
            );
            assert_eq!(response.retcode, RET_NOT_CONFIRMED, "{response:?}");
        }
    }

    struct ForwardStore;
    impl StoreReader for ForwardStore {
        fn get_msg(&self, id: i32) -> Option<StoredMessageView> {
            match id {
                1 | 3 => Some(StoredMessageView {
                    message_id: id,
                    message_type: "group".into(),
                    real_id: id,
                    sender: serde_json::json!({"user_id": 10001}),
                    message: serde_json::json!([{"type":"forward","data":{"id":"res-1"}}]),
                    time: 10,
                }),
                2 => Some(StoredMessageView {
                    message_id: 2,
                    message_type: "group".into(),
                    real_id: 2,
                    sender: serde_json::json!({"user_id": 20002}),
                    message: serde_json::json!([{"type":"text","data":{"text":"not forward"}}]),
                    time: 11,
                }),
                _ => None,
            }
        }
        fn login_info(&self) -> Option<(u64, String)> {
            Some((10001, "caligo".into()))
        }
        fn online_status(&self) -> Option<bool> {
            Some(true)
        }
        fn forward_reference(&self, message_id: i32) -> Option<caligo_model::onebot_traits::ForwardReference> {
            (message_id == 1 || message_id == 3).then(|| caligo_model::onebot_traits::ForwardReference {
                native_id: "9001".into(),
                peer_chat_type: 2,
                peer_uin: "30003".into(),
                peer_uid: "30003".into(),
                native_time: 10,
            })
        }
        fn forward_reference_by_res_id(&self, res_id: &str) -> Option<caligo_model::onebot_traits::ForwardReference> {
            (res_id == "res-1").then(|| self.forward_reference(1)).flatten()
        }
    }

    struct ForwardQueries {
        calls: std::cell::RefCell<Vec<HostQuery>>,
        outcome: Option<QueryOutcome>,
    }
    impl QueryBackend for ForwardQueries {
        fn query_host(&self, query: HostQuery, _: Duration) -> QueryOutcome {
            self.calls.borrow_mut().push(query.clone());
            if let Some(outcome) = self.outcome.clone() {
                return outcome;
            }
            let HostQuery::ForwardMessages {
                chat_type,
                peer_uid,
                root_message_id,
                parent_message_id,
            } = query
            else {
                panic!("unexpected query {query:?}");
            };
            assert_eq!(chat_type, 2);
            assert_eq!(peer_uid, "30003");
            assert_eq!(root_message_id, "9001");
            let text = |id: &str, user: &str, content: &str| {
                caligo_model::wrapper_message::WrapperMessage {
                    msg_id: id.into(), msg_seq: "1".into(), msg_random: "2".into(),
                    msg_time: "10".into(), client_seq: None, guild_id: "".into(),
                    chat_type: 2, msg_type: 2, sub_msg_type: 0,
                    peer_uid: "30003".into(), peer_uin: "30003".into(),
                    sender_uid: format!("u_{user}"), sender_uin: user.into(),
                    send_status: None,
                    elements: vec![caligo_model::wrapper_message::WrapperElement {
                        element_type: 1,
                        text_element: Some(caligo_model::wrapper_message::WrapperText {
                            content: content.into(), at_type: 0, at_uid: "".into(),
                            at_nt_uid: "".into(), at_tiny_id: "".into(),
                        }),
                        voice: None, image: None, video: None, file: None,
                        reply: None, face: None, ark: None, markdown: None,
                        multi_forward: None,
                    }],
                }
            };
            let records = if parent_message_id == "9001" {
                vec![
                    ForwardMessageRecord {
                        message: text("9001", "20002", "hello"),
                        sender_nickname: "Member".into(),
                    },
                    ForwardMessageRecord {
                        message: caligo_model::wrapper_message::WrapperMessage {
                            msg_id: "9002".into(), msg_seq: "1".into(), msg_random: "2".into(),
                            msg_time: "11".into(), client_seq: None, guild_id: "".into(),
                            chat_type: 2, msg_type: 2, sub_msg_type: 0,
                            peer_uid: "30003".into(), peer_uin: "30003".into(),
                            sender_uid: "u_second".into(), sender_uin: "20003".into(),
                            send_status: None,
                            elements: vec![
                                caligo_model::wrapper_message::WrapperElement {
                                    element_type: 6,
                                    text_element: None, voice: None, image: None,
                                    video: None, file: None, reply: None,
                                    face: Some(caligo_model::wrapper_message::WrapperFace {
                                        face_index: 14, face_type: 1,
                                    }),
                                    ark: None, markdown: None, multi_forward: None,
                                },
                                caligo_model::wrapper_message::WrapperElement {
                                    element_type: 16,
                                    text_element: None, voice: None, image: None,
                                    video: None, file: None, reply: None, face: None,
                                    ark: None, markdown: None,
                                    multi_forward: Some(caligo_model::wrapper_message::WrapperMultiForward {
                                        res_id: "res-2".into(), file_name: "f".into(),
                                        xml_content: "".into(),
                                    }),
                                },
                            ],
                        },
                        sender_nickname: "Second".into(),
                    },
                ]
            } else if parent_message_id == "9002" {
                vec![ForwardMessageRecord {
                    message: text("9003", "20004", "nested"),
                    sender_nickname: "Nested".into(),
                }]
            } else {
                panic!("unexpected parent {parent_message_id}");
            };
            QueryOutcome::Success(QueryData::ForwardMessages(records))
        }
    }

    #[test]
    fn get_forward_msg_expands_ordered_nodes_and_nested_cards() {
        let queries = ForwardQueries {
            calls: std::cell::RefCell::new(vec![]),
            outcome: None,
        };
        let response = handle_action_with_queries(
            "get_forward_msg",
            &serde_json::json!({"message_id": 1}),
            serde_json::json!("echo"),
            &mut ConfirmedSink::default(),
            &ForwardStore,
            &queries,
        );
        assert_eq!(response.status, "ok", "{response:?}");
        assert_eq!(response.echo, serde_json::json!("echo"));
        assert_eq!(
            response.data,
            serde_json::json!({"messages": [
                {"type":"node","data":{"user_id":20002,"nickname":"Member","content":[
                    {"type":"text","data":{"text":"hello"}}
                ]}},
                {"type":"node","data":{"user_id":20003,"nickname":"Second","content":[
                    {"type":"face","data":{"id":"14"}},
                    {"type":"forward","data":{"id":"res-2","content":[
                        {"type":"node","data":{"user_id":20004,"nickname":"Nested","content":[
                            {"type":"text","data":{"text":"nested"}}
                        ]}}
                    ]}}
                ]}}
            ]})
        );
        let calls = queries.calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], HostQuery::ForwardMessages {
            chat_type: 2, peer_uid: "30003".into(),
            root_message_id: "9001".into(), parent_message_id: "9001".into(),
        });
        assert_eq!(calls[1], HostQuery::ForwardMessages {
            chat_type: 2, peer_uid: "30003".into(),
            root_message_id: "9001".into(), parent_message_id: "9002".into(),
        });

        let queries = ForwardQueries {
            calls: std::cell::RefCell::new(vec![]),
            outcome: None,
        };
        let response = handle_action_with_queries(
            "get_forward_msg",
            &serde_json::json!({"id": "res-1"}),
            Value::Null,
            &mut ConfirmedSink::default(),
            &ForwardStore,
            &queries,
        );
        assert_eq!(response.status, "ok", "{response:?}");
        assert_eq!(response.data["messages"].as_array().unwrap().len(), 2);
        assert_eq!(queries.calls.borrow().len(), 2);
    }

    #[test]
    fn get_forward_msg_rejects_invalid_targets_and_maps_host_failures() {
        let queries = ForwardQueries {
            calls: std::cell::RefCell::new(vec![]),
            outcome: None,
        };
        for (params, retcode) in [
            (serde_json::json!({}), RET_BAD_PARAMS),
            (serde_json::json!({"message_id": 1, "id": "res-1"}), RET_BAD_PARAMS),
            (serde_json::json!({"message_id": "0"}), RET_BAD_PARAMS),
            (serde_json::json!({"message_id": 2}), RET_BAD_REQUEST),
            (serde_json::json!({"message_id": 99}), RET_BAD_REQUEST),
            (serde_json::json!({"id": "unknown-res"}), RET_BAD_REQUEST),
            (serde_json::json!({"id": " "}), RET_BAD_PARAMS),
        ] {
            let response = handle_action_with_queries(
                "get_forward_msg", &params, Value::Null, &mut ConfirmedSink::default(),
                &ForwardStore, &queries,
            );
            assert_eq!(response.retcode, retcode, "{params}: {response:?}");
        }
        assert!(queries.calls.borrow().is_empty());

        for (outcome, retcode) in [
            (QueryOutcome::Unsupported, RET_UNSUPPORTED),
            (QueryOutcome::NotReady, RET_NOT_READY),
            (QueryOutcome::PermissionDenied, RET_PERMISSION_DENIED),
            (QueryOutcome::Rejected { code: 404, reason: "forward message unavailable".into() }, RET_BAD_REQUEST),
            (QueryOutcome::Rejected { code: 422, reason: "forward contains unsupported element".into() }, RET_UNSUPPORTED),
            (QueryOutcome::Timeout, RET_NOT_CONFIRMED),
            (QueryOutcome::Disconnected, RET_NOT_CONFIRMED),
            (QueryOutcome::InvalidResponse, RET_BAD_REQUEST),
        ] {
            let queries = ForwardQueries {
                calls: std::cell::RefCell::new(vec![]),
                outcome: Some(outcome.clone()),
            };
            let response = handle_action_with_queries(
                "get_forward_msg",
                &serde_json::json!({"message_id": 1}),
                Value::Null,
                &mut ConfirmedSink::default(),
                &ForwardStore,
                &queries,
            );
            assert_eq!(response.retcode, retcode, "{outcome:?}: {response:?}");
            assert_eq!(queries.calls.borrow().len(), 1);
        }
    }

    #[test]
    fn node_segments_resolve_persisted_messages_in_order() {
        let mut sink = RichSink::default();
        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[
                {"type":"node","data":{"id":11}},
                {"type":"node","data":{"id":"12"}},
                {"type":"node","data":{"id":13}}
            ]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, 0, "{response:?}");
        assert_eq!(
            sink.rich,
            vec![vec![SendSegment::Forward {
                nodes: vec![
                    caligo_model::onebot_traits::ForwardNode::Existing { native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into() },
                    caligo_model::onebot_traits::ForwardNode::Existing { native_id: "9002".into(), chat_type: 2, peer_uid: "30003".into() },
                    caligo_model::onebot_traits::ForwardNode::Existing { native_id: "9003".into(), chat_type: 2, peer_uid: "30003".into() },
                ]
            }]]
        );

        let mut sink = RichSink::default();
        let response = handle_action_with_queries(
            "send_private_msg",
            &serde_json::json!({"user_id":20002,"message":[
                {"type":"node","data":{"id":21}}
            ]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, 0, "{response:?}");
        assert_eq!(
            sink.rich,
            vec![vec![SendSegment::Forward {
                nodes: vec![caligo_model::onebot_traits::ForwardNode::Existing { native_id: "9101".into(), chat_type: 1, peer_uid: "u_peer".into() }]
            }]]
        );

        let mut sink = RichSink::default();
        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[
                {"type":"node","data":{"content":[{"type":"text","data":{"text":"custom-a"}}]}},
                {"type":"node","data":{"content":"custom-b"}}
            ]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, 0, "{response:?}");
        assert_eq!(
            sink.rich,
            vec![vec![SendSegment::Forward {
                nodes: vec![
                    caligo_model::onebot_traits::ForwardNode::Custom {
                        segments: vec![ForwardCustomSegment::Text { text: "custom-a".into() }],
                        nickname: None,
                    },
                    caligo_model::onebot_traits::ForwardNode::Custom {
                        segments: vec![ForwardCustomSegment::Text { text: "custom-b".into() }],
                        nickname: None,
                    },
                ]
            }]]
        );

        for (content, expected_segments, expected_nickname) in [
            (
                serde_json::json!([
                    {"type":"text","data":{"text":"look "}},
                    {"type":"face","data":{"id":14}}
                ]),
                vec![
                    ForwardCustomSegment::Text { text: "look ".into() },
                    ForwardCustomSegment::Face { id: 14 },
                ],
                None,
            ),
            (
                serde_json::json!([{"type":"json","data":{"data":"{\"app\":\"x\"}"}}]),
                vec![ForwardCustomSegment::Json { data: "{\"app\":\"x\"}".into() }],
                None,
            ),
            (
                serde_json::json!([{"type":"face","data":{"id":"1"}}]),
                vec![ForwardCustomSegment::Face { id: 1 }],
                Some("Card Name".to_string()),
            ),
        ] {
            let data = if expected_nickname.is_some() {
                serde_json::json!({
                    "content": content,
                    "user_id": 10001,
                    "nickname": "Card Name"
                })
            } else {
                serde_json::json!({"content": content})
            };
            let mut sink = RichSink::default();
            let response = handle_action_with_queries(
                "send_group_msg",
                &serde_json::json!({"group_id":30003,"message":[{"type":"node","data":data}]}),
                Value::Null,
                &mut sink,
                &RichStore,
                &FakeQueries,
            );
            assert_eq!(response.retcode, 0, "{response:?}");
            assert_eq!(
                sink.rich,
                vec![vec![SendSegment::Forward {
                    nodes: vec![caligo_model::onebot_traits::ForwardNode::Custom {
                        segments: expected_segments,
                        nickname: expected_nickname,
                    }]
                }]]
            );
        }


        let mut sink = RichSink::default();
        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[
                {"type":"node","data":{"id":11}},
                {"type":"node","data":{"content":"mixed-custom"}}
            ]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, 0, "{response:?}");
        assert_eq!(
            sink.rich,
            vec![vec![SendSegment::Forward {
                nodes: vec![
                    caligo_model::onebot_traits::ForwardNode::Existing {
                        native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into()
                    },
                    caligo_model::onebot_traits::ForwardNode::Custom {
                        segments: vec![ForwardCustomSegment::Text { text: "mixed-custom".into() }],
                        nickname: None,
                    },
                ]
            }]]
        );

        let mut sink = RichSink::default();
        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[{"type":"node","data":{"id":21}}]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, 0, "{response:?}");
        assert_eq!(
            sink.rich,
            vec![vec![SendSegment::Forward {
                nodes: vec![caligo_model::onebot_traits::ForwardNode::Existing {
                    native_id: "9101".into(), chat_type: 1, peer_uid: "u_peer".into()
                }]
            }]]
        );

        for (params, expected) in [
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":[{"type":"image","data":{"file":"base64://x"}}]}}
                ]}),
                RET_UNSUPPORTED,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":[{"type":"markdown","data":{"content":"# x"}}]}}
                ]}),
                RET_UNSUPPORTED,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":[{"type":"at","data":{"qq":"1"}}]}}
                ]}),
                RET_UNSUPPORTED,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":[{"type":"text","data":{"text":"x"}},{"type":"json","data":{"data":"{\"app\":\"x\"}"}}]}}
                ]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":"x","user_id":20002}}
                ]}),
                RET_UNSUPPORTED,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":"x","time":123}}
                ]}),
                RET_UNSUPPORTED,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":"x","extra":1}}
                ]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"id":11,"nickname":"x"}}
                ]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":""}}
                ]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"content":"z".repeat(48*1024+1)}}
                ]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"id":11}},
                    {"type":"text","data":{"text":"tail"}}
                ]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"id":99}}
                ]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"id":11}},
                    {"type":"node","data":{"id":11}}
                ]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"group_id":30003,"message":[
                    {"type":"node","data":{"id":13}},
                    {"type":"node","data":{"id":11}}
                ]}),
                RET_BAD_PARAMS,
            ),
        ] {
            let mut sink = RichSink::default();
            let response = handle_action_with_queries(
                "send_group_msg", &params, Value::Null, &mut sink, &RichStore, &FakeQueries,
            );
            assert_eq!(response.retcode, expected, "{params}: {response:?}");
            assert!(sink.rich.is_empty());
        }

        struct UnsupportedForward;
        impl SendSink for UnsupportedForward {
            fn send(&mut self, _: &SendPayload) -> Result<SendDisposition, String> {
                panic!("forward must not fall back to plain text")
            }
            fn send_rich(&mut self, _: SendTarget, _: Vec<SendSegment>) -> Result<SendDisposition, String> {
                Ok(SendDisposition::Unsupported { reason: "forward not advertised".into() })
            }
        }
        let mut sink = UnsupportedForward;
        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[{"type":"node","data":{"id":11}}]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, RET_UNSUPPORTED);

        struct UnknownForward;
        impl SendSink for UnknownForward {
            fn send(&mut self, _: &SendPayload) -> Result<SendDisposition, String> {
                panic!("forward must not fall back to plain text")
            }
            fn send_rich(&mut self, _: SendTarget, _: Vec<SendSegment>) -> Result<SendDisposition, String> {
                Ok(SendDisposition::DeliveryUnknown { reason: "receipt deadline elapsed".into() })
            }
        }
        let mut sink = UnknownForward;
        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[{"type":"node","data":{"id":11}}]}),
            Value::Null,
            &mut sink,
            &RichStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, RET_NOT_CONFIRMED);
    }

    #[test]
    fn reply_to_another_conversation_is_rejected_before_dispatch() {
        struct OtherStore;
        impl StoreReader for OtherStore {
            fn get_msg(&self, _: i32) -> Option<StoredMessageView> { None }
            fn login_info(&self) -> Option<(u64, String)> { None }
            fn online_status(&self) -> Option<bool> { None }
            fn forward_reference_by_res_id(&self, _: &str) -> Option<caligo_model::onebot_traits::ForwardReference> { None }
            fn reply_reference(&self, _: i32) -> Option<caligo_model::onebot_traits::ReplyReference> {
                Some(caligo_model::onebot_traits::ReplyReference {
                    replay_msg_id: "9007199254740993".into(),
                    replay_msg_seq: "7".into(),
                    sender_uin: "20002".into(),
                    reply_msg_client_seq: None,
                    peer_chat_type: 2,
                    peer_uid: "40004".into(),
                    peer_uin: "40004".into(),
                })
            }
        }
        let mut sink = RichSink::default();
        let response = handle_action_with_queries(
            "send_group_msg",
            &serde_json::json!({"group_id":30003,"message":[{"type":"reply","data":{"id":42}}]}),
            Value::Null,
            &mut sink,
            &OtherStore,
            &FakeQueries,
        );
        assert_eq!(response.retcode, RET_BAD_PARAMS);
        assert!(sink.rich.is_empty());
    }

    #[test]
    fn async_aliases_share_payload_and_terminal_results_with_canonical_actions() {
        struct ResultSink {
            result: SendDisposition,
            calls: Vec<SendPayload>,
        }
        impl SendSink for ResultSink {
            fn send(&mut self, payload: &SendPayload) -> Result<SendDisposition, String> {
                self.calls.push(payload.clone());
                Ok(self.result.clone())
            }
        }
        for alias in ACTION_REGISTRY
            .iter()
            .filter(|entry| entry.name != entry.canonical)
        {
            let canonical = resolve_action(alias.canonical).unwrap();
            let ActionHandlerKind::Send {
                target,
                allow_async: true,
            } = alias.handler
            else {
                panic!("unexpected alias: {}", alias.name);
            };
            assert_eq!(
                canonical.handler,
                ActionHandlerKind::Send {
                    target,
                    allow_async: false
                }
            );
            for params in [
                serde_json::json!({"group_id":7,"user_id":8,"message":"hello"}),
                serde_json::json!({"message_type":"private","user_id":8,"message":[{"type":"text","data":{"text":"hello"}}]}),
            ] {
                // Direct sends require their own target; supply it for both cases.
                let mut params = params;
                params["group_id"] = serde_json::json!(7);
                for disposition in [
                    SendDisposition::Confirmed { message_id: 42 },
                    SendDisposition::DeliveryUnknown {
                        reason: "unknown; do not retry".into(),
                    },
                    SendDisposition::Unsupported {
                        reason: "mapping unavailable".into(),
                    },
                    SendDisposition::AcceptedUnconfirmed,
                ] {
                    let mut standard_sink = ResultSink {
                        result: disposition.clone(),
                        calls: vec![],
                    };
                    let mut alias_sink = ResultSink {
                        result: disposition.clone(),
                        calls: vec![],
                    };
                    let echo = serde_json::json!({"alias":alias.name});
                    let standard = handle_action(
                        canonical.name,
                        &params,
                        echo.clone(),
                        &mut standard_sink,
                        &FakeStore,
                    );
                    let asynchronous = handle_action(
                        alias.name,
                        &params,
                        echo.clone(),
                        &mut alias_sink,
                        &FakeStore,
                    );
                    assert_eq!(standard_sink.calls.len(), 1);
                    assert_eq!(standard_sink.calls, alias_sink.calls);
                    assert_eq!(asynchronous.echo, echo);
                    if disposition == SendDisposition::AcceptedUnconfirmed {
                        assert_eq!(standard.retcode, RET_NOT_CONFIRMED);
                        assert_eq!(standard.data, Value::Null);
                        assert_eq!(asynchronous, ActionResponse::async_accepted(echo));
                    } else {
                        assert_eq!(standard, asynchronous);
                    }
                }
            }
        }
    }

    #[test]
    fn registry_permissions_and_serialized_input_schemas_describe_implemented_inputs() {
        let serialized = serde_json::to_value(ACTION_REGISTRY).unwrap();
        for (entry, metadata) in ACTION_REGISTRY.iter().zip(serialized.as_array().unwrap()) {
            let schema = &metadata["input_schema"];
            assert_eq!(schema["type"], "object");
            let expected_schema = match entry.handler {
                ActionHandlerKind::UploadImage => {
                    assert_eq!(entry.permission, ActionPermission::Write);
                    assert_eq!(metadata["permission"], "write");
                    assert_eq!(schema["required"], serde_json::json!(["file"]));
                    assert_eq!(schema["properties"]["file"]["type"], "string");
                    ActionInputSchema::ImageUpload
                }
                ActionHandlerKind::DeleteImageUpload => {
                    assert_eq!(entry.permission, ActionPermission::Write);
                    assert_eq!(metadata["permission"], "write");
                    assert_eq!(schema["required"], serde_json::json!(["upload_id"]));
                    assert_eq!(schema["properties"]["upload_id"]["type"], "string");
                    ActionInputSchema::ImageUploadId
                }
                ActionHandlerKind::UploadVideo => {
                    assert_eq!(entry.permission, ActionPermission::Write);
                    assert_eq!(metadata["permission"], "write");
                    assert_eq!(schema["required"], serde_json::json!(["file"]));
                    assert_eq!(schema["properties"]["file"]["type"], "string");
                    assert_eq!(schema["properties"]["file"]["pattern"], "^base64://");
                    ActionInputSchema::VideoUpload
                }
                ActionHandlerKind::DeleteVideoUpload => {
                    assert_eq!(entry.permission, ActionPermission::Write);
                    assert_eq!(metadata["permission"], "write");
                    assert_eq!(schema["required"], serde_json::json!(["upload_id"]));
                    assert_eq!(schema["properties"]["upload_id"]["type"], "string");
                    assert_eq!(schema["properties"]["upload_id"]["pattern"], "^caligo-video-upload:");
                    ActionInputSchema::VideoUploadId
                }
                ActionHandlerKind::UploadFile => {
                    assert_eq!(entry.permission, ActionPermission::Write);
                    assert_eq!(metadata["permission"], "write");
                    assert_eq!(schema["required"], serde_json::json!(["file", "name"]));
                    assert_eq!(schema["properties"]["file"]["type"], "string");
                    assert_eq!(schema["properties"]["file"]["pattern"], "^base64://");
                    assert_eq!(schema["properties"]["name"]["type"], "string");
                    ActionInputSchema::FileUpload
                }
                ActionHandlerKind::DeleteFileUpload => {
                    assert_eq!(entry.permission, ActionPermission::Write);
                    assert_eq!(metadata["permission"], "write");
                    assert_eq!(schema["required"], serde_json::json!(["upload_id"]));
                    assert_eq!(schema["properties"]["upload_id"]["type"], "string");
                    assert_eq!(schema["properties"]["upload_id"]["pattern"], "^caligo-file-upload:");
                    ActionInputSchema::FileUploadId
                }
                ActionHandlerKind::Send { target, .. } => {
                    assert_eq!(entry.permission, ActionPermission::Write);
                    assert_eq!(metadata["permission"], "write");
                    assert_eq!(
                        schema["properties"]["message"]["anyOf"][0]["type"],
                        "string"
                    );
                    assert_eq!(
                        schema["properties"]["message"]["anyOf"][1]["items"]["properties"]["type"]
                            ["const"],
                        "text"
                    );
                    let key = if target == SendTargetKind::Private {
                        "user_id"
                    } else {
                        "group_id"
                    };
                    assert_eq!(schema["properties"][key]["minimum"], 0);
                    assert_eq!(schema["properties"][key]["maximum"], u64::MAX);
                    match target {
                        SendTargetKind::Group => {
                            assert_eq!(
                                schema["required"],
                                serde_json::json!(["group_id", "message"])
                            );
                            ActionInputSchema::GroupMessage
                        }
                        SendTargetKind::Private => {
                            assert_eq!(
                                schema["required"],
                                serde_json::json!(["user_id", "message"])
                            );
                            ActionInputSchema::PrivateMessage
                        }
                        SendTargetKind::Inferred => {
                            assert_eq!(schema["required"], serde_json::json!(["message"]));
                            assert_eq!(schema["anyOf"].as_array().unwrap().len(), 2);
                            ActionInputSchema::Message
                        }
                    }
                }
                handler => {
                    assert_eq!(entry.permission, ActionPermission::Read);
                    assert_eq!(metadata["permission"], "read");
                    if handler == ActionHandlerKind::GetMessage {
                        assert_eq!(schema["required"], serde_json::json!(["message_id"]));
                        assert_eq!(schema["properties"]["message_id"]["minimum"], i32::MIN);
                        assert_eq!(schema["properties"]["message_id"]["maximum"], i32::MAX);
                        ActionInputSchema::MessageId
                    } else if handler == ActionHandlerKind::GetImage {
                        assert_eq!(schema["oneOf"], serde_json::json!([{"required":["file"]},{"required":["file_id"]}]));
                        ActionInputSchema::Image
                    } else if handler == ActionHandlerKind::GetRecord {
                        assert_eq!(schema["oneOf"], serde_json::json!([{"required":["file"]},{"required":["file_id"]}]));
                        assert_eq!(schema["properties"]["out_format"]["enum"], serde_json::json!(["silk", "wav", "ogg"]));
                        ActionInputSchema::Record
                    } else if matches!(handler,ActionHandlerKind::GetGroupMemberList|ActionHandlerKind::GetGroupMemberInfo) {
                        if handler == ActionHandlerKind::GetGroupMemberList {ActionInputSchema::GroupMemberList} else {ActionInputSchema::GroupMemberInfo}
                    } else if handler == ActionHandlerKind::GetGroupInfo {
                        assert_eq!(schema["required"], serde_json::json!(["group_id"]));
                        assert_eq!(schema["properties"]["group_id"]["minimum"], 1);
                        assert_eq!(schema["properties"]["group_id"]["maximum"], u64::MAX);
                        assert_eq!(schema["properties"]["no_cache"]["type"], "boolean");
                        ActionInputSchema::GroupInfo
                    } else if handler == ActionHandlerKind::GetForwardMsg {
                        assert_eq!(
                            schema["anyOf"],
                            serde_json::json!([{"required":["message_id"]},{"required":["id"]}])
                        );
                        ActionInputSchema::ForwardMessage
                    } else {
                        assert_eq!(schema["properties"], serde_json::json!({}));
                        ActionInputSchema::Empty
                    }
                }
            };
            assert_eq!(entry.input_schema, expected_schema);
        }
    }

    #[test]
    fn async_variant_has_null_data_and_preserves_arbitrary_echo() {
        let mut sink = FakeSink {
            ready: true,
            ..Default::default()
        };
        let (action, params, echo) = parse_action(
            r#"{"action":"send_group_msg_async","params":{"group_id":263402786,"message":"hi"},"echo":{"seq":3}}"#,
        ).unwrap();
        let response = handle_action(&action, &params, echo, &mut sink, &FakeStore);
        assert_eq!(response.status, "async");
        assert_eq!(
            serde_json::to_value(&response).unwrap()["data"],
            Value::Null
        );
        assert_eq!(
            serde_json::to_value(&response).unwrap()["echo"],
            serde_json::json!({"seq":3})
        );
    }

    #[test]
    fn standard_send_does_not_report_queue_acceptance_as_success() {
        let mut sink = FakeSink {
            ready: true,
            ..Default::default()
        };
        let r = handle_action(
            "send_group_msg",
            &serde_json::json!({"group_id":1,"message":"x"}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(r.retcode, RET_NOT_CONFIRMED);
        assert_eq!(r.data, Value::Null);
    }

    #[test]
    fn unsupported_and_unknown_sends_keep_distinct_public_results() {
        struct ResultSink(SendDisposition);
        impl SendSink for ResultSink {
            fn send(&mut self, _: &SendPayload) -> Result<SendDisposition, String> {
                Ok(self.0.clone())
            }
        }
        let payload = serde_json::json!({"group_id":1,"message":"x"});
        let unsupported = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":2,"message":"x"}),
            Value::Null,
            &mut ResultSink(SendDisposition::Unsupported {
                reason: "private mapping unavailable".into(),
            }),
            &FakeStore,
        );
        assert_eq!(unsupported.retcode, RET_UNSUPPORTED);
        assert_eq!(
            unsupported.wording.as_deref(),
            Some("private mapping unavailable")
        );
        assert_eq!(unsupported.data, Value::Null);

        let unknown = handle_action(
            "send_group_msg",
            &payload,
            Value::Null,
            &mut ResultSink(SendDisposition::DeliveryUnknown {
                reason: "receipt deadline elapsed".into(),
            }),
            &FakeStore,
        );
        assert_eq!(unknown.retcode, RET_NOT_CONFIRMED);
        assert_eq!(unknown.wording.as_deref(), Some("receipt deadline elapsed"));
        assert_eq!(unknown.data, Value::Null);
    }

    #[test]
    fn private_user_ids_are_preserved_as_distinct_uins() {
        let mut sink = FakeSink {
            ready: true,
            ..Default::default()
        };
        for user_id in [123, 456] {
            handle_action(
                "send_private_msg_async",
                &serde_json::json!({"user_id":user_id,"message":"hi"}),
                Value::Null,
                &mut sink,
                &FakeStore,
            );
        }
        assert_eq!(sink.last[0].target, SendTarget::Private { user_id: 123 });
        assert_eq!(sink.last[1].target, SendTarget::Private { user_id: 456 });
    }

    #[test]
    fn get_msg_returns_complete_standard_fields_and_int32_id() {
        let response = handle_action(
            "get_msg",
            &serde_json::json!({"message_id":42}),
            Value::Null,
            &mut FakeSink::default(),
            &FakeStore,
        );
        let data = serde_json::to_value(response).unwrap()["data"].clone();
        assert_eq!(data["message_type"], "group");
        assert_eq!(data["real_id"], 398263);
        assert_eq!(data["sender"]["user_id"], 123);
        assert_eq!(data["message"][0]["data"]["text"], "hello");
        let bad = handle_action(
            "get_msg",
            &serde_json::json!({"message_id":i64::MAX}),
            Value::Null,
            &mut FakeSink::default(),
            &FakeStore,
        );
        assert_eq!(bad.retcode, RET_BAD_PARAMS);
    }

    #[test]
    fn login_status_and_version_do_not_invent_missing_runtime_state() {
        struct Unknown;
        impl StoreReader for Unknown {
            fn get_msg(&self, _: i32) -> Option<StoredMessageView> {
                None
            }
            fn login_info(&self) -> Option<(u64, String)> {
                None
            }
            fn online_status(&self) -> Option<bool> {
                None
            }
            fn forward_reference_by_res_id(&self, _: &str) -> Option<caligo_model::onebot_traits::ForwardReference> {
                None
            }
        }
        let mut sink = FakeSink::default();
        assert_eq!(
            handle_action(
                "get_login_info",
                &Value::Null,
                Value::Null,
                &mut sink,
                &Unknown
            )
            .retcode,
            RET_NOT_READY
        );
        assert_eq!(
            handle_action("get_status", &Value::Null, Value::Null, &mut sink, &Unknown).retcode,
            RET_NOT_READY
        );
        let version = serde_json::to_value(handle_action(
            "get_version_info",
            &Value::Null,
            Value::Null,
            &mut sink,
            &Unknown,
        ))
        .unwrap();
        assert!(!version["data"]["app_version"].as_str().unwrap().is_empty());
    }

    struct GroupStore;

    impl StoreReader for GroupStore {
        fn get_msg(&self, _: i32) -> Option<StoredMessageView> {
            None
        }
        fn login_info(&self) -> Option<(u64, String)> {
            None
        }
        fn online_status(&self) -> Option<bool> {
            Some(true)
        }
        fn forward_reference_by_res_id(&self, _: &str) -> Option<caligo_model::onebot_traits::ForwardReference> {
            None
        }
        fn group_peers(&self) -> Vec<String> {
            vec!["1098345913".into(), "1102382705".into()]
        }
    }

    #[test]
    fn directory_queries_do_not_report_learned_peers_as_complete_platform_data() {
        // Preserve the internal index without presenting its partial observations
        // as a group directory, placeholder names/counts, or an empty friend list.
        assert_eq!(GroupStore.group_peers(), ["1098345913", "1102382705"]);
        for store in [&GroupStore as &dyn StoreReader, &FakeStore] {
            for (action, params) in [
                ("get_group_list", Value::Null),
                (
                    "get_group_info",
                    serde_json::json!({"group_id":1102382705u64}),
                ),
                ("get_group_info", serde_json::json!({"group_id":999u64})),
                ("get_friend_list", Value::Null),
            ] {
                assert!(is_supported_action(action));
                assert!(resolve_action(action).is_some());
                let echo = serde_json::json!({"action":action, "request":[1, false]});
                let mut sink = ConfirmedSink::default();
                let response = handle_action(action, &params, echo.clone(), &mut sink, store);
                assert_eq!(response.status, "failed");
                assert_eq!(response.retcode, RET_UNSUPPORTED);
                assert_eq!(response.data, Value::Null);
                assert_eq!(response.echo, echo);
                assert!(sink.0.is_empty());
            }
        }
    }

    #[test]
    fn unsupported_segments_are_rejected_without_text_fallback() {
        for segment in ["forward"] {
            let mut sink = ConfirmedSink::default();
            let params = serde_json::json!({
                "group_id": 7,
                "message": [{"type":segment, "data":{"id":"1"}}]
            });
            let response = handle_action(
                "send_group_msg",
                &params,
                serde_json::json!({"segment":segment}),
                &mut sink,
                &FakeStore,
            );
            assert_eq!(response.retcode, RET_UNSUPPORTED, "{segment}: {response:?}");
            assert!(sink.0.is_empty(), "{segment} must not fall back to text");
        }
    }

    #[test]
    fn get_image_roundtrips_each_format_and_maps_explicit_failures() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use caligo_model::capability::{ImageDownload, ImageInfo};
        use caligo_model::image::ImageFormat;
        struct FormatStore(ImageInfo);
        impl StoreReader for FormatStore {
            fn get_msg(&self, _: i32) -> Option<StoredMessageView> {
                None
            }
            fn login_info(&self) -> Option<(u64, String)> {
                None
            }
            fn online_status(&self) -> Option<bool> {
                None
            }
            fn image_info(&self, file: &str) -> Option<ImageInfo> {
                (file == "caligo-image:10001:42").then(|| self.0.clone())
            }
            fn forward_reference_by_res_id(&self, _: &str) -> Option<caligo_model::onebot_traits::ForwardReference> {
                None
            }
        }
        struct FormatQueries {
            info: ImageInfo,
            bytes: Vec<u8>,
            outcome: Option<QueryOutcome>,
        }
        impl QueryBackend for FormatQueries {
            fn query_host(&self, query: HostQuery, _: Duration) -> QueryOutcome {
                if let Some(outcome) = &self.outcome {
                    return outcome.clone();
                }
                let HostQuery::ImageDownload { format, .. } = query else {
                    panic!("expected image download")
                };
                assert_eq!(format, self.info.format);
                QueryOutcome::Success(QueryData::ImageDownload(ImageDownload {
                    info: self.info.clone(),
                    image_hex: self
                        .bytes
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect(),
                }))
            }
        }
        let cases = [
            (
                ImageFormat::Png,
                1001,
                "png",
                "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==",
            ),
            (
                ImageFormat::Jpeg,
                1000,
                "jpg",
                "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDACgcHiMeGSgjISMtKygwPGRBPDc3PHtYXUlkkYCZlo+AjIqgtObDoKrarYqMyP/L2u71////m8H////6/+b9//j/2wBDASstLTw1PHZBQXb4pYyl+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAT/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFQEBAQAAAAAAAAAAAAAAAAAABAX/xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIRAxEAPwCUAdYf/9k=",
            ),
            (
                ImageFormat::Gif,
                2000,
                "gif",
                "R0lGODdhAQABAIAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==",
            ),
            (
                ImageFormat::Webp,
                1002,
                "webp",
                "UklGRhwAAABXRUJQVlA4TA8AAAAvAAAAAAcQ/Y/+ByKi/wEA",
            ),
        ];
        for (format, pic_type, extension, encoded) in cases {
            let bytes = STANDARD.decode(encoded).unwrap();
            let info = ImageInfo {
                chat_type: 1,
                peer_uid: "u_peer".into(),
                sender_uin: "20002".into(),
                message_id: "100".into(),
                element_id: "200".into(),
                size: bytes.len() as u32,
                md5: "0123456789abcdef0123456789abcdef".into(),
                width: 1,
                height: 1,
                pic_type,
                format,
                file_uuid: None,
            };
            let store = FormatStore(info.clone());
            let queries = FormatQueries {
                info: info.clone(),
                bytes: bytes.clone(),
                outcome: None,
            };
            let response = handle_action_with_queries(
                "get_image",
                &serde_json::json!({"file":"caligo-image:10001:42"}),
                Value::Null,
                &mut ConfirmedSink::default(),
                &store,
                &queries,
            );
            assert_eq!(response.retcode, 0, "{format:?}: {response:?}");
            assert_eq!(response.data["file_name"], format!("image.{extension}"));
            assert_eq!(response.data["file_size"], bytes.len().to_string());
            assert_eq!(
                STANDARD.decode(response.data["base64"].as_str().unwrap()).unwrap(),
                bytes
            );
            for (outcome, expected_code) in [
                (
                    QueryOutcome::Success(QueryData::ImageDownload(ImageDownload {
                        info: info.clone(),
                        image_hex: STANDARD.encode(&bytes),
                    })),
                    RET_BAD_REQUEST,
                ),
                (QueryOutcome::InvalidResponse, RET_BAD_REQUEST),
                (
                    QueryOutcome::Rejected {
                        code: 404,
                        reason: "image message unavailable".into(),
                    },
                    RET_BAD_REQUEST,
                ),
                (QueryOutcome::Unsupported, RET_UNSUPPORTED),
                (QueryOutcome::Timeout, RET_NOT_CONFIRMED),
            ] {
                let queries = FormatQueries {
                    info: info.clone(),
                    bytes: bytes.clone(),
                    outcome: Some(outcome),
                };
                let response = handle_action_with_queries(
                    "get_image",
                    &serde_json::json!({"file":"caligo-image:10001:42"}),
                    Value::Null,
                    &mut ConfirmedSink::default(),
                    &store,
                    &queries,
                );
                assert_eq!(response.retcode, expected_code, "{format:?}");
                assert_eq!(response.data, Value::Null);
            }
            let queries = FormatQueries {
                info: info.clone(),
                bytes: bytes.clone(),
                outcome: Some(QueryOutcome::Rejected {
                    code: 404,
                    reason: "image message unavailable".into(),
                }),
            };
            let response = handle_action_with_queries(
                "get_image",
                &serde_json::json!({"file":"caligo-image:10001:42"}),
                Value::Null,
                &mut ConfirmedSink::default(),
                &store,
                &queries,
            );
            assert_eq!(response.retcode, RET_BAD_REQUEST);
            assert_eq!(response.wording.as_deref(), Some("图片资源不可用或已失效"));
        }
    }

    #[test]
    fn image_formats_are_validated_explicitly_without_text_fallback() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        #[derive(Default)]
        struct FormatSink {
            sent: Option<Vec<u8>>,
            text_calls: usize,
            uploaded: Option<Vec<u8>>,
        }
        impl SendSink for FormatSink {
            fn send(&mut self, _payload: &SendPayload) -> Result<SendDisposition, String> {
                self.text_calls += 1;
                Ok(SendDisposition::Confirmed { message_id: 1 })
            }
            fn send_image(
                &mut self,
                _target: SendTarget,
                image: Vec<u8>,
            ) -> Result<SendDisposition, String> {
                self.sent = Some(image);
                Ok(SendDisposition::Confirmed { message_id: 2 })
            }
            fn upload_image(
                &mut self,
                image: Vec<u8>,
            ) -> Result<
                caligo_model::capability::ImageUpload,
                caligo_model::capability::ImageUploadError,
            > {
                let metadata = caligo_model::image::inspect(&image)
                    .map_err(|_| caligo_model::capability::ImageUploadError::Invalid)?;
                self.uploaded = Some(image.clone());
                Ok(caligo_model::capability::ImageUpload {
                    upload_id: "caligo-upload:10001:0123456789abcdef0123456789abcdef".into(),
                    size: image.len() as u32,
                    sha256: "0".repeat(64),
                    width: metadata.width,
                    height: metadata.height,
                    format: metadata.format,
                    created_at_unix_ms: 1,
                    expires_at_unix_ms: 2,
                })
            }
        }
        const JPEG_B64: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDACgcHiMeGSgjISMtKygwPGRBPDc3PHtYXUlkkYCZlo+AjIqgtObDoKrarYqMyP/L2u71////m8H////6/+b9//j/2wBDASstLTw1PHZBQXb4pYyl+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj4+Pj/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAT/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFQEBAQAAAAAAAAAAAAAAAAAABAX/xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIRAxEAPwCUAdYf/9k=";
        const GIF_B64: &str = "R0lGODdhAQABAIAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==";
        const WEBP_B64: &str = "UklGRhwAAABXRUJQVlA4TA8AAAAvAAAAAAcQ/Y/+ByKi/wEA";
        let jpeg = STANDARD.decode(JPEG_B64).unwrap();
        let gif = STANDARD.decode(GIF_B64).unwrap();
        let webp = STANDARD.decode(WEBP_B64).unwrap();
        for (action, params, format, expected) in [
            (
                "send_private_msg",
                serde_json::json!({"user_id":8,"message":[{"type":"image","data":{"file":format!("base64://{JPEG_B64}")}}]}),
                "jpeg",
                jpeg.clone(),
            ),
            (
                "send_group_msg",
                serde_json::json!({"group_id":9,"message":[{"type":"image","data":{"file":format!("base64://{GIF_B64}")}}]}),
                "gif",
                gif.clone(),
            ),
            (
                "send_private_msg",
                serde_json::json!({"user_id":8,"message":[{"type":"image","data":{"file":format!("base64://{WEBP_B64}")}}]}),
                "webp",
                webp.clone(),
            ),
        ] {
            let mut sink = FormatSink::default();
            let sent = handle_action(action, &params, Value::Null, &mut sink, &FakeStore);
            assert_eq!(sent.retcode, 0, "{format}: {sent:?}");
            assert_eq!(sink.sent.as_ref(), Some(&expected));
            assert_eq!(sink.text_calls, 0);
            let mut sink = FormatSink::default();
            let upload = handle_action(
                "upload_image",
                &serde_json::json!({"file":format!("base64://{}",STANDARD.encode(&expected))}),
                Value::Null,
                &mut sink,
                &FakeStore,
            );
            assert_eq!(upload.retcode, 0, "{format}: {upload:?}");
            assert_eq!(upload.data["format"], format);
            assert_eq!(sink.uploaded.as_ref(), Some(&expected));
        }
        let bmp = STANDARD.encode([b'B', b'M', 0, 0, 0, 0]);
        for action in ["upload_image"] {
            let response = handle_action(
                action,
                &serde_json::json!({"file":format!("base64://{bmp}")}),
                Value::Null,
                &mut FormatSink::default(),
                &FakeStore,
            );
            assert_eq!(response.retcode, RET_UNSUPPORTED, "{response:?}");
        }
        let mut sink = FormatSink::default();
        let send_bmp = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"image","data":{"file":format!("base64://{bmp}")}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(send_bmp.retcode, RET_UNSUPPORTED);
        assert!(sink.sent.is_none() && sink.text_calls == 0);
        let corrupt = STANDARD.encode(&jpeg[..jpeg.len() - 1]);
        let mut sink = FormatSink::default();
        let send_bad = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"image","data":{"file":format!("base64://{corrupt}")}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(send_bad.retcode, RET_BAD_PARAMS);
        assert!(sink.sent.is_none() && sink.text_calls == 0);
        let mut sink = FormatSink::default();
        let upload_bad = handle_action(
            "upload_image",
            &serde_json::json!({"file":format!("base64://{corrupt}")}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(upload_bad.retcode, RET_BAD_PARAMS);
        assert!(sink.uploaded.is_none());
        let svg = STANDARD.encode(b"<svg></svg>");
        let mut sink = FormatSink::default();
        let send_svg = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"image","data":{"file":format!("base64://{svg}")}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(send_svg.retcode, RET_UNSUPPORTED);
        assert!(sink.sent.is_none() && sink.text_calls == 0);
        let oversized = format!("base64://{}", "A".repeat(4 * caligo_model::image::MAX_SEND_BYTES.div_ceil(3) + 4));
        let mut sink = FormatSink::default();
        let send_big = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"image","data":{"file":oversized}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(send_big.retcode, RET_BAD_PARAMS);
        assert!(sink.sent.is_none() && sink.text_calls == 0);
    }

    #[test]
    fn image_upload_is_separate_from_send_and_deletable() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        #[derive(Default)]
        struct UploadSink {
            png: Option<Vec<u8>>,
            sent: Option<Vec<u8>>,
        }
        impl SendSink for UploadSink {
            fn send(&mut self, _payload: &SendPayload) -> Result<SendDisposition, String> {
                Err("text send unused".into())
            }
            fn send_image(&mut self, _target: SendTarget, png: Vec<u8>) -> Result<SendDisposition, String> {
                self.sent = Some(png);
                Ok(SendDisposition::Confirmed { message_id: 42 })
            }
            fn upload_image(
                &mut self,
                png: Vec<u8>,
            ) -> Result<caligo_model::capability::ImageUpload, caligo_model::capability::ImageUploadError> {
                self.png = Some(png.clone());
                Ok(caligo_model::capability::ImageUpload {
                    upload_id: "caligo-upload:10001:0123456789abcdef0123456789abcdef".into(),
                    size: png.len() as u32,
                    sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
                    width: 1,
                    height: 1,
                    format: caligo_model::image::ImageFormat::Png,
                    created_at_unix_ms: 1,
                    expires_at_unix_ms: 2,
                })
            }
            fn resolve_image_upload(&mut self, upload_id: &str) -> Result<Vec<u8>, String> {
                if upload_id == "caligo-upload:10001:0123456789abcdef0123456789abcdef" {
                    self.png.clone().ok_or_else(|| "上传资源不存在或已失效".into())
                } else {
                    Err("上传资源不存在或已失效".into())
                }
            }
            fn delete_image_upload(&mut self, upload_id: &str) -> Result<(), String> {
                if upload_id == "caligo-upload:10001:0123456789abcdef0123456789abcdef"
                    && self.png.take().is_some()
                {
                    Ok(())
                } else {
                    Err("上传资源不存在或已失效".into())
                }
            }
        }
        let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==").unwrap();
        let mut sink = UploadSink::default();
        let upload = handle_action(
            "upload_image",
            &serde_json::json!({"file":format!("base64://{}",STANDARD.encode(&png))}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(upload.retcode, 0, "{upload:?}");
        let upload_id = upload.data["upload_id"].as_str().unwrap().to_string();
        assert_eq!(sink.png.as_ref().unwrap(), &png);
        let read = handle_action(
            "get_image",
            &serde_json::json!({"file": upload_id}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(read.retcode, 0, "{read:?}");
        assert_eq!(read.data["file_size"], png.len().to_string());
        assert_eq!(read.data["file_name"], "image.png");
        assert_eq!(
            STANDARD.decode(read.data["base64"].as_str().unwrap()).unwrap(),
            png
        );
        let sent = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"image","data":{"file":upload_id}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(sent.retcode, 0, "{sent:?}");
        assert_eq!(sink.sent.as_ref().unwrap(), &png);
        assert_eq!(
            handle_action("delete_image_upload", &serde_json::json!({"upload_id":upload_id}), Value::Null, &mut sink, &FakeStore).retcode,
            0
        );
        assert!(sink.png.is_none());
        let send_deleted = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"image","data":{"file":upload_id}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(send_deleted.retcode, RET_UNSUPPORTED);
        assert_eq!(send_deleted.data, Value::Null);
        assert!(send_deleted.wording.as_deref().unwrap().contains("上传资源不存在或已失效"));
        let read_deleted = handle_action(
            "get_image",
            &serde_json::json!({"file": upload_id}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(read_deleted.retcode, RET_UNSUPPORTED);
        assert_eq!(read_deleted.data, Value::Null);
        assert!(read_deleted.wording.as_deref().unwrap().contains("上传资源不存在或已失效"));
        let delete_deleted = handle_action(
            "delete_image_upload",
            &serde_json::json!({"upload_id": upload_id}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(delete_deleted.retcode, RET_UNSUPPORTED);
        assert_eq!(delete_deleted.data, Value::Null);
        assert_eq!(
            handle_action("upload_image", &serde_json::json!({"file":"base64://not-png"}), Value::Null, &mut sink, &FakeStore).retcode,
            RET_BAD_PARAMS
        );
        assert_eq!(
            handle_action("delete_image_upload", &serde_json::json!({"upload_id":"nope"}), Value::Null, &mut sink, &FakeStore).retcode,
            RET_BAD_PARAMS
        );
    }

    #[test]
    fn video_upload_send_failure_codes_and_resource_lifetime_are_explicit() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        #[derive(Default)]
        struct VideoSink {
            upload_error: Option<caligo_model::capability::VideoUploadError>,
            send_result: Option<SendDisposition>,
            uploads: u32,
            sent: Vec<(SendTarget, caligo_model::capability::VideoSendResource)>,
        }
        impl SendSink for VideoSink {
            fn send(&mut self, _payload: &SendPayload) -> Result<SendDisposition, String> {
                Err("text send unused".into())
            }
            fn upload_video(
                &mut self,
                mp4: Vec<u8>,
            ) -> Result<caligo_model::capability::VideoUpload, caligo_model::capability::VideoUploadError> {
                if let Some(error) = self.upload_error {
                    return Err(error);
                }
                if !caligo_model::video::validate_mp4(&mp4) {
                    return Err(caligo_model::capability::VideoUploadError::Invalid);
                }
                self.uploads += 1;
                Ok(test_video_upload())
            }
            fn resolve_video_upload(
                &mut self,
                upload_id: &str,
            ) -> Result<caligo_model::capability::VideoSendResource, String> {
                if upload_id != TEST_VIDEO_UPLOAD_ID {
                    return Err("视频上传资源不存在或已失效".into());
                }
                Ok(caligo_model::capability::VideoSendResource {
                    info: test_video_upload(),
                    video_path: "C:/spool/video.mp4".into(),
                    thumb_path: "C:/spool/video.png".into(),
                    thumb_sha256: "b".repeat(64),
                    thumb_size: 70,
                })
            }
            fn delete_video_upload(&mut self, upload_id: &str) -> Result<(), String> {
                if upload_id == TEST_VIDEO_UPLOAD_ID {
                    Ok(())
                } else {
                    Err("视频上传资源不存在或已失效".into())
                }
            }
            fn send_video(
                &mut self,
                target: SendTarget,
                resource: caligo_model::capability::VideoSendResource,
            ) -> Result<SendDisposition, String> {
                self.sent.push((target, resource));
                Ok(self
                    .send_result
                    .clone()
                    .unwrap_or(SendDisposition::Confirmed { message_id: 42 }))
            }
        }
        let valid = format!("base64://{TEST_MP4_BASE64}");
        let mut sink = VideoSink::default();
        let uploaded = handle_action(
            "upload_video",
            &serde_json::json!({"file": valid}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(uploaded.retcode, 0, "{uploaded:?}");
        assert_eq!(uploaded.data["upload_id"], TEST_VIDEO_UPLOAD_ID);
        assert_eq!(sink.uploads, 1);
        assert!(sink.sent.is_empty(), "upload must not send a message");

        let sent = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"video","data":{"file":TEST_VIDEO_UPLOAD_ID}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(sent.retcode, 0, "{sent:?}");
        assert_eq!(sent.data["message_id"], 42);
        assert_eq!(sink.sent.len(), 1);
        assert_eq!(sink.sent[0].0, SendTarget::Private { user_id: 8 });
        assert_eq!(sink.sent[0].1.info.upload_id, TEST_VIDEO_UPLOAD_ID);

        let direct = handle_action(
            "send_group_msg",
            &serde_json::json!({"group_id":7,"message":[{"type":"video","data":{"file":valid}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(direct.retcode, 0, "{direct:?}");
        assert_eq!(sink.uploads, 2);
        assert_eq!(sink.sent.len(), 2);
        assert_eq!(sink.sent[1].0, SendTarget::Group { group_id: 7 });

        let unknown = handle_action(
            "send_group_msg",
            &serde_json::json!({"group_id":7,"message":[{"type":"video","data":{"file":"caligo-video-upload:10001:ffffffffffffffffffffffffffffffff"}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(unknown.retcode, RET_UNSUPPORTED);
        assert_eq!(sink.sent.len(), 2);

        for (variant, code) in [
            (caligo_model::capability::VideoUploadError::Invalid, RET_BAD_PARAMS),
            (caligo_model::capability::VideoUploadError::TooLarge, RET_BAD_PARAMS),
            (caligo_model::capability::VideoUploadError::Unsupported, RET_UNSUPPORTED),
            (caligo_model::capability::VideoUploadError::Timeout, RET_NOT_CONFIRMED),
            (caligo_model::capability::VideoUploadError::Tool, RET_NOT_READY),
            (caligo_model::capability::VideoUploadError::Capacity, RET_BAD_REQUEST),
            (caligo_model::capability::VideoUploadError::Storage, RET_BAD_REQUEST),
        ] {
            sink.upload_error = Some(variant);
            let response = handle_action(
                "upload_video",
                &serde_json::json!({"file": valid}),
                Value::Null,
                &mut sink,
                &FakeStore,
            );
            assert_eq!(response.retcode, code, "{variant:?}: {response:?}");
        }
        sink.upload_error = None;
        sink.send_result = Some(SendDisposition::Unsupported {
            reason: "当前宿主未支持视频发送".into(),
        });
        let unsupported = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"video","data":{"file":TEST_VIDEO_UPLOAD_ID}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(unsupported.retcode, RET_UNSUPPORTED);

        for (params, code) in [
            (serde_json::json!({"file":"base64://not-base64!"}), RET_BAD_PARAMS),
            (
                serde_json::json!({"file":format!("base64://{}", STANDARD.encode(b"plain text"))}),
                RET_BAD_PARAMS,
            ),
            (serde_json::json!({}), RET_BAD_PARAMS),
            (
                serde_json::json!({"user_id":8,"message":[{"type":"video","data":{"file":"base64://x","extra":1}}]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"user_id":8,"message":[{"type":"video","data":{"file":1}}]}),
                RET_BAD_PARAMS,
            ),
            (
                serde_json::json!({"user_id":8,"message":[{"type":"text","data":{"text":"hi"}},{"type":"video","data":{"file":TEST_VIDEO_UPLOAD_ID}}]}),
                RET_BAD_PARAMS,
            ),
        ] {
            let action = if params.get("file").is_some() { "upload_video" } else { "send_private_msg" };
            let response = handle_action(action, &params, Value::Null, &mut sink, &FakeStore);
            assert_eq!(response.retcode, code, "{action} {params}: {response:?}");
        }
        let mut huge = "base64://".to_string();
        huge.push_str(&"A".repeat(4 * caligo_model::video::MAX_SEND_BYTES.div_ceil(3) + 1));
        assert_eq!(
            handle_action(
                "upload_video",
                &serde_json::json!({"file": huge}),
                Value::Null,
                &mut sink,
                &FakeStore,
            )
            .retcode,
            RET_BAD_PARAMS
        );
        assert_eq!(
            handle_action(
                "delete_video_upload",
                &serde_json::json!({"upload_id": TEST_VIDEO_UPLOAD_ID}),
                Value::Null,
                &mut sink,
                &FakeStore,
            )
            .retcode,
            0
        );
        assert_eq!(
            handle_action(
                "delete_video_upload",
                &serde_json::json!({"upload_id": "nope"}),
                Value::Null,
                &mut sink,
                &FakeStore,
            )
            .retcode,
            RET_BAD_PARAMS
        );
    }

    #[test]
    fn file_upload_send_failure_codes_and_resource_lifetime_are_explicit() {
        #[derive(Default)]
        struct FileSink {
            upload_error: Option<caligo_model::capability::FileUploadError>,
            send_result: Option<SendDisposition>,
            uploads: u32,
            sent: Vec<(SendTarget, caligo_model::capability::FileSendResource)>,
        }
        impl SendSink for FileSink {
            fn send(&mut self, _payload: &SendPayload) -> Result<SendDisposition, String> {
                Err("text send unused".into())
            }
            fn upload_file(
                &mut self,
                name: String,
                bytes: Vec<u8>,
            ) -> Result<caligo_model::capability::FileUpload, caligo_model::capability::FileUploadError> {
                if let Some(error) = self.upload_error {
                    return Err(error);
                }
                if !caligo_model::file::validate_upload(&name, &bytes) {
                    return Err(caligo_model::capability::FileUploadError::Invalid);
                }
                self.uploads += 1;
                Ok(test_file_upload(name, bytes.len() as u32))
            }
            fn resolve_file_upload(
                &mut self,
                upload_id: &str,
            ) -> Result<caligo_model::capability::FileSendResource, String> {
                if upload_id != TEST_FILE_UPLOAD_ID {
                    return Err("文件上传资源不存在或已失效".into());
                }
                Ok(caligo_model::capability::FileSendResource {
                    info: test_file_upload("probe.txt".into(), 5),
                    file_path: "C:/spool/file.bin".into(),
                })
            }
            fn delete_file_upload(&mut self, upload_id: &str) -> Result<(), String> {
                if upload_id == TEST_FILE_UPLOAD_ID {
                    Ok(())
                } else {
                    Err("文件上传资源不存在或已失效".into())
                }
            }
            fn send_file(
                &mut self,
                target: SendTarget,
                resource: caligo_model::capability::FileSendResource,
            ) -> Result<SendDisposition, String> {
                self.sent.push((target, resource));
                Ok(self
                    .send_result
                    .clone()
                    .unwrap_or(SendDisposition::Confirmed { message_id: 42 }))
            }
        }
        let valid = format!("base64://{TEST_FILE_BASE64}");
        let mut sink = FileSink::default();
        let uploaded = handle_action(
            "upload_file",
            &serde_json::json!({"file": valid, "name": "probe.txt"}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(uploaded.retcode, 0, "{uploaded:?}");
        assert_eq!(uploaded.data["upload_id"], TEST_FILE_UPLOAD_ID);
        assert_eq!(uploaded.data["name"], "probe.txt");
        assert_eq!(uploaded.data["size"], 5);
        assert_eq!(sink.uploads, 1);
        assert!(sink.sent.is_empty(), "upload must not send a message");

        let sent = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"file","data":{"file":TEST_FILE_UPLOAD_ID}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(sent.retcode, 0, "{sent:?}");
        assert_eq!(sent.data["message_id"], 42);
        assert_eq!(sink.sent.len(), 1);
        assert_eq!(sink.sent[0].0, SendTarget::Private { user_id: 8 });
        assert_eq!(sink.sent[0].1.info.upload_id, TEST_FILE_UPLOAD_ID);
        assert_eq!(sink.sent[0].1.info.name, "probe.txt");

        let direct = handle_action(
            "send_group_msg",
            &serde_json::json!({"group_id":7,"message":[{"type":"file","data":{"file":valid,"name":"note.txt"}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(direct.retcode, 0, "{direct:?}");
        assert_eq!(sink.uploads, 2);
        assert_eq!(sink.sent.len(), 2);
        assert_eq!(sink.sent[1].0, SendTarget::Group { group_id: 7 });

        let unknown = handle_action(
            "send_group_msg",
            &serde_json::json!({"group_id":7,"message":[{"type":"file","data":{"file":"caligo-file-upload:10001:ffffffffffffffffffffffffffffffff"}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(unknown.retcode, RET_UNSUPPORTED);
        assert_eq!(sink.sent.len(), 2);

        for (variant, code) in [
            (caligo_model::capability::FileUploadError::Invalid, RET_BAD_PARAMS),
            (caligo_model::capability::FileUploadError::TooLarge, RET_BAD_PARAMS),
            (caligo_model::capability::FileUploadError::Unsupported, RET_UNSUPPORTED),
            (caligo_model::capability::FileUploadError::Capacity, RET_BAD_REQUEST),
            (caligo_model::capability::FileUploadError::Storage, RET_BAD_REQUEST),
        ] {
            sink.upload_error = Some(variant);
            let response = handle_action(
                "upload_file",
                &serde_json::json!({"file": valid, "name": "probe.txt"}),
                Value::Null,
                &mut sink,
                &FakeStore,
            );
            assert_eq!(response.retcode, code, "{variant:?}: {response:?}");
        }
        sink.upload_error = None;
        sink.send_result = Some(SendDisposition::Unsupported {
            reason: "当前宿主未支持文件发送".into(),
        });
        let unsupported = handle_action(
            "send_private_msg",
            &serde_json::json!({"user_id":8,"message":[{"type":"file","data":{"file":TEST_FILE_UPLOAD_ID}}]}),
            Value::Null,
            &mut sink,
            &FakeStore,
        );
        assert_eq!(unsupported.retcode, RET_UNSUPPORTED);

        for (action, params, code) in [
            ("upload_file", serde_json::json!({"file":"base64://not-base64!","name":"probe.txt"}), RET_BAD_PARAMS),
            ("upload_file", serde_json::json!({"file":"base64://","name":"probe.txt"}), RET_BAD_PARAMS),
            ("upload_file", serde_json::json!({"file":valid}), RET_BAD_PARAMS),
            ("upload_file", serde_json::json!({"file":valid,"name":"../probe.txt"}), RET_BAD_PARAMS),
            ("upload_file", serde_json::json!({"file":valid,"name":"setup.exe"}), RET_BAD_PARAMS),
            ("upload_file", serde_json::json!({"file":valid,"name":"probe.txt","extra":1}), RET_BAD_PARAMS),
            ("send_private_msg", serde_json::json!({"user_id":8,"message":[{"type":"file","data":{"file":"base64://x","extra":1}}]}), RET_BAD_PARAMS),
            ("send_private_msg", serde_json::json!({"user_id":8,"message":[{"type":"file","data":{"file":1}}]}), RET_BAD_PARAMS),
            ("send_private_msg", serde_json::json!({"user_id":8,"message":[{"type":"file","data":{"file":TEST_FILE_UPLOAD_ID,"name":"../x.txt"}}]}), RET_BAD_PARAMS),
            ("send_private_msg", serde_json::json!({"user_id":8,"message":[{"type":"text","data":{"text":"hi"}},{"type":"file","data":{"file":TEST_FILE_UPLOAD_ID}}]}), RET_BAD_PARAMS),
        ] {
            let response = handle_action(action, &params, Value::Null, &mut sink, &FakeStore);
            assert_eq!(response.retcode, code, "{action} {params}: {response:?}");
        }
        let mut huge = "base64://".to_string();
        huge.push_str(&"A".repeat(4 * caligo_model::file::MAX_SEND_BYTES.div_ceil(3) + 1));
        assert_eq!(
            handle_action(
                "upload_file",
                &serde_json::json!({"file": huge, "name": "probe.txt"}),
                Value::Null,
                &mut sink,
                &FakeStore,
            )
            .retcode,
            RET_BAD_PARAMS
        );
        assert_eq!(
            handle_action(
                "delete_file_upload",
                &serde_json::json!({"upload_id": TEST_FILE_UPLOAD_ID}),
                Value::Null,
                &mut sink,
                &FakeStore,
            )
            .retcode,
            0
        );
        assert_eq!(
            handle_action(
                "delete_file_upload",
                &serde_json::json!({"upload_id": "nope"}),
                Value::Null,
                &mut sink,
                &FakeStore,
            )
            .retcode,
            RET_BAD_PARAMS
        );
    }

    #[test]
    fn unsupported_group_info_rejects_missing_or_invalid_id_without_fake_data() {
        for params in [
            Value::Null,
            serde_json::json!({}),
            serde_json::json!({"group_id":null}),
            serde_json::json!({"group_id":0}),
            serde_json::json!({"group_id":-1}),
            serde_json::json!({"group_id":"1102382705"}),
            serde_json::json!({"group_id":1.5}),
            serde_json::json!({"group_id":true}),
        ] {
            let echo = serde_json::json!(["invalid", params.clone()]);
            let mut sink = ConfirmedSink::default();
            let response = handle_action(
                "get_group_info",
                &params,
                echo.clone(),
                &mut sink,
                &GroupStore,
            );
            assert_eq!(response.status, "failed");
            assert_eq!(response.retcode, RET_BAD_PARAMS);
            assert_eq!(response.data, Value::Null);
            assert_eq!(response.echo, echo);
            assert!(sink.0.is_empty());
        }
        // Valid request shape still has no actual directory backend.
        let response = handle_action(
            "get_group_info",
            &serde_json::json!({"group_id":u64::MAX}),
            Value::Null,
            &mut ConfirmedSink::default(),
            &GroupStore,
        );
        assert_eq!(response.retcode, RET_UNSUPPORTED);
        assert_eq!(response.data, Value::Null);
    }
}
