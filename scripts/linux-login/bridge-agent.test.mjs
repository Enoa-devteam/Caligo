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
const TOKEN = 'c'.repeat(64);
const ACCOUNT = '1694717255';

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

function record({ chatType = 1, peerUid = 'u_peer', peerUin = '10002', senderUin = '10002', text = 'incoming', msgId = '7001', sendStatus = 2 } = {}) {
  return {
    msgId,
    msgSeq: '1',
    msgRandom: '2',
    msgTime: '1798790000',
    clientSeq: '3',
    guildId: '',
    chatType,
    msgType: 1,
    subMsgType: 0,
    peerUid,
    peerUin,
    senderUid: chatType === 2 ? 'u_sender' : peerUid,
    senderUin,
    sendStatus,
    elements: [{ elementType: 1, textElement: { content: text, atType: 0, atUid: '', atNtUid: '', atTinyId: '' } }],
  };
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
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'caligo-bridge-test-'));
  const tokenPath = path.join(temp, 'agent.token');
  fs.writeFileSync(tokenPath, TOKEN);
  const sentFrames = [];
  const sockets = [];
  const logs = [];
  let bindingCalls = 0;
  let sendCall = 0;
  const calls = {
    queryRemoves: 0,
    loginRemoves: 0,
    groupRemoves: 0,
    msgRemoves: 0,
    msgListenerAdds: 0,
    sendMsg: [],
    getMsgsByMsgId: [],
    getUidByUin: [],
  };
  const profileListeners = [];
  const groupListeners = [];
  let msgListener = null;
  let autoSend = options.autoSend || 'success';
  let readbackOverride = null;

  function coreWrite(message, socket) {
    sentFrames.push({ message, socket });
    if (message.t === 'hello') {
      if (options.rejectHello) {
        socket.emit('data', frame({ t: 'hello_ack', d: { protocol_version: 3, core_build: 'test', connection_epoch: 1, accepted: false, reject_reason: 'auth failed' } }));
      } else {
        socket.emit('data', frame({ t: 'hello_ack', d: { protocol_version: 3, core_build: 'test', connection_epoch: sockets.length, accepted: true, reject_reason: null } }));
      }
    }
  }

  const sentRecord = () => record({
    chatType: options.lastSendChat || 1,
    peerUid: options.lastPeerUid || 'u_peer',
    peerUin: options.lastPeerUin || '10002',
    senderUin: ACCOUNT,
    text: options.lastText || 'outgoing',
    msgId: '9001',
    sendStatus: 2,
  });

  const msg = {
    sendMsg(peerType, peer, elements, extra) {
      sendCall += 1;
      calls.sendMsg.push({ peerType, peer, elements, extra });
      const text = elements[0].textElement.content;
      options.lastText = text;
      options.lastSendChat = peer.chatType;
      options.lastPeerUid = peer.peerUid;
      options.lastPeerUin = peer.chatType === 2 ? peer.peerUid : '10002';
      options.lastGuildId = peer.guildId;
      if (autoSend === 'success') {
        const row = sentRecord();
        row.guildId = peer.guildId || '';
        row.msgId = '9001';
        setTimeout(() => {
          if (msgListener) {
            msgListener.onAddSendMsg({ ...row, sendStatus: 1 });
            msgListener.onMsgInfoListUpdate({ ...row, sendStatus: 2 });
          }
        }, 10);
        return Promise.resolve({ result: 0 });
      }
      if (autoSend === 'ambiguous') {
        return Promise.resolve({ result: 7 });
      }
      if (autoSend === 'reject') {
        return Promise.reject(new Error('rejected'));
      }
      return Promise.resolve({ result: 0 });
    },
    getMsgsByMsgId(peer, ids) {
      calls.getMsgsByMsgId.push({ peer, ids });
      if (readbackOverride) return Promise.resolve(readbackOverride);
      const row = sentRecord();
      row.guildId = options.lastGuildId || '';
      row.msgId = ids[0];
      row.sendStatus = 2;
      return Promise.resolve({ result: 0, msgList: [row] });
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
    generateMsgUniqueId(chat, serverTime) {
      calls.cookies = (calls.cookies || 0) + 1;
      return 'cookie-' + chat + '-' + serverTime + (calls.cookies > 1 ? '-' + calls.cookies : '');
    },
  };

  const profile = {
    getSelfStatus() {
      setTimeout(() => {
        for (const listener of profileListeners) {
          if (listener && typeof listener.onSelfStatusChanged === 'function') {
            listener.onSelfStatusChanged({ uid: 'u_self', uin: ACCOUNT, status: 2 });
          }
        }
      }, 5);
      return Promise.resolve();
    },
    addKernelProfileListener(listener) {
      profileListeners.push(listener);
      return 77;
    },
    removeKernelProfileListener(id) {
      calls.loginRemoves += 1;
      calls.lastProfileListenerId = id;
    },
    getCoreAndBaseInfo(store, keys) {
      const map = new Map();
      for (const uid of keys) {
        if (uid === 'u_self') {
          map.set(uid, { coreInfo: { uid: 'u_self', uin: ACCOUNT, nick: 'SelfNick', remark: '' } });
        } else if (uid === 'u_peer') {
          map.set(uid, { coreInfo: { uid: 'u_peer', uin: '10002', nick: 'PeerNick', remark: 'PeerRemark' } });
        }
      }
      return Promise.resolve(map);
    },
    getUidByUin(service, uins) {
      calls.getUidByUin.push({ service, uins });
      const map = new Map();
      if (uins.includes('10002')) map.set('10002', 'u_peer');
      return Promise.resolve(map);
    },
  };

  const buddy = {
    getBuddyListV2() {
      return Promise.resolve({ result: 0, data: [{ buddyUids: ['u_peer'] }] });
    },
  };

  let groupListenerId = 1;
  const group = {
    getGroupList() {
      setTimeout(() => {
        for (const listener of groupListeners) {
          if (listener && typeof listener.onGroupListUpdate === 'function') {
            listener.onGroupListUpdate(0, [{ groupCode: '30003', groupName: 'TestGroup', memberCount: 2, maxMember: 200 }]);
          }
        }
      }, 5);
      return Promise.resolve({ result: 0 });
    },
    addKernelGroupListener(listener) {
      groupListeners.push(listener);
      return String(groupListenerId++);
    },
    removeKernelGroupListener(id) {
      calls.groupRemoves += 1;
      calls.lastGroupListenerId = id;
    },
  };

  const msf = { getServerTime() { return '1798790000'; } };
  const session = {
    getSessionId() { return 'sid-1'; },
    getMsgService() {
      return options.freshServiceWrappers ? { ...msg } : msg;
    },
    getProfileService() {
      return options.freshServiceWrappers ? { ...profile } : profile;
    },
    getBuddyService() { return buddy; },
    getGroupService() { return group; },
    getMSFService() { return msf; },
  };

  const binding = (kind) => {
    bindingCalls += 1;
    if (kind !== 'QQNT') throw new Error('unexpected binding');
    return { NodeIQQNTWrapperSession: { getNTWrapperSession(name) { return name === 'nt_1' ? session : null; } } };
  };

  let nextSocketOptions = null;
  const net = {
    createConnection() {
      const socket = new FakeCoreSocket(coreWrite);
      sockets.push(socket);
      if (nextSocketOptions && nextSocketOptions.connectError) {
        setImmediate(() => socket.emit('error', new Error('connect failed')));
        nextSocketOptions = null;
      } else {
        setImmediate(() => socket.emit('connect'));
      }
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
    pid: 5151,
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
  function scope(epoch = 1) {
    return { account: ACCOUNT, host_nonce: null, session_generation: null, connection_epoch: epoch };
  }
  async function hello(epoch = 1) {
    const helloFrame = await waitFor(() => sentFrames.find((row) => row.message.t === 'hello'), 'hello');
    const sock = helloFrame.socket;
    const hello = helloFrame.message.d;
    return { hello, sock, scope: { account: ACCOUNT, host_nonce: hello.host_nonce, session_generation: hello.session_generation, connection_epoch: epoch } };
  }
  function stop() {
    vm.runInContext('globalThis.__caligo_bridge_stop()', sandbox);
  }
  function cleanup() {
    stop();
    fs.rmSync(temp, { recursive: true, force: true });
  }
  return {
    sandbox, sentFrames, sockets, logs, calls, profile, buddy, group, msg, session,
    get bindingCalls() { return bindingCalls; },
    get listener() { return msgListener; },
    set autoSend(value) { autoSend = value; },
    set readbackOverride(value) { readbackOverride = value; },
    sendCore, scope, hello, stop, cleanup,
    setNextConnectError() { nextSocketOptions = { connectError: true }; },
  };
}

test('bridge agent refuses admission before any native call', async () => {
  const h = makeHarness({ admission: { baseline_id: 'unknown', ok: false, reason: 'module_hash_mismatch', files_checked: 7, mismatch_roles: ['session-shell-wrapper'] } });
  try {
    await sleep(50);
    assert.equal(h.bindingCalls, 0);
    assert.equal(h.sockets.length, 0);
    assert.ok(h.logs.join('').includes('bridge-admission-rejected'));
  } finally { h.cleanup(); }
});

test('bridge agent handshakes v3, advertises capabilities and performs login/friend/group queries', async () => {
  const h = makeHarness({ freshServiceWrappers: true });
  try {
    const { hello, sock, scope } = await h.hello(1);
    assert.equal(hello.protocol_version, 3);
    assert.equal(hello.business_protocol_revision, 4);
    assert.equal(hello.role, 'bridge');
    assert.equal(hello.account, ACCOUNT);
    assert.equal(hello.module_baseline, 'qq-linux-3.2.36-55723');
    assert.equal(hello.auth_token, TOKEN);
    assert.ok(hello.session_generation > 0 && hello.host_nonce > 0);
    assert.ok(hello.host_process_created_utc.endsWith('Z'));

    const caps = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'query_capabilities'), 'query caps');
    assert.deepEqual(caps.message.d.capabilities, [
      'login_info', 'self_profile', 'friend_list', 'group_list',
      'group_info', 'group_members', 'group_member_uid',
      'uin_to_uid', 'uid_to_uin', 'messages_by_id',
      'voice_info', 'voice_download', 'exact_voice_download',
      'image_info', 'image_download', 'forward_messages',
    ]);
    assert.deepEqual(caps.message.d.scope, scope);
    const sendCaps = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'send_capabilities'), 'send caps');
    assert.equal(sendCaps.message.d.private_text, true);
    assert.equal(sendCaps.message.d.group_text, true);
    assert.equal(sendCaps.message.d.private_voice, true);
    assert.equal(sendCaps.message.d.group_voice, true);
    assert.equal(sendCaps.message.d.private_image, true);
    assert.equal(sendCaps.message.d.group_image, true);
    assert.equal(sendCaps.message.d.private_reply, true);
    assert.equal(sendCaps.message.d.group_reply, true);
    assert.equal(sendCaps.message.d.group_mention, true);
    assert.equal(sendCaps.message.d.private_face, true);
    assert.equal(sendCaps.message.d.group_face, true);
    assert.equal(sendCaps.message.d.private_json, true);
    assert.equal(sendCaps.message.d.group_json, true);
    assert.equal(sendCaps.message.d.private_markdown, false);
    assert.equal(sendCaps.message.d.group_markdown, false);
    assert.equal(sendCaps.message.d.private_forward, true);
    assert.equal(sendCaps.message.d.group_forward, true);
    assert.equal(sendCaps.message.d.private_video, true);
    assert.equal(sendCaps.message.d.group_video, true);
    assert.equal(sendCaps.message.d.private_file, true);
    assert.equal(sendCaps.message.d.group_file, true);
    const imageCaps = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'image_capabilities'), 'image caps');
    assert.deepEqual(imageCaps.message.d.capabilities, {
      private_inbound: ['png', 'jpeg', 'gif', 'webp'],
      group_inbound: ['png', 'jpeg', 'gif', 'webp'],
      private_outbound: ['png', 'jpeg', 'gif', 'webp'],
      group_outbound: ['png', 'jpeg', 'gif', 'webp'],
    });
    const loginState = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'login_state'), 'login state');
    assert.equal(loginState.message.d.state.phase, 'confirmed');
    assert.equal(loginState.message.d.state.qr_png_base64, undefined);

    h.sendCore({ t: 'query', d: { request_id: 'q-login', scope, timeout_ms: 2000, query: { kind: 'login_info' } } }, sock);
    let result = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'query_result' && row.message.d.request_id === 'q-login'), 'login result');
    assert.deepEqual(result.message.d.outcome, {
      status: 'success',
      data: { kind: 'login_info', data: { user_id: ACCOUNT, nickname: 'SelfNick', online: true } },
    });
    assert.ok(h.calls.loginRemoves >= 1);

    h.sendCore({ t: 'query', d: { request_id: 'q-self', scope, timeout_ms: 2000, query: { kind: 'self_profile' } } }, sock);
    result = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'query_result' && row.message.d.request_id === 'q-self'), 'self result');
    assert.equal(result.message.d.outcome.data.kind, 'self_profile');

    h.sendCore({ t: 'query', d: { request_id: 'q-friends', scope, timeout_ms: 2000, query: { kind: 'friend_list' } } }, sock);
    result = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'query_result' && row.message.d.request_id === 'q-friends'), 'friend result');
    assert.deepEqual(result.message.d.outcome, {
      status: 'success',
      data: { kind: 'friend_list', data: [{ user_id: '10002', nickname: 'PeerNick', remark: 'PeerRemark' }] },
    });

    h.sendCore({ t: 'query', d: { request_id: 'q-groups', scope, timeout_ms: 2000, query: { kind: 'group_list' } } }, sock);
    result = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'query_result' && row.message.d.request_id === 'q-groups'), 'group result');
    assert.deepEqual(result.message.d.outcome, {
      status: 'success',
      data: { kind: 'group_list', data: [{ group_id: '30003', group_name: 'TestGroup', member_count: 2, max_member_count: 200 }] },
    });
    assert.ok(h.calls.groupRemoves >= 1);
    assert.equal(h.calls.msgListenerAdds, 1, 'fresh service wrappers must not re-register the listener');

    h.sendCore({ t: 'query', d: { request_id: 'q-unsupported', scope, timeout_ms: 2000, query: { kind: 'uid_to_uin', params: { uid: 'u_peer' } } } }, sock);
    result = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'query_result' && row.message.d.request_id === 'q-unsupported'), 'unsupported result');
    assert.deepEqual(result.message.d.outcome, { status: 'unsupported' });

    // Wrong scope is ignored, not answered with stale data.
    h.sendCore({ t: 'query', d: { request_id: 'q-stale', scope: { ...scope, connection_epoch: 99 }, timeout_ms: 1000, query: { kind: 'login_info' } } }, sock);
    await sleep(60);
    assert.equal(h.sentFrames.some((row) => row.message.t === 'query_result' && row.message.d.request_id === 'q-stale'), false);
  } finally { h.cleanup(); }
});

test('bridge agent publishes incoming private/group text and retries unacked events on reconnect', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'message listener');
    const privateRecord = record({ msgId: '8001', text: 'private incoming' });
    h.listener.onRecvMsg([privateRecord]);
    const event = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'event' && row.message.d.event.native_id === '8001'), 'private event');
    const ev = event.message.d.event;
    assert.equal(ev.session.kind, 'private');
    assert.equal(ev.session.peer, '10002');
    assert.equal(ev.direction, 'incoming');
    assert.equal(ev.text, 'private incoming');
    assert.equal(ev.wrapper_message.source, 'recv');
    assert.equal(ev.wrapper_message.binding.account, ACCOUNT);
    assert.equal(ev.wrapper_message.binding.host_nonce, scope.host_nonce);
    assert.equal(ev.wrapper_message.record.elements[0].textElement.content, 'private incoming');
    // Do not ACK this event; it must be replayed after a reconnect.

    const groupRecord = record({ msgId: '8002', chatType: 2, peerUid: '30003', peerUin: '30003', senderUin: '10002', text: 'group incoming' });
    h.listener.onRecvMsg([groupRecord]);
    const gEvent = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'event' && row.message.d.event.native_id === '8002'), 'group event');
    assert.equal(gEvent.message.d.event.session.kind, 'group');
    assert.equal(gEvent.message.d.event.session.peer, '30003');
    h.sendCore({ t: 'event_ack', d: { event_seq: gEvent.message.d.event.event_seq, suppressed: false } }, sock);

    sock.destroy();
    await sleep(30);
    const second = await waitFor(() => h.sockets.length >= 2 && h.sentFrames.find((row) => row.socket === h.sockets[1] && row.message.t === 'hello'), 'reconnect hello');
    assert.ok(second);
    const replay = await waitFor(() => h.sentFrames.find((row) => row.socket === h.sockets[1] && row.message.t === 'event'), 'replayed event');
    assert.equal(replay.message.d.event.native_id, '8001');
    assert.equal(h.sentFrames.some((row) => row.socket === h.sockets[1] && row.message.t === 'event' && row.message.d.event.native_id === '8002'), false);
  } finally { h.cleanup(); }
});

test('bridge agent sends private/group text through native call, exact readback and self-sent event', async () => {
  const h = makeHarness({ freshServiceWrappers: true });
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    h.sendCore({ t: 'dispatch', d: { request_id: 's-priv', wire_seq: 1, timeout_ms: 2000, target: { account: ACCOUNT, kind: 'private', peer: '10002' }, text: 'hello private' } }, sock);
    const result = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'send_result' && row.message.d.request_id === 's-priv'), 'private send result');
    assert.deepEqual(result.message.d.outcome, { t: 'success', d: { native_id: '9001' } });
    assert.equal(h.calls.getUidByUin.length, 1);
    assert.equal(h.calls.getUidByUin[0].service, 'FriendsServiceImpl');
    assert.equal(h.calls.sendMsg.length, 1);
    assert.equal(h.calls.sendMsg[0].peer.chatType, 1);
    assert.equal(h.calls.sendMsg[0].peer.peerUid, 'u_peer');
    assert.equal(h.calls.sendMsg[0].peer.guildId, 'cookie-1-1798790000');
    assert.equal(h.calls.getMsgsByMsgId.length, 1);
    assert.equal(h.calls.getMsgsByMsgId[0].ids[0], '9001');
    const nativeStarted = h.sentFrames.find((row) => row.message.t === 'native_started' && row.message.d.request_id === 's-priv');
    assert.ok(nativeStarted);
    assert.ok(h.sentFrames.indexOf(nativeStarted) < h.sentFrames.indexOf(result));
    const selfEvent = h.sentFrames.find((row) => row.message.t === 'event' && row.message.d.event.native_id === '9001');
    assert.ok(selfEvent);
    assert.equal(selfEvent.message.d.event.direction, 'self_sent');
    assert.equal(selfEvent.message.d.event.wrapper_message.source, 'add_send');
    assert.ok(h.sentFrames.indexOf(selfEvent) < h.sentFrames.indexOf(result));
    h.sendCore({ t: 'send_result_ack', d: { request_id: 's-priv', notice_id: result.message.d.notice_id, terminal: true } }, sock);

    h.sendCore({ t: 'dispatch', d: { request_id: 's-group', wire_seq: 2, timeout_ms: 2000, target: { account: ACCOUNT, kind: 'group', peer: '30003' }, text: 'hello group' } }, sock);
    const groupResult = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'send_result' && row.message.d.request_id === 's-group'), 'group send result');
    assert.equal(groupResult.message.d.outcome.t, 'success');
    const groupCall = h.calls.sendMsg[h.calls.sendMsg.length - 1];
    assert.equal(groupCall.peer.chatType, 2);
    assert.equal(groupCall.peer.peerUid, '30003');

    h.sendCore({ t: 'dispatch_rich', d: { request_id: 's-rich', wire_seq: 3, timeout_ms: 2000, scope, chat_type: 1, peer_uin: '10002', segments: [{ type: 'text', text: 'rich ' }, { type: 'text', text: 'text' }] } }, sock);
    const richResult = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'send_result' && row.message.d.request_id === 's-rich'), 'rich result');
    assert.equal(richResult.message.d.outcome.t, 'success');
    assert.equal(h.calls.sendMsg[h.calls.sendMsg.length - 1].elements[0].textElement.content, 'rich text');

    h.sendCore({ t: 'dispatch_rich', d: { request_id: 's-bad', wire_seq: 4, timeout_ms: 2000, scope, chat_type: 2, peer_uin: '30003', segments: [{ type: 'markdown', content: 'blocked' }] } }, sock);
    const badResult = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'send_result' && row.message.d.request_id === 's-bad'), 'unsupported result');
    assert.equal(badResult.message.d.outcome.t, 'failure');
    assert.equal(h.sentFrames.some((row) => row.message.t === 'native_started' && row.message.d.request_id === 's-bad'), false);
    assert.equal(h.calls.msgListenerAdds, 1, 'queries and sends reuse one listener');
  } finally { h.cleanup(); }
});

test('bridge agent reports ambiguous/readback-mismatch sends as unknown without resending', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    h.autoSend = 'ambiguous';
    h.sendCore({ t: 'dispatch', d: { request_id: 's-amb', wire_seq: 1, timeout_ms: 1000, target: { account: ACCOUNT, kind: 'private', peer: '10002' }, text: 'ambiguous' } }, sock);
    const amb = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'send_result' && row.message.d.request_id === 's-amb'), 'ambiguous result');
    assert.equal(amb.message.d.outcome.t, 'unknown');
    assert.equal(h.calls.sendMsg.length, 1);

    h.autoSend = 'success';
    h.readbackOverride = { result: 0, msgList: [] };
    h.sendCore({ t: 'dispatch', d: { request_id: 's-miss', wire_seq: 2, timeout_ms: 1000, target: { account: ACCOUNT, kind: 'private', peer: '10002' }, text: 'missed readback' } }, sock);
    const miss = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'send_result' && row.message.d.request_id === 's-miss'), 'readback miss result');
    assert.equal(miss.message.d.outcome.t, 'unknown');
    assert.equal(h.calls.sendMsg.length, 2);

    // Reconnect replays an unacked result once, without a new native call.
    h.readbackOverride = null;
    h.autoSend = 'success';
    h.sendCore({ t: 'dispatch', d: { request_id: 's-replay', wire_seq: 3, timeout_ms: 1500, target: { account: ACCOUNT, kind: 'private', peer: '10002' }, text: 'replay result' } }, sock);
    const replayResult = await waitFor(() => h.sentFrames.find((row) => row.message.t === 'send_result' && row.message.d.request_id === 's-replay'), 'replay result');
    assert.equal(replayResult.message.d.outcome.t, 'success');
    const sendsBefore = h.calls.sendMsg.length;
    sock.destroy();
    await sleep(30);
    await waitFor(() => h.sockets.length >= 2 && h.sentFrames.find((row) => row.socket === h.sockets[1] && row.message.t === 'hello'), 'reconnect');
    const replayed = await waitFor(() => h.sentFrames.find((row) => row.socket === h.sockets[1] && row.message.t === 'send_result' && row.message.d.request_id === 's-replay'), 'replayed result');
    assert.equal(replayed.message.d.outcome.t, 'success');
    assert.equal(h.calls.sendMsg.length, sendsBefore, 'unknown/result replay never invokes sendMsg again');
  } finally { h.cleanup(); }
});

test('bridge agent removes the QQ listener on stop and ignores login loss/reconfirm', async () => {
  const h = makeHarness();
  try {
    const { sock, scope } = await h.hello(1);
    await waitFor(() => h.listener, 'listener');
    h.sendCore({ t: 'query', d: { request_id: 'q-login2', scope, timeout_ms: 2000, query: { kind: 'login_info' } } }, sock);
    await waitFor(() => h.sentFrames.find((row) => row.message.t === 'query_result' && row.message.d.request_id === 'q-login2'), 'login result');
    vm.runInContext("globalThis.__caligo_bridge_on_login_state({phase:'offline',detail:'logout'});", h.sandbox);
    await sleep(30);
    assert.equal(h.sockets[0].destroyed, true);
    const offline = h.sentFrames.find((row) => row.message.t === 'login_state' && row.message.d.state.phase === 'offline');
    assert.ok(offline);
    assert.equal(offline.message.d.state.detail, 'logout');
    vm.runInContext("globalThis.__caligo_bridge_on_login_state({phase:'confirmed',account:'" + ACCOUNT + "'});", h.sandbox);
    await waitFor(() => h.sockets.length >= 2 && h.sentFrames.find((row) => row.socket === h.sockets[1] && row.message.t === 'hello'), 'second connection');
    h.stop();
    await sleep(20);
    assert.ok(h.calls.msgRemoves >= 1);
    const socketCount = h.sockets.length;
    await sleep(700);
    assert.equal(h.sockets.length, socketCount, 'stopped agent does not reconnect');
  } finally { h.cleanup(); }
});

test('bridge agent handles rejected hello and unknown core messages without throwing', async () => {
  const h = makeHarness({ rejectHello: true });
  try {
    await waitFor(() => h.sentFrames.find((row) => row.message.t === 'hello'), 'hello');
    await sleep(40);
    assert.ok(h.logs.join('').includes('bridge-hello-rejected'));
    assert.equal(h.sockets[0].destroyed, true);
  } finally { h.cleanup(); }

  const ok = makeHarness();
  try {
    const { sock } = await ok.hello(1);
    await waitFor(() => ok.listener, 'listener');
    ok.sendCore({ t: 'future_unknown', d: { value: 1 } }, sock);
    await sleep(20);
    assert.ok(ok.logs.join('').includes('bridge-core-unknown-message'));
  } finally { ok.cleanup(); }
});
