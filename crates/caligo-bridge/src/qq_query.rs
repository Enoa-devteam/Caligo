//! Fixed read-only wrapper query executor scripts.
//!
//! The scripts in this module are a closed enum of wrapper calls. The caller
//! executes them on the QQ owner thread through `qq_v8::exec_script`.

use caligo_model::capability::{
    HostQuery, QueryCapability, QueryData, QueryOutcome, QueryScope, MAX_IMAGE_BYTES,
    MAX_IMAGE_DOWNLOAD_BYTES, MAX_QUERY_BYTES, MAX_QUERY_TIMEOUT_MS, MAX_VOICE_BYTES,
    MAX_VOICE_DOWNLOAD_BYTES,
};
use serde_json::Value;

/// Capabilities with an implemented and bounded wrapper contract.
/// LoginInfo is served by the exact-profile owner adapter.
pub const SUPPORTED_CAPABILITIES: &[QueryCapability] = &[
    QueryCapability::UinToUid,
    QueryCapability::UidToUin,
    QueryCapability::MessagesById,
    QueryCapability::FriendList,
    QueryCapability::GroupList,
    QueryCapability::GroupInfo,
    QueryCapability::VoiceInfo,
    QueryCapability::VoiceDownload,
    QueryCapability::ExactVoiceDownload,
    QueryCapability::ImageInfo,
    QueryCapability::ImageDownload,
    QueryCapability::GroupMembers,
    QueryCapability::GroupMemberUid,
    QueryCapability::LoginInfo,
    QueryCapability::SelfProfile,
    QueryCapability::ForwardMessages,
];

pub fn supported_capabilities() -> &'static [QueryCapability] {
    // Newly admitted operations form a suffix bound to the exact pilot profile.
    &SUPPORTED_CAPABILITIES[..SUPPORTED_CAPABILITIES.len() - 10]
}

pub fn is_supported(query: &HostQuery) -> bool {
    supported_capabilities().contains(&query.capability())
}

/// Verify the paths of the modules actually mapped in the current process.
/// A caller-provided baseline label or installed version is insufficient.
pub fn matches_voice_profile(loaded_modules: &[String]) -> bool {
    use sha2::{Digest, Sha256};
    use std::io::Read as _;
    use std::path::Path;

    const MODULES: [(&str, &str); 3] = [
        (
            "wrapper.node",
            "0D8B94448F4DAFE7337B88D6A568B004224C37FCBE2BD1142C1AF7624FBD534C",
        ),
        (
            "QQNT.dll",
            "75B19E58A123B0513E99DF4DF3EBC6524478535BA44651024D6A20821F5086E5",
        ),
        (
            "major.node",
            "4564E402D1CF43A0F15982411596CF38B8D9B8FBC78F5E7CA717E27C24C74A07",
        ),
    ];
    MODULES.into_iter().all(|(name, expected)| {
        let mut paths = loaded_modules.iter().map(Path::new).filter(|path| {
            path.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
        });
        let Some(path) = paths.next() else {
            return false;
        };
        if paths.next().is_some() {
            return false;
        }
        let Ok(mut file) = std::fs::File::open(path) else {
            return false;
        };
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let Ok(count) = file.read(&mut buffer) else {
                return false;
            };
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        caligo_model::hex::hex_upper(hasher.finalize()) == expected
    })
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).expect("JSON string serialization is infallible")
}

fn kind(query: &HostQuery) -> &'static str {
    match query {
        HostQuery::LoginInfo => "login_info",
        HostQuery::SelfProfile => "self_profile",
        HostQuery::FriendList => "friend_list",
        HostQuery::GroupList => "group_list",
        HostQuery::GroupInfo { .. } => "group_info",
        HostQuery::GroupMembers { .. } => "group_members",
        HostQuery::GroupMemberUid { .. } => "group_member_uid",
        HostQuery::UinToUid { .. } => "uin_to_uid",
        HostQuery::UidToUin { .. } => "uid_to_uin",
        HostQuery::MessagesById { .. } => "messages_by_id",
        HostQuery::VoiceInfo { .. } => "voice_info",
        HostQuery::VoiceDownload { .. } => "voice_download",
        HostQuery::ExactVoiceDownload { .. } => "exact_voice_download",
        HostQuery::ImageInfo { .. } => "image_info",
        HostQuery::ImageDownload { .. } => "image_download",
        HostQuery::ForwardMessages { .. } => "forward_messages",
    }
}

fn query_args(query: &HostQuery) -> String {
    match query {
        HostQuery::UinToUid { uin } => format!("{{uin:{}}}", json_string(uin)),
        HostQuery::UidToUin { uid } => format!("{{uid:{}}}", json_string(uid)),
        HostQuery::MessagesById {
            chat_type,
            peer_uid,
            message_ids,
        } => format!(
            "{{chatType:{chat_type},peerUid:{},ids:{}}}",
            json_string(peer_uid),
            serde_json::to_string(message_ids).expect("message id serialization is infallible")
        ),
        HostQuery::GroupInfo { group_id } => format!("{{groupCode:{}}}", json_string(group_id)),
        HostQuery::GroupMembers { group_id, force_refresh } => format!("{{groupCode:{},forceRefresh:{force_refresh}}}",json_string(group_id)),
        HostQuery::GroupMemberUid { group_id, user_id } => format!(
            "{{groupCode:{},uin:{}}}",
            json_string(group_id),
            json_string(user_id)
        ),
        HostQuery::VoiceInfo {
            peer_uid,
            message_id,
            element_id,
        } => format!(
            "{{peerUid:{},msgId:{},elementId:{},maxBytes:{MAX_VOICE_BYTES}}}",
            json_string(peer_uid),
            json_string(message_id),
            json_string(element_id),
        ),
        HostQuery::VoiceDownload {
            peer_uid,
            message_id,
            element_id,
        } => format!(
            "{{peerUid:{},msgId:{},elementId:{},maxBytes:{MAX_VOICE_DOWNLOAD_BYTES}}}",
            json_string(peer_uid),
            json_string(message_id),
            json_string(element_id),
        ),
        HostQuery::ExactVoiceDownload { chat_type, peer_uid, sender_uin, message_id, element_id } => format!(
            "{{chatType:{chat_type},peerUid:{},senderUin:{},msgId:{},elementId:{},maxBytes:{MAX_VOICE_DOWNLOAD_BYTES}}}",
            json_string(peer_uid), json_string(sender_uin), json_string(message_id), json_string(element_id)
        ),
        HostQuery::ImageInfo { chat_type, peer_uid, sender_uin, message_id, element_id, format }
        | HostQuery::ImageDownload { chat_type, peer_uid, sender_uin, message_id, element_id, format } => format!(
            "{{chatType:{chat_type},peerUid:{},senderUin:{},msgId:{},elementId:{},maxBytes:{},format:{}}}",
            json_string(peer_uid), json_string(sender_uin), json_string(message_id), json_string(element_id),
            if matches!(query, HostQuery::ImageDownload { .. }) { MAX_IMAGE_DOWNLOAD_BYTES } else { MAX_IMAGE_BYTES },
            json_string(format.as_str())
        ),
        HostQuery::ForwardMessages { chat_type, peer_uid, root_message_id, parent_message_id } => format!(
            "{{chatType:{chat_type},peerUid:{},rootMsgId:{},parentMsgId:{}}}",
            json_string(peer_uid), json_string(root_message_id), json_string(parent_message_id)
        ),
        HostQuery::LoginInfo | HostQuery::SelfProfile | HostQuery::FriendList | HostQuery::GroupList => "{}".into(),
    }
}

const QUERY_STATE_JS: &str = r#"
  function live(p) {
    var b = R.queryBinding;
    return !R.stopped && R.queryPending.get(p.requestId) === p && p.status === 'pending' &&
      Date.now() < p.deadline && String(R.sid) === p.sid && b && b.sid === p.sid &&
      b.account === p.scope.account && b.hostNonce === p.scope.hostNonce &&
      b.sessionGeneration === p.scope.sessionGeneration && b.connectionEpoch === p.scope.connectionEpoch;
  }
  function validGroupListenerId(id, usesStringId) {
    if (!usesStringId) return Number.isSafeInteger(id) && id >= 0;
    // The pinned wrapper exports the unsigned native ID as decimal text. Zero denotes failed registration.
    return typeof id === 'string' && /^[1-9][0-9]{0,19}$/.test(id) &&
      (id.length < 20 || id <= '18446744073709551615');
  }
  function closeDetail(p) {
    if (!p.detailService || p.detailClosed) return;
    p.detailClosed = true;
    if (p.status !== 'success' && p.status !== 'rejected') R.queryGroupDetailBlocked = true;
    if (!p.detailRegistered) {
      R.queryGroupDetailBlocked = true;
      if (R.queryGroupDetailActive === p) R.queryGroupDetailActive = null;
      delete p.detailData;
      return;
    }
    try {
      p.detailService.removeKernelGroupListener(p.detailListenerId);
    } catch (e) {
      R.queryGroupDetailBlocked = true;
      p.status = 'invalid_response'; p.reason = 'group detail listener cleanup'; delete p.data;
    }
    if (R.queryGroupDetailActive === p) R.queryGroupDetailActive = null;
    delete p.detailData;
  }
  function observe(p, stage, value, keys) {
    try {
      function type(v) { return v === null ? 'null' : Array.isArray(v) ? 'array' : v instanceof Map ? 'map' : typeof v; }
      var fields = {value:type(value)};
      keys.slice(0,14).forEach(function(k) { fields[k] = type(value == null ? undefined : value[k]); });
      if (Array.isArray(value)) fields.length = Math.min(value.length,2048);
      if (value instanceof Map) fields.size = Math.min(value.size,2048);
      if (!p.diagnostics) p.diagnostics = [];
      if (p.diagnostics.length === 8) p.diagnostics.shift();
      p.diagnostics.push({stage:stage,fields:fields});
    } catch (e) {}
  }
"#;

const COMMON_JS: &str = r#"
  function reply(status, data, code, reason) {
    var out = {status:status};
    if (data !== undefined) out.data = data;
    if (code !== undefined) out.code = code;
    if (reason !== undefined) out.reason = reason;
    return JSON.stringify(out);
  }
  function plain(v, depth, seen) {
    if (depth > 12) throw new Error('response depth over budget');
    if (v === null || typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean') return v;
    if (typeof v !== 'object' || seen.indexOf(v) >= 0) throw new Error('non-owned response');
    seen.push(v); var out;
    if (Array.isArray(v)) { if (v.length > 2048) throw new Error('response array over budget'); out = []; for (var i=0; i<v.length; i++) out.push(plain(v[i], depth+1, seen)); }
    else { var keys = Object.keys(v); if (keys.length > 256) throw new Error('response object over budget'); out = {}; keys.forEach(function(k) { out[k] = plain(v[k], depth+1, seen); }); }
    seen.pop(); return out;
  }
  function terminal(p, status, code, reason) {
    if (R.queryPending.get(p.requestId) === p) { p.status = status; p.reason = reason; closeDetail(p); R.queryPending.delete(p.requestId); if (R.queryGroupActive === p) R.queryGroupActive = null; }
    return reply(p.status, undefined, code, p.reason);
  }
  function finish(p, data) {
    try {
      var copy = plain(data, 0, []);
      if (Buffer.byteLength(JSON.stringify(copy), 'utf8') > 524288) throw new Error('response over budget');
      if (R.queryPending.get(p.requestId) === p) { p.status = 'success'; p.data = copy; }
    } catch (e) { fail(p, String(e)); }
  }
  function fail(p, reason) {
    if (R.queryPending.get(p.requestId) === p) { p.status = 'invalid_response'; p.reason = String(reason).slice(0,160); }
  }
  function settle(value, p, callback) {
    Promise.resolve(value).then(function(v) { try { callback(v); } catch (e) { fail(p, e); } }, function(e) { fail(p, e); });
  }
  function sameScope(binding, scope, sid) {
    return binding && binding.account === scope.account && binding.hostNonce === scope.hostNonce &&
      binding.sessionGeneration === scope.sessionGeneration && binding.connectionEpoch === scope.connectionEpoch &&
      binding.sid === String(sid);
  }
  function noteMedia(R, row) {
    try {
      if (!Array.isArray(R.mediaDiagnostics)) R.mediaDiagnostics = [];
      if (R.mediaDiagnostics.length < 8) R.mediaDiagnostics.push(row);
    } catch (_) {}
  }
  function imageExtension(format) {
    if (format === 'png') return 'png';
    if (format === 'jpeg') return 'jpg';
    if (format === 'gif') return 'gif';
    if (format === 'webp') return 'webp';
    return null;
  }
  function imagePicTypeAllowed(format, picType, selfSent) {
    if (format === 'png') return selfSent ? (picType === 1000 || picType === 1001) : picType === 1001;
    if (format === 'jpeg') return picType === 1000 || picType === 1003;
    if (format === 'gif') return picType === 2000;
    if (format === 'webp') return picType === 1002;
    return false;
  }
  function imageMinBytes(format) {
    if (format === 'png') return 33;
    if (format === 'jpeg') return 4;
    if (format === 'gif') return 14;
    if (format === 'webp') return 20;
    return 1;
  }
  function imageInspectHeader(data) {
    try {
      function be16(o) { return (data[o] << 8) | data[o + 1]; }
      function le16(o) { return data[o] | (data[o + 1] << 8); }
      function le32(o) { return (data[o] | (data[o + 1] << 8) | (data[o + 2] << 16) | (data[o + 3] << 24)) >>> 0; }
      if (data.length >= 24 && data.subarray(0, 8).toString('hex') === '89504e470d0a1a0a' &&
          data.subarray(12, 16).toString('ascii') === 'IHDR') {
        return {format:'png', width:data.readUInt32BE(16), height:data.readUInt32BE(20)};
      }
      if (data.length >= 4 && data[0] === 0xFF && data[1] === 0xD8) {
        var at = 2;
        while (at + 4 <= data.length) {
          if (data[at] !== 0xFF) return null;
          while (at < data.length && data[at] === 0xFF) at++;
          if (at >= data.length) return null;
          var marker = data[at++];
          if (marker === 0xD9 || marker === 0xDA) return null;
          if (marker === 0x01 || (marker >= 0xD0 && marker <= 0xD7)) continue;
          if (at + 2 > data.length) return null;
          var len = be16(at);
          if (len < 2 || at + len > data.length) return null;
          if (marker >= 0xC0 && marker <= 0xCF && marker !== 0xC4 && marker !== 0xC8 && marker !== 0xCC) {
            if (len < 8) return null;
            return {format:'jpeg', height:be16(at + 3), width:be16(at + 5)};
          }
          at += len;
        }
        return null;
      }
      if (data.length >= 10 && (data.subarray(0, 6).toString('ascii') === 'GIF87a' ||
          data.subarray(0, 6).toString('ascii') === 'GIF89a')) {
        return {format:'gif', width:le16(6), height:le16(8)};
      }
      if (data.length >= 20 && data.subarray(0, 4).toString('ascii') === 'RIFF' &&
          data.subarray(8, 12).toString('ascii') === 'WEBP') {
        var chunk = data.subarray(12, 16).toString('ascii');
        if (chunk === 'VP8 ' && data.length >= 30)
          return {format:'webp', width:le16(26) & 0x3fff, height:le16(28) & 0x3fff};
        if (chunk === 'VP8L' && data.length >= 25) {
          var bits = le32(21);
          return {format:'webp', width:1 + (bits & 0x3fff), height:1 + ((bits >>> 14) & 0x3fff)};
        }
        if (chunk === 'VP8X' && data.length >= 30) {
          return {format:'webp',
            width:1 + (data[24] | (data[25] << 8) | (data[26] << 16)),
            height:1 + (data[27] | (data[28] << 8) | (data[29] << 16))};
        }
      }
    } catch (_) {}
    return null;
  }
  function startMediaDownload(R, p, service, info, chatType, voiceCache) {
    var fs = process.getBuiltinModule('node:fs');
    var path = process.getBuiltinModule('node:path');
    var os = process.getBuiltinModule('node:os');
    var crypto = process.getBuiltinModule('node:crypto');
    if (!fs || !path || !os || !crypto) throw new Error('voice file helpers unavailable');
    var root = fs.realpathSync(os.tmpdir());
    var format = typeof info.format === 'string' ? info.format : null;
    var image = imageExtension(format) !== null;
    var extension = image ? imageExtension(format) : null;
    var windows = process.platform === 'win32';
    var samePath = function (left, right) { return windows ? left.toLowerCase() === right.toLowerCase() : left === right; };
    var cacheFile = null;
    // Register the exact host-selected cache target before dispatch, never trust a callback-selected path.
    // QQ's Documents/Tencent Files directory may be a junction; bind the registered basename to its real parent.
    if (image && typeof service.getRichMediaFilePathForGuild === 'function') {
      var cacheName = info.md5 + '.' + extension;
      var rawCacheFile = service.getRichMediaFilePathForGuild({md5HexStr:info.md5,fileName:cacheName,
        elementType:2,elementSubType:0,thumbSize:0,needCreate:true,downloadType:1,file_uuid:''});
      if (typeof rawCacheFile !== 'string' || !path.isAbsolute(rawCacheFile) ||
          rawCacheFile !== path.normalize(rawCacheFile) ||
          (windows && !/^[a-zA-Z]:[\\/]/.test(rawCacheFile)) ||
          !samePath(path.basename(rawCacheFile),cacheName)) throw new Error('image cache path shape');
      var cacheParent = fs.realpathSync(path.dirname(rawCacheFile));
      if (typeof cacheParent !== 'string' || !path.isAbsolute(cacheParent) ||
          (windows && !/^[a-zA-Z]:[\\/]/.test(cacheParent))) throw new Error('image cache path shape');
      cacheFile = path.join(cacheParent, cacheName);
    }
    // The PTT path comes from the already matched wrapper element. The pilot
    // uses .amr for incoming voice and .silk for self-sent private/group voice.
    var voiceCachePath = voiceCache && voiceCache.path;
    if (pilot9936 && !image && typeof voiceCachePath === 'string' &&
        voiceCachePath.length <= 1024 && path.isAbsolute(voiceCachePath) &&
        voiceCachePath === path.normalize(voiceCachePath) &&
        (!windows || /^[a-zA-Z]:[\\/]/.test(voiceCachePath))) {
      var cacheParent = path.dirname(voiceCachePath);
      var cacheParts = cacheParent.split(path.sep);
      var month = cacheParts[cacheParts.length - 2];
      var expectedParent = [p.scope.account, 'nt_qq', 'nt_data', 'Ptt', month, 'Ori'].join(path.sep);
      if (/^[0-9]{4}-(0[1-9]|1[0-2])$/.test(month) &&
          samePath(cacheParts.slice(-6).join(path.sep), expectedParent) &&
          samePath(path.basename(voiceCachePath), info.md5 + voiceCache.extension)) {
        try {
          if (samePath(fs.realpathSync(cacheParent), cacheParent)) cacheFile = voiceCachePath;
        } catch (_) {}
      }
    }
    var directory = fs.mkdtempSync(path.join(root, 'caligo-media-'));
    var file = path.join(directory, image ? 'image.' + extension : 'voice.silk');
    function pttCallbackPath(value) {
      if (!pilot9936 || image || !voiceCache) return false;
      if (typeof value !== 'string' || !path.isAbsolute(value) || value !== path.normalize(value) ||
          (windows && !/^[a-zA-Z]:[\\/]/.test(value))) return false;
      var base = path.basename(value);
      if (base.indexOf(info.md5) !== 0) return false;
      if (voiceCache.extension && !base.endsWith(voiceCache.extension)) return false;
      var parent = path.dirname(value);
      var parts = parent.split(path.sep);
      var month = parts[parts.length - 2];
      var expected = [p.scope.account, 'nt_qq', 'nt_data', 'Ptt', month, 'Ori'].join(path.sep);
      return /^[0-9]{4}-(0[1-9]|1[0-2])$/.test(month) &&
        samePath(parts.slice(-6).join(path.sep), expected);
    }
    function callbackFile(result) {
      if (!result || typeof result.filePath !== 'string') return null;
      if (!image) {
        if (result.filePath === file) return file;
        if (cacheFile !== null && samePath(result.filePath, cacheFile)) return cacheFile;
        return pttCallbackPath(result.filePath) ? path.normalize(result.filePath) : null;
      }
      if (!path.isAbsolute(result.filePath)) return null;
      var normalized = path.normalize(result.filePath);
      var canonical = normalized;
      try {
        canonical = path.join(fs.realpathSync(path.dirname(normalized)), path.basename(normalized));
      } catch (_) {}
      if (samePath(normalized,file) || samePath(canonical,file)) return file;
      if (cacheFile && (samePath(canonical,cacheFile) || samePath(normalized,cacheFile))) return cacheFile;
      return null;
    }
    function cachedSelfChat(result, sourceFile) {
      // The hash-verified pilot reports null for self-sent private/group cached image callbacks.
      // Identity is already bound to the exact stored message/element and format-specific md5 path.
      if (!(pilot9936 && image && (chatType === 1 || chatType === 2) &&
        info.sender_uin === p.scope.account &&
        result && result.chatType === null && cacheFile !== null && sourceFile === cacheFile)) return false;
      // PNG picType 1001 was not part of the observed 1000 null-chat shape and stays strict.
      return format !== 'png' || info.pic_type === 1000;
    }
    function cachedVoice(result, sourceFile) {
      return !image && result && result.chatType === null && result.fileErrCode === '0' &&
        sourceFile !== null && ((cacheFile !== null && sourceFile === cacheFile) || pttCallbackPath(sourceFile));
    }
    function noteDownload(stage, result) {
      if (!image && !pilot9936) return;
      try {
        var row = {media:image ? 'image' : 'voice',stage:stage};
        if (stage === 'promise') row.result = result && result.result === 0 ? 'accepted' :
          (result && typeof result.result === 'number' ? 'rejected' : 'unknown');
        if (stage === 'callback') {
          row.message_matches = !!result && result.msgId === info.message_id;
          row.element_matches = !!result && result.msgElementId === info.element_id;
          row.chat_matches = !!result && result.chatType === chatType;
          var callbackChat = result && result.chatType;
          row.callback_chat = callbackChat === 1 ? 'private' : callbackChat === 2 ? 'group' :
            callbackChat === 0 ? 'zero' : callbackChat === '1' ? 'string_private' :
            callbackChat === '2' ? 'string_group' : callbackChat === undefined ? 'missing' :
            callbackChat === null ? 'null' : 'other';
          row.path_matches = !!result && result.filePath === file;
          row.registered_path_matches = callbackFile(result) !== null;
          row.error_is_string = !!result && typeof result.fileErrCode === 'string';
          try {
            var callbackPath = result && result.filePath;
            row.path_absolute = typeof callbackPath === 'string' && path.isAbsolute(callbackPath);
            row.path_normalized = typeof callbackPath === 'string' && callbackPath === path.normalize(callbackPath);
            if (typeof callbackPath === 'string') {
              var callbackBase = path.basename(callbackPath);
              row.path_md5_prefix = callbackBase.indexOf(info.md5) === 0;
              row.path_extension = callbackBase.endsWith('.amr') ? 'amr' :
                callbackBase.endsWith('.silk') ? 'silk' : 'other';
              var callbackParts = path.dirname(callbackPath).split(path.sep);
              var callbackMonth = callbackParts[callbackParts.length - 2];
              var callbackExpected = [p.scope.account, 'nt_qq', 'nt_data', 'Ptt', callbackMonth, 'Ori'].join(path.sep);
              row.path_under_ptt = callbackParts.length >= 6 &&
                /^[0-9]{4}-(0[1-9]|1[0-2])$/.test(callbackMonth) &&
                samePath(callbackParts.slice(-6).join(path.sep), callbackExpected);
            }
          } catch (_) {}
          row.error_is_zero = !!result && result.fileErrCode === '0';
          row.slot_matches = R.voiceDownload === complete;
          row.pending = !R.stopped && R.queryPending.get(p.requestId) === p &&
            p.status === 'pending' && Date.now() < p.deadline;
        }
        noteMedia(R, row);
      } catch (_) {}
    }
    function cleanup() {
      try {
        if (!fs.lstatSync(directory).isSymbolicLink() && fs.realpathSync(directory) === directory) {
          try { fs.unlinkSync(file); } catch (e) {}
          fs.rmdirSync(directory);
        }
      } catch (e) {}
    }
    function complete(result) {
      noteDownload('callback', result);
      var sourceFile = callbackFile(result);
      if (!result || result.msgId !== info.message_id || result.msgElementId !== info.element_id ||
          (result.chatType !== chatType && !cachedSelfChat(result, sourceFile) && !cachedVoice(result, sourceFile)) ||
          typeof result.fileErrCode !== 'string' ||
          sourceFile === null || R.voiceDownload !== complete) return;
      var descriptor;
      try {
        if (R.stopped || R.queryPending.get(p.requestId) !== p || p.status !== 'pending' || Date.now() >= p.deadline) return;
        if (result.fileErrCode !== '0') {
          p.status = 'rejected'; p.code = 502; p.reason = 'native voice download rejected';
          return;
        }
        var stats = fs.lstatSync(sourceFile);
        try {
          var head = Buffer.alloc(16);
          var hf = fs.openSync(sourceFile, 'r');
          var hn = fs.readSync(hf, head, 0, 16, 0);
          fs.closeSync(hf);
          var silkHeader = hn >= 9 && (head.subarray(0, 9).toString('ascii') === '#!SILK_V3' ||
            (head[0] === 2 && head.subarray(1, 10).toString('ascii') === '#!SILK_V3'));
          var amrHeader = hn >= 5 && head.subarray(0, 5).toString('ascii') === '#!AMR';
          var ext = path.extname(sourceFile).toLowerCase();
          if (pilot9936) noteMedia(R, {media:'voice', stage:'output_shape', size_matches:stats.size === info.size,
            silk_header:silkHeader, amr_header:amrHeader,
            extension:ext === '.amr' ? 'amr' : ext === '.silk' ? 'silk' : 'other'});
        } catch (_) {}
        var resolvedFile = fs.realpathSync(sourceFile);
        var resolvedMatches = image ? samePath(resolvedFile, sourceFile) : true;
        if (!stats.isFile() || !resolvedMatches || stats.size !== info.size) throw new Error('voice output shape');
        descriptor = fs.openSync(sourceFile, 'r');
        var opened = fs.fstatSync(descriptor);
        if (!opened.isFile() || opened.dev !== stats.dev || opened.ino !== stats.ino ||
            opened.size !== info.size) throw new Error('voice output changed');
        var data = Buffer.alloc(info.size);
        var offset = 0;
        while (offset < data.length) {
          var count = fs.readSync(descriptor, data, offset, data.length - offset, offset);
          if (!count) throw new Error('voice output truncated');
          offset += count;
        }
        if (fs.fstatSync(descriptor).size !== info.size ||
            crypto.createHash('md5').update(data).digest('hex') !== info.md5) throw new Error('voice output integrity');
        if (image) {
          var header = imageInspectHeader(data);
          if (!header || header.format !== format ||
              header.width !== info.width || header.height !== info.height)
            throw new Error('image output format');
          finish(p, {kind:'image_download',data:{info:info,image_hex:data.toString('hex')}});
        } else {
          if (data.subarray(0,9).toString('ascii') !== '#!SILK_V3' &&
              !(data[0] === 2 && data.subarray(1,10).toString('ascii') === '#!SILK_V3')) throw new Error('voice output format');
          finish(p, {kind:'voice_download',data:{info:info,silk_hex:data.toString('hex')}});
        }
        noteDownload('validated');
      } catch (e) { noteDownload('validation_failed'); fail(p, 'media output validation failed'); }
      finally {
        if (descriptor !== undefined) { try { fs.closeSync(descriptor); } catch (e) {} }
        cleanup();
        R.voiceDownload = null;
      }
    }
    // Keep the slot and its unique path until the exact callback, even if the
    // caller times out. Reuse could mistake a late native completion for a retry.
    R.voiceDownload = complete;
    try {
      noteDownload('dispatch');
      var result = service.downloadRichMedia({msgId:info.message_id,elementId:info.element_id,
        peerUid:info.peer_uid,chatType:chatType,fileModelId:'0',downSourceType:0,downloadSourceType:0,
        triggerType:1,thumbSize:0,downloadType:1,filePath:file});
      Promise.resolve(result).then(function(value) {
        noteDownload('promise', value);
        if (value && typeof value.result === 'number' && value.result !== 0 && R.voiceDownload === complete) {
          fail(p, 'voice download submission rejected');
        }
      }, function() { noteDownload('promise_rejected'); fail(p, 'voice download submission outcome unknown'); });
    } catch (e) { noteDownload('dispatch_threw'); fail(p, 'voice download submission outcome unknown'); }
  }
  function forwardUnsupported(message) {
    var error = new Error(message); error.forwardUnsupported = true; return error;
  }
  function forwardDec(value) { return typeof value === 'string' && /^[0-9]{1,128}$/.test(value); }
  function forwardPosDec(value) { return forwardDec(value) && /[1-9]/.test(value); }
  function forwardUid(value) {
    return typeof value === 'string' && /^u_[A-Za-z0-9_-]{1,128}$/.test(value);
  }
  function forwardTextElement(t) {
    if (!t || typeof t !== 'object' || Array.isArray(t) || typeof t.content !== 'string')
      throw new Error('forward text shape');
    var at = t.atType === undefined ? 0 : t.atType;
    if (!Number.isInteger(at) || at < 0 || at > 2) throw new Error('forward mention shape');
    var uid = '', nt = '', tiny = '';
    if (at === 1) {
      uid = 'all'; nt = 'all';
    } else if (at === 2) {
      uid = typeof t.atUid === 'string' ? t.atUid : '';
      nt = typeof t.atNtUid === 'string' ? t.atNtUid : '';
      tiny = typeof t.atTinyId === 'string' ? t.atTinyId : '';
      if (!forwardPosDec(uid) || !forwardUid(nt) ||
          !(tiny === '' || tiny === '0' || forwardPosDec(tiny)))
        throw new Error('forward mention identity');
    }
    return {content:t.content, atType:at, atUid:uid, atNtUid:nt, atTinyId:tiny};
  }
  function forwardElement(element, state) {
    if (!element || typeof element !== 'object' || Array.isArray(element))
      throw new Error('forward element shape');
    var t = element.textElement;
    var count = function (text) {
      state.bytes += Buffer.byteLength(text, 'utf8');
      if (state.bytes > 49152) throw new Error('forward text too large');
    };
    if (element.elementType === 1) {
      if (!t) throw new Error('forward text missing');
      var text = forwardTextElement(t);
      count(text.content);
      return {elementType:1, textElement:text};
    }
    if (element.elementType === 6) {
      var face = element.faceElement;
      var faceType = face && face.faceType === undefined ? 1 : face && face.faceType;
      if (t || element.replyElement || !face || !Number.isInteger(face.faceIndex) ||
          face.faceIndex < 0 || face.faceIndex > 2147483647 ||
          !Number.isInteger(faceType) || faceType < 0 || faceType > 6)
        throw new Error('forward face shape');
      return {elementType:6, face:{faceIndex:face.faceIndex, faceType:faceType}};
    }
    if (element.elementType === 7) {
      var reply = element.replyElement;
      if (!reply || typeof reply.replayMsgId !== 'string' ||
          !/^[1-9][0-9]{0,127}$/.test(reply.replayMsgId) ||
          typeof reply.replayMsgSeq !== 'string' ||
          !/^[1-9][0-9]{0,127}$/.test(reply.replayMsgSeq) ||
          (reply.sourceMsgText !== undefined && typeof reply.sourceMsgText !== 'string') ||
          (typeof reply.sourceMsgText === 'string' &&
            Buffer.byteLength(reply.sourceMsgText, 'utf8') > 4096))
        throw new Error('forward reply shape');
      var out = {elementType:7, reply:{replayMsgId:reply.replayMsgId,
        replayMsgSeq:reply.replayMsgSeq,
        sourceMsgText:typeof reply.sourceMsgText === 'string' ? reply.sourceMsgText : ''}};
      if (t !== undefined && t !== null) {
        if (typeof t !== 'object' || Array.isArray(t) || typeof t.content !== 'string' ||
            (t.atType !== undefined && t.atType !== 0) ||
            !(t.atUid === undefined || t.atUid === '' || t.atUid === '0') ||
            !(t.atNtUid === undefined || t.atNtUid === '' || t.atNtUid === null) ||
            !(t.atTinyId === undefined || t.atTinyId === '' || t.atTinyId === '0'))
          throw new Error('forward reply text shape');
        count(t.content);
        out.textElement = {content:t.content, atType:0, atUid:'', atNtUid:'', atTinyId:''};
      }
      return out;
    }
    if (element.elementType === 10) {
      var ark = element.arkElement;
      if (t || !ark || typeof ark.bytesData !== 'string' || ark.bytesData.length === 0)
        throw new Error('forward ark shape');
      if (Buffer.byteLength(ark.bytesData, 'utf8') > 49152)
        throw new Error('forward text too large');
      var parsed;
      try { parsed = JSON.parse(ark.bytesData); } catch (_) { throw new Error('forward ark shape'); }
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed))
        throw new Error('forward ark shape');
      count(ark.bytesData);
      return {elementType:10, ark:{bytesData:ark.bytesData}};
    }
    if (element.elementType === 14) {
      var markdown = element.markdownElement;
      if (t || !markdown || typeof markdown.content !== 'string' || markdown.content.length === 0)
        throw new Error('forward markdown shape');
      count(markdown.content);
      return {elementType:14, markdown:{content:markdown.content}};
    }
    if (element.elementType === 16) {
      var forward = element.multiForwardMsgElement;
      if (t || element.replyElement || !forward || typeof forward.resId !== 'string' ||
          forward.resId.length === 0 || forward.resId.length > 512 ||
          /\s/.test(forward.resId) ||
          (forward.fileName !== undefined && typeof forward.fileName !== 'string') ||
          (forward.xmlContent !== undefined && typeof forward.xmlContent !== 'string') ||
          (typeof forward.fileName === 'string' &&
            Buffer.byteLength(forward.fileName, 'utf8') > 4096) ||
          (typeof forward.xmlContent === 'string' &&
            Buffer.byteLength(forward.xmlContent, 'utf8') > 4096))
        throw new Error('forward card shape');
      return {elementType:16, multiForward:{resId:forward.resId,
        fileName:typeof forward.fileName === 'string' ? forward.fileName : '',
        xmlContent:typeof forward.xmlContent === 'string' ? forward.xmlContent : ''}};
    }
    throw forwardUnsupported('forward unsupported element');
  }
  function forwardRecord(m) {
    if (!m || typeof m !== 'object' || Array.isArray(m))
      throw new Error('forward record shape');
    var strings = ['msgId','msgSeq','msgRandom','msgTime','guildId','peerUid','peerUin',
      'senderUid','senderUin'];
    for (var i = 0; i < strings.length; i++) {
      if (typeof m[strings[i]] !== 'string') throw new Error('forward record field');
    }
    if (!/^[1-9][0-9]{0,127}$/.test(m.msgId) || !forwardDec(m.msgSeq) ||
        !forwardDec(m.msgRandom) || !/^[0-9]{1,20}$/.test(m.msgTime))
      throw new Error('forward message identity');
    if (!forwardUid(m.senderUid) || !/^[1-9][0-9]{0,19}$/.test(m.senderUin))
      throw new Error('forward sender identity');
    if (!Number.isInteger(m.chatType) || (m.chatType !== 1 && m.chatType !== 2) ||
        !Number.isInteger(m.msgType) || m.msgType < 0 ||
        !Number.isInteger(m.subMsgType) || m.subMsgType < 0 ||
        m.guildId.length > 128)
      throw new Error('forward message shape');
    var peerOk = m.chatType === 1
      ? forwardUid(m.peerUid) && forwardPosDec(m.peerUin)
      : forwardPosDec(m.peerUid) && m.peerUid === m.peerUin && forwardPosDec(m.peerUin);
    if (!peerOk) throw new Error('forward peer shape');
    if (m.clientSeq !== undefined && m.clientSeq !== null &&
        (typeof m.clientSeq !== 'string' || !forwardDec(m.clientSeq)))
      throw new Error('forward client sequence');
    if (m.sendStatus !== undefined && m.sendStatus !== null &&
        (!Number.isInteger(m.sendStatus) || m.sendStatus < 0 || m.sendStatus > 3))
      throw new Error('forward status shape');
    var nickname = '';
    if (m.sendNickName !== undefined && m.sendNickName !== null) {
      if (typeof m.sendNickName !== 'string') throw new Error('forward nickname shape');
      nickname = m.sendNickName;
    }
    if (m.sendMemberName !== undefined && m.sendMemberName !== null) {
      if (typeof m.sendMemberName !== 'string') throw new Error('forward nickname shape');
      if (!nickname) nickname = m.sendMemberName;
    }
    if (Buffer.byteLength(nickname, 'utf8') > 4096 || /[\u0000-\u001f\u007f]/.test(nickname))
      throw new Error('forward nickname shape');
    if (!Array.isArray(m.elements) || m.elements.length < 1 || m.elements.length > 128)
      throw new Error('forward elements shape');
    var state = {bytes:0}, elements = [];
    for (var j = 0; j < m.elements.length; j++) {
      elements.push(forwardElement(m.elements[j], state));
    }
    return {message:{msgId:m.msgId, msgSeq:m.msgSeq, msgRandom:m.msgRandom, msgTime:m.msgTime,
      clientSeq:m.clientSeq === undefined ? null : m.clientSeq, guildId:m.guildId,
      chatType:m.chatType, msgType:m.msgType, subMsgType:m.subMsgType,
      peerUid:m.peerUid, peerUin:m.peerUin, senderUid:m.senderUid, senderUin:m.senderUin,
      sendStatus:m.sendStatus === undefined ? null : m.sendStatus, elements:elements},
      sender_nickname:nickname};
  }
"#;

/// Build a fixed start script. Registration precedes every wrapper API call.
pub fn build_query_start_js(
    request_id: &str,
    scope: &QueryScope,
    query: &HostQuery,
    timeout_ms: u64,
) -> String {
    build_profile_query_start_js(request_id, scope, query, timeout_ms, false)
}

/// `pilot_9_9_36` is true only for the hash-verified 9.9.36-53644 profile.
pub fn build_profile_query_start_js(
    request_id: &str,
    scope: &QueryScope,
    query: &HostQuery,
    timeout_ms: u64,
    pilot_9_9_36: bool,
) -> String {
    let timeout_ms = timeout_ms.min(MAX_QUERY_TIMEOUT_MS);
    let mut js = String::from(
        r#"(function() {
  var G = globalThis, R = G.__caligo_d8;
  var requestId = __REQUEST__, scope = {account:__ACCOUNT__,hostNonce:__NONCE__,sessionGeneration:__GEN__,connectionEpoch:__EPOCH__};
  var queryKind = __KIND__, args = __ARGS__, timeoutMs = __TIMEOUT__;
  var pilot9936 = __PILOT_9_9_36__;
"#,
    );
    js.push_str(QUERY_STATE_JS);
    js.push_str(COMMON_JS);
    js.push_str(
        r#"  try {
    if (!R || typeof R !== 'object' || !R.session || !R.sid) return reply('not_ready', undefined, undefined, 'd8 session missing');
    if (R.stopped) return reply('not_ready', undefined, undefined, 'd8 session stopped');
    if (!(R.queryPending instanceof Map)) {
      if (R.queryPending !== undefined) return reply('rejected', undefined, 409, 'pending store shape');
      R.queryPending = new Map();
    }
    var binding = {account:scope.account,hostNonce:scope.hostNonce,sessionGeneration:scope.sessionGeneration,connectionEpoch:scope.connectionEpoch,sid:String(R.sid)};
    if (R.queryBinding && !sameScope(R.queryBinding, scope, R.sid)) {
      var sameIdentity = R.queryBinding.account === scope.account && R.queryBinding.hostNonce === scope.hostNonce && R.queryBinding.sessionGeneration === scope.sessionGeneration;
      if (!sameIdentity) return reply('rejected', undefined, 409, 'scope binding mismatch');
      R.queryPending.forEach(function(old, oldId) { if (old.sid !== String(R.sid) || old.scope.connectionEpoch !== scope.connectionEpoch) { closeDetail(old); old.status = 'disconnected'; R.queryPending.delete(oldId); if (R.queryGroupActive === old) R.queryGroupActive = null; } });
      R.queryBinding = binding;
    }
    if (!R.queryBinding) R.queryBinding = binding;
    if (R.queryPending.size >= 32) return reply('not_ready', undefined, undefined, 'pending capacity');
    if (R.queryPending.has(requestId)) return reply('rejected', undefined, 409, 'duplicate request');
    if (typeof requestId !== 'string' || requestId.length === 0 || requestId.length > 128 || timeoutMs < 1) return reply('rejected', undefined, 400, 'invalid request');
    var p = {requestId:requestId,kind:queryKind,scope:scope,sid:String(R.sid),status:'pending',deadline:Date.now()+timeoutMs};
    R.queryPending.set(requestId, p);

    if (queryKind === 'login_info') { return terminal(p, 'not_ready', undefined, 'current account source not verified'); }
    if (queryKind === 'uin_to_uid' || queryKind === 'uid_to_uin') {
      var profile = R.session.getProfileService && R.session.getProfileService();
      var method = queryKind === 'uin_to_uid' ? profile && profile.getUidByUin : profile && profile.getUinByUid;
      if (!profile || typeof method !== 'function') { return terminal(p, 'unsupported'); }
      var key = queryKind === 'uin_to_uid' ? args.uin : args.uid;
      var result = method.call(profile, 'FriendsServiceImpl', [key]);
      settle(result, p, function(map) {
        if (!(map instanceof Map)) throw new Error('mapping result is not Map');
        var value = Map.prototype.get.call(map, key);
        if (typeof value !== 'string') throw new Error('mapping key missing');
        if (queryKind === 'uin_to_uid' && !/^u_[A-Za-z0-9_-]{1,128}$/.test(value)) throw new Error('invalid uid');
        if (queryKind === 'uid_to_uin' && !/^[1-9][0-9]{0,19}$/.test(value)) throw new Error('invalid uin');
        finish(p, queryKind === 'uin_to_uid' ? {kind:'uid',data:value} : {kind:'uin',data:value});
      });
      return reply('pending');
    }
    if (queryKind === 'messages_by_id') {
      var msg = R.session.getMsgService && R.session.getMsgService();
      if (!msg || typeof msg.getMsgsByMsgId !== 'function') { return terminal(p, 'unsupported'); }
      var peer = {chatType:args.chatType,peerUid:args.peerUid};
      settle(msg.getMsgsByMsgId.call(msg, peer, args.ids), p, function(value) {
        if (!value || (value.result !== undefined && value.result !== 0) || (value.errCode !== undefined && value.errCode !== 0) || !Array.isArray(value.msgList)) throw new Error('message result shape');
        var records = value.msgList.map(function(m) {
          var required = ['msgId','msgSeq','msgRandom','msgTime','guildId','chatType','msgType','subMsgType','peerUid','peerUin','senderUid','senderUin','elements'];
          if (!m || typeof m !== 'object') throw new Error('message shape');
          for (var i=0; i<required.length; i++) if (!(required[i] in m)) throw new Error('message field missing');
          var strings = ['msgId','msgSeq','msgRandom','msgTime','guildId','peerUid','peerUin','senderUid','senderUin'];
          for (var j=0; j<strings.length; j++) if (typeof m[strings[j]] !== 'string') throw new Error('message string shape');
          if (m.clientSeq !== undefined && m.clientSeq !== null && typeof m.clientSeq !== 'string') throw new Error('message client sequence shape');
          if (!Number.isInteger(m.chatType) || !Number.isInteger(m.msgType) || !Number.isInteger(m.subMsgType) || (m.sendStatus !== undefined && m.sendStatus !== null && !Number.isInteger(m.sendStatus))) throw new Error('message numeric shape');
          return {msgId:m.msgId,msgSeq:m.msgSeq,msgRandom:m.msgRandom,msgTime:m.msgTime,clientSeq:m.clientSeq === undefined ? null : m.clientSeq,guildId:m.guildId,chatType:m.chatType,msgType:m.msgType,subMsgType:m.subMsgType,peerUid:m.peerUid,peerUin:m.peerUin,senderUid:m.senderUid,senderUin:m.senderUin,sendStatus:m.sendStatus === undefined ? null : m.sendStatus,elements:plain(m.elements,0,[])};
        });
        finish(p, {kind:'messages',data:records});
      });
      return reply('pending');
    }
    if (queryKind === 'forward_messages') {
      var forwardService = R.session.getMsgService && R.session.getMsgService();
      if (!forwardService || typeof forwardService.getMultiMsg !== 'function') {
        return terminal(p, 'unsupported');
      }
      var forwardPeer = {chatType:args.chatType,peerUid:args.peerUid,guildId:''};
      settle(forwardService.getMultiMsg.call(forwardService, forwardPeer, args.rootMsgId, args.parentMsgId),
        p, function(value) {
        if (R.stopped || R.queryPending.get(requestId) !== p || p.status !== 'pending' ||
            Date.now() >= p.deadline) return;
        if (value && (value.result === 0 || value.result === undefined) &&
            Array.isArray(value.msgList) && value.msgList.length === 0) {
          p.status = 'rejected'; p.code = 404; p.reason = 'forward message unavailable';
          closeDetail(p);
          return;
        }
        if (!value || value.result !== 0 || !Array.isArray(value.msgList))
          throw new Error('forward result shape');
        if (value.msgList.length < 1 || value.msgList.length > 500)
          throw new Error('forward result size');
        function forwardFinish(list) {
          var forwardRecords = [];
          for (var i = 0; i < list.length; i++) {
            try {
              forwardRecords.push(forwardRecord(list[i]));
            } catch (e) {
              if (e && e.forwardUnsupported) {
                p.status = 'rejected'; p.code = 422;
                p.reason = 'forward contains unsupported element';
                closeDetail(p);
                return;
              }
              throw e;
            }
          }
          finish(p, {kind:'forward_messages', data:forwardRecords});
        }
        var forwardMissing = [], forwardSeen = {};
        function forwardNeedUid(uid) {
          if (!forwardUid(uid) || Object.prototype.hasOwnProperty.call(forwardSeen, uid)) return;
          forwardSeen[uid] = true; forwardMissing.push(uid);
        }
        for (var k = 0; k < value.msgList.length; k++) {
          var raw = value.msgList[k];
          if (!raw || typeof raw !== 'object' || Array.isArray(raw)) continue;
          if ((typeof raw.senderUin !== 'string' || raw.senderUin === '' || raw.senderUin === '0') &&
              typeof raw.senderUid === 'string') forwardNeedUid(raw.senderUid);
          if (raw.chatType === 1 &&
              (typeof raw.peerUin !== 'string' || raw.peerUin === '' || raw.peerUin === '0') &&
              typeof raw.peerUid === 'string') forwardNeedUid(raw.peerUid);
        }
        function forwardComplete(rawMessage, uinFor) {
          if (!rawMessage || typeof rawMessage !== 'object' || Array.isArray(rawMessage))
            return rawMessage;
          var out = rawMessage, copied = false;
          function copy() { if (!copied) { out = Object.assign({}, rawMessage); copied = true; } }
          if ((typeof rawMessage.senderUin !== 'string' ||
              rawMessage.senderUin === '' || rawMessage.senderUin === '0') &&
              typeof rawMessage.senderUid === 'string') {
            var su = uinFor(rawMessage.senderUid);
            if (/^[1-9][0-9]{0,19}$/.test(su)) { copy(); out.senderUin = su; }
          }
          if (rawMessage.chatType === 1) {
            if ((typeof rawMessage.peerUin !== 'string' ||
                rawMessage.peerUin === '' || rawMessage.peerUin === '0') &&
                typeof rawMessage.peerUid === 'string') {
              var pu = uinFor(rawMessage.peerUid);
              if (/^[1-9][0-9]{0,19}$/.test(pu)) { copy(); out.peerUin = pu; }
            }
          } else if (rawMessage.chatType === 2 && forwardPosDec(rawMessage.peerUid) &&
              (typeof rawMessage.peerUin !== 'string' ||
                rawMessage.peerUin === '' || rawMessage.peerUin === '0')) {
            copy(); out.peerUin = rawMessage.peerUid;
          }
          return out;
        }
        if (!forwardMissing.length) {
          forwardFinish(value.msgList.map(function(rawMessage) {
            return forwardComplete(rawMessage, function() { return ''; });
          }));
          return;
        }
        var forwardProfile = R.session.getProfileService && R.session.getProfileService();
        if (!forwardProfile || typeof forwardProfile.getUinByUid !== 'function') {
          throw new Error('forward uin resolution unavailable');
        }
        settle(forwardProfile.getUinByUid.call(forwardProfile, 'FriendsServiceImpl', forwardMissing),
          p, function(map) {
          if (R.stopped || R.queryPending.get(requestId) !== p || p.status !== 'pending' ||
              Date.now() >= p.deadline) return;
          if (!(map instanceof Map)) throw new Error('forward uin map shape');
          var resolved = value.msgList.map(function(rawMessage) {
            return forwardComplete(rawMessage, function(uid) {
              var found = Map.prototype.get.call(map, uid);
              if (typeof found === 'string') return found;
              if (typeof found === 'number' && Number.isSafeInteger(found) && found > 0)
                return String(found);
              return '';
            });
          });
          forwardFinish(resolved);
        });
      });
      return reply('pending');
    }
    if (queryKind === 'voice_info' || queryKind === 'voice_download' || queryKind === 'exact_voice_download') {
      var voiceService = R.session.getMsgService && R.session.getMsgService();
      if (!voiceService || typeof voiceService.getMsgsByMsgId !== 'function') return terminal(p, 'unsupported');
      var exact = queryKind === 'exact_voice_download';
      var download = queryKind !== 'voice_info';
      var chatType = exact ? args.chatType : 1;
      if (download && (typeof voiceService.downloadRichMedia !== 'function' ||
          !R.listener || typeof R.listener.onRichMediaDownloadComplete !== 'function' ||
          typeof process.getBuiltinModule !== 'function')) return terminal(p, 'unsupported');
      if (download && R.voiceDownload) return terminal(p, 'rejected', 409, 'voice download already in flight');
      if (download && pilot9936) noteMedia(R, {media:'voice',stage:'readback'});
      settle(voiceService.getMsgsByMsgId({chatType:chatType,peerUid:args.peerUid,guildId:''}, [args.msgId]), p, function(value) {
        if (R.stopped || R.queryPending.get(requestId) !== p || p.status !== 'pending' || Date.now() >= p.deadline) return;
        if (!value || value.result !== 0 || !Array.isArray(value.msgList) || value.msgList.length !== 1) {
          if (value && value.result === 0 && Array.isArray(value.msgList) && value.msgList.length === 0) {
            terminal(p, 'rejected', 404, 'voice message unavailable');
            return;
          }
          throw new Error('voice message readback shape');
        }
        var message = value.msgList[0];
        if (!message || message.msgId !== args.msgId || message.chatType !== chatType || message.peerUid !== args.peerUid ||
            typeof message.senderUin !== 'string' || !/^[1-9][0-9]{0,19}$/.test(message.senderUin) ||
            (exact && (message.senderUin !== args.senderUin ||
              (chatType === 2 && message.peerUin !== args.peerUid) ||
              (message.senderUin === scope.account && message.sendStatus !== 2))) ||
            (chatType === 1 && message.senderUin !== scope.account && message.senderUid !== args.peerUid) ||
            (!exact && message.senderUin === scope.account) ||
            !Array.isArray(message.elements) || message.elements.length > 128) throw new Error('voice message identity');
        var matches = message.elements.filter(function(item) { return item && item.elementId === args.elementId; });
        if (matches.length !== 1 || matches[0].elementType !== 4 || !matches[0].pttElement) throw new Error('voice element identity');
        var voice = matches[0].pttElement;
        if (typeof voice.fileSize !== 'string' || !/^[1-9][0-9]{0,7}$/.test(voice.fileSize) ||
            Number(voice.fileSize) > args.maxBytes || typeof voice.md5HexStr !== 'string' ||
            !/^[0-9a-fA-F]{32}$/.test(voice.md5HexStr)) throw new Error('voice metadata shape');
        var info = {peer_uid:args.peerUid,message_id:args.msgId,element_id:args.elementId,
          size:Number(voice.fileSize),md5:voice.md5HexStr.toLowerCase()};
        if (!download) {
          finish(p, {kind:'voice_info',data:info});
          return;
        }
        if (R.voiceDownload) { p.status = 'rejected'; p.code = 409; return; }
        if (pilot9936) noteMedia(R, {media:'voice',stage:'readback_matched'});
        var voiceCache = null;
        if (pilot9936) {
          if (!exact || (chatType === 2 && message.senderUin !== scope.account)) {
            voiceCache = {path:voice.filePath,extension:'.amr'};
          } else if ((chatType === 1 || chatType === 2) && message.senderUin === scope.account && message.sendStatus === 2) {
            voiceCache = {path:voice.filePath,extension:'.silk'};
          }
        }
        startMediaDownload(R, p, voiceService, info, chatType, voiceCache);
      });
      return reply('pending');
    }
    if (queryKind === 'image_info' || queryKind === 'image_download') {
      var imageService = R.session.getMsgService && R.session.getMsgService();
      if (!imageService || typeof imageService.getMsgsByMsgId !== 'function') return terminal(p, 'unsupported');
      var imageDownload = queryKind === 'image_download';
      if (imageDownload && (typeof imageService.downloadRichMedia !== 'function' ||
          !R.listener || typeof R.listener.onRichMediaDownloadComplete !== 'function' ||
          typeof process.getBuiltinModule !== 'function')) return terminal(p, 'unsupported');
      if (imageDownload && R.voiceDownload) return terminal(p, 'rejected', 409, 'media download already in flight');
      var imageFormat = args.format;
      var selfSent = args.senderUin === scope.account;
      if (imageExtension(imageFormat) === null) return terminal(p, 'unsupported');
      var formatCaps = selfSent
        ? (R.imageOutbound && R.imageOutbound[args.chatType])
        : (R.imageInbound && R.imageInbound[args.chatType]);
      var formatAllowed = Array.isArray(formatCaps)
        ? formatCaps.indexOf(imageFormat) >= 0 : imageFormat === 'png';
      if (!formatAllowed) return terminal(p, 'unsupported');
      settle(imageService.getMsgsByMsgId({chatType:args.chatType,peerUid:args.peerUid,guildId:''}, [args.msgId]), p, function(value) {
        if (R.stopped || R.queryPending.get(requestId) !== p || p.status !== 'pending' || Date.now() >= p.deadline) return;
        if (value && (value.result !== 0 || (Array.isArray(value.msgList) && value.msgList.length === 0))) {
          terminal(p, 'rejected', 404, 'image message unavailable');
          return;
        }
        if (!value || !Array.isArray(value.msgList) || value.msgList.length !== 1) throw new Error('image readback shape');
        var m = value.msgList[0];
        if (!m || m.msgId !== args.msgId || m.chatType !== args.chatType || m.peerUid !== args.peerUid ||
            m.senderUin !== args.senderUin || (m.senderUin === scope.account && m.sendStatus !== 2) ||
            (args.chatType === 1 && m.senderUin !== scope.account && m.senderUid !== args.peerUid) ||
            (args.chatType === 2 && m.peerUin !== args.peerUid) ||
            !Array.isArray(m.elements) || m.elements.length !== 1) {
          terminal(p, 'rejected', 404, 'image message unavailable');
          return;
        }
        var element = m.elements[0];
        if (!element || element.elementId !== args.elementId || element.elementType !== 2 ||
            !element.picElement) {
          terminal(p, 'rejected', 404, 'image message unavailable');
          return;
        }
        var pic = element.picElement;
        if (!imagePicTypeAllowed(imageFormat, pic.picType, selfSent) || pic.picSubType !== 0) {
          terminal(p, 'rejected', 404, 'image message unavailable');
          return;
        }
        var size = pic.fileSize;
        if (typeof size === 'string' && /^[1-9][0-9]{0,7}$/.test(size)) size = Number(size);
        if (!Number.isInteger(size) || size < imageMinBytes(imageFormat) || size > args.maxBytes ||
            !Number.isInteger(pic.picWidth) || pic.picWidth < 1 || pic.picWidth > 32768 ||
            !Number.isInteger(pic.picHeight) || pic.picHeight < 1 || pic.picHeight > 32768 ||
            pic.picWidth * pic.picHeight > 100000000 || typeof pic.md5HexStr !== 'string' ||
            !/^[0-9a-fA-F]{32}$/.test(pic.md5HexStr)) {
          terminal(p, 'rejected', 404, 'image message unavailable');
          return;
        }
        var info = {chat_type:args.chatType,peer_uid:args.peerUid,sender_uin:args.senderUin,
          message_id:args.msgId,element_id:args.elementId,size:size,md5:pic.md5HexStr.toLowerCase(),
          width:pic.picWidth,height:pic.picHeight,pic_type:pic.picType,format:imageFormat};
        if (typeof pic.fileUuid === 'string' && pic.fileUuid.length > 0 && pic.fileUuid.length <= 256)
          info.file_uuid = pic.fileUuid;
        if (!imageDownload) { finish(p, {kind:'image_info',data:info}); return; }
        if (R.voiceDownload) { p.status = 'rejected'; p.code = 409; return; }
        startMediaDownload(R, p, imageService, info, args.chatType);
      });
      return reply('pending');
    }
    if (queryKind === 'friend_list') {
      var buddy = R.session.getBuddyService && R.session.getBuddyService();
      var prof2 = R.session.getProfileService && R.session.getProfileService();
      if (!buddy || !prof2 || typeof buddy.getBuddyListV2 !== 'function' || typeof prof2.getCoreAndBaseInfo !== 'function') { return terminal(p, 'unsupported'); }
      settle(buddy.getBuddyListV2.call(buddy, '0', true, 0), p, function(br) {
        observe(p, 'buddy_result', br, ['result','errCode','data']);
        if (!br || (br.result !== undefined && br.result !== 0) || (br.errCode !== undefined && br.errCode !== 0) || !Array.isArray(br.data)) throw new Error('buddy result shape');
        var uids = new Set();
        br.data.forEach(function(category) {
          observe(p, 'buddy_category', category, ['buddyUids']);
          if (!category || !Array.isArray(category.buddyUids)) throw new Error('buddy category shape');
          category.buddyUids.forEach(function(uid) {
            if (typeof uid !== 'string') { observe(p, 'buddy_uid', uid, []); throw new Error('buddy uid type'); }
            uids.add(uid);
            if (uids.size > 2048) throw new Error('buddy list over budget');
          });
        });
        var keys = Array.from(uids);
        settle(prof2.getCoreAndBaseInfo.call(prof2, 'nodeStore', keys), p, function(info) {
          observe(p, 'profile_result', info, []);
          if (!(info instanceof Map)) throw new Error('profile result is not Map');
          var out = keys.map(function(uid) { var item = Map.prototype.get.call(info, uid); observe(p, 'profile_item', item && item.coreInfo, ['uin','nick','remark']); if (!item || !item.coreInfo || typeof item.coreInfo.uin !== 'string' || typeof item.coreInfo.nick !== 'string' || typeof item.coreInfo.remark !== 'string') throw new Error('profile item missing'); return {user_id:item.coreInfo.uin,nickname:item.coreInfo.nick,remark:item.coreInfo.remark}; });
          finish(p, {kind:'friend_list',data:out});
        });
      });
      return reply('pending');
    }
    if (queryKind === 'group_list') {
      var group = R.session.getGroupService && R.session.getGroupService();
      if (!group || typeof group.getGroupList !== 'function' || typeof group.addKernelGroupListener !== 'function') { return terminal(p, 'unsupported'); }
      if (R.queryGroupActive) { R.queryPending.delete(p.requestId); return reply('rejected', undefined, 409, 'group list singleflight'); }
      if (!R.queryGroupListener) {
        R.queryGroupListener = {onGroupListUpdate:function(updateType, list) {
          if (updateType !== 0 && updateType !== 1) return;
          if (!Array.isArray(list)) return;
          var active = R.queryGroupActive;
          if (!active || active.status !== 'pending') return;
          try {
            if (list.length > 2048) throw new Error('group list over budget');
            var groupIds = new Set();
            var out = list.map(function(g) {
              observe(active, 'group_item', g, ['groupCode','groupName','memberCount','maxMember']);
              if (!g || typeof g.groupCode !== 'string' || typeof g.groupName !== 'string' || !Number.isInteger(g.memberCount) || !Number.isInteger(g.maxMember)) throw new Error('group shape');
              if (!/^[0-9]{1,20}$/.test(g.groupCode) || BigInt(g.groupCode) === 0n || BigInt(g.groupCode) > 18446744073709551615n) throw new Error('invalid group id');
              if (groupIds.has(g.groupCode)) throw new Error('duplicate group id');
              if (Buffer.byteLength(g.groupName, 'utf8') > 4096) throw new Error('group name over budget');
              if (g.memberCount < 0 || g.memberCount > 4294967295) throw new Error('group member count out of range');
              if (g.maxMember < 0 || g.maxMember > 4294967295) throw new Error('group capacity out of range');
              if (g.memberCount > g.maxMember && (g.maxMember === 0 || !active.allowOverCapacity)) throw new Error(g.maxMember === 0 ? 'group capacity zero with members' : 'group member count exceeds capacity');
              groupIds.add(g.groupCode);
              return {group_id:g.groupCode,group_name:g.groupName,member_count:g.memberCount,max_member_count:g.maxMember};
            });
            finish(active, {kind:'group_list',data:out});
          } catch (e) { fail(active, e); }
        }};
        R.queryGroupListenerId = group.addKernelGroupListener(R.queryGroupListener);
        R.queryGroupListenerRetained = true;
      }
      p.allowOverCapacity = pilot9936;
      R.queryGroupActive = p;
      settle(group.getGroupList.call(group, true), p, function(result) { observe(p, 'group_list_result', result, ['result']); if (result && result.result !== undefined && result.result !== 0) fail(p, 'group list result'); });
      return reply('pending');
    }
    if (queryKind === 'group_member_uid') {
      var uidService = R.session.getGroupService && R.session.getGroupService();
      if (!uidService || typeof uidService.getAllMemberList !== 'function') return terminal(p, 'unsupported');
      settle(uidService.getAllMemberList.call(uidService, args.groupCode, true), p, function(value) {
        observe(p, 'member_result', value, ['errCode','result']);
        if (!value || !Number.isInteger(value.errCode)) throw new Error('member response shape');
        if (value.errCode !== 0) { p.status='rejected';p.code=value.errCode;p.reason='native member query rejected';return; }
        var result=value.result;
        if (!result || result.finish !== true || !(result.infos instanceof Map) || !Array.isArray(result.ids) ||
            result.infos.size > 2048 || result.ids.length !== result.infos.size) throw new Error('incomplete member snapshot');
        var found=null;
        result.ids.forEach(function(id) {
          if (!id || typeof id.uid !== 'string' || !/^u_[A-Za-z0-9_-]{1,128}$/.test(id.uid)) throw new Error('invalid member key');
          var m=result.infos.get(id.uid);
          if (!m || m.uid !== id.uid || typeof m.uin !== 'string' || !/^[1-9][0-9]{0,19}$/.test(m.uin)) throw new Error('invalid member identity');
          if (m.uin === args.uin) found = m;
        });
        if (!found) { p.status='rejected';p.code=404;p.reason='group member not found';return; }
        var name = typeof found.nick === 'string' && Buffer.byteLength(found.nick,'utf8') <= 4096 ? found.nick : '';
        if (!name && typeof found.cardName === 'string' && Buffer.byteLength(found.cardName,'utf8') <= 4096) name = found.cardName;
        finish(p,{kind:'group_member_uid',data:{group_id:args.groupCode,user_id:args.uin,uid:found.uid,name:name}});
      });
      return reply('pending');
    }
    if (queryKind === 'group_members') {
      var memberService = R.session.getGroupService && R.session.getGroupService();
      if (!memberService || typeof memberService.getAllMemberList !== 'function') return terminal(p, 'unsupported');
      settle(memberService.getAllMemberList.call(memberService, args.groupCode, args.forceRefresh), p, function(value) {
        observe(p, 'member_result', value, ['errCode','result']);
        if (!value || !Number.isInteger(value.errCode)) throw new Error('member response shape');
        if (value.errCode !== 0) { p.status='rejected';p.code=value.errCode;p.reason='native member query rejected';return; }
        var result=value.result;
        observe(p, 'member_snapshot', result, ['finish','infos','ids']);
        if (!result || result.finish !== true || !(result.infos instanceof Map) || !Array.isArray(result.ids) ||
            result.infos.size > 2048 || result.ids.length !== result.infos.size) throw new Error('incomplete member snapshot');
        var ids=new Set(), uins=new Set(), members=[];
        function count(n) {if (!Number.isSafeInteger(n) || n < 0 || n > 4294967295) throw new Error('invalid member count');return n;}
        function decimal(v) {
          if (pilot9936 && Number.isSafeInteger(v) && v >= 0) return String(v);
          if (typeof v !== 'string' || !/^[0-9]{1,20}$/.test(v) || BigInt(v)>18446744073709551615n) throw new Error('invalid member timestamp');
          return v;
        }
        function text(v) {if (typeof v !== 'string' || Buffer.byteLength(v,'utf8')>4096) throw new Error('invalid member text');return v;}
        result.ids.forEach(function(id) {
          if (!id || typeof id.uid !== 'string' || !/^u_[A-Za-z0-9_-]+$/.test(id.uid) || ids.has(id.uid)) throw new Error('invalid member key');
          ids.add(id.uid);
          var m=result.infos.get(id.uid);
          observe(p, 'member_item', m, ['uid','uin','isDelete','isRobot','role','nick','cardName','joinTime','lastSpeakTime','shutUpTime','qqLevel','memberRealLevel','memberSpecialTitle']);
          if (!m || m.uid !== id.uid || typeof m.uin !== 'string' || !/^[1-9][0-9]{0,19}$/.test(m.uin) ||
              BigInt(m.uin)>18446744073709551615n || uins.has(m.uin) || m.isDelete !== false || typeof m.isRobot !== 'boolean') throw new Error('invalid member identity');
          uins.add(m.uin);
          var role={2:'member',3:'admin',4:'owner'}[m.role];
          if (!role) throw new Error('unknown member role');
          var level=m.memberRealLevel === undefined ? 0 : count(m.memberRealLevel), qq=0;
          if (m.qqLevel !== undefined) qq=count(count(m.qqLevel.crownNum)*64+count(m.qqLevel.sunNum)*16+count(m.qqLevel.moonNum)*4+count(m.qqLevel.starNum));
          members.push({user_id:m.uin,nickname:text(m.nick),card:text(m.cardName),
            sex:m.sex===1?'male':m.sex===2?'female':'unknown',age:m.age===undefined?0:count(m.age),level:String(level),qq_level:qq,
            join_time:decimal(m.joinTime),last_sent_time:decimal(m.lastSpeakTime),role:role,title:m.memberSpecialTitle===undefined?'':text(m.memberSpecialTitle),
            is_robot:m.isRobot,shut_up_timestamp:count(m.shutUpTime)});
        });
        finish(p,{kind:'group_members',data:{group_id:args.groupCode,members:members}});
      });
      return reply('pending');
    }
    if (queryKind === 'group_info') {
      var gs = R.session.getGroupService && R.session.getGroupService();
      if (!gs || typeof gs.getGroupDetailInfo !== 'function' || typeof gs.addKernelGroupListener !== 'function' ||
          typeof gs.removeKernelGroupListener !== 'function') return terminal(p, 'unsupported');
      if (R.queryGroupDetailBlocked || R.queryGroupDetailActive) return terminal(p, 'rejected', 409, 'group detail unavailable');
      p.groupCode = args.groupCode;
      p.detailService = gs;
      p.detailAccepted = false;
      p.detailRegistering = true;
      R.queryGroupDetailActive = p;
      function completeDetail() {
        if (live(p) && p.detailAccepted && p.detailData) finish(p, p.detailData);
      }
      p.detailListener = {onGroupDetailInfoChange:function(detail) {
        if (p.detailRegistering || !live(p)) return;
        observe(p, 'group_detail_event', detail, ['groupCode','groupName','memberNum','maxMemberNum']);
        try {
          if (!detail || typeof detail.groupCode !== 'string') throw new Error('group detail shape');
          if (detail.groupCode !== p.groupCode) return;
          if (typeof detail.groupName !== 'string' || !Number.isInteger(detail.memberNum) ||
              !Number.isInteger(detail.maxMemberNum)) throw new Error('group detail shape');
          p.detailData = {kind:'group_info',data:{group_id:detail.groupCode,group_name:detail.groupName,member_count:detail.memberNum,max_member_count:detail.maxMemberNum}};
          completeDetail();
        } catch (e) { fail(p, e); }
      }};
      // Fixed 9.9.36 contract: register before submission, join acceptance with the matching notification.
      p.detailListenerId = gs.addKernelGroupListener(p.detailListener);
      observe(p, 'group_detail_registration', p.detailListenerId, []);
      p.detailRegistered = validGroupListenerId(p.detailListenerId, pilot9936);
      if (!p.detailRegistered) {
        R.queryGroupDetailBlocked = true;
        throw new Error('group detail listener registration');
      }
      p.detailRegistering = false;
      settle(gs.getGroupDetailInfo.call(gs, args.groupCode, 2), p, function(result) {
        if (!live(p)) return;
        observe(p, 'group_detail_result', result, ['result']);
        if (!result || !Number.isSafeInteger(result.result)) throw new Error('group detail result shape');
        if (result.result !== 0) {
          p.status = 'rejected'; p.code = result.result; p.reason = 'native group detail rejected';
          return;
        }
        p.detailAccepted = true;
        completeDetail();
      });
      return reply('pending');
    }
    return terminal(p, 'unsupported');
  } catch (e) {
    var pending = R && R.queryPending instanceof Map && R.queryPending.get(requestId);
    if (pending) {
      var reason = String(e).slice(0,160);
      pending.status = 'invalid_response'; pending.reason = reason; closeDetail(pending); R.queryPending.delete(requestId); if (R.queryGroupActive === pending) R.queryGroupActive = null;
      var invalid = JSON.parse(reply('invalid_response', undefined, undefined, pending.reason));
      invalid.diagnostics = pending.diagnostics || [];
      return JSON.stringify(invalid);
    }
    return reply('rejected', undefined, 500, String(e).slice(0,160));
  }
})()"#,
    );
    for (needle, value) in [
        ("__PILOT_9_9_36__", pilot_9_9_36.to_string()),
        ("__REQUEST__", json_string(request_id)),
        ("__ACCOUNT__", json_string(&scope.account)),
        ("__NONCE__", json_string(&scope.host_nonce.to_string())),
        (
            "__GEN__",
            json_string(&scope.session_generation.to_string()),
        ),
        (
            "__EPOCH__",
            json_string(&scope.connection_epoch.to_string()),
        ),
        ("__KIND__", json_string(kind(query))),
        ("__TIMEOUT__", timeout_ms.to_string()),
        ("__ARGS__", query_args(query)),
    ] {
        js = js.replace(needle, &value);
    }
    js
}

/// Build a poll script. It performs no wrapper API call.
pub fn build_query_poll_js(request_id: &str, scope: &QueryScope) -> String {
    let mut js = String::from(
        r#"(function() {
  var G=globalThis,R=G.__caligo_d8,id=__REQUEST__,account=__ACCOUNT__,nonce=__NONCE__,gen=__GEN__,epoch=__EPOCH__;
  function out(status,data,code,reason){var v={status:status};if(data!==undefined)v.data=data;if(code!==undefined)v.code=code;if(reason!==undefined)v.reason=reason;return JSON.stringify(v);}
  if(!R||!(R.queryPending instanceof Map)||!sameScope(R.queryBinding,{account:account,hostNonce:nonce,sessionGeneration:gen,connectionEpoch:epoch},R.sid))return out('rejected',undefined,409,'scope binding mismatch');
  var p=R.queryPending.get(id);if(!p)return out('rejected',undefined,404,'request missing');
  if(p.scope.account!==account||p.scope.hostNonce!==nonce||p.scope.sessionGeneration!==gen||p.scope.connectionEpoch!==epoch||p.sid!==String(R.sid))return out('rejected',undefined,409,'request binding mismatch');
  if(p.status==='pending'&&Date.now()>=p.deadline){p.status='timeout';p.reason='query timeout';}
  if(p.status==='pending')return out('pending');
  closeDetail(p);
  var result=JSON.parse(out(p.status,p.data,p.code ?? (p.status==='invalid_response'?422:undefined),p.reason));
  if(p.status==='invalid_response')result.diagnostics=p.diagnostics||[];
  R.queryPending.delete(id);if(R.queryGroupActive===p)R.queryGroupActive=null;return JSON.stringify(result);
})()"#,
    );
    for (needle, value) in [
        ("__REQUEST__", json_string(request_id)),
        ("__ACCOUNT__", json_string(&scope.account)),
        ("__NONCE__", json_string(&scope.host_nonce.to_string())),
        (
            "__GEN__",
            json_string(&scope.session_generation.to_string()),
        ),
        (
            "__EPOCH__",
            json_string(&scope.connection_epoch.to_string()),
        ),
    ] {
        js = js.replace(needle, &value);
    }
    let mut prefix = String::from(
        "function sameScope(b,s,sid){return b&&b.account===s.account&&b.hostNonce===s.hostNonce&&b.sessionGeneration===s.sessionGeneration&&b.connectionEpoch===s.connectionEpoch&&b.sid===String(sid);}\n",
    );
    js = js.replacen(
        "  function out(",
        &format!("{}\n  function out(", QUERY_STATE_JS),
        1,
    );
    prefix.push_str(&js);
    prefix
}

/// Build cancellation without unregistering the retained group listener.
pub fn build_query_cancel_js(request_id: &str, scope: &QueryScope) -> String {
    let mut js = String::from(
        r#"(function(){var R=globalThis.__caligo_d8,id=__REQUEST__,s={account:__ACCOUNT__,hostNonce:__NONCE__,sessionGeneration:__GEN__,connectionEpoch:__EPOCH__};function same(b){return b&&b.account===s.account&&b.hostNonce===s.hostNonce&&b.sessionGeneration===s.sessionGeneration&&b.connectionEpoch===s.connectionEpoch&&b.sid===String(R.sid);}if(!R||!(R.queryPending instanceof Map)||!same(R.queryBinding))return JSON.stringify({status:'rejected',code:409,reason:'scope binding mismatch'});var p=R.queryPending.get(id);if(!p)return JSON.stringify({status:'rejected',code:404,reason:'request missing'});closeDetail(p);if(p.status!=='invalid_response'){p.status='cancelled';p.reason='cancelled by caller';}R.queryPending.delete(id);if(R.queryGroupActive===p)R.queryGroupActive=null;return JSON.stringify({status:p.status,reason:p.reason});})()"#,
    );
    for (needle, value) in [
        ("__REQUEST__", json_string(request_id)),
        ("__ACCOUNT__", json_string(&scope.account)),
        ("__NONCE__", json_string(&scope.host_nonce.to_string())),
        (
            "__GEN__",
            json_string(&scope.session_generation.to_string()),
        ),
        (
            "__EPOCH__",
            json_string(&scope.connection_epoch.to_string()),
        ),
    ] {
        js = js.replace(needle, &value);
    }
    js.replacen(
        ";function same(b)",
        &format!(";{};function same(b)", QUERY_STATE_JS),
        1,
    )
}

/// Decode a terminal result. A pending response is returned as an error so
/// callers that need a terminal value cannot accidentally consume it.
pub fn decode_query_result(
    query: &HostQuery,
    scope: &QueryScope,
    json: &str,
) -> Result<QueryOutcome, &'static str> {
    decode_query_poll(query, scope, json)?.ok_or("query still pending")
}

/// Decode one poll. `Ok(None)` means the request remains pending.
pub fn decode_query_poll(
    query: &HostQuery,
    scope: &QueryScope,
    json: &str,
) -> Result<Option<QueryOutcome>, &'static str> {
    if json.len() > MAX_QUERY_BYTES {
        return Err("query response over budget");
    }
    let value: Value = serde_json::from_str(json).map_err(|_| "query response json")?;
    let status = value
        .get("status")
        .and_then(Value::as_str)
        .ok_or("query response status")?;
    let outcome = match status {
        "pending" => return Ok(None),
        "success" => {
            let data: QueryData =
                serde_json::from_value(value.get("data").cloned().ok_or("query response data")?)
                    .map_err(|_| "query response data shape")?;
            data.validate_for(query, scope)?;
            QueryOutcome::Success(data)
        }
        "unsupported" => QueryOutcome::Unsupported,
        "not_ready" => QueryOutcome::NotReady,
        "timeout" => QueryOutcome::Timeout,
        "cancelled" => QueryOutcome::Disconnected,
        "invalid_response" => QueryOutcome::InvalidResponse,
        "rejected" => QueryOutcome::Rejected {
            code: value.get("code").and_then(Value::as_i64).unwrap_or(400),
            reason: value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("rejected")
                .to_owned(),
        },
        _ => return Err("unknown query response status"),
    };
    Ok(Some(outcome))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn login_is_not_advertised_and_shapes_are_strict() {
        assert!(!is_supported(&HostQuery::LoginInfo));
        assert!(is_supported(&HostQuery::FriendList));
        let scope = QueryScope {
            account: "10001".into(),
            host_nonce: 1,
            session_generation: 2,
            connection_epoch: 3,
        };
        let q = HostQuery::UinToUid { uin: "9".into() };
        assert!(decode_query_result(
            &q,
            &scope,
            r#"{"status":"success","data":{"kind":"uin","data":"9"}}"#
        )
        .is_err());
    }

    #[test]
    fn voice_profile_rejects_missing_duplicate_and_wrong_modules() {
        assert!(!matches_voice_profile(&[]));
        let duplicate = vec![
            "C:/fixture/one/wrapper.node".into(),
            "C:/fixture/two/WRAPPER.NODE".into(),
        ];
        assert!(!matches_voice_profile(&duplicate));
        let dir = std::env::temp_dir().join(format!("caligo-voice-profile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wrapper = dir.join("wrapper.node");
        std::fs::write(&wrapper, b"synthetic module").unwrap();
        assert!(!matches_voice_profile(&[wrapper
            .to_str()
            .unwrap()
            .to_owned()]));
        std::fs::remove_file(&wrapper).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn group_member_uid_query_is_pilot_only_and_contract_checked() {
        let scope = QueryScope {
            account: "10001".into(),
            host_nonce: 1,
            session_generation: 2,
            connection_epoch: 3,
        };
        let query = HostQuery::GroupMemberUid {
            group_id: "30003".into(),
            user_id: "20002".into(),
        };
        assert!(!is_supported(&query));
        assert!(SUPPORTED_CAPABILITIES.contains(&QueryCapability::GroupMemberUid));
        let good = decode_query_poll(
            &query,
            &scope,
            r#"{"status":"success","data":{"kind":"group_member_uid","data":{"group_id":"30003","user_id":"20002","uid":"u_member","name":"member"}}}"#,
        )
        .unwrap();
        assert!(matches!(good, Some(QueryOutcome::Success(QueryData::GroupMemberUid(_)))));
        let wrong_group = decode_query_poll(
            &query,
            &scope,
            r#"{"status":"success","data":{"kind":"group_member_uid","data":{"group_id":"40004","user_id":"20002","uid":"u_member","name":"member"}}}"#,
        );
        assert!(wrong_group.is_err());
        let bad_uid = decode_query_poll(
            &query,
            &scope,
            r#"{"status":"success","data":{"kind":"group_member_uid","data":{"group_id":"30003","user_id":"20002","uid":"not-a-uid","name":"member"}}}"#,
        );
        assert!(bad_uid.is_err());
    }
}
