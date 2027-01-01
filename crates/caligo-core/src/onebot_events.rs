//! OneBot 事件 fanout(N4;计划 §7-N4)。
//!
//! 有界订阅者(独立背压,计划 §9):每个订阅者一条有界 mpsc;发布时
//! try_send,满则**丢弃该订阅者的本条事件并计数**(不阻塞发布者、不阻塞
//! QQ 线程;丢弃数对订阅者可见)。订阅者断开(send 失败)自动注销。
//!
//! 事件内容 = JSON 文本(WS 推送 / HTTP POST 上报共用同一 fanout)。

use std::collections::HashMap;
use std::sync::mpsc;

use caligo_model::{Direction, EventSource, MsgEvent, OneBotMessageProjection, SessionKind};
use serde_json::{json, Map, Value};

use crate::message_store::{reply_id_value, ChatType, MessageStore};

/// 单订阅者队列上限(条)。
pub const SUBSCRIBER_QUEUE_CAP: usize = 256;

#[derive(Default)]
pub struct EventBus {
    next_id: u64,
    subscribers: HashMap<u64, (mpsc::SyncSender<String>, String, u64)>,
    /// 各订阅者累计丢弃数(诊断;随注销清除)。
    pub dropped_total: u64,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册订阅者(名称供诊断);返回接收端。
    pub fn subscribe(&mut self, name: &str) -> (u64, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::sync_channel::<String>(SUBSCRIBER_QUEUE_CAP);
        let id = self.next_id;
        self.next_id += 1;
        self.subscribers.insert(id, (tx, name.to_string(), 0));
        (id, rx)
    }

    pub fn unsubscribe(&mut self, id: u64) -> bool {
        self.subscribers.remove(&id).is_some()
    }

    pub fn subscriber_count(&self) -> usize {
        self.subscribers.len()
    }

    /// Queue losses for one current subscription; absent after unsubscribe.
    pub fn subscriber_dropped(&self, id: u64) -> Option<u64> {
        self.subscribers.get(&id).map(|(_, _, dropped)| *dropped)
    }

    /// 发布事件(JSON 文本)到全部订阅者;满队列丢弃并计数。
    /// 返回 (送达数, 丢弃数)。
    pub fn publish(&mut self, event_json: &str) -> (usize, u64) {
        let mut delivered = 0usize;
        let mut dropped = 0u64;
        let mut dead = Vec::new();
        for (id, (tx, _name, drops)) in self.subscribers.iter_mut() {
            match tx.try_send(event_json.to_string()) {
                Ok(()) => delivered += 1,
                Err(mpsc::TrySendError::Full(_)) => {
                    *drops += 1;
                    dropped += 1;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => dead.push(*id),
            }
        }
        for id in dead {
            self.subscribers.remove(&id);
        }
        self.dropped_total += dropped;
        (delivered, dropped)
    }
}

/// Build a OneBot V11 message event only when every required standard field
/// has an explicit source. In particular, do not infer subtype/font or
/// identities from the local sequence, text, or opaque sender UID.
pub fn message_event_json(
    self_id: u64,
    message_id: i32,
    event: &MsgEvent,
    store: Option<&MessageStore>,
) -> Option<String> {
    if self_id == 0
        || message_id <= 0
        || event.direction != Direction::Incoming
        || event.source != EventSource::Recv
    {
        return None;
    }
    let projection: &OneBotMessageProjection = event.onebot_projection.as_ref()?;
    if projection.peer_id == 0 || projection.sender_user_id == 0 {
        return None;
    }
    let (message_type, sub_type) = match (event.session.kind, projection.sub_type.as_deref()?) {
        (SessionKind::Private, "friend") => ("private", "friend"),
        (SessionKind::Group, "normal") => ("group", "normal"),
        _ => return None,
    };
    let chat_type = match event.session.kind {
        SessionKind::Private => ChatType::Private,
        SessionKind::Group => ChatType::Group,
    };
    let peer_id = projection.peer_id.to_string();
    let font = projection.font?;
    let (message, raw_message) = if event.wrapper_message.as_ref().and_then(|record| record.voice()).is_some() {
        let token = caligo_model::onebot_traits::voice_file_token(self_id, message_id);
        (json!([{"type":"record", "data":{"file":token}}]), format!("[CQ:record,file={token}]"))
    } else if let Some(image) = event.wrapper_message.as_ref().and_then(|record| record.image()) {
        let token = caligo_model::onebot_traits::image_file_token(self_id, message_id);
        let mut data = json!({"file":token});
        if let Some(media_id) = image.file_uuid.as_ref() {
            data["file_id"] = json!(media_id);
        }
        (json!([{"type":"image", "data":data}]), format!("[CQ:image,file={token}]"))
    } else if let Some((message, raw)) = rich_event_segments(event, store, &chat_type, &peer_id) {
        (message, raw)
    } else if event.text.is_empty() {
        return None;
    } else {
        (json!([{"type":"text", "data":{"text":event.text}}]), event.text.clone())
    };
    let mut sender = Map::new();
    sender.insert("user_id".into(), Value::from(projection.sender_user_id));
    if let Some(nickname) = projection.sender_nickname.as_ref() {
        sender.insert("nickname".into(), Value::String(nickname.clone()));
    }
    let mut body = json!({
        "time": projection.time,
        "self_id": self_id,
        "post_type": "message",
        "message_type": message_type,
        "sub_type": sub_type,
        "message_id": message_id,
        "user_id": projection.sender_user_id,
        "message": message,
        "raw_message": raw_message,
        "font": font,
        "sender": Value::Object(sender),
    });
    if event.session.kind == SessionKind::Group {
        body["group_id"] = Value::from(projection.peer_id);
        body["anonymous"] = Value::Null;
    }
    serde_json::to_string(&body).ok()
}

fn rich_event_segments(
    event: &MsgEvent,
    store: Option<&MessageStore>,
    chat_type: &ChatType,
    peer_id: &str,
) -> Option<(Value, String)> {
    use caligo_model::wrapper_message::WrapperSegment;
    let segments = event.wrapper_message.as_ref()?.segments().ok()?;
    let mut message = Vec::new();
    let mut raw = String::new();
    for segment in &segments {
        match segment {
            WrapperSegment::Text { content, mention: None } => {
                if !content.is_empty() {
                    message.push(json!({"type":"text", "data":{"text":content}}));
                    raw.push_str(content);
                }
            }
            WrapperSegment::Text { content, mention: Some(mention) } => {
                message.push(json!({"type":"at", "data":{"qq":mention.at_uid}}));
                raw.push_str(&format!("[CQ:at,qq={}]", mention.at_uid));
                let rest = crate::message_store::mention_remainder(content);
                if !rest.is_empty() {
                    message.push(json!({"type":"text", "data":{"text":rest}}));
                    raw.push_str(rest);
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
                    store,
                    chat_type,
                    peer_id,
                    replay_msg_id,
                    replay_msg_seq,
                ) {
                    let id_text = match &id {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    message.push(json!({"type":"reply", "data":{"id":id}}));
                    raw.push_str(&format!("[CQ:reply,id={id_text}]"));
                }
            }
            WrapperSegment::Face { face_index, .. } => {
                let id = face_index.to_string();
                message.push(json!({"type":"face", "data":{"id":id}}));
                raw.push_str(&format!("[CQ:face,id={id}]"));
            }
            WrapperSegment::Ark { data } => {
                message.push(json!({"type":"json", "data":{"data":data}}));
                raw.push_str(&format!("[CQ:json,data={data}]"));
            }
            WrapperSegment::Markdown { content } => {
                message.push(json!({"type":"markdown", "data":{"content":content}}));
                raw.push_str(&format!("[CQ:markdown,content={content}]"));
            }
            WrapperSegment::Forward { res_id } => {
                message.push(json!({"type":"forward", "data":{"id":res_id}}));
                raw.push_str(&format!("[CQ:forward,id={res_id}]"));
            }
        }
    }
    (!message.is_empty()).then(|| (Value::Array(message), raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use caligo_model::{Direction, EventSource, NativeMessageId, SessionKey};

    #[test]
    fn publish_reaches_all_subscribers_with_echo_of_payload() {
        let mut bus = EventBus::new();
        let (id1, mut rx1) = bus.subscribe("ws-1");
        let (_id2, mut rx2) = bus.subscribe("http-post-1");
        let (d, dr) = bus.publish(r#"{"post_type":"message","raw_message":"hi"}"#);
        assert_eq!((d, dr), (2, 0));
        assert!(rx1.recv().unwrap().contains("hi"));
        assert!(rx2.recv().unwrap().contains("hi"));
        bus.unsubscribe(id1);
        assert_eq!(bus.subscriber_count(), 1);
    }

    #[test]
    fn slow_subscriber_drops_without_blocking_and_dead_unsubscribes() {
        let mut bus = EventBus::new();
        let (_slow_id, _slow_rx) = bus.subscribe("slow");
        // slow 订阅者的接收端已 move 走但未读 → 填满后丢弃。
        let (_fast_id, mut fast_rx) = bus.subscribe("fast");
        let mut dropped_total = 0u64;
        for i in 0..(SUBSCRIBER_QUEUE_CAP + 10) {
            let ev = format!(r#"{{"i":{i}}}"#);
            let (_, dr) = bus.publish(&ev);
            dropped_total += dr;
            // fast 订阅者随取随清,不应丢弃。
            let _ = fast_rx.try_recv().unwrap();
        }
        assert!(dropped_total > 0, "慢订阅者超限必须丢弃并计数");
        assert_eq!(bus.dropped_total, dropped_total);
        // 断开的订阅者:发布时自动注销。
        drop(_slow_rx);
        let (d, _) = bus.publish(r#"{"i":x}"#);
        assert_eq!(d, 1, "仅 fast 收到");
        assert_eq!(bus.subscriber_count(), 1);
    }

    fn incoming_event(kind: SessionKind) -> MsgEvent {
        MsgEvent {
            event_seq: 1,
            session_generation: 1,
            session: SessionKey::new("10001", kind, "20002"),
            direction: Direction::Incoming,
            sender: "opaque uid".into(),
            native_id: NativeMessageId("native-1".into()),
            text: "hello [CQ:at,qq=1]".into(),
            platform_time: None,
            wrapper_message: None,
            onebot_projection: Some(OneBotMessageProjection {
                peer_id: 20002,
                sender_user_id: 30003,
                real_id: 4,
                time: 123,
                sender_nickname: None,
                sub_type: Some(
                    if kind == SessionKind::Group {
                        "normal"
                    } else {
                        "friend"
                    }
                    .into(),
                ),
                font: Some(0),
            }),
            observed_at_unix_ms: 999,
            source: EventSource::Recv,
        }
    }

    #[test]
    fn rich_wrapper_event_renders_at_and_reply_segments() {
        use caligo_model::wrapper_message::{
            WrapperBinding, WrapperElement, WrapperMessage, WrapperMessageEnvelope, WrapperReply,
            WrapperSource, WrapperText,
        };
        let element = |element_type, text_element, reply| WrapperElement {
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
        };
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
                elements: vec![
                    element(
                        7,
                        None,
                        Some(WrapperReply {
                            replay_msg_id: "9007199254740993".into(),
                            replay_msg_seq: "7".into(),
                            source_msg_id_in_records: None,
                            source_msg_text: String::new(),
                        }),
                    ),
                    element(
                        1,
                        Some(WrapperText {
                            content: "@Bot hi".into(),
                            at_type: 2,
                            at_uid: "20002".into(),
                            at_nt_uid: "u_member".into(),
                            at_tiny_id: "20002".into(),
                        }),
                        None,
                    ),
                ],
            },
        };
        let event = MsgEvent {
            event_seq: 1,
            session_generation: 1,
            session: SessionKey::new("10001", SessionKind::Group, "30003"),
            direction: Direction::Incoming,
            sender: "20002".into(),
            native_id: NativeMessageId("9007199254740994".into()),
            text: envelope.plain_text().unwrap(),
            platform_time: Some(1_794_567_891),
            wrapper_message: Some(envelope),
            onebot_projection: Some(OneBotMessageProjection {
                peer_id: 30003,
                sender_user_id: 20002,
                real_id: 9,
                time: 1_794_567_891,
                sender_nickname: None,
                sub_type: Some("normal".into()),
                font: Some(0),
            }),
            observed_at_unix_ms: 10,
            source: EventSource::Recv,
        };
        let value: Value =
            serde_json::from_str(&message_event_json(10001, 9, &event, None).unwrap()).unwrap();
            assert_eq!(value["message"], json!([
            {"type":"reply","data":{"id":"9007199254740993"}},
            {"type":"at","data":{"qq":"20002"}},
            {"type":"text","data":{"text":" hi"}}
        ]));
        assert_eq!(value["raw_message"],
            "[CQ:reply,id=9007199254740993][CQ:at,qq=20002] hi");
    }

    #[test]
    fn face_json_markdown_events_keep_every_segment() {
        use caligo_model::wrapper_message::{
            WrapperArk, WrapperBinding, WrapperElement, WrapperFace, WrapperMarkdown,
            WrapperMessage, WrapperMessageEnvelope, WrapperSource,
        };
        let element = |element_type, face, ark, markdown| WrapperElement {
            element_type, text_element: None, voice: None, image: None, video: None, file: None, reply: None,
            face, ark, markdown,

            multi_forward: None,
        };
        let make = |elements, text: String| {
            let envelope = WrapperMessageEnvelope {
                binding: WrapperBinding {
                    account: "10001".into(), session_generation: 1, host_nonce: 9,
                    wrapper_session: "nt_fixture".into(),
                },
                wrapper_session: "nt_fixture".into(), source: WrapperSource::Recv,
                observed_at_unix_ms: 10,
                record: WrapperMessage {
                    msg_id: "9007199254740994".into(), msg_seq: "8".into(),
                    msg_random: "9".into(), msg_time: "1794567891".into(), client_seq: None,
                    guild_id: String::new(), chat_type: 2, msg_type: 2, sub_msg_type: 0,
                    peer_uid: "30003".into(), peer_uin: "30003".into(),
                    sender_uid: "u_member".into(), sender_uin: "20002".into(),
                    send_status: None, elements,
                },
            };
            MsgEvent {
                event_seq: 1, session_generation: 1,
                session: SessionKey::new("10001", SessionKind::Group, "30003"),
                direction: Direction::Incoming, sender: "20002".into(),
                native_id: NativeMessageId("9007199254740994".into()), text,
                platform_time: Some(1_794_567_891), wrapper_message: Some(envelope),
                onebot_projection: Some(OneBotMessageProjection {
                    peer_id: 30003, sender_user_id: 20002, real_id: 9, time: 1_794_567_891,
                    sender_nickname: None, sub_type: Some("normal".into()), font: Some(0),
                }),
                observed_at_unix_ms: 10, source: EventSource::Recv,
            }
        };
        let face_only = make(vec![element(6, Some(WrapperFace { face_index: 14, face_type: 1 }),
            None, None)], String::new());
        let value: Value =
            serde_json::from_str(&message_event_json(10001, 9, &face_only, None).unwrap()).unwrap();
        assert_eq!(value["message"], json!([{"type":"face","data":{"id":"14"}}]));
        assert_eq!(value["raw_message"], "[CQ:face,id=14]");

        let cards = make(vec![
            element(10, None, Some(WrapperArk { bytes_data: "{\"app\":\"x\"}".into() }), None),
            element(14, None, None, Some(WrapperMarkdown { content: "# title".into() })),
        ], String::new());
        let value: Value =
            serde_json::from_str(&message_event_json(10001, 9, &cards, None).unwrap()).unwrap();
        assert_eq!(value["message"], json!([
            {"type":"json","data":{"data":"{\"app\":\"x\"}"}},
            {"type":"markdown","data":{"content":"# title"}}
        ]));
    }

    #[test]
    fn forward_wrapper_event_renders_forward_segment() {
        use caligo_model::wrapper_message::{decode_d8_batch, WrapperBinding};
        let binding = WrapperBinding {
            account: "10001".into(), session_generation: 1, host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let batch = serde_json::json!({"schema":1,"sid":"nt_fixture","rejected":0,"overflow":0,
            "items":[{"source":"recv","observed_at_unix_ms":10,"record":{
                "msgId":"9007199254740994","msgSeq":"8","msgRandom":"9","msgTime":"1794567891",
                "guildId":"","chatType":2,"msgType":2,"subMsgType":0,
                "peerUid":"30003","peerUin":"30003","senderUid":"u_member","senderUin":"20002",
                "elements":[{"elementType":16,"multiForward":{
                    "resId":"res-1","fileName":"f","xmlContent":""}}]
            }}]});
        let mut envelope = decode_d8_batch(&batch.to_string(), &binding).unwrap().events.remove(0);
        let event = MsgEvent {
            event_seq: 1, session_generation: 1,
            session: SessionKey::new("10001", SessionKind::Group, "30003"),
            direction: Direction::Incoming, sender: "20002".into(),
            native_id: NativeMessageId("9007199254740994".into()),
            text: envelope.plain_text().unwrap(), platform_time: Some(1_794_567_891),
            wrapper_message: Some(envelope), onebot_projection: Some(OneBotMessageProjection {
                peer_id: 30003, sender_user_id: 20002, real_id: 9, time: 1_794_567_891,
                sender_nickname: None, sub_type: Some("normal".into()), font: Some(0),
            }),
            observed_at_unix_ms: 10, source: EventSource::Recv,
        };
        let value: Value =
            serde_json::from_str(&message_event_json(10001, 9, &event, None).unwrap()).unwrap();
        assert_eq!(value["message"], json!([{"type":"forward","data":{"id":"res-1"}}]));
        assert_eq!(value["raw_message"], "[CQ:forward,id=res-1]");
    }

    #[test]
    fn rich_reply_event_uses_local_message_id_and_omits_unresolved_zero() {
        use caligo_model::wrapper_message::{
            WrapperBinding, WrapperElement, WrapperMessage, WrapperMessageEnvelope, WrapperReply,
            WrapperSource, WrapperText,
        };
        use crate::message_store::{ChatType, MessageIdentity, MessageStore};
        let mut store = MessageStore::in_memory(10001, None, None, 1);
        let target = store
            .insert_confirmed(
                MessageIdentity {
                    account_id: 10001,
                    chat_type: ChatType::Group,
                    peer_id: "30003".into(),
                    native_id: "9007199254740993".into(),
                },
                1,
                json!({"user_id": 20002}),
                json!("target"),
                1_794_567_891,
                Some(7),
            )
            .unwrap();
        assert_eq!(target, 1);
        let binding = WrapperBinding {
            account: "10001".into(),
            session_generation: 1,
            host_nonce: 9,
            wrapper_session: "nt_fixture".into(),
        };
        let event = |native_id: &str, seq: &str, reply_id: &str, reply_seq: &str, body: &str| {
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
                    elements: vec![
                        WrapperElement {
                            element_type: 7,
                            text_element: None,
                            voice: None,
                            image: None,
                            video: None,
                            file: None,
                            reply: Some(WrapperReply {
                                replay_msg_id: reply_id.into(),
                                replay_msg_seq: reply_seq.into(),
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
                            text_element: Some(WrapperText {
                                content: body.into(),
                                at_type: 0,
                                at_uid: String::new(),
                                at_nt_uid: String::new(),
                                at_tiny_id: String::new(),
                            }),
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
                },
            };
            MsgEvent {
                event_seq: 1,
                session_generation: 1,
                session: SessionKey::new("10001", SessionKind::Group, "30003"),
                direction: Direction::Incoming,
                sender: "20002".into(),
                native_id: NativeMessageId(native_id.into()),
                text: body.into(),
                platform_time: Some(1_794_567_891),
                wrapper_message: Some(envelope),
                onebot_projection: Some(OneBotMessageProjection {
                    peer_id: 30003,
                    sender_user_id: 20002,
                    real_id: 9,
                    time: 1_794_567_891,
                    sender_nickname: None,
                    sub_type: Some("normal".into()),
                    font: Some(0),
                }),
                observed_at_unix_ms: 10,
                source: EventSource::Recv,
            }
        };
        let local = event("9007199254740994", "8", "0", "7", "quoted");
        let value: Value =
            serde_json::from_str(&message_event_json(10001, 9, &local, Some(&store)).unwrap())
                .unwrap();
        assert_eq!(value["message"][0], json!({"type":"reply","data":{"id":1}}));
        assert_eq!(value["message"][1], json!({"type":"text","data":{"text":"quoted"}}));
        assert_eq!(value["raw_message"], "[CQ:reply,id=1]quoted");
        let missing = event("9007199254740995", "9", "0", "999", "no-target");
        let value: Value = serde_json::from_str(
            &message_event_json(10001, 9, &missing, Some(&store)).unwrap(),
        )
        .unwrap();
        assert_eq!(value["message"], json!([{"type":"text","data":{"text":"no-target"}}]));
        assert_eq!(value["raw_message"], "no-target");
    }

    #[test]
    fn message_event_requires_complete_explicit_v11_fields_and_keeps_text_literal() {
        let event = incoming_event(SessionKind::Group);
        let value: Value =
            serde_json::from_str(&message_event_json(10001, 9, &event, None).unwrap()).unwrap();
        assert_eq!(value["post_type"], "message");
        assert_eq!(value["message_type"], "group");
        assert_eq!(value["sub_type"], "normal");
        assert_eq!(value["message_id"], 9);
        assert_eq!(value["message"][0]["type"], "text");
        assert_eq!(value["message"][0]["data"]["text"], "hello [CQ:at,qq=1]");
        assert_eq!(value["raw_message"], "hello [CQ:at,qq=1]");
        assert_eq!(value["anonymous"], Value::Null);
        assert!(value["sender"].get("nickname").is_none());

        let mut incomplete = event;
        incomplete.onebot_projection.as_mut().unwrap().font = None;
        assert!(message_event_json(10001, 9, &incomplete, None).is_none());
        incomplete.onebot_projection.as_mut().unwrap().font = Some(0);
        incomplete.onebot_projection.as_mut().unwrap().sub_type = None;
        assert!(message_event_json(10001, 9, &incomplete, None).is_none());
    }
}
