//! IPC v3 语义消息(计划 §6.2/C9:真实宿主身份握手)。
//!
//! v3 = v2 + bridge 侧宿主身份进 Hello + 有界发送响应期限/诊断:
//! - `host_nonce`:QQ bridge 宿主实例随机 nonce(宿主进程内一次生成,
//!   保持到 QQ 退出;PID 数字重用也无法与旧宿主混淆);
//! - `host_process_created_utc`:宿主进程创建时间(RFC3339 UTC;取不到
//!   必须如实为空)。
//!
//! v2 定义原样保留(`ipc_v2`);daemon 只受理 v3 握手 —— 旧消息因缺少
//! 必填字段反序列化失败而显式拒绝,不靠 serde 默认值放行(C9 反例 T05)。
//! frame/EventPayload/Role 与 v2 共用；发送结果与 Dispatch DTO 在 v3 独立。

use crate::capability::{HostQuery, QueryCapability, QueryOutcome, QueryScope};
use crate::onebot_traits::SendSegment;
use serde::{Deserialize, Serialize};

/// Read-only query contract, advertised separately after the v3 Hello binding.
pub const CAPABILITY_QUERY_REVISION: u32 = 1;

/// IPC 语义协议 v3。v2 保持原定义供历史对照;不接受 v2/v1 握手降级。
pub const PROTOCOL_VERSION_V3: u32 = 3;
/// Bridge/core business receipt contract revision, independent of frame/IPC v3.
pub const BUSINESS_PROTOCOL_REVISION: u32 = 4;

pub use super::ipc_v2::{EventPayload, Role};

/// v3 receipt payload carries diagnostics for ambiguous native response codes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d", rename_all = "snake_case")]
pub enum OutcomePayload {
    Success { native_id: String },
    AcceptedUnconfirmed,
    Failure { reason: String },
    Unknown { reason: Option<String> },
}

/// v3 core → bridge messages. v2 remains unchanged for historical readers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d", rename_all = "snake_case")]
pub enum CoreToBridgeMsg {
    HelloAck {
        protocol_version: u32,
        core_build: String,
        connection_epoch: u64,
        accepted: bool,
        reject_reason: Option<String>,
    },
    Dispatch {
        request_id: String,
        /// Unique sequence authority is core; persisted before dispatch.
        wire_seq: u32,
        /// Remaining response budget measured from durable request acceptance.
        timeout_ms: u64,
        target: serde_json::Value,
        text: String,
    },
    DispatchPrivateVoice {
        scope: QueryScope,
        request_id: String,
        wire_seq: u32,
        timeout_ms: u64,
        peer_uin: String,
        silk: Vec<u8>,
    },
    DispatchGroupVoice {
        scope: QueryScope,
        request_id: String,
        wire_seq: u32,
        timeout_ms: u64,
        group_id: String,
        silk: Vec<u8>,
    },
    DispatchImage {
        scope: QueryScope,
        request_id: String,
        wire_seq: u32,
        timeout_ms: u64,
        chat_type: u32,
        peer_uin: String,
        png: Vec<u8>,
    },
    /// Bounded video resource paths plus expected hashes/metadata. The bridge
    /// re-validates both files before writing QQ's cache and submitting sendMsg.
    DispatchVideo {
        scope: QueryScope,
        request_id: String,
        wire_seq: u32,
        timeout_ms: u64,
        chat_type: u32,
        peer_uin: String,
        video_path: String,
        thumb_path: String,
        video_sha256: String,
        thumb_sha256: String,
        size: u32,
        thumb_size: u32,
        width: u32,
        height: u32,
        duration_ms: u32,
    },
    /// Bounded file spool path plus expected hash/name/size. The bridge
    /// re-validates the file before writing QQ's cache and submitting sendMsg.
    DispatchFile {
        scope: QueryScope,
        request_id: String,
        wire_seq: u32,
        timeout_ms: u64,
        chat_type: u32,
        peer_uin: String,
        file_path: String,
        file_name: String,
        file_sha256: String,
        size: u32,
    },
    /// Ordered text/mention/reply segments. Reply targets are already
    /// resolved to native identities by core; no MessageStore handle crosses
    /// the bridge protocol.
    DispatchRich {
        scope: QueryScope,
        request_id: String,
        wire_seq: u32,
        timeout_ms: u64,
        chat_type: u32,
        peer_uin: String,
        segments: Vec<SendSegment>,
    },
    Query {
        request_id: String,
        scope: QueryScope,
        timeout_ms: u64,
        query: HostQuery,
    },
    /// Explicit user-triggered QR refresh after the observer was field-verified
    /// safe on the exact build. `getQRCodePicture()` runs on the bridge owner
    /// pump; the new QR still arrives only through `onQRCodeGetPicture`.
    LoginRefresh {
        scope: QueryScope,
    },
    HealthAck {},
    EventAck {
        event_seq: u64,
        suppressed: bool,
    },
    NativeStartedAck {
        request_id: String,
    },
    SendResultAck {
        request_id: String,
        /// Echo of the exact worker notice; zero is reserved for immediate rejections.
        notice_id: u64,
        terminal: bool,
    },
    Stopped {},
    Reject {
        reason: String,
    },
}

/// bridge → core 的 v3 消息(Hello 增加宿主身份;其余与 v2 一致)。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "d", rename_all = "snake_case")]
pub enum BridgeMsg {
    Hello {
        protocol_version: u32,
        /// Business receipt/state contract; mismatches are rejected, no downgrade.
        business_protocol_revision: u32,
        bridge_build: String,
        /// 认证凭据(hex;OS 随机,经 bootstrap 私有通道交付)。
        auth_token: String,
        role: Role,
        /// 期望接入的会话代次(bridge 侧已核实的会话身份)。
        session_generation: u64,
        account: String,
        /// 模块基线标识(与 v2 Hello 一致)。
        module_baseline: String,
        /// 宿主实例随机 nonce(进程内一次生成,保持到 QQ 退出)。
        host_nonce: u64,
        /// 宿主进程创建时间(RFC3339 UTC;取不到必须如实为空)。
        host_process_created_utc: String,
    },
    /// 接收事件上报(core 持久化成功 = EventAck 依据)。
    Event {
        event: EventPayload,
    },
    /// Ephemeral native login state (QR/status). Never journaled or persisted.
    LoginState {
        scope: QueryScope,
        state: crate::login::LoginStateSnapshot,
    },
    /// bridge 确认已进入 native 调用(执行侧受理后才可发送 —— C5)。
    NativeStarted {
        request_id: String,
    },
    /// 发送结果(receipt 契约三分类,与 runtime::NativeResult 对应)。
    SendResult {
        request_id: String,
        /// Nonzero resident-lifetime sequence; zero identifies an immediate rejection.
        notice_id: u64,
        outcome: OutcomePayload,
    },
    QueryCapabilities {
        revision: u32,
        scope: QueryScope,
        capabilities: Vec<QueryCapability>,
    },
    SendCapabilities {
        scope: QueryScope,
        private_text: bool,
        group_text: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_voice: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_voice: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_image: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_image: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_reply: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_reply: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_mention: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_face: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_face: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_json: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_json: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_markdown: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_markdown: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_forward: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_forward: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_video: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_video: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private_file: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        group_file: bool,
    },
    /// Per-direction, per-chat image format admission. Absence keeps the
    /// legacy PNG-only contract for older bridges.
    ImageCapabilities {
        scope: QueryScope,
        capabilities: crate::image::ImageCapabilities,
    },
    QueryResult {
        request_id: String,
        scope: QueryScope,
        outcome: QueryOutcome,
    },
    Health {
        ingress_pending: usize,
        native_ops_total: u64,
    },
    Stop {},
}

pub use super::ipc_v2::{ControlMsg, CoreToControlMsg};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoke_control_messages_roundtrip() {
        let request = ControlMsg::RevokeSession { reason: "identity_changed".into() };
        let bytes = serde_json::to_vec(&request).unwrap();
        assert_eq!(serde_json::from_slice::<ControlMsg>(&bytes).unwrap(), request);

        let ack = CoreToControlMsg::RevokeAck {
            accepted: true,
            cancelled_unsent: 2,
            delivery_unknown: 1,
            session_generation: 7,
            reject_reason: None,
        };
        let bytes = serde_json::to_vec(&ack).unwrap();
        assert_eq!(serde_json::from_slice::<CoreToControlMsg>(&bytes).unwrap(), ack);
        assert!(String::from_utf8_lossy(&bytes).contains("revoke_ack"));
    }

    /// v2 Hello 缺少 v3 必填字段 → 反序列化必须失败(不允许默认值放行)。
    #[test]
    fn v2_hello_without_host_identity_fails_to_decode() {
        let v2 = r#"{"t":"hello","d":{
            "protocol_version":2,
            "bridge_build":"b",
            "auth_token":"tok",
            "role":"bridge",
            "session_generation":1,
            "account":"10001",
            "module_baseline":"m"
        }}"#;
        let r: Result<BridgeMsg, _> = serde_json::from_str(v2);
        assert!(r.is_err(), "v2 Hello 不得被 v3 静默接受");
    }

    #[test]
    fn result_and_ack_require_notice_id() {
        let old_result = r#"{"t":"send_result","d":{"request_id":"r","outcome":{"t":"accepted_unconfirmed"}}}"#;
        let old_ack = r#"{"t":"send_result_ack","d":{"request_id":"r","terminal":false}}"#;
        assert!(serde_json::from_str::<BridgeMsg>(old_result).is_err());
        assert!(serde_json::from_str::<CoreToBridgeMsg>(old_ack).is_err());
        let ack = CoreToBridgeMsg::SendResultAck { request_id: "r".into(), notice_id: 42, terminal: false };
        let bytes = serde_json::to_vec(&ack).unwrap();
        assert_eq!(serde_json::from_slice::<CoreToBridgeMsg>(&bytes).unwrap(), ack);
    }

    /// v3 Hello 完整字段可解码。
    #[test]
    fn login_state_roundtrips_with_fixed_scope() {
        let state = crate::login::LoginStateSnapshot {
            revision: 3,
            phase: crate::login::LoginPhase::WaitingQr,
            detail: None,
            qr_png_base64: Some(
                "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg=="
                    .into(),
            ),
        };
        let scope = QueryScope {
            account: "10001".into(),
            host_nonce: 7,
            session_generation: 1,
            connection_epoch: 2,
        };
        let msg = BridgeMsg::LoginState { scope: scope.clone(), state: state.clone() };
        let bytes = serde_json::to_vec(&msg).unwrap();
        let decoded: BridgeMsg = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn v3_hello_with_host_identity_decodes() {
        let v3 = r#"{"t":"hello","d":{
            "protocol_version":3,
            "business_protocol_revision":2,
            "bridge_build":"b",
            "auth_token":"tok",
            "role":"bridge",
            "session_generation":1,
            "account":"10001",
            "module_baseline":"m",
            "host_nonce":123456789,
            "host_process_created_utc":"2026-10-08T00:00:00Z"
        }}"#;
        let msg: BridgeMsg = serde_json::from_str(v3).unwrap();
        match msg {
            BridgeMsg::Hello {
                host_nonce,
                host_process_created_utc,
                ..
            } => {
                assert_eq!(host_nonce, 123456789);
                assert_eq!(host_process_created_utc, "2026-10-08T00:00:00Z");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn old_v3_hello_without_business_revision_is_rejected() {
        let old_v3 = r#"{"t":"hello","d":{
            "protocol_version":3,
            "bridge_build":"b",
            "auth_token":"tok",
            "role":"bridge",
            "session_generation":1,
            "account":"10001",
            "module_baseline":"m",
            "host_nonce":123456789,
            "host_process_created_utc":"2026-10-08T00:00:00Z"
        }}"#;
        assert!(serde_json::from_str::<BridgeMsg>(old_v3).is_err());
    }

    #[test]
    fn capability_query_revision_and_typed_wire_round_trip() {
        let scope = QueryScope {
            account: "10001".into(),
            host_nonce: 7,
            session_generation: 1,
            connection_epoch: 2,
        };
        let advertise = BridgeMsg::QueryCapabilities {
            revision: CAPABILITY_QUERY_REVISION,
            scope: scope.clone(),
            capabilities: vec![QueryCapability::FriendList],
        };
        assert_eq!(
            serde_json::from_slice::<BridgeMsg>(&serde_json::to_vec(&advertise).unwrap()).unwrap(),
            advertise
        );
        let query = CoreToBridgeMsg::Query {
            request_id: "query-lab".into(),
            scope: scope.clone(),
            timeout_ms: 1_000,
            query: HostQuery::FriendList,
        };
        assert_eq!(
            serde_json::from_slice::<CoreToBridgeMsg>(&serde_json::to_vec(&query).unwrap())
                .unwrap(),
            query
        );
        let send_capabilities = BridgeMsg::SendCapabilities {
            scope: scope.clone(),
            private_text: true,
            group_text: false,
            private_voice: false,
            group_voice: false,
            private_image: false,
            group_image: false,
            private_reply: false,
            group_reply: false,
            group_mention: false,
            private_face: false,
            group_face: false,
            private_json: false,
            group_json: false,
            private_markdown: false,
            group_markdown: false,
            private_forward: false,
            group_forward: false,
            private_video: false,
            group_video: false,
            private_file: false,
            group_file: false,
        };
        assert_eq!(
            serde_json::from_slice::<BridgeMsg>(&serde_json::to_vec(&send_capabilities).unwrap())
                .unwrap(),
            send_capabilities
        );
        let legacy = serde_json::to_value(&send_capabilities).unwrap();
        assert!(legacy["d"].get("group_voice").is_none());
        assert!(legacy["d"].get("private_voice").is_none());
        assert!(legacy["d"].get("private_image").is_none());
        assert!(legacy["d"].get("group_image").is_none());
        assert!(legacy["d"].get("private_reply").is_none());
        assert!(legacy["d"].get("group_reply").is_none());
        assert!(legacy["d"].get("group_mention").is_none());
        assert!(legacy["d"].get("private_face").is_none());
        assert!(legacy["d"].get("group_face").is_none());
        assert!(legacy["d"].get("private_json").is_none());
        assert!(legacy["d"].get("group_json").is_none());
        assert!(legacy["d"].get("private_markdown").is_none());
        assert!(legacy["d"].get("group_markdown").is_none());
        assert!(legacy["d"].get("private_forward").is_none());
        assert!(legacy["d"].get("group_forward").is_none());
        assert!(legacy["d"].get("private_video").is_none());
        assert!(legacy["d"].get("group_video").is_none());
        assert!(legacy["d"].get("private_file").is_none());
        assert!(legacy["d"].get("group_file").is_none());
        assert!(matches!(serde_json::from_value::<BridgeMsg>(legacy.clone()).unwrap(),
            BridgeMsg::SendCapabilities {private_image:false,group_image:false,private_video:false,group_video:false,private_file:false,group_file:false,..}));
        let image = CoreToBridgeMsg::DispatchImage {scope:scope.clone(),request_id:"image-lab".into(),
            wire_seq:9,timeout_ms:1000,chat_type:2,peer_uin:"30003".into(),png:vec![1,2,3]};
        assert_eq!(serde_json::from_value::<CoreToBridgeMsg>(serde_json::to_value(&image).unwrap()).unwrap(),image);
        let video = CoreToBridgeMsg::DispatchVideo {
            scope: scope.clone(), request_id: "video-lab".into(), wire_seq: 11,
            timeout_ms: 1000, chat_type: 1, peer_uin: "20002".into(),
            video_path: "C:/spool/a.mp4".into(), thumb_path: "C:/spool/a.png".into(),
            video_sha256: "a".repeat(64), thumb_sha256: "b".repeat(64),
            size: 1024, thumb_size: 70, width: 320, height: 240, duration_ms: 2000,
        };
        assert_eq!(
            serde_json::from_value::<CoreToBridgeMsg>(serde_json::to_value(&video).unwrap()).unwrap(),
            video
        );
        let file = CoreToBridgeMsg::DispatchFile {
            scope: scope.clone(), request_id: "file-lab".into(), wire_seq: 12,
            timeout_ms: 1000, chat_type: 2, peer_uin: "30003".into(),
            file_path: "C:/spool/a.bin".into(), file_name: "probe.txt".into(),
            file_sha256: "c".repeat(64), size: 1024,
        };
        assert_eq!(
            serde_json::from_value::<CoreToBridgeMsg>(serde_json::to_value(&file).unwrap()).unwrap(),
            file
        );
        let rich = CoreToBridgeMsg::DispatchRich {
            scope: scope.clone(),
            request_id: "rich-lab".into(),
            wire_seq: 10,
            timeout_ms: 1000,
            chat_type: 2,
            peer_uin: "30003".into(),
            segments: vec![
                SendSegment::Reply { target: crate::onebot_traits::ReplyReference {
                    replay_msg_id: "9007199254740993".into(),
                    replay_msg_seq: "7".into(),
                    sender_uin: "20002".into(),
                    reply_msg_client_seq: None,
                    peer_chat_type: 2,
                    peer_uid: "30003".into(),
                    peer_uin: "30003".into(),
                }},
                SendSegment::Mention { qq: "20002".into(), uid: "u_member".into(), name: "member".into() },
                SendSegment::Text { text: " hi".into() },
            ],
        };
        assert_eq!(
            serde_json::from_value::<CoreToBridgeMsg>(serde_json::to_value(&rich).unwrap()).unwrap(),
            rich
        );
        let mut group = legacy;
        group["d"]["group_voice"] = serde_json::json!(true);
        assert!(matches!(
            serde_json::from_value::<BridgeMsg>(group).unwrap(),
            BridgeMsg::SendCapabilities { group_voice: true, private_voice: false, .. }
        ));
        let result = BridgeMsg::QueryResult {
            request_id: "query-lab".into(),
            scope,
            outcome: QueryOutcome::Unsupported,
        };
        assert_eq!(
            serde_json::from_slice::<BridgeMsg>(&serde_json::to_vec(&result).unwrap()).unwrap(),
            result
        );
        assert!(serde_json::from_str::<CoreToBridgeMsg>(r#"{"t":"query","d":{"request_id":"q","scope":{"account":"10001","host_nonce":7,"session_generation":1,"connection_epoch":2},"timeout_ms":10,"query":{"kind":"eval","params":"script"}}}"#).is_err());
        assert!(serde_json::from_str::<BridgeMsg>(r#"{"t":"query_capabilities","d":{"scope":{"account":"10001","host_nonce":7,"session_generation":1,"connection_epoch":2},"capabilities":[]}}"#).is_err());
    }

    #[test]
    fn v3_dispatch_timeout_and_unknown_diagnostic_round_trip() {
        let dispatch = CoreToBridgeMsg::Dispatch {
            request_id: "R-timeout".into(),
            wire_seq: 12,
            timeout_ms: 18_000,
            target: serde_json::json!({"kind":"group","peer":"123"}),
            text: "hello".into(),
        };
        let encoded = serde_json::to_vec(&dispatch).unwrap();
        assert!(String::from_utf8_lossy(&encoded).contains("\"timeout_ms\":18000"));
        let decoded: CoreToBridgeMsg = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, dispatch);

        let result = BridgeMsg::SendResult {
            notice_id: 7,
            request_id: "R-timeout".into(),
            outcome: OutcomePayload::Unknown {
                reason: Some("errCode=1006501; provenance unverified".into()),
            },
        };
        let encoded = serde_json::to_vec(&result).unwrap();
        let decoded: BridgeMsg = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, result);
    }
}
