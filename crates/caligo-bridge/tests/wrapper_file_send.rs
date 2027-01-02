use caligo_bridge::qq_v8::{build_file_send_js, D8_POLL_JS, D8_START_JS, D8_STOP_JS};
use sha2::{Digest, Sha256};

const FILE_B64: &str = "aGVsbG8=";
const FILE_MD5: &str = "5d41402abc4b2a76b9719d911017c592";

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(bytes);
    caligo_model::hex::hex_lower(hash.finalize())
}

#[test]
fn wrapper_file_send_revalidates_spool_and_requires_fingerprint_readback() {
    use std::io::Write;
    let bytes = b"hello";
    assert_eq!(bytes.len(), 5);
    let sha = sha256_hex(bytes);
    let root = std::env::temp_dir().join(format!(
        "caligo-file-vm-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("spool")).unwrap();
    let file_path = root.join("spool").join("source.bin");
    let file_path_text = file_path.to_string_lossy().to_string();
    let quote = |text: &str| serde_json::to_string(text).unwrap();

    let send = build_file_send_js(
        1, "10001", "20002", "file-7", 42, 5000,
        &file_path_text, "probe.txt", &sha, 5,
    )
    .unwrap();
    let send_group = build_file_send_js(
        2, "10001", "30003", "file-7", 42, 5000,
        &file_path_text, "probe.txt", &sha, 5,
    )
    .unwrap();
    let send_bad_path = build_file_send_js(
        1, "10001", "20002", "file-bad-path", 43, 5000,
        "relative.bin", "probe.txt", &sha, 5,
    )
    .unwrap();
    assert!(build_file_send_js(
        1, "10001", "20002", "file-7", 42, 5000,
        &file_path_text, "probe.txt", &sha, 0,
    )
    .is_none());
    assert!(build_file_send_js(
        1, "10001", "20002", "file-7", 42, 5000,
        &file_path_text, "setup.exe", &sha, 5,
    )
    .is_none());
    assert!(build_file_send_js(
        1, "10001", "20002", "file-7", 42, 5000,
        &file_path_text, "../probe.txt", &sha, 5,
    )
    .is_none());

    let fixture = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const crypto = require('node:crypto');
const path = require('node:path');
const root = __ROOT__;
const fileSpool = __FILE_PATH__;
const fileBytes = Buffer.from('__FILE_B64__','base64');
const fileMd5 = '__FILE_MD5__';
const fileName = 'probe.txt';
const msgId = '90071992547409931247', elementId = '90071992547409931248';
const caligoVoiceAccount = '10001';
const size = fileBytes.length;
let listener, submits, reads, storageCalls, settle, mode, dest, cookie, now = 1000;
let chatType = 1, peerUid = 'u_peer', peerUin = '20002', profileCalls = 0;
Date.now = () => now;
const flush = () => new Promise(resolve => setImmediate(resolve));
function record(status, opts = {}) {
  const chat = opts.chatType ?? chatType;
  return {msgId: opts.msgId ?? msgId, msgSeq: '1', msgRandom: '2', msgTime: '1794567890',
    guildId: opts.guildId ?? cookie, chatType: chat, msgType: 2, subMsgType: 0,
    peerUid: opts.peerUid ?? peerUid, peerUin: opts.peerUin ?? peerUin,
    senderUid: 'u_self', senderUin: opts.senderUin ?? '10001', sendStatus: status,
    elements: [{elementType: 3, elementId: opts.elementId ?? elementId,
      fileElement: {fileName, fileSize: String(size), fileMd5: opts.md5 ?? fileMd5,
        fileUuid: 'native-file-id'}}]};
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
    assert.deepEqual(args, {md5HexStr: fileMd5, fileName, elementType: 3,
      elementSubType: 0, thumbSize: 0, needCreate: true, downloadType: 1, file_uuid: ''});
    return dest;
  },
  sendMsg(id, peer, [element], options) {
    submits++;
    assert.equal(globalThis.__caligo_res.sends['file-7'].wireSeq, 42);
    assert.equal(id, '0');
    assert.equal(options.size, 0);
    assert.deepEqual(peer, {chatType, peerUid, guildId: cookie});
    assert.equal(element.elementType, 3);
    assert.equal(element.textElement, undefined);
    const f = element.fileElement;
    assert.equal(f.fileName, fileName);
    assert.equal(f.folderId, '');
    assert.equal(f.filePath, dest);
    assert.equal(f.fileSize, String(size));
    assert.deepEqual(fs.readFileSync(dest), fileBytes);
    if (mode === 'throw') throw new Error('private cache path: ' + dest);
    return new Promise(resolve => { settle = resolve; });
  },
  getMsgsByMsgId(peer, ids) {
    reads++;
    assert.deepEqual(ids, [msgId]);
    assert.equal(peer.guildId, cookie);
    return {result: 0, msgList: [record(2, mode === 'bad_readback'
      ? {msgId: '999'} : {})]};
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
  mode = kind; cookie = 'file-cookie-' + kind; submits = reads = storageCalls = profileCalls = 0;
  settle = undefined; now = 1000;
  fs.mkdirSync(path.dirname(fileSpool), {recursive: true});
  fs.writeFileSync(fileSpool, fileBytes);
  const cacheRoot = path.join(root, 'cache', kind);
  dest = path.join(cacheRoot, 'Ori', fileName);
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
    const info = batch.items[0].record.elements[0].file;
    assert.equal(batch.items[0].record.elements[0].elementType, 3);
    assert.deepEqual(info, {chat_type: chatType, peer_uid: peerUid, sender_uin: '10001',
      message_id: msgId, element_id: elementId, name: fileName, size, md5: fileMd5,
      file_uuid: 'native-file-id'});
    process.stdout.write(JSON.stringify(batch) + '\n');
  }
  assert.ok(!JSON.stringify(batch).includes('source.bin'));
  assert.ok(!JSON.stringify(batch).includes('cache'));
  return batch.sendResults['file-7'];
}
function notify() {
  listener.onAddSendMsg(record(1, {guildId: 'wrong-cookie'}));
  listener.onAddSendMsg(record(1, {md5: '0'.repeat(32)}));
  listener.onAddSendMsg(record(1));
  listener.onMsgInfoListUpdate([record(2, {elementId: '999'}), record(2)]);
}
(async () => {
  setup('unbound', '30003');
  assert.deepEqual(run(), {err: 'file_profile_unavailable'});
  assert.equal(storageCalls + submits, 0);

  setup('bad_hash');
  fs.writeFileSync(fileSpool, Buffer.from('HELLO'));
  assert.deepEqual(run(), {err: 'file_spool_hash_mismatch'});
  assert.equal(submits, 0); assert.equal(storageCalls, 0);
  fs.writeFileSync(fileSpool, fileBytes);

  setup('bad_path');
  assert.deepEqual(JSON.parse(eval(sendBadPath)), {err: 'invalid_file_spool_path'});
  assert.equal(submits, 0);

  setup('conflict');
  assert.deepEqual(run(), {err: 'file_storage_mismatch'});
  assert.deepEqual(fs.readFileSync(dest), Buffer.alloc(size));
  assert.equal(submits, 0);

  setup('good');
  assert.deepEqual(run(), {fired: true, mid: 'file-7'});
  assert.deepEqual(run(), {err: 'send_capacity_or_duplicate'});
  assert.deepEqual(fs.readFileSync(dest), fileBytes);
  assert.equal(path.basename(dest), fileName);
  notify(); await flush();
  assert.deepEqual(outcome(true), {status: 'done', msgId});
  settle({result: 0, msgId: 'promise-id'}); await flush();
  assert.equal(submits, 1); assert.equal(reads, 1);
  const inbound = record(2, {peerUid: 'u_friend', peerUin: '20002', senderUin: '20002'});
  listener.onRecvMsg({...inbound, senderUid: 'u_friend'});
  const afterInbound = JSON.parse(eval(poll));
  assert.equal(afterInbound.items.length, 0, 'inbound file must remain unsupported');
  assert.ok(afterInbound.rejected >= 1, 'inbound file must be rejected, not silently dropped');

  setup('group');
  chatType = 2; peerUid = peerUin = '30003';
  const profileBefore = profileCalls;
  assert.equal(JSON.parse(eval(sendGroup)).fired, true);
  listener.onAddSendMsg({...record(1), chatType: 1});
  listener.onMsgInfoListUpdate([record(2, {peerUid: 'other', peerUin: 'other'})]);
  await flush();
  assert.equal(reads, 0);
  notify(); await flush();
  assert.deepEqual(outcome(true), {status: 'done', msgId});
  settle({result: 0}); await flush();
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
  assert.deepEqual(outcome(), {status: 'unknown', reason: 'file_submit_unknown'});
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
    .replace("__FILE_PATH__", &quote(&file_path_text))
    .replace("__FILE_B64__", FILE_B64)
    .replace("__FILE_MD5__", FILE_MD5);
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
        let file = batch.events[0].file().unwrap();
        assert_eq!(file.size, 5);
        assert_eq!(file.name, "probe.txt");
        assert_eq!(file.md5, FILE_MD5);
        assert_eq!(file.file_uuid.as_deref(), Some("native-file-id"));
    }
}