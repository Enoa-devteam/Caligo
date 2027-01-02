use caligo_bridge::qq_v8::{build_video_send_js, D8_POLL_JS, D8_START_JS, D8_STOP_JS};
use sha2::{Digest, Sha256};

const MP4_B64: &str = "AAAAGGZ0eXBpc29tAAAAAGlzb21tcDQxAAAACG1vb3YAAAAJbWRhdAA=";
const MP4_MD5: &str = "b30aa352897b02a1255f7142d5322ded";
const PNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63105432fe0f000214016604e0de7f0000000049454e44ae426082";
const PNG_MD5: &str = "e605ef58c3bb5f33463782ab90d58295";

fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(bytes);
    caligo_model::hex::hex_lower(hash.finalize())
}

#[test]
fn wrapper_video_send_revalidates_spool_and_requires_fingerprint_readback() {
    use std::io::Write;
    let mut video = Vec::new();
    video.extend_from_slice(&24u32.to_be_bytes());
    video.extend_from_slice(b"ftyp");
    video.extend_from_slice(b"isom\0\0\0\0isommp41");
    video.extend_from_slice(&8u32.to_be_bytes());
    video.extend_from_slice(b"moov");
    video.extend_from_slice(&9u32.to_be_bytes());
    video.extend_from_slice(b"mdat\0");
    let thumb = hex_bytes(PNG_HEX);
    assert_eq!(video.len(), 41);
    assert_eq!(thumb.len(), 70);
    let video_sha = sha256_hex(&video);
    let thumb_sha = sha256_hex(&thumb);
    let root = std::env::temp_dir().join(format!(
        "caligo-video-vm-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("spool")).unwrap();
    let video_path = root.join("spool").join("source.mp4");
    let thumb_path = root.join("spool").join("source.png");
    let video_path_text = video_path.to_string_lossy().to_string();
    let thumb_path_text = thumb_path.to_string_lossy().to_string();
    let quote = |text: &str| serde_json::to_string(text).unwrap();

    let send = build_video_send_js(
        1, "10001", "20002", "video-7", 42, 5000,
        &video_path_text, &thumb_path_text, &video_sha, &thumb_sha,
        41, 70, 320, 240, 2000,
    )
    .unwrap();
    let send_group = build_video_send_js(
        2, "10001", "30003", "video-7", 42, 5000,
        &video_path_text, &thumb_path_text, &video_sha, &thumb_sha,
        41, 70, 320, 240, 2000,
    )
    .unwrap();
    let send_bad_path = build_video_send_js(
        1, "10001", "20002", "video-bad-path", 43, 5000,
        "relative.mp4", &thumb_path_text, &video_sha, &thumb_sha,
        41, 70, 320, 240, 2000,
    )
    .unwrap();
    assert!(build_video_send_js(
        1, "10001", "20002", "video-7", 42, 5000,
        &video_path_text, &thumb_path_text, &video_sha, &thumb_sha,
        41, 70, 320, 240, 0,
    )
    .is_none());
    assert!(build_video_send_js(
        1, "10001", "20002", "video-7", 42, 5000,
        &video_path_text, &thumb_path_text, "A".repeat(64).as_str(), &thumb_sha,
        41, 70, 320, 240, 2000,
    )
    .is_none());

    let fixture = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const crypto = require('node:crypto');
const path = require('node:path');
const root = __ROOT__;
const videoSpool = __VIDEO_PATH__;
const thumbSpool = __THUMB_PATH__;
const videoBytes = Buffer.from('__MP4_B64__','base64');
const thumbBytes = Buffer.from('__PNG_HEX__','hex');
const mp4Md5 = '__MP4_MD5__', thumbMd5 = '__PNG_MD5__';
const msgId = '90071992547409931237', elementId = '90071992547409931238';
const caligoVoiceAccount = '10001';
const size = videoBytes.length, thumbSize = thumbBytes.length;
let listener, submits, reads, storageCalls, settle, mode, dest, thumbDest, cookie, now = 1000;
let chatType = 1, peerUid = 'u_peer', peerUin = '20002', profileCalls = 0;
Date.now = () => now;
const flush = () => new Promise(resolve => setImmediate(resolve));
const samePath = (a, b) => process.platform === 'win32'
  ? a.toLowerCase() === b.toLowerCase() : a === b;
function record(status, opts = {}) {
  const chat = opts.chatType ?? chatType;
  return {msgId: opts.msgId ?? msgId, msgSeq: '1', msgRandom: '2', msgTime: '1794567890',
    guildId: opts.guildId ?? cookie, chatType: chat, msgType: 2, subMsgType: 0,
    peerUid: opts.peerUid ?? peerUid, peerUin: opts.peerUin ?? peerUin,
    senderUid: 'u_self', senderUin: opts.senderUin ?? '10001', sendStatus: status,
    elements: [{elementType: 5, elementId: opts.elementId ?? elementId,
      videoElement: {fileSize: String(size), videoMd5: opts.md5 ?? mp4Md5,
        fileWidth: 320, fileHeight: 240, fileTime: 2, fileName: mp4Md5 + '.mp4',
        fileUuid: 'native-video-id'}}]};
}
const service = {
  addKernelMsgListener(value) { listener = value; return 8; },
  removeKernelMsgListener() { return true; },
  generateMsgUniqueId(chat, time) {
    assert.equal(chat, chatType);
    assert.equal(time, 'qq-time');
    return cookie;
  },
  getRichMediaFilePathForGuild(args) {
    storageCalls++;
    assert.deepEqual(args, {md5HexStr: mp4Md5, fileName: mp4Md5 + '.mp4', elementType: 5,
      elementSubType: 0, thumbSize: 0, needCreate: true, downloadType: 1, file_uuid: ''});
    return dest;
  },
  sendMsg(id, peer, [element], options) {
    submits++;
    assert.equal(globalThis.__caligo_res.sends['video-7'].wireSeq, 42);
    assert.equal(id, '0');
    assert.equal(options.size, 0);
    assert.deepEqual(peer, {chatType, peerUid, guildId: cookie});
    assert.equal(element.elementType, 5);
    const v = element.videoElement;
    assert.equal(v.fileName, mp4Md5 + '.mp4');
    assert.equal(v.filePath, dest);
    assert.equal(v.videoMd5, mp4Md5);
    assert.equal(v.thumbMd5, thumbMd5);
    assert.equal(v.fileTime, 2);
    assert.equal(v.thumbSize, thumbSize);
    assert.equal(v.thumbWidth, 320);
    assert.equal(v.thumbHeight, 240);
    assert.equal(v.fileSize, String(size));
    assert.equal(typeof v.thumbPath.get, 'function');
    assert.equal(v.thumbPath.get(0), thumbDest);
    assert.deepEqual(fs.readFileSync(dest), videoBytes);
    assert.deepEqual(fs.readFileSync(thumbDest), thumbBytes);
    if (mode === 'throw') throw new Error('private cache path: ' + dest);
    return new Promise(resolve => { settle = resolve; });
  },
  getMsgsByMsgId(peer, ids) {
    reads++;
    assert.deepEqual(ids, [msgId]);
    assert.equal(peer.guildId, cookie);
    return {result: 0, msgList: [record(2, mode === 'bad_readback'
      ? {elementId: '999'} : {})]};
  }
};
const session = {getSessionId: () => 1, getMsgService: () => service,
  getMSFService: () => ({getServerTime: () => 'qq-time'}),
  getProfileService: () => ({getUidByUin(source, ids) {
    profileCalls++;
    assert.equal(chatType, 1);
    assert.equal(source, 'FriendsServiceImpl');
    assert.deepEqual(ids, ['20002']);
    return new Map([['20002', 'u_peer']]);
  }})};
process._linkedBinding = () => ({NodeIQQNTWrapperSession: {getNTWrapperSession: () => session}});
function setup(kind, armedAccount = '10001') {
  if (globalThis.__caligo_res) eval(stop);
  mode = kind; cookie = 'video-cookie-' + kind; submits = reads = storageCalls = profileCalls = 0;
  settle = undefined; now = 1000;
  fs.mkdirSync(path.dirname(videoSpool), {recursive: true});
  fs.writeFileSync(videoSpool, videoBytes);
  fs.writeFileSync(thumbSpool, thumbBytes);
  const cacheRoot = path.join(root, 'cache', kind);
  dest = path.join(cacheRoot, 'Ori', mp4Md5 + '.mp4');
  thumbDest = path.join(cacheRoot, 'Thumb', mp4Md5 + '_0.png');
  if (kind === 'conflict') {
    fs.mkdirSync(path.dirname(dest), {recursive: true});
    fs.writeFileSync(dest, Buffer.alloc(size));
  }
  const caligoVoiceAccount = armedAccount;
  assert.ok(eval(start).startsWith('ARMED'));
}
const run = () => JSON.parse(eval(send));
function outcome(projected = false) {
  const batch = JSON.parse(eval(poll));
  if (projected) {
    assert.equal(batch.items.length, 1);
    assert.equal(batch.items[0].source, 'add_send');
    const info = batch.items[0].record.elements[0].video;
    assert.equal(batch.items[0].record.elements[0].elementType, 5);
    assert.deepEqual(info, {chat_type: chatType, peer_uid: peerUid, sender_uin: '10001',
      message_id: msgId, element_id: elementId, size, md5: mp4Md5, width: 320, height: 240,
      duration_ms: 2000, file_uuid: 'native-video-id'});
    process.stdout.write(JSON.stringify(batch) + '\n');
  }
  assert.ok(!JSON.stringify(batch).includes('source.mp4'));
  assert.ok(!JSON.stringify(batch).includes('cache'));
  return batch.sendResults['video-7'];
}
function notify() {
  listener.onAddSendMsg(record(1, {guildId: 'wrong-cookie'}));
  listener.onAddSendMsg(record(1, {md5: '0'.repeat(32)}));
  listener.onAddSendMsg(record(1));
  listener.onMsgInfoListUpdate([record(2, {elementId: '999'}), record(2)]);
}
(async () => {
  setup('unbound', '30003');
  assert.deepEqual(run(), {err: 'video_profile_unavailable'});
  assert.equal(storageCalls + submits, 0);

  setup('bad_hash');
  fs.writeFileSync(videoSpool, Buffer.alloc(size));
  assert.deepEqual(run(), {err: 'video_spool_hash_mismatch'});
  assert.equal(submits, 0); assert.equal(storageCalls, 0);
  fs.writeFileSync(videoSpool, videoBytes);

  setup('bad_path');
  assert.deepEqual(JSON.parse(eval(sendBadPath)), {err: 'invalid_video_spool_path'});
  assert.equal(submits, 0);

  setup('conflict');
  assert.deepEqual(run(), {err: 'video_storage_mismatch'});
  assert.deepEqual(fs.readFileSync(dest), Buffer.alloc(size));
  assert.equal(submits, 0);

  setup('good');
  assert.deepEqual(run(), {fired: true, mid: 'video-7'});
  assert.deepEqual(run(), {err: 'send_capacity_or_duplicate'});
  assert.deepEqual(fs.readFileSync(dest), videoBytes);
  assert.deepEqual(fs.readFileSync(thumbDest), thumbBytes);
  assert.equal(path.basename(path.dirname(dest)).toLowerCase(), 'ori');
  assert.equal(path.basename(path.dirname(thumbDest)).toLowerCase(), 'thumb');
  notify(); await flush();
  assert.equal(outcome().status, 'pending');
  settle({result: 0, msgId: 'promise-id'}); await flush();
  assert.deepEqual(outcome(true), {status: 'done', msgId});
  assert.equal(submits, 1); assert.equal(reads, 1);
  const inbound = record(2, {peerUid: 'u_friend', peerUin: '20002', senderUin: '20002'});
  listener.onRecvMsg({...inbound, senderUid: 'u_friend'});
  const afterInbound = JSON.parse(eval(poll));
  assert.equal(afterInbound.items.length, 0, 'inbound video must remain unsupported');
  assert.ok(afterInbound.rejected >= 1, 'inbound video must be rejected, not silently dropped');

  setup('group');
  chatType = 2; peerUid = peerUin = '30003';
  const profileBefore = profileCalls;
  assert.equal(JSON.parse(eval(sendGroup)).fired, true);
  listener.onAddSendMsg({...record(1), chatType: 1});
  listener.onMsgInfoListUpdate([record(2)]);
  await flush();
  assert.equal(reads, 0);
  notify(); settle({result: 0}); await flush();
  assert.deepEqual(outcome(true), {status: 'done', msgId});
  assert.equal(submits, 1); assert.equal(reads, 1);
  assert.equal(profileCalls, profileBefore);
  chatType = 1; peerUid = 'u_peer'; peerUin = '20002';

  setup('bad_readback');
  assert.equal(run().fired, true);
  settle({result: 0}); await flush();
  assert.equal(outcome().status, 'accepted');
  notify(); await flush();
  assert.deepEqual(outcome(), {status: 'unknown', reason: 'exact_query_identity_mismatch'});
  assert.equal(submits, 1);

  setup('ambiguous');
  assert.equal(run().fired, true);
  listener.onAddSendMsg(record(1));
  listener.onAddSendMsg(record(1, {msgId: '999'}));
  settle({result: 0}); await flush();
  assert.equal(outcome().status, 'unknown');
  assert.equal(reads, 0);

  setup('throw');
  assert.equal(run().fired, true);
  assert.deepEqual(outcome(), {status: 'unknown', reason: 'video_submit_unknown'});
  assert.equal(submits, 1); assert.equal(fs.existsSync(dest), true);

  setup('timeout');
  assert.equal(run().fired, true);
  now = 7000;
  assert.deepEqual(outcome(), {status: 'unknown', reason: 'timeout'});
  settle({result: 0}); await flush();
  assert.equal(outcome(), undefined);
  assert.ok(eval(stop).startsWith('STOPPED'));
  notify(); await flush();
  assert.equal(reads, 0); assert.equal(fs.existsSync(dest), true);
})().catch(error => { console.error(error); process.exitCode = 1; })
  .finally(() => fs.rmSync(root, {recursive: true, force: true}));
"#
    .replace("__ROOT__", &quote(&root.to_string_lossy()))
    .replace("__VIDEO_PATH__", &quote(&video_path_text))
    .replace("__THUMB_PATH__", &quote(&thumb_path_text))
    .replace("__MP4_B64__", MP4_B64)
    .replace("__PNG_HEX__", PNG_HEX)
    .replace("__MP4_MD5__", MP4_MD5)
    .replace("__PNG_MD5__", PNG_MD5);
    let script = format!(
        "const start={}, poll={}, stop={}, send={}, sendGroup={}, sendBadPath={};\n",
        quote(D8_START_JS),
        quote(D8_POLL_JS),
        quote(D8_STOP_JS),
        quote(&send),
        quote(&send_group),
        quote(&send_bad_path),
    ) + &fixture;

    let mut node = std::process::Command::new("node")
        .arg("--unhandled-rejections=strict")
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    node.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    let output = node.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 2, "{stdout}");
    for line in stdout.lines() {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        let binding = caligo_model::wrapper_message::WrapperBinding {
            account: "10001".into(),
            host_nonce: 9,
            session_generation: 1,
            wrapper_session: value["sid"].as_str().unwrap().into(),
        };
        let batch = caligo_model::wrapper_message::decode_d8_batch(line, &binding).unwrap();
        assert_eq!(batch.events.len(), 1);
        let video = batch.events[0].video().unwrap();
        assert_eq!(video.size, 41);
        assert_eq!(video.width, 320);
        assert_eq!(video.height, 240);
        assert_eq!(video.duration_ms, 2000);
        assert_eq!(video.file_uuid.as_deref(), Some("native-video-id"));
    }
}
