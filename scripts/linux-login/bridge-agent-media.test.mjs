import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import vm from 'node:vm';
import crypto from 'node:crypto';
import { EventEmitter } from 'node:events';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const AGENT_SOURCE = fs.readFileSync(path.join(ROOT, 'scripts/linux-login/bridge-agent.js'), 'utf8');
const TOKEN = 'd'.repeat(64);
const ACCOUNT = '1694717255';
const SELF_UID = 'u_self';
const PEER_UID = 'u_peer';
const PEER_UIN = '10002';
const GROUP_ID = '30003';

function sleep(ms) { return new Promise((resolve) => setTimeout(resolve, ms)); }

async function waitFor(predicate, page = 'condition', timeout = 4000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    const value = predicate();
    if (value) return value;
    await sleep(10);
  }
  throw new Error('timed out waiting for ' + page);
}

function sha256(data) {
  return crypto.createHash('sha256').update(data).digest('hex');
}

function md5(data) {
  return crypto.createHash('md5').update(data).digest('hex');
}

function textElement(content, extra = {}) {
  return {
    elementType: 1,
    elementId: '',
    textElement: {
      content,
      atType: extra.atType === undefined ? 0 : extra.atType,
      atUid: extra.atUid === undefined ? '' : extra.atUid,
      atNtUid: extra.atNtUid === undefined ? '' : extra.atNtUid,
      atTinyId: extra.atTinyId === undefined ? '' : extra.atTinyId,
    },
  };
}

function pngBytes(width = 10, height = 20, fill = 0x41) {
  const bytes = Buffer.alloc(64, fill);
  Buffer.from('89504e470d0a1a0a', 'hex').copy(bytes, 0);
  bytes.writeUInt32BE(13, 8);
  bytes.write('IHDR', 12, 'ascii');
  bytes.writeUInt32BE(width, 16);
  bytes.writeUInt32BE(height, 20);
  return bytes;
}

function jpegBytes(width = 32, height = 24, fill = 0x42) {
  const bytes = Buffer.alloc(32, fill);
  bytes[0] = 0xFF;
  bytes[1] = 0xD8;
  bytes[2] = 0xFF;
  bytes[3] = 0xC0;
  bytes[4] = 0x00;
  bytes[5] = 0x11;
  bytes[6] = 0x08;
  bytes[7] = 0;
  bytes[8] = height;
  bytes[9] = 0;
  bytes[10] = width;
  bytes[11] = 0x03;
  return bytes;
}

function gifBytes(width = 8, height = 6, fill = 0x43) {
  const bytes = Buffer.alloc(32, fill);
  Buffer.from('GIF89a', 'ascii').copy(bytes, 0);
  bytes.writeUInt16LE(width, 6);
  bytes.writeUInt16LE(height, 8);
  return bytes;
}

function webpBytes(width = 12, height = 14, fill = 0x44) {
  const bytes = Buffer.alloc(64, fill);
  Buffer.from('RIFF', 'ascii').copy(bytes, 0);
  Buffer.from('WEBP', 'ascii').copy(bytes, 8);
  Buffer.from('VP8X', 'ascii').copy(bytes, 12);
  bytes[24] = (width - 1) & 0xff;
  bytes[25] = ((width - 1) >> 8) & 0xff;
  bytes[26] = ((width - 1) >> 16) & 0xff;
  bytes[27] = (height - 1) & 0xff;
  bytes[28] = ((height - 1) >> 8) & 0xff;
  bytes[29] = ((height - 1) >> 16) & 0xff;
  return bytes;
}

function silkBytes(seed = 0x51, length = 24) {
  const bytes = Buffer.alloc(length, seed);
  Buffer.from('#!SILK_V3', 'ascii').copy(bytes, 1);
  bytes[0] = 2;
  return bytes;
}

function rawRecord(overrides = {}) {
  const chatType = overrides.chatType === undefined ? 1 : overrides.chatType;
  const base = {
    msgId: '7001',
    msgSeq: '1',
    msgRandom: '2',
    msgTime: '1798790000',
    clientSeq: '3',
    guildId: '',
    chatType,
    msgType: 1,
    subMsgType: 0,
    peerUid: chatType === 1 ? PEER_UID : GROUP_ID,
    peerUin: chatType === 1 ? PEER_UIN : GROUP_ID,
    senderUid: chatType === 1 ? PEER_UID : 'u_member',
    senderUin: PEER_UIN,
    sendStatus: 2,
    elements: [textElement('incoming')],
  };
  return { ...base, ...overrides };
}

class FakeCoreSocket extends EventEmitter {
  constructor(onWrite) {
    super();
    this.destroyed = false;
    this.buffer = Buffer.alloc(0);
    this.onWrite = onWrite;
  }
  write(data) {
    if (this.destroyed) throw new Error('destroyed');
    const chunk = Buffer.isBuffer(data) ? data : Buffer.from(String(data));
    this.buffer = Buffer.concat([this.buffer, chunk]);
    while (this.buffer.length >= 8) {
      const magic = this.buffer.readUInt32LE(0);
      const len = this.buffer.readUInt32LE(4);
      assert.equal(magic, 0x314c4743);
      if (this.buffer.length < 8 + len) return true;
      const payload = this.buffer.subarray(8, 8 + len);
      this.buffer = this.buffer.subarray(8 + len);
      this.onWrite(JSON.parse(payload.toString('utf8')), this);
    }
    return true;
  }
  end() { this.destroy(); }
  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    setImmediate(() => this.emit('close'));
  }
}

function frame(message) {
  const payload = Buffer.from(JSON.stringify(message), 'utf8');
  const out = Buffer.alloc(8 + payload.length);
  out.writeUInt32LE(0x314c4743, 0);
  out.writeUInt32LE(payload.length, 4);
  payload.copy(out, 8);
  return out;
}

function makeHarness(options = {}) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'caligo-bridge-media-test-'));
  const tokenPath = path.join(temp, 'agent.token');
  fs.writeFileSync(tokenPath, TOKEN);
  const sentFrames = [];
  const sockets = [];
  const logs = [];
  const store = new Map();
  const forwardExpansions = new Map();
  const calls = {
    sendMsg: [],
    getMsgsByMsgId: [],
    multiForward: [],
    getMultiMsg: [],
    downloadRichMedia: [],
    getRichMediaPath: [],
    groupDetail: [],
    allMemberList: [],
    groupRemoves: 0,
    msgRemoves: 0,
    msgListenerAdds: 0,
  };
  const uidToUin = new Map([[SELF_UID, ACCOUNT], [PEER_UID, PEER_UIN], ['u_peer2', '10003'], ['u_member', PEER_UIN]]);
  const uinToUid = new Map([[ACCOUNT, SELF_UID], [PEER_UIN, PEER_UID], ['10003', 'u_peer2']]);
  let msgListener = null;
  let nextId = 9100;
  let nextElementId = 500;
  let cookieSeq = 0;
  let sendMode = options.sendMode || 'success';
  let sendPending = options.sendPending === true;
  let omitCallbackElementId = options.omitCallbackElementId === true;
  let multiMsgHandler = options.multiMsgHandler || null;
  let downloadHandler = options.downloadHandler || null;
  let getMsgsHandler = options.getMsgsHandler || null;
  let memberResponse = options.memberResponse || null;
  let groupDetail = options.groupDetail || null;
  let groupDetailReject = options.groupDetailReject || 0;
  let forwardPromiseResult = options.forwardPromiseResult === undefined ? 0 : options.forwardPromiseResult;

  function peerUinFor(uid) {
    if (uidToUin.has(uid)) return uidToUin.get(uid);
    if (/^[0-9]+$/.test(uid)) return uid;
    return uid;
  }

  function readbackElements(peer, elements) {
    const out = JSON.parse(JSON.stringify(elements.map((element) => {
      const copy = { ...element };
      if (copy.elementType === 1 || copy.elementType === 7 || copy.elementType === 6 ||
          copy.elementType === 10 || copy.elementType === 14 || copy.elementType === 16) {
        if (copy.elementType === 6 && copy.faceElement) {
          copy.faceElement = { ...copy.faceElement };
        }
        if (copy.elementType === 10 && copy.arkElement) {
          copy.arkElement = { ...copy.arkElement };
        }
        if (copy.elementType === 14 && copy.markdownElement) {
          copy.markdownElement = { ...copy.markdownElement };
        }
        if (copy.elementType === 16 && copy.multiForwardMsgElement) {
          copy.multiForwardMsgElement = { ...copy.multiForwardMsgElement };
        }
        return copy;
      }
      if (copy.elementType === 2 && copy.picElement) {
        copy.elementId = String(++nextElementId);
        copy.picElement = { ...copy.picElement, fileUuid: 'image-file-uuid' };
        return copy;
      }
      if (copy.elementType === 4 && copy.pttElement) {
        copy.elementId = String(++nextElementId);
        copy.pttElement = { ...copy.pttElement };
        return copy;
      }
      if (copy.elementType === 5 && copy.videoElement) {
        copy.elementId = String(++nextElementId);
        copy.videoElement = { ...copy.videoElement, fileUuid: 'video-file-uuid' };
        return copy;
      }
      if (copy.elementType === 3 && copy.fileElement) {
        copy.elementId = String(++nextElementId);
        copy.fileElement = { ...copy.fileElement, fileUuid: 'file-file-uuid' };
        return copy;
      }
      return copy;
    })));
    return out;
  }

  function buildRow(peer, elements, msgId, guildId) {
    return {
      msgId,
      msgSeq: '1',
      msgRandom: '2',
      msgTime: '1798790000',
      clientSeq: '3',
      guildId: guildId === undefined ? (peer.guildId || '') : guildId,
      chatType: peer.chatType,
      msgType: 1,
      subMsgType: 0,
      peerUid: peer.peerUid,
      peerUin: peer.chatType === 1 ? peerUinFor(peer.peerUid) : peer.peerUid,
      senderUid: SELF_UID,
      senderUin: ACCOUNT,
      sendStatus: 2,
      elements,
    };
  }

  const msg = {
    sendMsg(peerType, peer, elements, extra) {
      calls.sendMsg.push({ peerType, peer, elements, extra });
      if (sendMode === 'ambiguous') return Promise.resolve({ result: 7 });
      if (sendMode === 'reject') return Promise.reject(new Error('rejected'));
      if (sendMode === 'throw') throw new Error('send threw');
      const msgId = String(nextId++);
      const row = buildRow(peer, readbackElements(peer, elements), msgId);
      store.set(msgId, row);
      const callbackRow = omitCallbackElementId
        ? { ...row, elements: row.elements.map((element) => ({ ...element, elementId: undefined })) }
        : row;
      setTimeout(() => {
        if (msgListener) {
          msgListener.onAddSendMsg({ ...callbackRow, sendStatus: 1 });
          msgListener.onMsgInfoListUpdate({ ...callbackRow, sendStatus: 2 });
        }
      }, 5);
      if (sendPending) return new Promise(() => {});
      return Promise.resolve({ result: 0 });
    },
    getMsgsByMsgId(peer, ids) {
      calls.getMsgsByMsgId.push({ peer, ids });
      if (getMsgsHandler) return Promise.resolve(getMsgsHandler(peer, ids));
      const list = ids.map((id) => store.get(String(id))).filter(Boolean);
      return Promise.resolve({ result: 0, msgList: list });
    },
    multiForwardMsgWithComment(msgInfos, srcPeer, targetPeer, extra, extra2) {
      calls.multiForward.push({ msgInfos, srcPeer, targetPeer, extra, extra2 });
      if (forwardPromiseResult === 'reject') return Promise.reject(new Error('forward rejected'));
      if (forwardPromiseResult === 'ambiguous') return Promise.resolve({ result: 9 });
      const msgId = String(nextId++);
      const cardRow = buildRow(targetPeer, [{
        elementType: 16,
        elementId: String(++nextElementId),
        multiForwardMsgElement: { resId: 'res-' + msgId, fileName: '', xmlContent: '' },
      }], msgId, '');
      store.set(msgId, cardRow);
      const expansion = msgInfos.map((info) => store.get(String(info.msgId))).filter(Boolean);
      forwardExpansions.set(msgId, expansion);
      setTimeout(() => {
        if (msgListener) msgListener.onMsgInfoListUpdate({ ...cardRow, sendStatus: 2 });
      }, 5);
      return Promise.resolve({ result: forwardPromiseResult });
    },
    getMultiMsg(peer, rootId, parentId) {
      calls.getMultiMsg.push({ peer, rootId, parentId });
      if (multiMsgHandler) return Promise.resolve(multiMsgHandler(peer, rootId, parentId));
      const list = forwardExpansions.get(String(parentId)) || [];
      return Promise.resolve({ result: 0, msgList: list });
    },
    getRichMediaFilePathForGuild(args) {
      calls.getRichMediaPath.push(args);
      return path.join(temp, 'qqcache', 'type-' + args.elementType, args.fileName);
    },
    downloadRichMedia(args) {
      calls.downloadRichMedia.push(args);
      if (downloadHandler) return downloadHandler(args, msgListener);
      return Promise.resolve({ result: 0 });
    },
    generateMsgUniqueId(chat, serverTime) {
      cookieSeq += 1;
      return 'cookie-' + chat + '-' + serverTime + '-' + cookieSeq;
    },
    addKernelMsgListener(listener) {
      calls.msgListenerAdds += 1;
      msgListener = listener;
      return undefined;
    },
    removeKernelMsgListener(id) {
      calls.msgRemoves += 1;
      calls.lastMsgListenerId = id;
    },
  };

  const profileListeners = [];
  const profile = {
    getSelfStatus() {
      setTimeout(() => {
        for (const listener of profileListeners) {
          if (listener && typeof listener.onSelfStatusChanged === 'function') {
            listener.onSelfStatusChanged({ uid: SELF_UID, uin: ACCOUNT, status: 2 });
          }
        }
      }, 5);
      return Promise.resolve();
    },
    addKernelProfileListener(listener) {
      profileListeners.push(listener);
      return 77;
    },
    removeKernelProfileListener() {},
    getCoreAndBaseInfo(storeName, keys) {
      const map = new Map();
      for (const uid of keys) {
        if (uid === SELF_UID) map.set(uid, { coreInfo: { uid, uin: ACCOUNT, nick: 'SelfNick', remark: '' } });
        else if (uid === PEER_UID) map.set(uid, { coreInfo: { uid, uin: PEER_UIN, nick: 'PeerNick', remark: 'PeerRemark' } });
        else if (uid === 'u_peer2') map.set(uid, { coreInfo: { uid, uin: '10003', nick: 'Peer2Nick', remark: '' } });
      }
      return Promise.resolve(map);
    },
    getUidByUin(service, uins) {
      const map = new Map();
      for (const uin of uins) if (uinToUid.has(uin)) map.set(uin, uinToUid.get(uin));
      return Promise.resolve(map);
    },
    getUinByUid(service, uids) {
      const map = new Map();
      for (const uid of uids) if (uidToUin.has(uid)) map.set(uid, uidToUin.get(uid));
      return Promise.resolve(map);
    },
  };

  const buddy = {
    getBuddyListV2() {
      return Promise.resolve({ result: 0, data: [{ buddyUids: [PEER_UID] }] });
    },
  };

  const groupListeners = new Map();
  let nextGroupListener = 1;
  const group = {
    getGroupList() {
      setTimeout(() => {
        for (const listener of [...groupListeners.values()]) {
          if (listener && typeof listener.onGroupListUpdate === 'function') {
            listener.onGroupListUpdate(0, [{ groupCode: GROUP_ID, groupName: 'TestGroup', memberCount: 2, maxMember: 200 }]);
          }
        }
      }, 5);
      return Promise.resolve({ result: 0 });
    },
    addKernelGroupListener(listener) {
      const id = String(nextGroupListener++);
      groupListeners.set(id, listener);
      return id;
    },
    removeKernelGroupListener(id) {
      calls.groupRemoves += 1;
      groupListeners.delete(id);
    },
    getGroupDetailInfo(groupCode, source) {
      calls.groupDetail.push({ groupCode, source });
      if (groupDetailReject === 0) {
        setTimeout(() => {
          const detail = groupDetail || { groupCode, groupName: 'TestGroup', memberNum: 2, maxMemberNum: 200 };
          for (const listener of [...groupListeners.values()]) {
            if (listener && typeof listener.onGroupDetailInfoChange === 'function') {
              listener.onGroupDetailInfoChange(detail);
            }
          }
        }, 5);
      }
      return Promise.resolve({ result: groupDetailReject });
    },
    getAllMemberList(groupCode, force) {
      calls.allMemberList.push({ groupCode, force });
      if (memberResponse) return Promise.resolve(memberResponse);
      const infos = new Map();
      infos.set('u_member', {
        uid: 'u_member', uin: '10002', nick: 'PeerNick', cardName: 'PeerCard',
        sex: 1, age: 10, role: 3, memberRealLevel: 12,
        qqLevel: { crownNum: 1, sunNum: 2, moonNum: 1, starNum: 3 },
        joinTime: '1700000000', lastSpeakTime: '1798700000', shutUpTime: 0,
        memberSpecialTitle: '', isDelete: false, isRobot: false,
      });
      infos.set('u_peer2', {
        uid: 'u_peer2', uin: '10003', nick: 'Peer2Nick', cardName: 'Peer2Card',
        sex: 2, age: 0, role: 2, memberRealLevel: 0,
        qqLevel: { crownNum: 0, sunNum: 0, moonNum: 0, starNum: 1 },
        joinTime: '1700000001', lastSpeakTime: '1798700001', shutUpTime: 60,
        memberSpecialTitle: '', isDelete: false, isRobot: false,
      });
      return Promise.resolve({
        errCode: 0,
        result: { finish: true, infos, ids: [{ uid: 'u_member' }, { uid: 'u_peer2' }] },
      });
    },
  };

  const msf = { getServerTime() { return '1798790000'; } };
  const session = {
    getSessionId() { return 'sid-media'; },
    getMsgService() { return msg; },
    getProfileService() { return profile; },
    getBuddyService() { return buddy; },
    getGroupService() { return group; },
    getMSFService() { return msf; },
  };

  const binding = () => ({
    NodeIQQNTWrapperSession: {
      getNTWrapperSession(name) { return name === 'nt_1' ? session : null; },
    },
  });

  const sentRecordHook = () => null;
  const net = {
    createConnection() {
      const socket = new FakeCoreSocket((message, sock) => {
        sentFrames.push({ message, socket: sock });
        if (message.t === 'hello') {
          const ack = { t: 'hello_ack', d: { protocol_version: 3, core_build: 'test', connection_epoch: sockets.length, accepted: true, reject_reason: null } };
          socket.emit('data', frame(ack));
        }
      });
      sockets.push(socket);
      setImmediate(() => socket.emit('connect'));
      return socket;
    },
  };
  const customRequire = (id) => {
    if (id === 'fs') return fs;
    if (id === 'os') return os;
    if (id === 'net') return net;
    if (id === 'crypto') return crypto;
    if (id === 'path') return path;
    throw new Error('unexpected require ' + id);
  };
  const fakeProcess = {
    pid: 6262,
    env: {
      CALIGO_BRIDGE_SOCKET: path.join(temp, 'core-bridge.sock'),
      CALIGO_CORE_TOKEN_FILE: tokenPath,
      CALIGO_ACCOUNT: ACCOUNT,
      CALIGO_BRIDGE_TEST_CONFIRMED: '1',
    },
    _linkedBinding: binding,
    stderr: { write: (chunk) => logs.push(String(chunk)) },
    on() {},
  };
  const sandbox = {
    require: customRequire,
    process: fakeProcess,
    Buffer,
    console,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    setImmediate,
    clearImmediate,
    Promise,
    Map,
    Set,
    Date,
    JSON,
    Math,
    Proxy,
    Reflect,
    Error,
  };
  sandbox.__caligo_linux_admission = options.admission || {
    baseline_id: 'qq-linux-3.2.36-55723', ok: true, reason: 'ok', files_checked: 7, mismatch_roles: [],
  };
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(AGENT_SOURCE, sandbox, { filename: 'bridge-agent.js' });

  function sendCore(message, socket = sockets[sockets.length - 1]) {
    assert.ok(socket, 'core socket exists');
    socket.emit('data', frame(message));
  }
  async function hello(epoch = 1) {
    const helloFrame = await waitFor(() => sentFrames.find((row) => row.message.t === 'hello'), 'hello');
    const sock = helloFrame.socket;
    const helloData = helloFrame.message.d;
    return {
      hello: helloData,
      sock,
      scope: {
        account: ACCOUNT,
        host_nonce: helloData.host_nonce,
        session_generation: helloData.session_generation,
        connection_epoch: epoch,
      },
    };
  }
  function stop() {
    vm.runInContext('globalThis.__caligo_bridge_stop()', sandbox);
  }
  function cleanup() {
    stop();
    fs.rmSync(temp, { recursive: true, force: true });
  }
  return {
    sandbox, sentFrames, sockets, logs, calls, profile, buddy, group, msg, session, temp, store,
    get listener() { return msgListener; },
    get bindingCalls() { return 0; },
    set sendMode(value) { sendMode = value; },
    set multiMsgHandler(value) { multiMsgHandler = value; },
    set downloadHandler(value) { downloadHandler = value; },
    set getMsgsHandler(value) { getMsgsHandler = value; },
    set memberResponse(value) { memberResponse = value; },
    set groupDetail(value) { groupDetail = value; },
    set groupDetailReject(value) { groupDetailReject = value; },
    set forwardPromiseResult(value) { forwardPromiseResult = value; },
    addMessage(row) { store.set(String(row.msgId), row); return row; },
    forwardExpansions,
    sendCore, hello, stop, cleanup,
  };
}

function query(h, sock, scope, requestId, kind, params, timeout = 2000) {
  h.sendCore({
    t: 'query',
    d: { request_id: requestId, scope, timeout_ms: timeout, query: { kind, params } },
  }, sock);
}

function waitQuery(h, requestId) {
  return waitFor(() => h.sentFrames.find((row) =>
    row.message.t === 'query_result' && row.message.d.request_id === requestId), requestId);
}

test('bridge normalizes inbound rich segments and media, rejecting inbound video/file', async () => {
  const h = makeHarness();
  try {
    const { sock } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    const mention = rawRecord({
      msgId: '7101',
      elements: [textElement('@Peer', { atType: 2, atUid: PEER_UIN, atNtUid: PEER_UID })],
    });
    const reply = rawRecord({
      msgId: '7102',
      elements: [{
        elementType: 7,
        elementId: '',
        replyElement: {
          replayMsgId: '0',
          replayMsgSeq: '7',
          sourceMsgText: '',
        },
        textElement: { content: 'quoted', atType: 0, atUid: '', atNtUid: '', atTinyId: '' },
      }],
    });
    const face = rawRecord({
      msgId: '7103',
      elements: [{
        elementType: 6,
        elementId: '',
        faceElement: { faceIndex: 1, faceType: 1 },
      }],
    });
    const ark = rawRecord({
      msgId: '7104',
      elements: [{
        elementType: 10,
        elementId: '',
        arkElement: { bytesData: JSON.stringify({ app: 'com.example', prompt: 'x' }) },
      }],
    });
    const markdown = rawRecord({
      msgId: '7105',
      elements: [{ elementType: 14, elementId: '', markdownElement: { content: '# title' } }],
    });
    const forwardCard = rawRecord({
      msgId: '7106',
      elements: [{
        elementType: 16,
        elementId: '',
        multiForwardMsgElement: { resId: 'res-in-1', fileName: 'cards', xmlContent: '' },
      }],
    });
    const png = pngBytes(16, 12);
    const image = rawRecord({
      msgId: '7107',
      elements: [{
        elementType: 2,
        elementId: '7107',
        picElement: {
          md5HexStr: md5(png), fileSize: String(png.length), picWidth: 16, picHeight: 12,
          picType: 1001, picSubType: 0, fileUuid: 'uuid-in-1',
        },
      }],
    });
    const silk = silkBytes(0x52, 20);
    const voice = rawRecord({
      msgId: '7108',
      elements: [{
        elementType: 4,
        elementId: '7108',
        pttElement: { fileSize: String(silk.length), md5HexStr: md5(silk), filePath: '/tmp/voice.amr' },
      }],
    });
    const inboundVideo = rawRecord({
      msgId: '7109',
      elements: [{
        elementType: 5,
        elementId: 'e-video-1',
        videoElement: { fileSize: '100', videoMd5: md5('v'), fileWidth: 10, fileHeight: 10, fileTime: 1 },
      }],
    });
    const inboundFile = rawRecord({
      msgId: '7110',
      elements: [{
        elementType: 3,
        elementId: 'e-file-1',
        fileElement: { fileName: 'a.txt', fileSize: '10', fileMd5: md5('f') },
      }],
    });
    h.listener.onRecvMsg([
      mention, reply, face, ark, markdown, forwardCard, image, voice,
      inboundVideo, inboundFile,
    ]);
    const mentionEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '7101'), 'mention event');
    assert.equal(mentionEvent.message.d.event.wrapper_message.record.elements[0].textElement.atType, 2);
    assert.equal(mentionEvent.message.d.event.wrapper_message.record.elements[0].textElement.atUid, PEER_UIN);
    assert.equal(mentionEvent.message.d.event.wrapper_message.record.elements[0].textElement.atNtUid, PEER_UID);

    const replyEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '7102'), 'reply event');
    const replyElements = replyEvent.message.d.event.wrapper_message.record.elements;
    assert.equal(replyElements[0].elementType, 7);
    assert.equal(replyElements[0].reply.replayMsgId, '0');
    assert.equal(replyElements[0].reply.replayMsgSeq, '7');
    assert.equal(replyElements[0].textElement.content, 'quoted');
    assert.equal(replyEvent.message.d.event.text, 'quoted');

    const faceEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '7103'), 'face event');
    assert.deepEqual(faceEvent.message.d.event.wrapper_message.record.elements[0].face, { faceIndex: 1, faceType: 1 });

    const arkEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '7104'), 'ark event');
    assert.equal(arkEvent.message.d.event.wrapper_message.record.elements[0].ark.bytesData, JSON.stringify({ app: 'com.example', prompt: 'x' }));

    const mdEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '7105'), 'markdown event');
    assert.equal(mdEvent.message.d.event.wrapper_message.record.elements[0].markdown.content, '# title');

    const forwardEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '7106'), 'forward event');
    assert.deepEqual(forwardEvent.message.d.event.wrapper_message.record.elements[0].multiForward, {
      resId: 'res-in-1', fileName: 'cards', xmlContent: '',
    });

    const imageEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '7107'), 'image event');
    const imageInfo = imageEvent.message.d.event.wrapper_message.record.elements[0].image;
    assert.equal(imageInfo.format, 'png');
    assert.equal(imageInfo.pic_type, 1001);
    assert.equal(imageInfo.size, png.length);
    assert.equal(imageInfo.md5, md5(png));
    assert.equal(imageInfo.file_uuid, 'uuid-in-1');
    assert.equal(imageEvent.message.d.event.text, '');

    const voiceEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '7108'), 'voice event');
    assert.deepEqual(voiceEvent.message.d.event.wrapper_message.record.elements[0].voice, {
      element_id: '7108', size: silk.length, md5: md5(silk),
    });

    await sleep(40);
    assert.equal(h.sentFrames.some((row) => row.message.t === 'event' &&
      (row.message.d.event.native_id === '7109' || row.message.d.event.native_id === '7110')), false);
  } finally { h.cleanup(); }
});

test('bridge sends rich mention/reply/face/json and rejects markdown before native', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'rich-1', wire_seq: 1, timeout_ms: 2000, scope,
        chat_type: 2, peer_uin: GROUP_ID,
        segments: [
          { type: 'reply', target: {
            replay_msg_id: '9001', replay_msg_seq: '7', sender_uin: '10002',
            peer_chat_type: 2, peer_uid: GROUP_ID, peer_uin: GROUP_ID,
          } },
          { type: 'mention', qq: '10002', uid: 'u_member', name: 'Member' },
          { type: 'face', id: 14 },
          { type: 'text', text: ' hi' },
        ],
      },
    }, sock);
    const result = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'rich-1'), 'rich result');
    assert.deepEqual(result.message.d.outcome, { t: 'success', d: { native_id: '9100' } });
    const call = h.calls.sendMsg[h.calls.sendMsg.length - 1];
    assert.equal(call.peer.chatType, 2);
    assert.equal(call.peer.peerUid, GROUP_ID);
    assert.equal(call.elements.length, 4);
    assert.equal(call.elements[0].elementType, 7);
    assert.equal(call.elements[0].replyElement.replayMsgId, '9001');
    assert.equal(call.elements[0].replyElement.replayMsgSeq, '7');
    assert.equal(call.elements[0].replyElement._replyMsgPeer.peerUid, GROUP_ID);
    assert.equal(call.elements[1].elementType, 1);
    assert.equal(call.elements[1].textElement.content, '@Member');
    assert.equal(call.elements[1].textElement.atType, 2);
    assert.equal(call.elements[1].textElement.atUid, '10002');
    assert.equal(call.elements[1].textElement.atNtUid, 'u_member');
    assert.equal(call.elements[2].elementType, 6);
    assert.deepEqual(JSON.parse(JSON.stringify(call.elements[2].faceElement)), { faceIndex: 14, faceType: 1 });
    assert.equal(call.elements[3].textElement.content, ' hi');
    const event = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '9100'), 'rich event');
    assert.equal(event.message.d.event.direction, 'self_sent');
    assert.equal(event.message.d.event.wrapper_message.source, 'add_send');
    assert.equal(event.message.d.event.text, '@Member hi');

    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'rich-all', wire_seq: 2, timeout_ms: 2000, scope,
        chat_type: 2, peer_uin: GROUP_ID,
        segments: [{ type: 'mention', qq: 'all', uid: 'all', name: '全体成员' }],
      },
    }, sock);
    const allResult = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'rich-all'), 'all result');
    assert.equal(allResult.message.d.outcome.t, 'success');
    const allCall = h.calls.sendMsg[h.calls.sendMsg.length - 1];
    assert.equal(allCall.elements[0].textElement.content, '@全体成员');
    assert.equal(allCall.elements[0].textElement.atType, 1);
    assert.equal(allCall.elements[0].textElement.atUid, 'all');
    assert.equal(allCall.elements[0].textElement.atNtUid, 'all');

    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'rich-json', wire_seq: 3, timeout_ms: 2000, scope,
        chat_type: 1, peer_uin: PEER_UIN,
        segments: [{ type: 'json', data: JSON.stringify({ app: 'com.example', prompt: '[card]' }) }],
      },
    }, sock);
    const jsonResult = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'rich-json'), 'json result');
    assert.equal(jsonResult.message.d.outcome.t, 'success');
    const jsonCall = h.calls.sendMsg[h.calls.sendMsg.length - 1];
    assert.equal(jsonCall.elements[0].elementType, 10);
    assert.equal(jsonCall.elements[0].arkElement.bytesData, JSON.stringify({ app: 'com.example', prompt: '[card]' }));

    const before = h.calls.sendMsg.length;
    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'rich-md', wire_seq: 4, timeout_ms: 2000, scope,
        chat_type: 1, peer_uin: PEER_UIN,
        segments: [{ type: 'markdown', content: '# blocked' }],
      },
    }, sock);
    const mdResult = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'rich-md'), 'markdown result');
    assert.equal(mdResult.message.d.outcome.t, 'failure');
    assert.equal(h.calls.sendMsg.length, before);
    assert.equal(h.sentFrames.some((row) =>
      row.message.t === 'native_started' && row.message.d.request_id === 'rich-md'), false);

    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'rich-private-reply', wire_seq: 5, timeout_ms: 2000, scope,
        chat_type: 1, peer_uin: PEER_UIN,
        segments: [{ type: 'reply', target: {
          replay_msg_id: '9001', replay_msg_seq: '7', sender_uin: '10002',
          peer_chat_type: 1, peer_uid: PEER_UID, peer_uin: PEER_UIN,
        } }],
      },
    }, sock);
    const badReply = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'rich-private-reply'), 'bad reply');
    assert.equal(badReply.message.d.outcome.t, 'failure');
    assert.equal(h.calls.sendMsg.length, before);

    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'rich-stale', wire_seq: 6, timeout_ms: 2000,
        scope: { ...scope, connection_epoch: 99 },
        chat_type: 1, peer_uin: PEER_UIN,
        segments: [{ type: 'text', text: 'stale' }],
      },
    }, sock);
    await sleep(50);
    assert.equal(h.calls.sendMsg.length, before);
    assert.equal(h.sentFrames.some((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'rich-stale'), false);
  } finally { h.cleanup(); }
});

test('bridge sends voice, reports voice info and downloads exact voice bytes', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    const silk = silkBytes(0x53, 30);
    h.sendCore({
      t: 'dispatch_private_voice',
      d: {
        request_id: 'voice-1', wire_seq: 1, timeout_ms: 2000, scope,
        peer_uin: PEER_UIN, silk: [...silk],
      },
    }, sock);
    const result = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'voice-1'), 'voice result');
    assert.deepEqual(result.message.d.outcome, { t: 'success', d: { native_id: '9100' } });
    const call = h.calls.sendMsg[h.calls.sendMsg.length - 1];
    assert.equal(call.peer.chatType, 1);
    assert.equal(call.peer.peerUid, PEER_UID);
    assert.equal(call.elements[0].elementType, 4);
    assert.equal(call.elements[0].pttElement.fileSize, String(silk.length));
    assert.equal(call.elements[0].pttElement.md5HexStr, md5(silk));
    assert.ok(fs.existsSync(call.elements[0].pttElement.filePath));
    const event = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '9100'), 'voice event');
    const voiceElement = event.message.d.event.wrapper_message.record.elements[0].voice;
    assert.match(voiceElement.element_id, /^[0-9]+$/);
    assert.equal(voiceElement.size, silk.length);
    assert.equal(voiceElement.md5, md5(silk));

    const incomingSilk = silkBytes(0x54, 20);
    h.addMessage(rawRecord({
      msgId: '7201',
      elements: [{
        elementType: 4,
        elementId: '7201',
        pttElement: {
          fileSize: String(incomingSilk.length),
          md5HexStr: md5(incomingSilk),
          filePath: path.join(h.temp, 'nt_data', 'Ptt', '2027-01', 'Ori', md5(incomingSilk) + '.amr'),
        },
      }],
    }));
    query(h, sock, scope, 'q-voice-info', 'voice_info', {
      peer_uid: PEER_UID, message_id: '7201', element_id: '7201',
    });
    const infoResult = await waitQuery(h, 'q-voice-info');
    assert.deepEqual(infoResult.message.d.outcome, {
      status: 'success',
      data: {
        kind: 'voice_info',
        data: {
          peer_uid: PEER_UID, message_id: '7201', element_id: '7201',
          size: incomingSilk.length, md5: md5(incomingSilk),
        },
      },
    });

    h.downloadHandler = (args, listener) => {
      fs.writeFileSync(args.filePath, incomingSilk);
      setTimeout(() => {
        listener.onRichMediaDownloadComplete({
          msgId: '7201', msgElementId: '7201', chatType: 1,
          filePath: args.filePath, fileErrCode: '0',
        });
      }, 5);
      return Promise.resolve({ result: 0 });
    };
    query(h, sock, scope, 'q-voice-download', 'voice_download', {
      peer_uid: PEER_UID, message_id: '7201', element_id: '7201',
    });
    const downloadResult = await waitQuery(h, 'q-voice-download');
    assert.equal(downloadResult.message.d.outcome.status, 'success');
    assert.equal(downloadResult.message.d.outcome.data.kind, 'voice_download');
    assert.equal(downloadResult.message.d.outcome.data.data.silk_hex, incomingSilk.toString('hex'));
    assert.equal(downloadResult.message.d.outcome.data.data.info.size, incomingSilk.length);

    h.downloadHandler = (args, listener) => {
      fs.writeFileSync(args.filePath, incomingSilk);
      setTimeout(() => {
        listener.onRichMediaDownloadComplete({
          msgId: '7201', msgElementId: '9999', chatType: 1,
          filePath: args.filePath, fileErrCode: '0',
        });
        listener.onRichMediaDownloadComplete({
          msgId: '7201', msgElementId: '7201', chatType: 1,
          filePath: args.filePath, fileErrCode: '0',
        });
      }, 5);
      return Promise.resolve({ result: 0 });
    };
    query(h, sock, scope, 'q-voice-download-2', 'exact_voice_download', {
      chat_type: 1, peer_uid: PEER_UID, sender_uin: PEER_UIN,
      message_id: '7201', element_id: '7201',
    });
    const exact = await waitQuery(h, 'q-voice-download-2');
    assert.equal(exact.message.d.outcome.status, 'success');
    assert.equal(exact.message.d.outcome.data.data.silk_hex, incomingSilk.toString('hex'));
  } finally { h.cleanup(); }
});

test('bridge sends images and downloads exact image bytes with format checks', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    const png = pngBytes(18, 9);
    h.sendCore({
      t: 'dispatch_image',
      d: {
        request_id: 'image-1', wire_seq: 1, timeout_ms: 2000, scope,
        chat_type: 2, peer_uin: GROUP_ID, png: [...png],
      },
    }, sock);
    const result = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'image-1'), 'image result');
    assert.deepEqual(result.message.d.outcome, { t: 'success', d: { native_id: '9100' } });
    const call = h.calls.sendMsg[h.calls.sendMsg.length - 1];
    assert.equal(call.peer.chatType, 2);
    assert.equal(call.elements[0].elementType, 2);
    assert.equal(call.elements[0].picElement.picType, 1000);
    assert.equal(call.elements[0].picElement.md5HexStr, md5(png));
    assert.equal(call.elements[0].picElement.fileName, md5(png) + '.png');
    assert.ok(fs.existsSync(call.elements[0].picElement.sourcePath));
    const event = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '9100'), 'image event');
    const imageInfo = event.message.d.event.wrapper_message.record.elements[0].image;
    assert.equal(imageInfo.format, 'png');
    assert.equal(imageInfo.pic_type, 1000);
    assert.equal(imageInfo.file_uuid, 'image-file-uuid');
    assert.equal(event.message.d.event.text, '');

    for (const [format, bytes, picType, ext] of [
      ['jpeg', jpegBytes(), 1003, 'jpg'],
      ['gif', gifBytes(), 2000, 'gif'],
      ['webp', webpBytes(), 1002, 'webp'],
    ]) {
      const msgId = '730' + format.length;
      const elementId = '78' + format.length;
      h.addMessage(rawRecord({
        msgId,
        elements: [{
          elementType: 2,
          elementId,
          picElement: {
            md5HexStr: md5(bytes), fileSize: String(bytes.length),
            picWidth: format === 'jpeg' ? 32 : format === 'gif' ? 8 : 12,
            picHeight: format === 'jpeg' ? 24 : format === 'gif' ? 6 : 14,
            picType, picSubType: 0,
          },
        }],
      }));
      query(h, sock, scope, 'q-image-' + format, 'image_info', {
        chat_type: 1, peer_uid: PEER_UID, sender_uin: PEER_UIN,
        message_id: msgId, element_id: elementId, format,
      });
      const outcome = await waitQuery(h, 'q-image-' + format);
      assert.equal(outcome.message.d.outcome.status, 'success', format);
      assert.equal(outcome.message.d.outcome.data.kind, 'image_info');
      assert.equal(outcome.message.d.outcome.data.data.format, format);
      assert.equal(outcome.message.d.outcome.data.data.pic_type, picType);
    }

    const incomingPng = pngBytes(20, 11, 0x55);
    h.addMessage(rawRecord({
      msgId: '7311',
      elements: [{
        elementType: 2,
        elementId: '7311',
        picElement: {
          md5HexStr: md5(incomingPng), fileSize: String(incomingPng.length),
          picWidth: 20, picHeight: 11, picType: 1001, picSubType: 0, fileUuid: 'uuid-7311',
        },
      }],
    }));
    h.downloadHandler = (args, listener) => {
      fs.writeFileSync(args.filePath, incomingPng);
      setTimeout(() => {
        listener.onRichMediaDownloadComplete({
          msgId: '7311', msgElementId: '7311', chatType: 1,
          filePath: args.filePath, fileErrCode: '0',
        });
      }, 5);
      return Promise.resolve({ result: 0 });
    };
    query(h, sock, scope, 'q-image-download', 'image_download', {
      chat_type: 1, peer_uid: PEER_UID, sender_uin: PEER_UIN,
      message_id: '7311', element_id: '7311', format: 'png',
    });
    const download = await waitQuery(h, 'q-image-download');
    assert.equal(download.message.d.outcome.status, 'success');
    assert.equal(download.message.d.outcome.data.kind, 'image_download');
    assert.equal(download.message.d.outcome.data.data.image_hex, incomingPng.toString('hex'));
    assert.equal(download.message.d.outcome.data.data.info.file_uuid, 'uuid-7311');

    const cachedPng = pngBytes(21, 12, 0x66);
    const cachedId = '7312';
    h.addMessage(rawRecord({
      msgId: cachedId,
      elements: [{
        elementType: 2,
        elementId: cachedId,
        picElement: {
          md5HexStr: md5(cachedPng), fileSize: String(cachedPng.length),
          picWidth: 21, picHeight: 12, picType: 1001, picSubType: 0,
        },
      }],
    }));
    const cachedPath = path.join(h.temp, 'qqcache', 'type-2', md5(cachedPng) + '.png');
    fs.mkdirSync(path.dirname(cachedPath), { recursive: true });
    fs.writeFileSync(cachedPath, cachedPng);
    h.downloadHandler = (args, listener) => {
      setTimeout(() => {
        listener.onRichMediaDownloadComplete({
          msgId: cachedId, msgElementId: cachedId, chatType: null,
          filePath: cachedPath, fileErrCode: '0',
        });
      }, 5);
      return Promise.resolve({ result: 0 });
    };
    query(h, sock, scope, 'q-image-download-cached-null-chat', 'image_download', {
      chat_type: 1, peer_uid: PEER_UID, sender_uin: PEER_UIN,
      message_id: cachedId, element_id: cachedId, format: 'png',
    });
    const cachedDownload = await waitQuery(h, 'q-image-download-cached-null-chat');
    assert.equal(cachedDownload.message.d.outcome.status, 'success');
    assert.equal(cachedDownload.message.d.outcome.data.data.image_hex, cachedPng.toString('hex'));
  } finally { h.cleanup(); }
});

test('bridge sends file and video from daemon spool with verification', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    const fileBytes = Buffer.from('bounded ordinary file');
    const filePath = path.join(h.temp, 'spool-file.bin');
    fs.writeFileSync(filePath, fileBytes);
    h.sendCore({
      t: 'dispatch_file',
      d: {
        request_id: 'file-1', wire_seq: 1, timeout_ms: 2000, scope,
        chat_type: 2, peer_uin: GROUP_ID, file_path: filePath,
        file_name: 'report.txt', file_sha256: sha256(fileBytes), size: fileBytes.length,
      },
    }, sock);
    const fileResult = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'file-1'), 'file result');
    assert.deepEqual(fileResult.message.d.outcome, { t: 'success', d: { native_id: '9100' } });
    const fileCall = h.calls.sendMsg[h.calls.sendMsg.length - 1];
    assert.equal(fileCall.elements[0].elementType, 3);
    assert.equal(fileCall.elements[0].fileElement.fileName, 'report.txt');
    assert.equal(fileCall.elements[0].fileElement.fileSize, String(fileBytes.length));
    assert.ok(fs.existsSync(fileCall.elements[0].fileElement.filePath));
    const fileEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '9100'), 'file event');
    assert.equal(fileEvent.message.d.event.wrapper_message.record.elements[0].file.name, 'report.txt');
    assert.equal(fileEvent.message.d.event.wrapper_message.record.elements[0].file.md5, md5(fileBytes));
    assert.equal(fileEvent.message.d.event.wrapper_message.record.elements[0].file.file_uuid, 'file-file-uuid');
    assert.equal(fileEvent.message.d.event.text, '');

    const videoBytes = Buffer.alloc(48, 0x61);
    videoBytes.writeUInt32BE(32, 0);
    videoBytes.write('ftyp', 4, 'ascii');
    videoBytes.write('isom', 8, 'ascii');
    const thumbBytes = pngBytes(32, 18, 0x62);
    const videoPath = path.join(h.temp, 'spool-video.mp4');
    const thumbPath = path.join(h.temp, 'spool-thumb.png');
    fs.writeFileSync(videoPath, videoBytes);
    fs.writeFileSync(thumbPath, thumbBytes);
    h.sendCore({
      t: 'dispatch_video',
      d: {
        request_id: 'video-1', wire_seq: 2, timeout_ms: 2000, scope,
        chat_type: 1, peer_uin: PEER_UIN,
        video_path: videoPath, thumb_path: thumbPath,
        video_sha256: sha256(videoBytes), thumb_sha256: sha256(thumbBytes),
        size: videoBytes.length, thumb_size: thumbBytes.length,
        width: 32, height: 18, duration_ms: 1500,
      },
    }, sock);
    const videoResult = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'video-1'), 'video result');
    assert.deepEqual(videoResult.message.d.outcome, { t: 'success', d: { native_id: '9101' } });
    const videoCall = h.calls.sendMsg[h.calls.sendMsg.length - 1];
    assert.equal(videoCall.elements[0].elementType, 5);
    assert.equal(videoCall.elements[0].videoElement.fileName, md5(videoBytes) + '.mp4');
    assert.equal(videoCall.elements[0].videoElement.videoMd5, md5(videoBytes));
    assert.equal(videoCall.elements[0].videoElement.thumbMd5, md5(thumbBytes));
    assert.ok(videoCall.elements[0].videoElement.thumbPath instanceof Map);
    assert.ok(fs.existsSync(videoCall.elements[0].videoElement.thumbPath.get(0)));
    const videoEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.native_id === '9101'), 'video event');
    const videoInfo = videoEvent.message.d.event.wrapper_message.record.elements[0].video;
    assert.equal(videoInfo.width, 32);
    assert.equal(videoInfo.height, 18);
    assert.equal(videoInfo.duration_ms, 1500);
    assert.equal(videoInfo.file_uuid, 'video-file-uuid');

    const before = h.calls.sendMsg.length;
    h.sendCore({
      t: 'dispatch_file',
      d: {
        request_id: 'file-bad', wire_seq: 3, timeout_ms: 2000, scope,
        chat_type: 2, peer_uin: GROUP_ID, file_path: filePath,
        file_name: 'report.txt', file_sha256: '0'.repeat(64), size: fileBytes.length,
      },
    }, sock);
    const badResult = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'file-bad'), 'bad file result');
    assert.equal(badResult.message.d.outcome.t, 'failure');
    assert.equal(h.calls.sendMsg.length, before);
  } finally { h.cleanup(); }
});

test('bridge answers group, mapping, message and forward queries', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    query(h, sock, scope, 'q-group-info', 'group_info', { group_id: GROUP_ID });
    const groupInfo = await waitQuery(h, 'q-group-info');
    assert.deepEqual(groupInfo.message.d.outcome, {
      status: 'success',
      data: {
        kind: 'group_info',
        data: { group_id: GROUP_ID, group_name: 'TestGroup', member_count: 2, max_member_count: 200 },
      },
    });
    assert.ok(h.calls.groupRemoves >= 1);

    query(h, sock, scope, 'q-group-members', 'group_members', { group_id: GROUP_ID, force_refresh: true });
    const members = await waitQuery(h, 'q-group-members');
    assert.equal(members.message.d.outcome.status, 'success');
    assert.equal(members.message.d.outcome.data.kind, 'group_members');
    assert.equal(members.message.d.outcome.data.data.group_id, GROUP_ID);
    assert.equal(members.message.d.outcome.data.data.members.length, 2);
    const first = members.message.d.outcome.data.data.members[0];
    assert.equal(first.user_id, '10002');
    assert.equal(first.role, 'admin');
    assert.equal(first.qq_level, 1 * 64 + 2 * 16 + 1 * 4 + 3);
    assert.equal(first.sex, 'male');

    query(h, sock, scope, 'q-member-uid', 'group_member_uid', {
      group_id: GROUP_ID, user_id: '10002',
    });
    const memberUid = await waitQuery(h, 'q-member-uid');
    assert.deepEqual(memberUid.message.d.outcome, {
      status: 'success',
      data: {
        kind: 'group_member_uid',
        data: { group_id: GROUP_ID, user_id: '10002', uid: 'u_member', name: 'PeerNick' },
      },
    });

    query(h, sock, scope, 'q-uin-uid', 'uin_to_uid', { uin: PEER_UIN });
    const uinUid = await waitQuery(h, 'q-uin-uid');
    assert.deepEqual(uinUid.message.d.outcome, {
      status: 'success', data: { kind: 'uid', data: PEER_UID },
    });
    query(h, sock, scope, 'q-uid-uin', 'uid_to_uin', { uid: PEER_UID });
    const uidUin = await waitQuery(h, 'q-uid-uin');
    assert.deepEqual(uidUin.message.d.outcome, {
      status: 'success', data: { kind: 'uin', data: PEER_UIN },
    });
    query(h, sock, scope, 'q-uid-missing', 'uid_to_uin', { uid: 'u_missing' });
    const uidMissing = await waitQuery(h, 'q-uid-missing');
    assert.equal(uidMissing.message.d.outcome.status, 'invalid_response');

    h.addMessage(rawRecord({
      msgId: '7401',
      elements: [textElement('stored text')],
    }));
    query(h, sock, scope, 'q-messages', 'messages_by_id', {
      chat_type: 1, peer_uid: PEER_UID, message_ids: ['7401'],
    });
    const messages = await waitQuery(h, 'q-messages');
    assert.equal(messages.message.d.outcome.status, 'success');
    assert.equal(messages.message.d.outcome.data.kind, 'messages');
    assert.equal(messages.message.d.outcome.data.data[0].msgId, '7401');
    assert.equal(messages.message.d.outcome.data.data[0].elements[0].textElement.content, 'stored text');

    const forwardRaw = [
      rawRecord({
        msgId: '7501', chatType: 2,
        senderUid: 'u_member', senderUin: '0',
        sendNickName: 'Alice',
        elements: [textElement('forwarded')],
      }),
      rawRecord({
        msgId: '7502', chatType: 2,
        senderUid: 'u_member', senderUin: PEER_UIN,
        sendMemberName: 'Bob',
        elements: [{
          elementType: 6,
          elementId: '',
          faceElement: { faceIndex: 2, faceType: 1 },
        }],
      }),
    ];
    h.multiMsgHandler = () => ({ result: 0, msgList: forwardRaw });
    query(h, sock, scope, 'q-forward', 'forward_messages', {
      chat_type: 2, peer_uid: GROUP_ID, root_message_id: '7500', parent_message_id: '7500',
    });
    const forward = await waitQuery(h, 'q-forward');
    assert.equal(forward.message.d.outcome.status, 'success');
    assert.equal(forward.message.d.outcome.data.kind, 'forward_messages');
    assert.equal(forward.message.d.outcome.data.data.length, 2);
    assert.equal(forward.message.d.outcome.data.data[0].message.senderUin, PEER_UIN);
    assert.equal(forward.message.d.outcome.data.data[0].sender_nickname, 'Alice');
    assert.equal(forward.message.d.outcome.data.data[1].sender_nickname, 'Bob');
    assert.equal(forward.message.d.outcome.data.data[1].message.elements[0].face.faceIndex, 2);

    h.multiMsgHandler = () => ({
      result: 0,
      msgList: [rawRecord({
        msgId: '7503', chatType: 2,
        elements: [{
          elementType: 2,
          elementId: '7503',
          picElement: {
            md5HexStr: md5(pngBytes()), fileSize: '64', picWidth: 10, picHeight: 20,
            picType: 1001, picSubType: 0,
          },
        }],
      })],
    });
    query(h, sock, scope, 'q-forward-media', 'forward_messages', {
      chat_type: 2, peer_uid: GROUP_ID, root_message_id: '7503', parent_message_id: '7503',
    });
    const forwardMedia = await waitQuery(h, 'q-forward-media');
    assert.equal(forwardMedia.message.d.outcome.status, 'rejected');
    assert.equal(forwardMedia.message.d.outcome.data.code, 422);

    const replyRecord = rawRecord({
      msgId: '7504', chatType: 2,
      senderUid: 'u_member', senderUin: PEER_UIN,
      elements: [{
        elementType: 7,
        elementId: '',
        replyElement: { replayMsgId: 0, replayMsgSeq: '0', sourceMsgText: null, sourceMsgIdInRecords: '123' },
        textElement: { content: 'quoted', atType: 0, atUid: '', atNtUid: '', atTinyId: '' },
      }],
    });
    replyRecord.msgSeq = 12;
    replyRecord.guildId = undefined;
    h.multiMsgHandler = () => ({ result: 0, msgList: [replyRecord] });
    query(h, sock, scope, 'q-forward-reply-shape', 'forward_messages', {
      chat_type: 2, peer_uid: GROUP_ID, root_message_id: '7504', parent_message_id: '7504',
    });
    const forwardReply = await waitQuery(h, 'q-forward-reply-shape');
    assert.equal(forwardReply.message.d.outcome.status, 'success');
    const normalizedReply = forwardReply.message.d.outcome.data.data[0].message;
    assert.equal(normalizedReply.msgSeq, '12');
    assert.equal(normalizedReply.guildId, '');
    assert.equal(normalizedReply.elements[0].reply.replayMsgId, '0');
    assert.equal(normalizedReply.elements[0].reply.replayMsgSeq, '0');
    assert.equal(normalizedReply.elements[0].reply.sourceMsgText, '');
    assert.equal(normalizedReply.elements[0].reply.sourceMsgIdInRecords, '123');
    assert.equal(normalizedReply.elements[0].textElement.content, 'quoted');

    h.multiMsgHandler = () => ({ result: 0, msgList: [] });
    query(h, sock, scope, 'q-forward-missing', 'forward_messages', {
      chat_type: 2, peer_uid: GROUP_ID, root_message_id: '7599', parent_message_id: '7599',
    });
    const forwardMissing = await waitQuery(h, 'q-forward-missing');
    assert.equal(forwardMissing.message.d.outcome.status, 'rejected');
    assert.equal(forwardMissing.message.d.outcome.data.code, 404);
  } finally { h.cleanup(); }
});

test('bridge settles file send from exact readback with pending promise and empty callback element ids', async () => {
  const h = makeHarness({ sendPending: true, omitCallbackElementId: true });
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    const fileBytes = Buffer.from('pending file promise payload');
    const filePath = path.join(h.temp, 'spool-pending.bin');
    fs.writeFileSync(filePath, fileBytes);
    h.sendCore({
      t: 'dispatch_file',
      d: {
        request_id: 'file-pending', wire_seq: 1, timeout_ms: 1000, scope,
        chat_type: 2, peer_uin: GROUP_ID, file_path: filePath,
        file_name: 'pending.txt', file_sha256: sha256(fileBytes), size: fileBytes.length,
      },
    }, sock);
    const result = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'file-pending'), 'pending file result');
    assert.equal(result.message.d.outcome.t, 'success');
    const event = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.wrapper_message.record.elements[0].file), 'pending file event');
    assert.equal(event.message.d.event.wrapper_message.record.elements[0].file.name, 'pending.txt');
  } finally { h.cleanup(); }
});

test('bridge forwards direct existing messages and custom clone nodes', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    h.addMessage(rawRecord({
      msgId: '7601', chatType: 2,
      elements: [textElement('existing one')],
    }));
    h.addMessage(rawRecord({
      msgId: '7602', chatType: 2,
      elements: [textElement('existing two')],
    }));
    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'forward-direct', wire_seq: 1, timeout_ms: 2000, scope,
        chat_type: 2, peer_uin: GROUP_ID,
        segments: [{
          type: 'forward',
          nodes: [
            { kind: 'existing', native_id: '7601', chat_type: 2, peer_uid: GROUP_ID },
            { kind: 'existing', native_id: '7602', chat_type: 2, peer_uid: GROUP_ID },
          ],
        }],
      },
    }, sock);
    const direct = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'forward-direct'), 'direct forward result');
    assert.equal(direct.message.d.outcome.t, 'success');
    assert.equal(h.calls.multiForward.length, 1);
    assert.deepEqual(JSON.parse(JSON.stringify(h.calls.multiForward[0].msgInfos)), [
      { msgId: '7601', senderShowName: '' },
      { msgId: '7602', senderShowName: '' },
    ]);
    assert.equal(h.calls.multiForward[0].srcPeer.chatType, 2);
    assert.equal(h.calls.multiForward[0].srcPeer.peerUid, GROUP_ID);
    assert.equal(h.calls.multiForward[0].targetPeer.peerUid, GROUP_ID);
    const directEvent = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'event' && row.message.d.event.wrapper_message.record.elements[0].multiForward), 'direct forward event');
    assert.equal(directEvent.message.d.event.wrapper_message.record.elements[0].multiForward.resId.startsWith('res-'), true);

    const sendsBefore = h.calls.sendMsg.length;
    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'forward-custom', wire_seq: 2, timeout_ms: 2000, scope,
        chat_type: 2, peer_uin: GROUP_ID,
        segments: [{
          type: 'forward',
          nodes: [
            { kind: 'custom', nickname: 'Alice', segments: [{ type: 'text', text: 'clone text' }] },
            { kind: 'custom', segments: [{ type: 'face', id: 3 }] },
          ],
        }],
      },
    }, sock);
    const custom = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'forward-custom'), 'custom forward result');
    assert.equal(custom.message.d.outcome.t, 'success');
    assert.equal(h.calls.sendMsg.length, sendsBefore + 2);
    const selfCalls = h.calls.sendMsg.slice(sendsBefore);
    assert.equal(selfCalls[0].peer.chatType, 1);
    assert.equal(selfCalls[0].peer.peerUid, SELF_UID);
    assert.equal(selfCalls[0].elements[0].textElement.content, 'clone text');
    assert.equal(selfCalls[1].elements[0].faceElement.faceIndex, 3);
    assert.equal(h.calls.multiForward.length, 2);
    const forwardCall = h.calls.multiForward[1];
    assert.equal(forwardCall.srcPeer.peerUid, SELF_UID);
    assert.equal(forwardCall.msgInfos.length, 2);
    assert.equal(forwardCall.msgInfos[0].senderShowName, 'Alice');
    assert.equal(forwardCall.msgInfos[1].senderShowName, 'QQ用户');

    h.multiMsgHandler = () => ({
      result: 0,
      msgList: [rawRecord({
        msgId: '9999', chatType: 2, senderUin: ACCOUNT, senderUid: SELF_UID,
        elements: [textElement('wrong node')],
      })],
    });
    h.sendCore({
      t: 'dispatch_rich',
      d: {
        request_id: 'forward-mismatch', wire_seq: 3, timeout_ms: 2000, scope,
        chat_type: 2, peer_uin: GROUP_ID,
        segments: [{
          type: 'forward',
          nodes: [{ kind: 'existing', native_id: '7601', chat_type: 2, peer_uid: GROUP_ID }],
        }],
      },
    }, sock);
    const mismatch = await waitFor(() => h.sentFrames.find((row) =>
      row.message.t === 'send_result' && row.message.d.request_id === 'forward-mismatch'), 'mismatch forward result');
    assert.equal(mismatch.message.d.outcome.t, 'unknown');
    assert.equal(h.calls.multiForward.length, 3);
  } finally { h.cleanup(); }
});

test('bridge cleans up media downloads on mismatch, error and timeout', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    const silk = silkBytes(0x55, 18);
    h.addMessage(rawRecord({
      msgId: '7701',
      elements: [{
        elementType: 4,
        elementId: '7701',
        pttElement: { fileSize: String(silk.length), md5HexStr: md5(silk) },
      }],
    }));
    h.downloadHandler = (args, listener) => {
      fs.writeFileSync(args.filePath, Buffer.concat([silk.subarray(0, 2), Buffer.from('tampered')]));
      setTimeout(() => {
        listener.onRichMediaDownloadComplete({
          msgId: '7701', msgElementId: '7701', chatType: 1,
          filePath: args.filePath, fileErrCode: '0',
        });
      }, 5);
      return Promise.resolve({ result: 0 });
    };
    query(h, sock, scope, 'q-voice-bad-size', 'voice_download', {
      peer_uid: PEER_UID, message_id: '7701', element_id: '7701',
    });
    const badSize = await waitQuery(h, 'q-voice-bad-size');
    assert.equal(badSize.message.d.outcome.status, 'invalid_response');

    h.downloadHandler = (args, listener) => {
      setTimeout(() => {
        listener.onRichMediaDownloadComplete({
          msgId: '7701', msgElementId: '7701', chatType: 1,
          filePath: args.filePath, fileErrCode: '5',
        });
      }, 5);
      return Promise.resolve({ result: 0 });
    };
    query(h, sock, scope, 'q-voice-rejected', 'voice_download', {
      peer_uid: PEER_UID, message_id: '7701', element_id: '7701',
    });
    const rejected = await waitQuery(h, 'q-voice-rejected');
    assert.equal(rejected.message.d.outcome.status, 'rejected');
    assert.equal(rejected.message.d.outcome.data.code, 502);

    h.downloadHandler = () => Promise.resolve({ result: 7 });
    query(h, sock, scope, 'q-voice-submit-rejected', 'voice_download', {
      peer_uid: PEER_UID, message_id: '7701', element_id: '7701',
    });
    const submitRejected = await waitQuery(h, 'q-voice-submit-rejected');
    assert.equal(submitRejected.message.d.outcome.status, 'invalid_response');

    h.downloadHandler = () => new Promise(() => {});
    query(h, sock, scope, 'q-voice-timeout', 'voice_download', {
      peer_uid: PEER_UID, message_id: '7701', element_id: '7701',
    }, 100);
    const timedOut = await waitQuery(h, 'q-voice-timeout');
    assert.equal(timedOut.message.d.outcome.status, 'timeout');

    h.downloadHandler = (args, listener) => {
      fs.writeFileSync(args.filePath, silk);
      setTimeout(() => {
        listener.onRichMediaDownloadComplete({
          msgId: '7701', msgElementId: '7701', chatType: 1,
          filePath: args.filePath, fileErrCode: '0',
        });
      }, 5);
      return Promise.resolve({ result: 0 });
    };
    query(h, sock, scope, 'q-voice-after-timeout', 'voice_download', {
      peer_uid: PEER_UID, message_id: '7701', element_id: '7701',
    });
    const after = await waitQuery(h, 'q-voice-after-timeout');
    assert.equal(after.message.d.outcome.status, 'success');
    assert.equal(after.message.d.outcome.data.data.silk_hex, silk.toString('hex'));
  } finally { h.cleanup(); }
});
