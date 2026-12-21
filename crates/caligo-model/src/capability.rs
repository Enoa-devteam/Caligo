//! Fixed read-only host operations. The wire never carries executable scripts.

use serde::{Deserialize, Serialize};

pub const MAX_QUERY_BYTES: usize = 512 * 1024;
pub const MAX_QUERY_ITEMS: usize = 2048;
pub const MAX_QUERY_TIMEOUT_MS: u64 = 30_000;
pub const MAX_VOICE_BYTES: u32 = 16 * 1024 * 1024;
/// Hex encoding plus the typed response envelope must fit one IPC frame.
pub const MAX_VOICE_DOWNLOAD_BYTES: u32 = 128 * 1024;
pub const MAX_IMAGE_BYTES: u32 = 16 * 1024 * 1024;
pub const MAX_IMAGE_DOWNLOAD_BYTES: u32 = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryCapability {
    LoginInfo,
    SelfProfile,
    FriendList,
    GroupList,
    GroupInfo,
    GroupMembers,
    GroupMemberUid,
    UinToUid,
    UidToUin,
    MessagesById,
    VoiceInfo,
    VoiceDownload,
    ExactVoiceDownload,
    ImageInfo,
    ImageDownload,
    ForwardMessages,
}

impl QueryCapability {
    /// Single authority for the broker's bounded advertisement size.
    pub const ALL: &'static [Self] = &[
        Self::LoginInfo,
        Self::SelfProfile,
        Self::FriendList,
        Self::GroupList,
        Self::GroupInfo,
        Self::GroupMembers,
        Self::GroupMemberUid,
        Self::UinToUid,
        Self::UidToUin,
        Self::MessagesById,
        Self::VoiceInfo,
        Self::VoiceDownload,
        Self::ExactVoiceDownload,
        Self::ImageInfo,
        Self::ImageDownload,
        Self::ForwardMessages,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryScope {
    pub account: String,
    pub host_nonce: u64,
    pub session_generation: u64,
    pub connection_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "params",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum HostQuery {
    LoginInfo,
    /// One server-source refresh of the verified current account only.
    SelfProfile,
    FriendList,
    GroupList,
    GroupInfo {
        group_id: String,
    },
    GroupMembers {
        group_id: String,
        force_refresh: bool,
    },
    /// One group member's native UID plus display name, resolved from the
    /// bounded member snapshot. Only the UID/name cross IPC for @ sending.
    GroupMemberUid {
        group_id: String,
        user_id: String,
    },
    UinToUid {
        uin: String,
    },
    UidToUin {
        uid: String,
    },
    MessagesById {
        chat_type: u32,
        peer_uid: String,
        message_ids: Vec<String>,
    },
    /// Exact private incoming voice element. IDs are native decimal strings.
    VoiceInfo {
        peer_uid: String,
        message_id: String,
        element_id: String,
    },
    /// Fetch one identified incoming private Silk element into bounded owned bytes.
    VoiceDownload {
        peer_uid: String,
        message_id: String,
        element_id: String,
    },
    /// Download by durable sender, conversation and element identity.
    ExactVoiceDownload {
        chat_type: u32,
        peer_uid: String,
        sender_uin: String,
        message_id: String,
        element_id: String,
    },
    /// One admitted image element, identified by its exact conversation, sender and format.
    ImageInfo {
        chat_type: u32,
        peer_uid: String,
        sender_uin: String,
        message_id: String,
        element_id: String,
        format: crate::image::ImageFormat,
    },
    ImageDownload {
        chat_type: u32,
        peer_uid: String,
        sender_uin: String,
        message_id: String,
        element_id: String,
        format: crate::image::ImageFormat,
    },
    /// Expand one merged-forward card by exact conversation and native ids.
    /// `root_message_id` is the outer card; `parent_message_id` is the card
    /// being expanded (equal for a top-level card; a nested node id otherwise).
    ForwardMessages {
        chat_type: u32,
        peer_uid: String,
        root_message_id: String,
        parent_message_id: String,
    },
}

fn native_message_id(value: &str) -> bool {
    value.len() <= 128
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.bytes().any(|b| b != b'0')
}

pub fn positive_decimal(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.parse::<u64>().is_ok_and(|n| n > 0)
}

fn native_uid(value: &str) -> bool {
    value.starts_with("u_")
        && value.len() > 2
        && value.len() <= 130
        && value[2..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl QueryScope {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !positive_decimal(&self.account)
            || self.host_nonce == 0
            || self.session_generation == 0
            || self.connection_epoch == 0
        {
            return Err("invalid query scope");
        }
        Ok(())
    }
}

impl HostQuery {
    pub fn capability(&self) -> QueryCapability {
        match self {
            Self::LoginInfo => QueryCapability::LoginInfo,
            Self::SelfProfile => QueryCapability::SelfProfile,
            Self::FriendList => QueryCapability::FriendList,
            Self::GroupList => QueryCapability::GroupList,
            Self::GroupInfo { .. } => QueryCapability::GroupInfo,
            Self::GroupMembers { .. } => QueryCapability::GroupMembers,
            Self::GroupMemberUid { .. } => QueryCapability::GroupMemberUid,
            Self::UinToUid { .. } => QueryCapability::UinToUid,
            Self::UidToUin { .. } => QueryCapability::UidToUin,
            Self::MessagesById { .. } => QueryCapability::MessagesById,
            Self::VoiceInfo { .. } => QueryCapability::VoiceInfo,
            Self::VoiceDownload { .. } => QueryCapability::VoiceDownload,
            Self::ExactVoiceDownload { .. } => QueryCapability::ExactVoiceDownload,
            Self::ImageInfo { .. } => QueryCapability::ImageInfo,
            Self::ImageDownload { .. } => QueryCapability::ImageDownload,
            Self::ForwardMessages { .. } => QueryCapability::ForwardMessages,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::GroupInfo { group_id } | Self::GroupMembers { group_id, .. } if !positive_decimal(group_id) => Err("invalid group id"),
            Self::GroupMemberUid { group_id, user_id }
                if !positive_decimal(group_id) || !positive_decimal(user_id) =>
                Err("invalid group member identity"),
            Self::UinToUid { uin } if !positive_decimal(uin) => Err("invalid UIN"),
            Self::UidToUin { uid } if !native_uid(uid) => Err("invalid UID"),
            Self::VoiceInfo {
                peer_uid,
                message_id,
                element_id,
            }
            | Self::VoiceDownload {
                peer_uid,
                message_id,
                element_id,
            } if !native_uid(peer_uid)
                || !native_message_id(message_id)
                || !native_message_id(element_id) =>
            {
                Err("invalid voice element identity")
            }
            Self::MessagesById {
                chat_type,
                peer_uid,
                message_ids,
            } => {
                if !matches!(chat_type, 1 | 2)
                    || (*chat_type == 1 && !native_uid(peer_uid))
                    || (*chat_type == 2 && !positive_decimal(peer_uid))
                    || message_ids.is_empty()
                    || message_ids.len() > 64
                    || message_ids.iter().any(|id| {
                        id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_digit())
                    })
                {
                    return Err("invalid exact-message query");
                }
                let mut ids = std::collections::HashSet::new();
                if message_ids.iter().any(|id| !ids.insert(id)) {
                    return Err("duplicate message id");
                }
                Ok(())
            }
            Self::ExactVoiceDownload {
                chat_type,
                peer_uid,
                sender_uin,
                message_id,
                element_id,
            }
            | Self::ImageInfo {
                chat_type,
                peer_uid,
                sender_uin,
                message_id,
                element_id,
                format: _,
            }
            | Self::ImageDownload {
                chat_type,
                peer_uid,
                sender_uin,
                message_id,
                element_id,
                format: _,
            } if !match *chat_type {
                1 => native_uid(peer_uid),
                2 => positive_decimal(peer_uid),
                _ => false,
            } || !positive_decimal(sender_uin)
                || !native_message_id(message_id)
                || !native_message_id(element_id) =>
            {
                Err("invalid exact media identity")
            }
            Self::ForwardMessages {
                chat_type,
                peer_uid,
                root_message_id,
                parent_message_id,
            } if !matches!(*chat_type, 1 | 2)
                || !match *chat_type {
                    1 => native_uid(peer_uid),
                    2 => positive_decimal(peer_uid),
                    _ => false,
                }
                || !native_message_id(root_message_id)
                || !native_message_id(parent_message_id) =>
            {
                Err("invalid forward message query")
            }
            _ => Ok(()),
        }
    }
}

/// One bounded message node returned by native multi-forward expansion. The
/// wrapper record is validated like an inbound record; paths and credentials
/// never cross IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForwardMessageRecord {
    pub message: crate::wrapper_message::WrapperMessage,
    pub sender_nickname: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginInfo {
    pub user_id: String,
    pub nickname: String,
    pub online: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FriendInfo {
    pub user_id: String,
    pub nickname: String,
    pub remark: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupInfo {
    pub group_id: String,
    pub group_name: String,
    pub member_count: u32,
    pub max_member_count: u32,
}

/// A complete bounded member snapshot for one requested group. Native UID keys
/// and private profile fields are consumed in the bridge and never cross IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupMembers {
    pub group_id: String,
    pub members: Vec<GroupMember>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupMemberUid {
    pub group_id: String,
    pub user_id: String,
    pub uid: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupMember {
    pub user_id: String,
    pub nickname: String,
    pub card: String,
    pub sex: MemberSex,
    pub age: u32,
    pub level: String,
    pub qq_level: u32,
    pub join_time: String,
    pub last_sent_time: String,
    pub role: MemberRole,
    pub title: String,
    pub is_robot: bool,
    pub shut_up_timestamp: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberSex {
    Male,
    Female,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    Owner,
    Admin,
    Member,
}

impl GroupMembers {
    pub fn matches(&self, group_id: &str) -> bool {
        let timestamp = |v: &str| {
            !v.is_empty()
                && v.len() <= 20
                && v.bytes().all(|b| b.is_ascii_digit())
                && v.parse::<u64>().is_ok()
        };
        self.group_id == group_id
            && positive_decimal(group_id)
            && self.members.len() <= MAX_QUERY_ITEMS
            && self.members.iter().all(|m| {
                positive_decimal(&m.user_id)
                    && m.nickname.len() <= 4096
                    && m.card.len() <= 4096
                    && m.title.len() <= 4096
                    && timestamp(&m.level)
                    && timestamp(&m.join_time)
                    && timestamp(&m.last_sent_time)
            })
            && self
                .members
                .iter()
                .map(|m| &m.user_id)
                .collect::<std::collections::HashSet<_>>()
                .len()
                == self.members.len()
    }
}

/// Owned metadata only. The wrapper's local file path and media credentials
/// are excluded from the bridge protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceInfo {
    pub peer_uid: String,
    pub message_id: String,
    pub element_id: String,
    pub size: u32,
    pub md5: String,
}

impl VoiceInfo {
    fn matches(&self, peer_uid: &str, message_id: &str, element_id: &str, limit: u32) -> bool {
        self.peer_uid == peer_uid
            && (native_uid(peer_uid) || positive_decimal(peer_uid))
            && self.message_id == message_id
            && native_message_id(message_id)
            && self.element_id == element_id
            && native_message_id(element_id)
            && (1..=limit).contains(&self.size)
            && self.md5.len() == 32
            && self
                .md5
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceDownload {
    pub info: VoiceInfo,
    pub silk_hex: String,
}

/// Only owned, non-secret metadata crosses IPC. PNG is the first admitted format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageInfo {
    pub chat_type: u32,
    pub peer_uid: String,
    pub sender_uin: String,
    pub message_id: String,
    pub element_id: String,
    pub size: u32,
    pub md5: String,
    pub width: u32,
    pub height: u32,
    pub pic_type: u32,
    /// Admitted ordinary format. Older PNG-only stores default to PNG.
    #[serde(default)]
    pub format: crate::image::ImageFormat,
    /// Native media id when the wrapper exposes one. It is metadata, not part
    /// of message identity; older stores may omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_uuid: Option<String>,
}

impl ImageInfo {
    pub fn same_media(&self, other: &Self) -> bool {
        self.chat_type == other.chat_type
            && self.peer_uid == other.peer_uid
            && self.sender_uin == other.sender_uin
            && self.message_id == other.message_id
            && self.element_id == other.element_id
            && self.size == other.size
            && self.md5 == other.md5
            && self.width == other.width
            && self.height == other.height
            && self.pic_type == other.pic_type
            && self.format == other.format
            && match (&self.file_uuid, &other.file_uuid) {
                (Some(left), Some(right)) => left == right,
                _ => true,
            }
    }
    fn matches(&self, query: &HostQuery, limit: u32) -> bool {
        let (HostQuery::ImageInfo {
            chat_type,
            peer_uid,
            sender_uin,
            message_id,
            element_id,
            format,
        }
        | HostQuery::ImageDownload {
            chat_type,
            peer_uid,
            sender_uin,
            message_id,
            element_id,
            format,
        }) = query
        else {
            return false;
        };
        query.validate().is_ok()
            && self.chat_type == *chat_type
            && self.sender_uin == *sender_uin
            && self.size >= self.format.min_bytes()
            && self.peer_uid == *peer_uid
            && self.message_id == *message_id
            && self.element_id == *element_id
            && self.size <= limit
            && self.md5.len() == 32
            && self
                .md5
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && self.format == *format
            && self.format.accepts_pic_type(self.pic_type)
            && (1..=32768).contains(&self.width)
            && (1..=32768).contains(&self.height)
            && self.file_uuid.as_ref().is_none_or(|id| {
                !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
            })
            && u64::from(self.width) * u64::from(self.height) <= 100_000_000
    }
}

/// One video element admitted from D9 self-send readback (elementType 5).
/// The native readback is normalized to these bounded fields; paths, keys and
/// raw media bytes never cross IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoInfo {
    pub chat_type: u32,
    pub peer_uid: String,
    pub sender_uin: String,
    pub message_id: String,
    pub element_id: String,
    pub size: u32,
    pub md5: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
    /// Native media id when the wrapper exposes one (`fileUuid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_uuid: Option<String>,
}

impl VideoInfo {
    pub fn matches_element(
        &self,
        chat_type: u32,
        peer_uid: &str,
        sender_uin: &str,
        message_id: &str,
        element_id: &str,
    ) -> bool {
        let peer_ok = match chat_type {
            1 => native_uid(peer_uid),
            2 => positive_decimal(peer_uid),
            _ => false,
        };
        peer_ok
            && peer_uid == self.peer_uid
            && positive_decimal(sender_uin)
            && self.chat_type == chat_type
            && self.sender_uin == sender_uin
            && native_message_id(message_id)
            && self.message_id == message_id
            && native_message_id(element_id)
            && self.element_id == element_id
            && (1..=crate::video::MAX_SEND_BYTES as u32).contains(&self.size)
            && self.md5.len() == 32
            && self
                .md5
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && crate::video::valid_metadata(self.width, self.height, self.duration_ms)
            && self.file_uuid.as_ref().is_none_or(|id| {
                !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
            })
    }
}

/// Uploaded Caligo video resource. Bytes and cache paths stay in the daemon;
/// only bounded metadata crosses the action response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoUpload {
    pub upload_id: String,
    pub size: u32,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
    pub created_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
}

/// One bounded video upload request handed from the action layer to the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoUploadRequest {
    pub mp4: Vec<u8>,
    pub thumb_png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
}

/// Explicit video upload failure classes mapped to stable OneBot codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoUploadError {
    /// Bad container, missing video stream, invalid metadata or thumbnail.
    Invalid,
    /// Input exceeds the admitted byte bound.
    TooLarge,
    /// Media tools are not configured on this host.
    Unsupported,
    /// Media process timed out or was stopped.
    Timeout,
    /// Media process failed or produced an unusable output.
    Tool,
    /// Upload store capacity is exhausted.
    Capacity,
    /// Upload spool could not be written.
    Storage,
}

/// Internal resolved video resource shared by core handler and bridge dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSendResource {
    pub info: VideoUpload,
    pub video_path: String,
    pub thumb_path: String,
    pub thumb_sha256: String,
    pub thumb_size: u32,
}

pub const MAX_VIDEO_UPLOADS: usize = 8;
pub const VIDEO_UPLOAD_TTL_MS: u64 = 10 * 60 * 1000;
pub const MAX_VIDEO_UPLOAD_TOTAL_BYTES: usize =
    MAX_VIDEO_UPLOADS * crate::video::MAX_SEND_BYTES;

pub fn video_upload_id(value: &str) -> bool {
    value.len() <= 160 && value.starts_with("caligo-video-upload:")
}

/// One file element admitted from D9 self-send readback (elementType 3).
/// Incoming file elements remain explicitly unsupported. Paths and raw bytes
/// never cross IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileInfo {
    pub chat_type: u32,
    pub peer_uid: String,
    pub sender_uin: String,
    pub message_id: String,
    pub element_id: String,
    pub name: String,
    pub size: u32,
    pub md5: String,
    /// Native media id when the wrapper exposes one (`fileUuid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_uuid: Option<String>,
}

impl FileInfo {
    pub fn matches_element(
        &self,
        chat_type: u32,
        peer_uid: &str,
        sender_uin: &str,
        message_id: &str,
        element_id: &str,
    ) -> bool {
        let peer_ok = match chat_type {
            1 => native_uid(peer_uid),
            2 => positive_decimal(peer_uid),
            _ => false,
        };
        peer_ok
            && peer_uid == self.peer_uid
            && positive_decimal(sender_uin)
            && self.chat_type == chat_type
            && self.sender_uin == sender_uin
            && native_message_id(message_id)
            && self.message_id == message_id
            && native_message_id(element_id)
            && self.element_id == element_id
            && crate::file::valid_name(&self.name)
            && crate::file::supported_format(&self.name)
            && (1..=crate::file::MAX_SEND_BYTES as u32).contains(&self.size)
            && self.md5.len() == 32
            && self
                .md5
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && self.file_uuid.as_ref().is_none_or(|id| {
                !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
            })
    }
}

/// Uploaded Caligo file resource. Bytes and spool path stay in the daemon;
/// only bounded metadata crosses the action response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileUpload {
    pub upload_id: String,
    pub name: String,
    pub size: u32,
    pub sha256: String,
    pub created_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
}

/// One bounded file upload request handed from the action layer to the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileUploadRequest {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Explicit file upload failure classes mapped to stable OneBot codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileUploadError {
    /// Bad name, unsupported format, empty input or invalid metadata.
    Invalid,
    /// Input exceeds the admitted byte bound.
    TooLarge,
    /// File upload is not supported by this host.
    Unsupported,
    /// Upload store capacity is exhausted.
    Capacity,
    /// Upload spool could not be written.
    Storage,
}

/// Internal resolved file resource shared by core handler and bridge dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSendResource {
    pub info: FileUpload,
    pub file_path: String,
}

pub const MAX_FILE_UPLOADS: usize = 8;
pub const FILE_UPLOAD_TTL_MS: u64 = 10 * 60 * 1000;
pub const MAX_FILE_UPLOAD_TOTAL_BYTES: usize =
    MAX_FILE_UPLOADS * crate::file::MAX_SEND_BYTES;

pub fn file_upload_id(value: &str) -> bool {
    value.len() <= 160 && value.starts_with("caligo-file-upload:")
}

/// Uploaded Caligo image resource. Bytes stay in the daemon; only this
/// bounded metadata crosses the action response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageUpload {
    pub upload_id: String,
    pub size: u32,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub format: crate::image::ImageFormat,
    pub created_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageUploadError {
    /// Bad magic, truncated or malformed image bytes.
    Invalid,
    /// Recognized but unverified image format (BMP/APNG/SharpP/etc).
    UnsupportedFormat,
    /// Input exceeds the admitted byte bound.
    TooLarge,
    /// This host does not implement image upload.
    Unsupported,
    /// Upload store capacity is exhausted.
    Capacity,
    /// Upload store lock/storage unavailable.
    Storage,
}

pub const MAX_IMAGE_UPLOADS: usize = 8;
pub const IMAGE_UPLOAD_TTL_MS: u64 = 10 * 60 * 1000;
pub const MAX_IMAGE_UPLOAD_TOTAL_BYTES: usize = MAX_IMAGE_UPLOADS * crate::image::MAX_SEND_BYTES;

pub fn image_upload_id(value: &str) -> bool {
    value.len() <= 128 && value.starts_with("caligo-upload:")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageDownload {
    pub info: ImageInfo,
    pub image_hex: String,
}

fn direction_pic_type_valid(info: &ImageInfo, account: &str) -> bool {
    if info.sender_uin == account {
        info.format.accepts_self_pic_type(info.pic_type)
    } else {
        info.format.accepts_inbound_pic_type(info.pic_type)
    }
}

fn image_hex_bytes(download: &ImageDownload) -> Option<Vec<u8>> {
    let length = download.info.size as usize;
    if download.image_hex.len() != length.checked_mul(2)?
        || !download.image_hex.is_ascii()
    {
        return None;
    }
    if !download
        .image_hex
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return None;
    }
    (0..download.image_hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&download.image_hex[index..index + 2], 16).ok())
        .collect()
}

impl ImageDownload {
    fn valid_payload(&self) -> bool {
        let Some(bytes) = image_hex_bytes(self) else {
            return false;
        };
        let Ok(metadata) = crate::image::inspect(&bytes) else {
            return false;
        };
        metadata.format == self.info.format
            && metadata.width == self.info.width
            && metadata.height == self.info.height
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "data",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum QueryData {
    LoginInfo(LoginInfo),
    SelfProfile(LoginInfo),
    FriendList(Vec<FriendInfo>),
    GroupList(Vec<GroupInfo>),
    GroupInfo(GroupInfo),
    GroupMembers(GroupMembers),
    GroupMemberUid(GroupMemberUid),
    Uid(String),
    Uin(String),
    Messages(Vec<crate::wrapper_message::WrapperMessage>),
    VoiceInfo(VoiceInfo),
    VoiceDownload(VoiceDownload),
    ImageInfo(ImageInfo),
    ImageDownload(ImageDownload),
    ForwardMessages(Vec<ForwardMessageRecord>),
}

impl QueryData {
    pub fn validate_for(&self, query: &HostQuery, scope: &QueryScope) -> Result<(), &'static str> {
        let group_ok = |g: &GroupInfo| {
            positive_decimal(&g.group_id) && g.group_name.len() <= 4096
        };
        let valid = match (query, self) {
            (HostQuery::LoginInfo, Self::LoginInfo(info)) => {
                info.user_id == scope.account && info.nickname.len() <= 4096
            }
            (HostQuery::SelfProfile, Self::SelfProfile(info)) => {
                info.user_id == scope.account && info.online
                    && !info.nickname.trim().is_empty() && info.nickname.len() <= 4096
            }
            (HostQuery::FriendList, Self::FriendList(list)) => {
                list.len() <= MAX_QUERY_ITEMS
                    && list.iter().all(|f| {
                        positive_decimal(&f.user_id)
                            && f.nickname.len() <= 4096
                            && f.remark.len() <= 4096
                    })
                    && list
                        .iter()
                        .map(|f| &f.user_id)
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        == list.len()
            }
            (HostQuery::GroupList, Self::GroupList(list)) => {
                list.len() <= MAX_QUERY_ITEMS
                    && list.iter().all(|g| group_ok(g) && (g.max_member_count != 0 || g.member_count == 0))
                    && list
                        .iter()
                        .map(|g| &g.group_id)
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        == list.len()
            }
            (HostQuery::GroupInfo { group_id }, Self::GroupInfo(info)) => {
                &info.group_id == group_id && group_ok(info) && info.member_count <= info.max_member_count
            }
            (HostQuery::UinToUid { .. }, Self::Uid(uid)) => native_uid(uid),
            (HostQuery::GroupMembers { group_id, .. }, Self::GroupMembers(list)) => list.matches(group_id),
            (
                HostQuery::GroupMemberUid {
                    group_id,
                    user_id,
                },
                Self::GroupMemberUid(info),
            ) => {
                &info.group_id == group_id
                    && &info.user_id == user_id
                    && native_uid(&info.uid)
                    && info.name.len() <= 4096
            }
            (HostQuery::UidToUin { .. }, Self::Uin(uin)) => positive_decimal(uin),
            (HostQuery::ImageInfo { .. }, Self::ImageInfo(info)) => {
                info.matches(query, MAX_IMAGE_BYTES)
                    && direction_pic_type_valid(info, &scope.account)
            }
            (HostQuery::ImageDownload { .. }, Self::ImageDownload(download)) => {
                download.info.matches(query, MAX_IMAGE_DOWNLOAD_BYTES)
                    && direction_pic_type_valid(&download.info, &scope.account)
                    && download.valid_payload()
            }
            (
                HostQuery::VoiceInfo {
                    peer_uid,
                    message_id,
                    element_id,
                },
                Self::VoiceInfo(info),
            ) => info.matches(peer_uid, message_id, element_id, MAX_VOICE_BYTES),
            (
                HostQuery::VoiceDownload {
                    peer_uid,
                    message_id,
                    element_id,
                }
                | HostQuery::ExactVoiceDownload {
                    peer_uid,
                    message_id,
                    element_id,
                    ..
                },
                Self::VoiceDownload(download),
            ) => {
                let info = &download.info;
                query.validate().is_ok()
                    && info.matches(peer_uid, message_id, element_id, MAX_VOICE_DOWNLOAD_BYTES)
                    && download.silk_hex.len() == info.size as usize * 2
                    && download
                        .silk_hex
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    && (download.silk_hex.starts_with("232153494c4b5f5633")
                        || download.silk_hex.starts_with("02232153494c4b5f5633"))
            }
            (
                HostQuery::MessagesById {
                    chat_type,
                    peer_uid,
                    message_ids,
                },
                Self::Messages(list),
            ) => {
                let mut seen = std::collections::HashSet::new();
                list.len() == message_ids.len()
                    && list.iter().all(|record| {
                        record.chat_type == *chat_type
                            && &record.peer_uid == peer_uid
                            && message_ids.contains(&record.msg_id)
                            && seen.insert(&record.msg_id)
                    })
            }
            (HostQuery::ForwardMessages { .. }, Self::ForwardMessages(records)) => {
                !records.is_empty()
                    && records.len() <= crate::onebot_traits::MAX_FORWARD_EXPAND_NODES
                    && records.iter().all(|record| {
                        record.sender_nickname.len() <= 4096
                            && record.message.elements.len() <= 128
                            && record.message.elements.iter().all(|element| {
                                element.voice.is_none()
                                    && element.image.is_none()
                                    && element.video.is_none()
                                    && element.file.is_none()
                            })
                    })
            }
            _ => false,
        };
        if !valid {
            return Err("query response contract mismatch");
        }
        if let Self::Messages(records) = self {
            for record in records {
                let envelope = crate::wrapper_message::WrapperMessageEnvelope {
                    binding: crate::wrapper_message::WrapperBinding {
                        account: scope.account.clone(),
                        session_generation: scope.session_generation,
                        host_nonce: scope.host_nonce,
                        wrapper_session: "query-result".into(),
                    },
                    wrapper_session: "query-result".into(),
                    source: crate::wrapper_message::WrapperSource::Update,
                    observed_at_unix_ms: 1,
                    record: record.clone(),
                };
                envelope
                    .validate()
                    .map_err(|_| "invalid exact-message record")?;
            }
        }
        if let Self::ForwardMessages(records) = self {
            for record in records {
                let envelope = crate::wrapper_message::WrapperMessageEnvelope {
                    binding: crate::wrapper_message::WrapperBinding {
                        account: scope.account.clone(),
                        session_generation: scope.session_generation,
                        host_nonce: scope.host_nonce,
                        wrapper_session: "query-result".into(),
                    },
                    wrapper_session: "query-result".into(),
                    source: crate::wrapper_message::WrapperSource::Update,
                    observed_at_unix_ms: 1,
                    record: record.message.clone(),
                };
                envelope
                    .validate()
                    .map_err(|_| "invalid forward-message record")?;
            }
        }
        if serde_json::to_vec(self)
            .map_err(|_| "query encoding")?
            .len()
            > MAX_QUERY_BYTES
        {
            return Err("query response over budget");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    content = "data",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum QueryOutcome {
    Success(QueryData),
    Unsupported,
    NotReady,
    PermissionDenied,
    Rejected { code: i64, reason: String },
    Timeout,
    Disconnected,
    InvalidResponse,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn self_profile_has_no_target_and_cannot_be_satisfied_by_login_info() {
        let scope = QueryScope {account:"10001".into(),host_nonce:1,session_generation:2,connection_epoch:3};
        assert_eq!(serde_json::to_value(HostQuery::SelfProfile).unwrap(),serde_json::json!({"kind":"self_profile"}));
        assert!(serde_json::from_value::<HostQuery>(serde_json::json!({"kind":"self_profile","params":{"user_id":"10002"}})).is_err());
        let info=LoginInfo {user_id:"10001".into(),nickname:"Fresh".into(),online:true};
        assert!(QueryData::SelfProfile(info.clone()).validate_for(&HostQuery::SelfProfile,&scope).is_ok());
        assert!(QueryData::LoginInfo(info.clone()).validate_for(&HostQuery::SelfProfile,&scope).is_err());
        assert!(QueryData::SelfProfile(info.clone()).validate_for(&HostQuery::LoginInfo,&scope).is_err());
        for invalid in [LoginInfo {user_id:"10002".into(),..info.clone()}, LoginInfo {online:false,..info.clone()}, LoginInfo {nickname:" ".into(),..info}] {
            assert!(QueryData::SelfProfile(invalid).validate_for(&HostQuery::SelfProfile,&scope).is_err());
        }
        assert_eq!(QueryCapability::ALL.iter().filter(|&&c|c==QueryCapability::SelfProfile).count(),1);
    }

    #[test]
    fn fixed_operations_validate_identity_and_response_shape() {
        let scope = QueryScope {
            account: "10001".into(),
            host_nonce: 1,
            session_generation: 1,
            connection_epoch: 2,
        };
        assert!(scope.validate().is_ok());
        assert!(HostQuery::UinToUid { uin: "0".into() }.validate().is_err());
        assert!(HostQuery::UidToUin {
            uid: "arbitrary script".into()
        }
        .validate()
        .is_err());
        let query = HostQuery::GroupInfo {
            group_id: "20002".into(),
        };
        let info = GroupInfo {
            group_id: "30003".into(),
            group_name: "group".into(),
            member_count: 1,
            max_member_count: 2,
        };
        assert!(QueryData::GroupInfo(info)
            .validate_for(&query, &scope)
            .is_err());
        assert!(serde_json::from_str::<HostQuery>(r#"{"kind":"eval","params":"script"}"#).is_err());
        let empty = QueryData::FriendList(vec![]);
        assert!(empty.validate_for(&HostQuery::FriendList, &scope).is_ok());
        assert!(empty.validate_for(&HostQuery::GroupList, &scope).is_err());
    }

    #[test]
    fn image_format_direction_and_legacy_defaults_are_enforced() {
        use crate::image::ImageFormat;
        let scope = QueryScope {
            account: "10001".into(),
            host_nonce: 1,
            session_generation: 1,
            connection_epoch: 2,
        };
        let base = ImageInfo {
            chat_type: 1,
            peer_uid: "u_peer".into(),
            sender_uin: "20002".into(),
            message_id: "100".into(),
            element_id: "200".into(),
            size: 36,
            md5: "0123456789abcdef0123456789abcdef".into(),
            width: 1,
            height: 1,
            pic_type: 1000,
            format: ImageFormat::Jpeg,
            file_uuid: None,
        };
        let query = |format, sender_uin: &str| HostQuery::ImageInfo {
            chat_type: 1,
            peer_uid: "u_peer".into(),
            sender_uin: sender_uin.into(),
            message_id: "100".into(),
            element_id: "200".into(),
            format,
        };
        assert!(QueryData::ImageInfo(base.clone())
            .validate_for(&query(ImageFormat::Jpeg, "20002"), &scope)
            .is_ok());
        let mut foreign_png = base.clone();
        foreign_png.format = ImageFormat::Png;
        foreign_png.pic_type = 1000;
        assert!(QueryData::ImageInfo(foreign_png)
            .validate_for(&query(ImageFormat::Png, "20002"), &scope)
            .is_err());
        let mut self_png = base.clone();
        self_png.sender_uin = "10001".into();
        self_png.format = ImageFormat::Png;
        self_png.pic_type = 1000;
        assert!(QueryData::ImageInfo(self_png)
            .validate_for(&query(ImageFormat::Png, "10001"), &scope)
            .is_ok());
        let mut wrong_format = base.clone();
        assert!(QueryData::ImageInfo(wrong_format.clone())
            .validate_for(&query(ImageFormat::Webp, "20002"), &scope)
            .is_err());
        wrong_format.format = ImageFormat::Gif;
        wrong_format.pic_type = 2000;
        assert!(QueryData::ImageInfo(wrong_format)
            .validate_for(&query(ImageFormat::Gif, "20002"), &scope)
            .is_ok());
        let legacy: ImageInfo = serde_json::from_value(serde_json::json!({
            "chat_type":1,"peer_uid":"u_peer","sender_uin":"20002","message_id":"100",
            "element_id":"200","size":70,"md5":"e605ef58c3bb5f33463782ab90d58295",
            "width":1,"height":1,"pic_type":1001
        }))
        .unwrap();
        assert_eq!(legacy.format, ImageFormat::Png);
        assert!(QueryData::ImageInfo(legacy)
            .validate_for(&query(ImageFormat::Png, "20002"), &scope)
            .is_ok());

        let webp_hex = "524946461c000000574542505650384c0f0000002f000000000710fd8ffe0722a2ff0100";
        let mut webp = base;
        webp.format = ImageFormat::Webp;
        webp.pic_type = 1002;
        webp.size = 36;
        let download_query = HostQuery::ImageDownload {
            chat_type: 1,
            peer_uid: "u_peer".into(),
            sender_uin: "20002".into(),
            message_id: "100".into(),
            element_id: "200".into(),
            format: ImageFormat::Webp,
        };
        let good = ImageDownload {
            info: webp.clone(),
            image_hex: webp_hex.into(),
        };
        assert!(QueryData::ImageDownload(good.clone())
            .validate_for(&download_query, &scope)
            .is_ok());
        let mut wrong_bytes = good;
        wrong_bytes.image_hex = "474946383761010001008000000000000000002c000000000100010000080400010404003b".into();
        assert!(QueryData::ImageDownload(wrong_bytes)
            .validate_for(&download_query, &scope)
            .is_err());
    }

    #[test]
    fn forward_message_query_and_records_are_strictly_bounded() {
        let scope = QueryScope {
            account: "10001".into(),
            host_nonce: 1,
            session_generation: 1,
            connection_epoch: 2,
        };
        let query = HostQuery::ForwardMessages {
            chat_type: 2,
            peer_uid: "30003".into(),
            root_message_id: "9001".into(),
            parent_message_id: "9002".into(),
        };
        assert!(query.validate().is_ok());
        assert_eq!(query.capability(), QueryCapability::ForwardMessages);
        for invalid in [
            HostQuery::ForwardMessages {
                chat_type: 1,
                peer_uid: "30003".into(),
                root_message_id: "9001".into(),
                parent_message_id: "9002".into(),
            },
            HostQuery::ForwardMessages {
                chat_type: 2,
                peer_uid: "u_group".into(),
                root_message_id: "9001".into(),
                parent_message_id: "9002".into(),
            },
            HostQuery::ForwardMessages {
                chat_type: 2,
                peer_uid: "30003".into(),
                root_message_id: "0".into(),
                parent_message_id: "9002".into(),
            },
            HostQuery::ForwardMessages {
                chat_type: 2,
                peer_uid: "30003".into(),
                root_message_id: "9001".into(),
                parent_message_id: "not-a-number".into(),
            },
        ] {
            assert!(invalid.validate().is_err(), "{invalid:?}");
        }
        let record: ForwardMessageRecord = serde_json::from_value(serde_json::json!({
            "message": {
                "msgId":"9001","msgSeq":"1","msgRandom":"2","msgTime":"10",
                "clientSeq":null,"guildId":"","chatType":2,"msgType":2,"subMsgType":0,
                "peerUid":"30003","peerUin":"30003","senderUid":"u_member",
                "senderUin":"20002","sendStatus":null,
                "elements":[{"elementType":1,"textElement":{
                    "content":"hello","atType":0,"atUid":"","atNtUid":"","atTinyId":""
                }}]
            },
            "sender_nickname":"Member"
        }))
        .unwrap();
        let data = QueryData::ForwardMessages(vec![record.clone()]);
        assert!(data.validate_for(&query, &scope).is_ok());
        assert!(QueryData::ForwardMessages(vec![]).validate_for(&query, &scope).is_err());
        let mut bad_nickname = record.clone();
        bad_nickname.sender_nickname = "x".repeat(4097);
        assert!(QueryData::ForwardMessages(vec![bad_nickname])
            .validate_for(&query, &scope)
            .is_err());
        let mut bad_sender = record.clone();
        bad_sender.message.sender_uin = "0".into();
        assert!(QueryData::ForwardMessages(vec![bad_sender])
            .validate_for(&query, &scope)
            .is_err());
        let mut media = record;
        media.message.elements = vec![crate::wrapper_message::WrapperElement {
            element_type: 4,
            text_element: None,
            voice: Some(crate::wrapper_message::WrapperVoice {
                element_id: "1".into(),
                size: 1,
                md5: "0".repeat(32),
            }),
            image: None, video: None, file: None, reply: None, face: None,
            ark: None, markdown: None, multi_forward: None,
        }];
        assert!(QueryData::ForwardMessages(vec![media])
            .validate_for(&query, &scope)
            .is_err());
    }
}
