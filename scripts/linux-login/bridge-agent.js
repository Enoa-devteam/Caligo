// Caligo Linux in-process bridge agent (issue #43 / P3).
//
// Runs in the official Linux QQ Electron main process after login-agent.js.
// Admission is computed synchronously by login-agent before any native call;
// this agent only registers a message listener and speaks the shared v3
// bridge IPC to the Rust core over a private Unix-domain socket. It owns:
// - get_login_info/self_profile, get_friend_list and get_group_list queries;
// - text-only private/group receive (onRecvMsg) and send (sendMsg with
//   add/update correlation and exact getMsgsByMsgId readback);
// - bounded event/result retry windows across core reconnects (unknown is
//   never retried/re-sent as a new native call).
(function () {
  'use strict';
  var fs = require('fs');
  var net = require('net');
  var crypto = require('crypto');
  var G = globalThis;

  var socketPath = process.env.CALIGO_BRIDGE_SOCKET || '/run/caligo/core-bridge';
  var tokenPath = process.env.CALIGO_CORE_TOKEN_FILE ||
    process.env.CALIGO_AGENT_TOKEN_FILE || '/var/lib/caligo/agent.token';
  var moduleBaseline = process.env.CALIGO_BRIDGE_MODULE_BASELINE || 'qq-linux-3.2.36-55723';
  var bridgeBuild = process.env.CALIGO_BRIDGE_BUILD || 'caligo-linux-bridge 0.4.0';
  var PROTOCOL_VERSION = 3;
  var BUSINESS_REVISION = 4;
  var CAPABILITY_QUERY_REVISION = 1;
  var FRAME_MAGIC = 0x314c4743;
  var MAX_FRAME_SIZE = 1024 * 1024;
  var MAX_QUERY_BYTES = 512 * 1024;
  var MAX_TEXT_BYTES = 49152;
  var MAX_PENDING_EVENTS = 128;
  var MAX_PENDING_EVENT_BYTES = 384 * 1024;
  var MAX_PENDING_SENDS = 32;
  var MAX_ACTIVE_QUERIES = 32;

  function log(message) {
    try {
      process.stderr.write('[caligo-bridge-agent] ' +
        String(message).replace(/[\r\n]+/g, ' ').slice(0, 200) + '\n');
    } catch (_) {}
  }

  function sleep(ms) {
    return new Promise(function (resolve) { setTimeout(resolve, Math.max(0, ms)); });
  }

  function validDecimal(value, positive) {
    if (typeof value !== 'string' || value.length === 0 || value.length > 128 ||
        !/^[0-9]+$/.test(value)) return false;
    return !positive || /[1-9]/.test(value);
  }

  function validUid(value) {
    return typeof value === 'string' && /^u_[A-Za-z0-9_-]{1,128}$/.test(value);
  }

  function validAccount(value) {
    return typeof value === 'string' && /^[1-9][0-9]{0,19}$/.test(value);
  }

  function decimalString(value, positive) {
    if (typeof value === 'number') {
      if (!Number.isSafeInteger(value) || value < 0) return null;
      var out = String(value);
      return !positive || /[1-9]/.test(out) ? out : null;
    }
    if (typeof value !== 'string' || !validDecimal(value, positive)) return null;
    return value;
  }

  function randomNonce() {
    try {
      var bytes = crypto.randomBytes(7);
      var value = 0;
      for (var i = 0; i < bytes.length; i++) value = value * 256 + bytes[i];
      return value > 0 ? value : 1;
    } catch (_) {
      return Math.max(1, Math.floor(Date.now() % 9007199254740991));
    }
  }

  function processCreatedUtc() {
    try {
      var stat = fs.readFileSync('/proc/self/stat', 'utf8');
      var close = stat.lastIndexOf(')');
      if (close > 0) {
        var fields = stat.slice(close + 1).trim().split(/\s+/);
        var startTicks = Number(fields[19]);
        var procStat = fs.readFileSync('/proc/stat', 'utf8');
        var match = procStat.match(/^btime\s+(\d+)/m);
        var boot = match ? Number(match[1]) : NaN;
        if (Number.isFinite(startTicks) && Number.isFinite(boot)) {
          var ms = (boot + startTicks / 100) * 1000;
          return new Date(ms).toISOString();
        }
      }
    } catch (_) {}
    return new Date().toISOString();
  }

  function encodeFrame(message) {
    var payload = Buffer.from(JSON.stringify(message), 'utf8');
    if (payload.length > MAX_FRAME_SIZE) return null;
    var frame = Buffer.allocUnsafe(8 + payload.length);
    frame.writeUInt32LE(FRAME_MAGIC, 0);
    frame.writeUInt32LE(payload.length, 4);
    payload.copy(frame, 8);
    return frame;
  }

  var admission = G.__caligo_linux_admission;
  if (!admission || typeof admission !== 'object' || admission.ok !== true) {
    admission = { baseline_id: 'unknown', ok: false, reason: 'admission_missing', files_checked: 0, mismatch_roles: [] };
  }
  var envAccount = process.env.CALIGO_ACCOUNT;
  var initialSnapshot = G.__caligo_linux_login_snapshot || null;
  var initialAccount = (initialSnapshot && validAccount(initialSnapshot.account))
    ? initialSnapshot.account
    : (validAccount(envAccount) ? envAccount : (validAccount(G.__caligo_linux_account) ? G.__caligo_linux_account : null));

  var S = {
    admission: admission,
    account: initialAccount,
    confirmed: false,
    stopping: false,
    hostNonce: randomNonce(),
    hostCreatedUtc: processCreatedUtc(),
    sessionGeneration: randomNonce(),
    wireSeq: 1,
    noticeSeq: 0,
    loginRevision: 0,
    pendingEvents: [],
    pendingEventBytes: 0,
    pendingSends: new Map(),
    pendingResults: new Map(),
    activeQueries: new Set(),
    cookieGuard: new Set(),
    QQ: {
      session: null,
      sessionName: null,
      sessionId: null,
      msg: null,
      profile: null,
      listener: null,
      listenerId: null,
      registrations: [],
    },
    core: {
      socket: null,
      connecting: false,
      connected: false,
      accepted: false,
      buffer: Buffer.alloc(0),
      scope: null,
      helloAckTimer: null,
      reconnectTimer: null,
      reconnectDelay: 500,
      qqRetryTimer: null,
    },
  };

  function coreReady() {
    var core = S.core;
    return !!(core.socket && core.connected && core.accepted && core.scope);
  }

  function currentScope() {
    if (!S.core.scope) return null;
    return {
      account: S.account,
      host_nonce: S.hostNonce,
      session_generation: S.sessionGeneration,
      connection_epoch: S.core.scope.connection_epoch,
    };
  }

  function scopeMatches(scope) {
    var expected = currentScope();
    return !!expected && !!scope && typeof scope === 'object' &&
      scope.account === expected.account &&
      scope.host_nonce === expected.host_nonce &&
      scope.session_generation === expected.session_generation &&
      scope.connection_epoch === expected.connection_epoch;
  }

  function writeFrame(message) {
    var core = S.core;
    if (!core.socket || !core.connected || core.socket.destroyed) return false;
    var frame = encodeFrame(message);
    if (!frame) return false;
    try {
      core.socket.write(frame);
      return true;
    } catch (_) {
      return false;
    }
  }

  function closeCoreSocket() {
    var core = S.core;
    if (core.helloAckTimer) {
      clearTimeout(core.helloAckTimer);
      core.helloAckTimer = null;
    }
    var socket = core.socket;
    core.socket = null;
    core.connecting = false;
    core.connected = false;
    core.accepted = false;
    core.scope = null;
    core.buffer = Buffer.alloc(0);
    if (socket) {
      try { socket.destroy(); } catch (_) {}
    }
  }

  function closeCoreSocketGracefully() {
    var core = S.core;
    if (core.helloAckTimer) {
      clearTimeout(core.helloAckTimer);
      core.helloAckTimer = null;
    }
    var socket = core.socket;
    core.socket = null;
    core.connecting = false;
    core.connected = false;
    core.accepted = false;
    core.scope = null;
    core.buffer = Buffer.alloc(0);
    if (socket) {
      try { socket.end(); } catch (_) { try { socket.destroy(); } catch (_) {} }
      var timer = setTimeout(function () {
        try { socket.destroy(); } catch (_) {}
      }, 500);
      if (timer && typeof timer.unref === 'function') timer.unref();
    }
  }

  function scheduleCoreReconnect(delay) {
    if (S.stopping || !S.confirmed || !S.admission.ok) return;
    var core = S.core;
    if (core.socket || core.reconnectTimer) return;
    var wait = typeof delay === 'number' ? delay : core.reconnectDelay;
    core.reconnectTimer = setTimeout(function () {
      core.reconnectTimer = null;
      connectCore();
    }, Math.max(100, wait));
    if (core.reconnectTimer && typeof core.reconnectTimer.unref === 'function') {
      core.reconnectTimer.unref();
    }
  }

  function deadlineIn(timeoutMs, cap) {
    var limit = typeof cap === 'number' ? cap : 10000;
    var value = Number.isInteger(timeoutMs) && timeoutMs > 0 ? timeoutMs : 5000;
    return Date.now() + Math.max(100, Math.min(value, limit));
  }

  function withTimeout(promise, deadline) {
    var remaining = Math.max(1, deadline - Date.now());
    return new Promise(function (resolve, reject) {
      var timer = setTimeout(function () { resolve({ timeout: true }); }, remaining);
      Promise.resolve(promise).then(function (value) {
        clearTimeout(timer); resolve(value);
      }, function (error) {
        clearTimeout(timer); reject(error);
      });
    });
  }

  // ---- QQ session and message listener ----

  function findLiveSession() {
    var binding;
    try { binding = process._linkedBinding('QQNT'); } catch (_) { return null; }
    var sessions = binding && binding.NodeIQQNTWrapperSession;
    if (!sessions || typeof sessions.getNTWrapperSession !== 'function') return null;
    for (var i = 0; i < 10; i++) {
      try {
        var session = sessions.getNTWrapperSession('nt_' + i);
        if (!session || typeof session !== 'object') continue;
        var sid = typeof session.getSessionId === 'function' ? session.getSessionId() : null;
        var sidValid = (typeof sid === 'string' && /^[A-Za-z0-9_-]{1,80}$/.test(sid) && sid !== '0') ||
          (Number.isSafeInteger(sid) && sid > 0);
        if (!sidValid) continue;
        var msg = typeof session.getMsgService === 'function' ? session.getMsgService() : null;
        if (!msg || typeof msg.sendMsg !== 'function' ||
            typeof msg.addKernelMsgListener !== 'function' ||
            typeof msg.getMsgsByMsgId !== 'function') continue;
        var profile = typeof session.getProfileService === 'function'
          ? session.getProfileService() : null;
        return {
          session: session,
          sessionName: 'nt_' + i,
          sessionId: sid,
          msg: msg,
          profile: profile,
        };
      } catch (_) {}
    }
    return null;
  }

  function sameBoundSession(bound, current) {
    return !!(bound && current && bound.sessionName && current.sessionName &&
      bound.sessionName === current.sessionName &&
      bound.sessionId === current.sessionId);
  }

  function bindQQSession() {
    var qq = findLiveSession();
    if (!qq) {
      S.QQ.session = null;
      S.QQ.msg = null;
      S.QQ.profile = null;
      if (!S.QQ.listener) {
        S.QQ.sessionName = null;
        S.QQ.sessionId = null;
      }
      return false;
    }
    if (S.QQ.listener && sameBoundSession(S.QQ, qq)) {
      // findLiveSession may return fresh JS service wrappers on each access.
      // Reuse the existing listener registration for this live session.
      S.QQ.session = qq.session;
      S.QQ.msg = qq.msg;
      S.QQ.profile = qq.profile || S.QQ.profile;
      return true;
    }
    var listener = {
      onRecvMsg: function (list) {
        try { if (S.confirmed && !S.stopping) handleIncomingList('recv', list); } catch (_) {}
      },
      onMsgInfoListUpdate: function (list) {
        try { if (S.confirmed && !S.stopping) handleIncomingList('update', list); } catch (_) {}
      },
      onAddSendMsg: function (message) {
        try { if (S.confirmed && !S.stopping) handleSendNotice('add_send', message); } catch (_) {}
      },
    };
    var listenerId;
    try {
      listenerId = qq.msg.addKernelMsgListener(listener);
    } catch (_) {
      log('bridge-listener-add-failed');
      return false;
    }
    S.QQ.session = qq.session;
    S.QQ.sessionName = qq.sessionName;
    S.QQ.sessionId = qq.sessionId;
    S.QQ.msg = qq.msg;
    S.QQ.profile = qq.profile;
    S.QQ.listener = listener;
    S.QQ.listenerId = listenerId;
    S.QQ.registrations.push({ msg: qq.msg, listenerId: listenerId });
    log('bridge-listener-armed sid=' + qq.sessionName);
    return true;
  }

  function removeQQListenersOnStop() {
    for (var i = 0; i < S.QQ.registrations.length; i++) {
      var item = S.QQ.registrations[i];
      try {
        if (item.msg && typeof item.msg.removeKernelMsgListener === 'function') {
          item.msg.removeKernelMsgListener(item.listenerId);
        }
      } catch (_) {}
    }
    S.QQ.registrations = [];
    S.QQ.listener = null;
    S.QQ.listenerId = null;
    S.QQ.msg = null;
    S.QQ.profile = null;
    S.QQ.session = null;
    S.QQ.sessionName = null;
    S.QQ.sessionId = null;
  }

  function ensureQQReady() {
    if (S.QQ.listener && S.QQ.session && S.QQ.msg) {
      // Keep the registered listener for this session; if QQ swapped the live
      // session, bind a new listener without unloading the old one. Service
      // wrapper objects may be fresh even for the same native session.
      var current = findLiveSession();
      if (!current) return false;
      if (sameBoundSession(S.QQ, current)) {
        S.QQ.session = current.session;
        S.QQ.msg = current.msg;
        S.QQ.profile = current.profile || S.QQ.profile;
        return true;
      }
    }
    return bindQQSession();
  }

  // ---- Normalized wrapper records ----

  function normalizeTextElement(element) {
    if (!element || element.elementType !== 1) return null;
    var text = element.textElement;
    if (!text || typeof text !== 'object' || typeof text.content !== 'string') return null;
    var atType = text.atType === undefined ? 0 : text.atType;
    if (atType !== 0) return null;
    function emptyMention(value) {
      return value === undefined || value === null || value === '' || value === '0';
    }
    if (!emptyMention(text.atUid) || !emptyMention(text.atNtUid) || !emptyMention(text.atTinyId)) {
      return null;
    }
    if (Buffer.byteLength(text.content, 'utf8') > MAX_TEXT_BYTES) return null;
    return {
      elementType: 1,
      textElement: { content: text.content, atType: 0, atUid: '', atNtUid: '', atTinyId: '' },
    };
  }

  function normalizeRecord(raw) {
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
    var msgId = decimalString(raw.msgId, true);
    var msgSeq = decimalString(raw.msgSeq, false);
    var msgRandom = decimalString(raw.msgRandom, false);
    var msgTime = decimalString(raw.msgTime, false);
    if (!msgId || msgSeq === null || msgRandom === null || msgTime === null) return null;
    var msgTimeNumber = Number(msgTime);
    if (!Number.isSafeInteger(msgTimeNumber) || msgTimeNumber < 0) return null;
    var chatType = raw.chatType;
    if (chatType !== 1 && chatType !== 2) return null;
    if (!Number.isSafeInteger(raw.msgType) || raw.msgType < 0 ||
        !Number.isSafeInteger(raw.subMsgType) || raw.subMsgType < 0) return null;
    var senderUid = raw.senderUid;
    var senderUin = decimalString(raw.senderUin, true);
    if (!validUid(senderUid) || !senderUin) return null;
    var peerUid;
    var peerUin;
    if (chatType === 1) {
      if (!validUid(raw.peerUid)) return null;
      peerUid = raw.peerUid;
      peerUin = decimalString(raw.peerUin, true);
      if (!peerUin) return null;
    } else {
      peerUid = decimalString(raw.peerUid, true);
      peerUin = decimalString(raw.peerUin === undefined || raw.peerUin === null || raw.peerUin === '0'
        ? peerUid : raw.peerUin, true);
      if (!peerUid || !peerUin || peerUid !== peerUin) return null;
    }
    var guildId = typeof raw.guildId === 'string' ? raw.guildId : '';
    if (guildId.length > 128) return null;
    var clientSeq = null;
    if (raw.clientSeq !== undefined && raw.clientSeq !== null) {
      clientSeq = decimalString(raw.clientSeq, false);
      if (clientSeq === null) return null;
    }
    var sendStatus = null;
    if (raw.sendStatus !== undefined && raw.sendStatus !== null) {
      if (!Number.isInteger(raw.sendStatus) || raw.sendStatus < 0 || raw.sendStatus > 3) return null;
      sendStatus = raw.sendStatus;
    }
    if (!Array.isArray(raw.elements) || raw.elements.length < 1 || raw.elements.length > 128) return null;
    var elements = [];
    var text = '';
    for (var i = 0; i < raw.elements.length; i++) {
      var element = normalizeTextElement(raw.elements[i]);
      if (!element) return null;
      elements.push(element);
      text += element.textElement.content;
    }
    if (text.length === 0 || Buffer.byteLength(text, 'utf8') > MAX_TEXT_BYTES) return null;
    return {
      msgId: msgId,
      msgSeq: msgSeq,
      msgRandom: msgRandom,
      msgTime: msgTime,
      clientSeq: clientSeq,
      guildId: guildId,
      chatType: chatType,
      msgType: raw.msgType,
      subMsgType: raw.subMsgType,
      peerUid: peerUid,
      peerUin: peerUin,
      senderUid: senderUid,
      senderUin: senderUin,
      sendStatus: sendStatus,
      elements: elements,
    };
  }

  function recordText(record) {
    var out = '';
    for (var i = 0; i < record.elements.length; i++) {
      out += record.elements[i].textElement.content;
    }
    return out;
  }

  function envelopeFor(record, source) {
    return {
      binding: {
        account: S.account,
        session_generation: S.sessionGeneration,
        host_nonce: S.hostNonce,
        wrapper_session: S.QQ.sessionName || 'nt_1',
      },
      wrapper_session: S.QQ.sessionName || 'nt_1',
      source: source,
      observed_at_unix_ms: Date.now(),
      record: record,
    };
  }

  function publishEvent(record, wrapperSource, eventSource, direction) {
    if (!S.account || !S.QQ.sessionName) return false;
    var envelope = envelopeFor(record, wrapperSource);
    var payload = {
      event_seq: S.wireSeq,
      session_generation: S.sessionGeneration,
      session: {
        account: S.account,
        kind: record.chatType === 2 ? 'group' : 'private',
        peer: record.peerUin,
      },
      direction: direction,
      sender: record.senderUin,
      native_id: record.msgId,
      text: recordText(record),
      platform_time: Number(record.msgTime),
      wrapper_message: envelope,
      observed_at_unix_ms: envelope.observed_at_unix_ms,
      source: eventSource,
    };
    var frame = { t: 'event', d: { event: payload } };
    var bytes;
    try { bytes = Buffer.byteLength(JSON.stringify(frame), 'utf8'); } catch (_) { return false; }
    if (bytes > 65536 || S.pendingEvents.length >= MAX_PENDING_EVENTS ||
        S.pendingEventBytes + bytes > MAX_PENDING_EVENT_BYTES) {
      log('bridge-event-backpressure');
      return false;
    }
    S.wireSeq += 1;
    S.pendingEvents.push({ seq: payload.event_seq, frame: frame, bytes: bytes });
    S.pendingEventBytes += bytes;
    if (coreReady()) writeFrame(frame);
    return true;
  }

  function acknowledgeEvent(seq) {
    for (var i = 0; i < S.pendingEvents.length; i++) {
      if (S.pendingEvents[i].seq === seq) {
        S.pendingEventBytes = Math.max(0, S.pendingEventBytes - S.pendingEvents[i].bytes);
        S.pendingEvents.splice(i, 1);
        return;
      }
    }
  }

  function selfSentRecord(record) {
    if (!record || typeof record !== 'object') return null;
    return {
      msgId: record.msgId,
      msgSeq: record.msgSeq,
      msgRandom: record.msgRandom,
      msgTime: record.msgTime,
      clientSeq: record.clientSeq === undefined ? null : record.clientSeq,
      guildId: typeof record.guildId === 'string' ? record.guildId : '',
      chatType: record.chatType,
      msgType: record.msgType,
      subMsgType: record.subMsgType,
      peerUid: record.peerUid,
      peerUin: record.peerUin,
      senderUid: record.senderUid,
      senderUin: record.senderUin,
      sendStatus: record.sendStatus === undefined ? null : record.sendStatus,
      elements: record.elements,
    };
  }

  // ---- Queries ----

  function queryOutcomeSuccess(data) {
    return { status: 'success', data: data };
  }

  function queryOutcomeRejected(code, reason) {
    return { status: 'rejected', data: { code: code, reason: reason } };
  }

  function queryOutcome(kind) {
    return { status: kind };
  }

  function removeProfileListener(profile, listenerId) {
    try {
      if (profile && typeof profile.removeKernelProfileListener === 'function') {
        profile.removeKernelProfileListener(listenerId);
      }
    } catch (_) {}
  }

  async function getSelfIdentity(timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session || !S.QQ.profile) {
      return { ok: false, reason: 'profile_unavailable' };
    }
    var session = S.QQ.session;
    var profile = S.QQ.profile;
    if (typeof profile.getSelfStatus !== 'function' ||
        typeof profile.addKernelProfileListener !== 'function' ||
        typeof profile.removeKernelProfileListener !== 'function') {
      return { ok: false, reason: 'profile_surface_unavailable' };
    }
    var captured = null;
    var listener = new Proxy({
      onSelfStatusChanged: function (info) {
        if (captured || !info || typeof info !== 'object') return;
        try {
          var uid = info.uid;
          var uin = typeof info.uin === 'string' ? info.uin
            : (typeof info.uin === 'number' && Number.isSafeInteger(info.uin) ? String(info.uin) : null);
          if (!validUid(uid) || !validAccount(uin) ||
              !Number.isSafeInteger(info.status) || info.status <= 0) return;
          captured = { uid: uid, uin: uin, status: info.status };
        } catch (_) {}
      },
    }, {
      get: function (target, key) {
        if (typeof key !== 'string') return undefined;
        if (key === 'onSelfStatusChanged') return target[key];
        return function () {};
      },
    });
    var listenerId;
    try {
      listenerId = profile.addKernelProfileListener(listener);
    } catch (_) {
      return { ok: false, reason: 'profile_listener_add_failed' };
    }
    try {
      try { Promise.resolve(profile.getSelfStatus()).catch(function () {}); } catch (_) {}
      var deadline = deadlineIn(timeoutMs, 5000);
      while (!captured && Date.now() < deadline) {
        if (S.stopping || !S.confirmed) return { ok: false, reason: 'not_ready' };
        await sleep(50);
      }
      if (!captured) return { ok: false, reason: 'self_status_timeout' };
      if (captured.status === 20) return { ok: false, reason: 'self_status_offline' };
      if (captured.uin !== S.account) return { ok: false, reason: 'account_mismatch' };
      try {
        var sid = typeof session.getSessionId === 'function' ? session.getSessionId() : null;
        var sidValid = (typeof sid === 'string' && /^[A-Za-z0-9_-]{1,80}$/.test(sid) && sid !== '0') ||
          (Number.isSafeInteger(sid) && sid > 0);
        if (!sidValid) return { ok: false, reason: 'session_changed' };
      } catch (_) {
        return { ok: false, reason: 'session_unavailable' };
      }
      var nickname = null;
      if (typeof profile.getCoreAndBaseInfo === 'function') {
        try {
          var info = await withTimeout(
            Promise.resolve(profile.getCoreAndBaseInfo('nodeStore', [captured.uid])),
            deadlineIn(timeoutMs, 4000));
          if (info instanceof Map) {
            var item = Map.prototype.get.call(info, captured.uid);
            var core = item && item.coreInfo;
            if (core && core.uid === captured.uid && core.uin === captured.uin &&
                typeof core.nick === 'string' && core.nick.trim().length > 0 &&
                core.nick.length <= 4096 && !/[\u0000-\u001f\u007f]/.test(core.nick)) {
              nickname = core.nick;
            }
          }
        } catch (_) {}
      }
      if (!nickname) return { ok: false, reason: 'nickname_unavailable' };
      return { ok: true, uid: captured.uid, uin: captured.uin, nickname: nickname, online: true };
    } finally {
      removeProfileListener(profile, listenerId);
    }
  }

  async function queryLogin(kind, timeoutMs) {
    var identity = await getSelfIdentity(timeoutMs);
    if (!identity.ok) {
      if (identity.reason === 'account_mismatch') {
        return queryOutcomeRejected(1502, 'account mismatch');
      }
      if (identity.reason === 'profile_unavailable' || identity.reason === 'profile_surface_unavailable' ||
          identity.reason === 'self_status_timeout' || identity.reason === 'self_status_offline' ||
          identity.reason === 'nickname_unavailable' || identity.reason === 'session_changed' ||
          identity.reason === 'session_unavailable' || identity.reason === 'not_ready') {
        return queryOutcome('not_ready');
      }
      return queryOutcome('invalid_response');
    }
    return queryOutcomeSuccess({
      kind: kind === 'self_profile' ? 'self_profile' : 'login_info',
      data: { user_id: identity.uin, nickname: identity.nickname, online: true },
    });
  }

  async function queryFriendList(timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session || !S.QQ.profile) return queryOutcome('not_ready');
    var session = S.QQ.session;
    var profile = S.QQ.profile;
    var buddy = typeof session.getBuddyService === 'function' ? session.getBuddyService() : null;
    if (!buddy || typeof buddy.getBuddyListV2 !== 'function' ||
        typeof profile.getCoreAndBaseInfo !== 'function') {
      return queryOutcome('unsupported');
    }
    var deadline = deadlineIn(timeoutMs, 10000);
    var result;
    try {
      result = await withTimeout(Promise.resolve(buddy.getBuddyListV2('0', true, 0)), deadline);
    } catch (_) {
      return queryOutcome('invalid_response');
    }
    if (result && result.timeout) return queryOutcome('timeout');
    if (!result || (result.result !== undefined && result.result !== 0) ||
        (result.errCode !== undefined && result.errCode !== 0) || !Array.isArray(result.data)) {
      return queryOutcome('invalid_response');
    }
    var uids = new Set();
    for (var i = 0; i < result.data.length; i++) {
      var category = result.data[i];
      if (!category || !Array.isArray(category.buddyUids)) return queryOutcome('invalid_response');
      for (var j = 0; j < category.buddyUids.length; j++) {
        var uid = category.buddyUids[j];
        if (!validUid(uid)) return queryOutcome('invalid_response');
        uids.add(uid);
        if (uids.size > 2048) return queryOutcome('invalid_response');
      }
    }
    var keys = Array.from(uids);
    if (keys.length === 0) return queryOutcomeSuccess({ kind: 'friend_list', data: [] });
    var info;
    try {
      info = await withTimeout(
        Promise.resolve(profile.getCoreAndBaseInfo('nodeStore', keys)),
        deadline);
    } catch (_) {
      return queryOutcome('invalid_response');
    }
    if (info && info.timeout) return queryOutcome('timeout');
    if (!(info instanceof Map)) return queryOutcome('invalid_response');
    var friends = [];
    var seenUins = new Set();
    for (var k = 0; k < keys.length; k++) {
      var item = Map.prototype.get.call(info, keys[k]);
      var core = item && item.coreInfo;
      if (!core) return queryOutcome('invalid_response');
      var uin = decimalString(core.uin, true);
      if (!uin || typeof core.nick !== 'string' || typeof core.remark !== 'string' ||
          core.nick.length > 4096 || core.remark.length > 4096 || seenUins.has(uin)) {
        return queryOutcome('invalid_response');
      }
      seenUins.add(uin);
      friends.push({ user_id: uin, nickname: core.nick, remark: core.remark });
    }
    return queryOutcomeSuccess({ kind: 'friend_list', data: friends });
  }

  async function queryGroupList(timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session) return queryOutcome('not_ready');
    var group = typeof S.QQ.session.getGroupService === 'function'
      ? S.QQ.session.getGroupService() : null;
    if (!group || typeof group.getGroupList !== 'function' ||
        typeof group.addKernelGroupListener !== 'function' ||
        typeof group.removeKernelGroupListener !== 'function') {
      return queryOutcome('unsupported');
    }
    var deadline = deadlineIn(timeoutMs, 10000);
    return new Promise(function (resolve) {
      var done = false;
      var listenerId = null;
      var added = false;
      var timer = null;
      function finish(outcome) {
        if (done) return;
        done = true;
        clearTimeout(timer);
        if (added) {
          try { group.removeKernelGroupListener(listenerId); } catch (_) {}
        }
        resolve(outcome);
      }
      var listener = {
        onGroupListUpdate: function (updateType, list) {
          if (done || (updateType !== 0 && updateType !== 1)) return;
          if (!Array.isArray(list)) { finish(queryOutcome('invalid_response')); return; }
          try {
            if (list.length > 2048) throw new Error('over budget');
            var groupIds = new Set();
            var out = [];
            for (var i = 0; i < list.length; i++) {
              var g = list[i];
              if (!g || typeof g.groupCode !== 'string' || typeof g.groupName !== 'string' ||
                  !Number.isInteger(g.memberCount) || !Number.isInteger(g.maxMember)) {
                throw new Error('group shape');
              }
              if (!validDecimal(g.groupCode, true) || groupIds.has(g.groupCode)) throw new Error('group id');
              if (Buffer.byteLength(g.groupName, 'utf8') > 4096) throw new Error('group name');
              if (g.memberCount < 0 || g.memberCount > 4294967295 ||
                  g.maxMember < 0 || g.maxMember > 4294967295) throw new Error('group counts');
              if (g.maxMember === 0 && g.memberCount !== 0) throw new Error('group capacity');
              groupIds.add(g.groupCode);
              out.push({
                group_id: g.groupCode,
                group_name: g.groupName,
                member_count: g.memberCount,
                max_member_count: g.maxMember,
              });
            }
            finish(queryOutcomeSuccess({ kind: 'group_list', data: out }));
          } catch (_) {
            finish(queryOutcome('invalid_response'));
          }
        },
      };
      try {
        listenerId = group.addKernelGroupListener(listener);
        added = true;
      } catch (_) {
        finish(queryOutcome('not_ready'));
        return;
      }
      var remaining = Math.max(1, deadline - Date.now());
      timer = setTimeout(function () { finish(queryOutcome('timeout')); }, remaining);
      try {
        var pending = group.getGroupList(true);
        Promise.resolve(pending).then(function (result) {
          if (done) return;
          if (result && result.result !== undefined && result.result !== 0) {
            finish(queryOutcomeRejected(result.result, 'native group list rejected'));
          }
        }, function () {
          if (!done) finish(queryOutcome('invalid_response'));
        });
      } catch (_) {
        finish(queryOutcome('not_ready'));
      }
    });
  }

  async function executeQuery(kind, timeoutMs) {
    if (kind === 'login_info') return queryLogin('login_info', timeoutMs);
    if (kind === 'self_profile') return queryLogin('self_profile', timeoutMs);
    if (kind === 'friend_list') return queryFriendList(timeoutMs);
    if (kind === 'group_list') return queryGroupList(timeoutMs);
    return queryOutcome('unsupported');
  }

  function handleQuery(d) {
    if (!d || typeof d !== 'object' || typeof d.request_id !== 'string' ||
        d.request_id.length === 0 || d.request_id.length > 128 ||
        !scopeMatches(d.scope) || !d.query || typeof d.query !== 'object') {
      return;
    }
    var requestId = d.request_id;
    if (S.activeQueries.has(requestId)) return;
    if (S.activeQueries.size >= MAX_ACTIVE_QUERIES) {
      writeFrame({
        t: 'query_result',
        d: { request_id: requestId, scope: d.scope, outcome: queryOutcomeRejected(409, 'query busy') },
      });
      return;
    }
    S.activeQueries.add(requestId);
    var kind = typeof d.query.kind === 'string' ? d.query.kind : 'unsupported';
    var timeoutMs = Number.isInteger(d.timeout_ms) ? d.timeout_ms : 5000;
    var scope = d.scope;
    Promise.resolve().then(function () {
      return executeQuery(kind, timeoutMs);
    }).catch(function () {
      return queryOutcome('invalid_response');
    }).then(function (outcome) {
      S.activeQueries.delete(requestId);
      var frame = {
        t: 'query_result',
        d: { request_id: requestId, scope: scope, outcome: outcome },
      };
      var bytes = 0;
      try { bytes = Buffer.byteLength(JSON.stringify(frame), 'utf8'); } catch (_) {}
      if (bytes === 0 || bytes > MAX_QUERY_BYTES) {
        frame = {
          t: 'query_result',
          d: { request_id: requestId, scope: scope, outcome: queryOutcome('invalid_response') },
        };
      }
      writeFrame(frame);
      log('bridge-query kind=' + kind + ' status=' + String(outcome && outcome.status || 'unknown'));
    });
  }

  // ---- Send ----

  function outcomeFailure(reason) {
    return { t: 'failure', d: { reason: reason } };
  }

  function outcomeUnknown(reason) {
    return { t: 'unknown', d: { reason: reason } };
  }

  function outcomeSuccess(nativeId) {
    return { t: 'success', d: { native_id: nativeId } };
  }

  function sendResultFrame(requestId, noticeId, outcome) {
    return {
      t: 'send_result',
      d: { request_id: requestId, notice_id: noticeId, outcome: outcome },
    };
  }

  function nextNotice() {
    S.noticeSeq += 1;
    return S.noticeSeq;
  }

  function queueSendResult(requestId, outcome, started) {
    var notice = nextNotice();
    var entry = { request_id: requestId, notice_id: notice, outcome: outcome, started: !!started };
    S.pendingResults.set(requestId, entry);
    if (coreReady()) writeFrame(sendResultFrame(requestId, notice, outcome));
  }

  function sendImmediateFailure(requestId, reason) {
    if (!requestId) return;
    var notice = 0;
    var entry = { request_id: requestId, notice_id: notice, outcome: outcomeFailure(reason), started: false };
    S.pendingResults.set(requestId, entry);
    if (coreReady()) writeFrame(sendResultFrame(requestId, notice, entry.outcome));
  }

  function markNativeStarted(requestId, pending) {
    pending.nativeStarted = true;
    if (coreReady()) writeFrame({ t: 'native_started', d: { request_id: requestId } });
  }

  function matchesTextSend(record, pending) {
    if (!record || record.senderUin !== pending.selfUin) return false;
    if (record.chatType !== pending.chat) return false;
    if (record.peerUid !== pending.peerUid) return false;
    if (record.peerUin !== pending.peerUin) return false;
    if (pending.cookie && record.guildId !== pending.cookie) return false;
    if (!Array.isArray(record.elements) || record.elements.length !== 1) return false;
    var element = record.elements[0];
    return element && element.elementType === 1 && element.textElement &&
      element.textElement.content === pending.text;
  }

  function settlePendingSend(pending, outcome) {
    if (pending.settled) return;
    pending.settled = true;
    if (pending.timer) { clearTimeout(pending.timer); pending.timer = null; }
    S.pendingSends.delete(pending.requestId);
    if (outcome.t === 'success') {
      var eventOk = publishEvent(pending.readbackRecord, 'add_send', 'recv', 'self_sent');
      if (!eventOk) {
        queueSendResult(pending.requestId, outcomeUnknown('event_backpressure'), true);
        log('bridge-send status=unknown');
        return;
      }
    }
    queueSendResult(pending.requestId, outcome, true);
    log('bridge-send status=' + String(outcome.t || 'unknown'));
  }

  function startReadback(pending) {
    if (pending.readbackStarted || pending.settled) return;
    pending.readbackStarted = true;
    var msg = S.QQ.msg;
    if (!msg || typeof msg.getMsgsByMsgId !== 'function') {
      settlePendingSend(pending, outcomeUnknown('readback_unavailable'));
      return;
    }
    Promise.resolve().then(function () {
      return msg.getMsgsByMsgId({
        chatType: pending.chat,
        peerUid: pending.peerUid,
        guildId: pending.cookie || '',
      }, [pending.addId]);
    }).then(function (value) {
      if (pending.settled || S.stopping) return;
      if (!value || (value.result !== undefined && value.result !== 0) ||
          !Array.isArray(value.msgList) || value.msgList.length !== 1) {
        settlePendingSend(pending, outcomeUnknown('exact_query_miss'));
        return;
      }
      var raw = value.msgList[0];
      var record = normalizeRecord(raw);
      var matched = !!record && record.msgId === pending.addId &&
        record.chatType === pending.chat && record.peerUid === pending.peerUid &&
        record.peerUin === pending.peerUin && record.senderUin === pending.selfUin &&
        record.sendStatus === 2 && recordText(record) === pending.text;
      if (!matched) {
        settlePendingSend(pending, outcomeUnknown('exact_query_identity_mismatch'));
        return;
      }
      pending.readbackRecord = record;
      if (pending.promiseDone) {
        if (pending.promiseAccepted) {
          settlePendingSend(pending, outcomeSuccess(record.msgId));
        } else {
          settlePendingSend(pending, outcomeUnknown(pending.unknownReason || 'promise_rejected'));
        }
      }
    }, function () {
      if (!pending.settled) settlePendingSend(pending, outcomeUnknown('exact_query_rejected'));
    });
  }

  function handleSendNotice(source, rawList) {
    var list = Array.isArray(rawList) ? rawList : [rawList];
    for (var i = 0; i < list.length && i < 128; i++) {
      var raw = list[i];
      if (!raw || typeof raw !== 'object') continue;
      var rawSenderUin = decimalString(raw.senderUin, true);
      if (!rawSenderUin || rawSenderUin !== S.account) continue;
      var rawChatType = raw.chatType;
      var rawPeerUid = rawChatType === 1 ? raw.peerUid : decimalString(raw.peerUid, true);
      var rawMsgId = decimalString(raw.msgId, true);
      if (!rawMsgId || (rawChatType !== 1 && rawChatType !== 2)) continue;
      S.pendingSends.forEach(function (pending) {
        if (pending.settled) return;
        if (rawChatType !== pending.chat || rawPeerUid !== pending.peerUid) return;
        if (pending.cookie && typeof raw.guildId === 'string' && raw.guildId && raw.guildId !== pending.cookie) return;
        if (!Array.isArray(raw.elements) || raw.elements.length !== 1) return;
        var element = raw.elements[0];
        if (!element || element.elementType !== 1 || !element.textElement ||
            element.textElement.content !== pending.text) return;
        if (source === 'add_send' || source === 'recv') {
          if (pending.addId && pending.addId !== rawMsgId) {
            settlePendingSend(pending, outcomeUnknown('multiple_add_send_ids'));
            return;
          }
          pending.addId = rawMsgId;
          if (raw.sendStatus === 2 || raw.sendStatus === undefined || raw.sendStatus === null) {
            startReadback(pending);
          }
        } else if (source === 'update') {
          if (raw.sendStatus === 2 && (!pending.addId || pending.addId === rawMsgId)) {
            if (!pending.addId) pending.addId = rawMsgId;
            startReadback(pending);
          }
        }
      });
    }
  }

  function handleIncomingList(source, rawList) {
    if (source !== 'recv') {
      handleSendNotice(source, rawList);
      return;
    }
    if (!Array.isArray(rawList)) return;
    for (var i = 0; i < rawList.length && i < 128; i++) {
      var raw = rawList[i];
      if (!raw || typeof raw !== 'object') continue;
      if (decimalString(raw.senderUin, true) === S.account) {
        handleSendNotice('recv', [raw]);
        continue;
      }
      var record = normalizeRecord(raw);
      if (!record) continue;
      publishEvent(record, 'recv', 'recv', 'incoming');
    }
  }

  function parseTarget(target, requestId) {
    if (!target || typeof target !== 'object') return { ok: false, reason: 'invalid_target' };
    if (target.account !== S.account) return { ok: false, reason: 'account_mismatch' };
    if (target.kind !== 'private' && target.kind !== 'group') return { ok: false, reason: 'invalid_target' };
    var peer = decimalString(target.peer, true);
    if (!peer) return { ok: false, reason: 'invalid_target' };
    if (target.kind === 'private' && peer === S.account) return { ok: false, reason: 'invalid_target' };
    return { ok: true, kind: target.kind, peer: peer };
  }

  function parseDispatchText(d, rich) {
    if (!d || typeof d !== 'object') return { ok: false, reason: 'invalid_dispatch' };
    if (typeof d.request_id !== 'string' || d.request_id.length === 0 || d.request_id.length > 128) {
      return { ok: false, reason: 'invalid_dispatch' };
    }
    var timeoutMs = Number.isInteger(d.timeout_ms) && d.timeout_ms > 0 ? d.timeout_ms : 30000;
    timeoutMs = Math.min(timeoutMs, 30000);
    if (!rich) {
      var target = parseTarget(d.target, d.request_id);
      if (!target.ok) return { ok: false, request_id: d.request_id, reason: target.reason };
      if (typeof d.text !== 'string' || d.text.length === 0 ||
          Buffer.byteLength(d.text, 'utf8') > MAX_TEXT_BYTES) {
        return { ok: false, request_id: d.request_id, reason: 'invalid_text' };
      }
      return {
        ok: true, request_id: d.request_id, chatType: target.kind === 'group' ? 2 : 1,
        peerUin: target.peer, text: d.text, timeoutMs: timeoutMs,
      };
    }
    var chatType = d.chat_type;
    if (chatType !== 1 && chatType !== 2) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_target' };
    }
    var peerUin = decimalString(d.peer_uin, true);
    if (!peerUin || (chatType === 1 && peerUin === S.account)) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_target' };
    }
    if (!Array.isArray(d.segments) || d.segments.length === 0 || d.segments.length > 64) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_text' };
    }
    var text = '';
    for (var i = 0; i < d.segments.length; i++) {
      var segment = d.segments[i];
      if (!segment || segment.type !== 'text' || typeof segment.text !== 'string') {
        return { ok: false, request_id: d.request_id, reason: 'unsupported_segment' };
      }
      text += segment.text;
    }
    if (text.length === 0 || Buffer.byteLength(text, 'utf8') > MAX_TEXT_BYTES) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_text' };
    }
    return {
      ok: true, request_id: d.request_id, chatType: chatType,
      peerUin: peerUin, text: text, timeoutMs: timeoutMs,
    };
  }

  async function beginSend(parsed) {
    var requestId = parsed.request_id;
    if (!S.confirmed || !ensureQQReady() || !S.QQ.msg || !S.QQ.session) {
      sendImmediateFailure(requestId, 'not_ready');
      return;
    }
    if (S.pendingSends.size >= MAX_PENDING_SENDS) {
      sendImmediateFailure(requestId, 'send capacity exhausted');
      return;
    }
    var msg = S.QQ.msg;
    var profile = S.QQ.profile;
    if (parsed.chatType === 1 &&
        (!profile || typeof profile.getUidByUin !== 'function')) {
      sendImmediateFailure(requestId, 'private_uid_mapping_unavailable');
      return;
    }
    var pending = {
      requestId: requestId,
      chat: parsed.chatType,
      peerUin: parsed.peerUin,
      peerUid: parsed.peerUin,
      text: parsed.text,
      selfUin: S.account,
      cookie: '',
      requireCookie: false,
      addId: null,
      promiseDone: false,
      promiseAccepted: false,
      unknownReason: null,
      readbackStarted: false,
      readbackRecord: null,
      nativeStarted: false,
      settled: false,
      timer: null,
    };
    S.pendingSends.set(requestId, pending);
    pending.timer = setTimeout(function () {
      if (!pending.settled) settlePendingSend(pending, outcomeUnknown('timeout'));
    }, Math.min(30000, parsed.timeoutMs + 1500));
    markNativeStarted(requestId, pending);
    var peerUid = parsed.peerUin;
    if (parsed.chatType === 1) {
      try {
        var mapped = await withTimeout(
          Promise.resolve(profile.getUidByUin('FriendsServiceImpl', [parsed.peerUin])),
          deadlineIn(parsed.timeoutMs, 5000));
        if (mapped && mapped.timeout) {
          settlePendingSend(pending, outcomeFailure('private_uid_mapping_timeout'));
          return;
        }
        if (!(mapped instanceof Map) || !Map.prototype.has.call(mapped, parsed.peerUin)) {
          settlePendingSend(pending, outcomeFailure('private_uid_mapping_missing'));
          return;
        }
        peerUid = Map.prototype.get.call(mapped, parsed.peerUin);
        if (!validUid(peerUid)) {
          settlePendingSend(pending, outcomeFailure('private_uid_mapping_invalid'));
          return;
        }
      } catch (_) {
        settlePendingSend(pending, outcomeFailure('private_uid_mapping_failed'));
        return;
      }
    }
    if (pending.settled || S.stopping || !S.confirmed) return;
    pending.peerUid = peerUid;
    var cookie = '';
    try {
      var msf = S.QQ.session && typeof S.QQ.session.getMSFService === 'function'
        ? S.QQ.session.getMSFService() : null;
      var serverTime = msf && typeof msf.getServerTime === 'function' ? msf.getServerTime() : null;
      if (typeof serverTime === 'string' && serverTime && serverTime !== '0' &&
          typeof msg.generateMsgUniqueId === 'function') {
        var generated = msg.generateMsgUniqueId(parsed.chatType, serverTime);
        if (typeof generated === 'string' && generated && generated !== '0' &&
            generated.length <= 256 && !S.cookieGuard.has(generated)) {
          cookie = generated;
          if (S.cookieGuard.size >= 65536) S.cookieGuard.clear();
          S.cookieGuard.add(cookie);
        }
      }
    } catch (_) {}
    pending.cookie = cookie;
    pending.requireCookie = cookie !== '';
    var peer = { chatType: parsed.chatType, guildId: cookie, peerUid: peerUid };
    var elements = [{ elementType: 1, textElement: { content: parsed.text } }];
    var call;
    if (pending.settled || S.stopping || !S.confirmed) return;
    try {
      call = msg.sendMsg('0', peer, elements, new Map());
    } catch (_) {
      settlePendingSend(pending, outcomeUnknown('send_threw'));
      return;
    }
    Promise.resolve(call).then(function (result) {
      if (pending.settled) return;
      pending.promiseDone = true;
      if (result && result.result === 0) {
        pending.promiseAccepted = true;
      } else if (result && Number.isSafeInteger(result.result)) {
        pending.promiseAccepted = false;
        pending.unknownReason = 'send_result_ambiguous';
      } else {
        pending.promiseAccepted = false;
        pending.unknownReason = 'send_result_missing';
      }
      if (!pending.promiseAccepted) {
        settlePendingSend(pending, outcomeUnknown(pending.unknownReason));
        return;
      }
      if (pending.readbackRecord) settlePendingSend(pending, outcomeSuccess(pending.readbackRecord.msgId));
    }, function () {
      if (pending.settled) return;
      pending.promiseDone = true;
      pending.promiseAccepted = false;
      pending.unknownReason = 'promise_rejected';
      settlePendingSend(pending, outcomeUnknown('promise_rejected'));
    });
  }

  function handleDispatch(d, rich) {
    var parsed = parseDispatchText(d, rich);
    if (!parsed.ok) {
      if (parsed.request_id) sendImmediateFailure(parsed.request_id, parsed.reason || 'invalid_dispatch');
      return;
    }
    Promise.resolve().then(function () { return beginSend(parsed); }).catch(function () {
      sendImmediateFailure(parsed.request_id, 'dispatch_failed');
    });
  }

  // ---- Core IPC session ----

  function flushAfterHello() {
    var scope = currentScope();
    if (!scope) return;
    writeFrame({
      t: 'query_capabilities',
      d: {
        revision: CAPABILITY_QUERY_REVISION,
        scope: scope,
        capabilities: ['login_info', 'self_profile', 'friend_list', 'group_list'],
      },
    });
    writeFrame({
      t: 'send_capabilities',
      d: { scope: scope, private_text: true, group_text: true },
    });
    S.loginRevision = 1;
    writeFrame({
      t: 'login_state',
      d: {
        scope: scope,
        state: { revision: S.loginRevision, phase: 'confirmed' },
      },
    });
    for (var i = 0; i < S.pendingEvents.length; i++) writeFrame(S.pendingEvents[i].frame);
    S.pendingSends.forEach(function (pending) {
      if (!pending.settled && pending.nativeStarted) {
        writeFrame({ t: 'native_started', d: { request_id: pending.requestId } });
      }
    });
    S.pendingResults.forEach(function (entry) {
      if (entry.started) writeFrame({ t: 'native_started', d: { request_id: entry.request_id } });
      writeFrame(sendResultFrame(entry.request_id, entry.notice_id, entry.outcome));
    });
  }

  function handleCoreMessage(message) {
    if (!message || typeof message !== 'object' || typeof message.t !== 'string') return;
    var core = S.core;
    if (!core.accepted) {
      if (message.t !== 'hello_ack' || !message.d || message.d.accepted !== true ||
          message.d.protocol_version !== PROTOCOL_VERSION ||
          !Number.isSafeInteger(message.d.connection_epoch) || message.d.connection_epoch <= 0) {
        log('bridge-hello-rejected');
        closeCoreSocket();
        core.reconnectDelay = Math.min(core.reconnectDelay * 2, 2000);
        scheduleCoreReconnect();
        return;
      }
      if (core.helloAckTimer) { clearTimeout(core.helloAckTimer); core.helloAckTimer = null; }
      core.accepted = true;
      core.scope = { connection_epoch: message.d.connection_epoch };
      core.reconnectDelay = 500;
      log('bridge-connected epoch=' + message.d.connection_epoch);
      flushAfterHello();
      return;
    }
    var d = message.d && typeof message.d === 'object' ? message.d : {};
    if (message.t === 'event_ack') {
      if (Number.isSafeInteger(d.event_seq)) acknowledgeEvent(d.event_seq);
      return;
    }
    if (message.t === 'send_result_ack') {
      if (typeof d.request_id === 'string') {
        var current = S.pendingResults.get(d.request_id);
        if (current && (d.notice_id === current.notice_id || d.notice_id === undefined)) {
          if (d.terminal === true) S.pendingResults.delete(d.request_id);
          else if (current.outcome && current.outcome.t !== 'accepted_unconfirmed') {
            S.pendingResults.delete(d.request_id);
          }
        }
      }
      return;
    }
    if (message.t === 'native_started_ack') return;
    if (message.t === 'query') { handleQuery(d); return; }
    if (message.t === 'dispatch') { handleDispatch(d, false); return; }
    if (message.t === 'dispatch_rich') { handleDispatch(d, true); return; }
    if (message.t === 'stopped') {
      log('bridge-core-stopped');
      closeCoreSocket();
      scheduleCoreReconnect();
      return;
    }
    if (message.t === 'health_ack') return;
    if (message.t === 'reject') {
      log('bridge-core-reject');
      return;
    }
    log('bridge-core-unknown-message');
  }

  function feedCore(chunk) {
    var core = S.core;
    if (!chunk || chunk.length === 0) return;
    core.buffer = Buffer.concat([core.buffer, chunk]);
    if (core.buffer.length > MAX_FRAME_SIZE + 16) {
      closeCoreSocket();
      scheduleCoreReconnect();
      return;
    }
    while (core.buffer.length >= 8) {
      var magic = core.buffer.readUInt32LE(0);
      var len = core.buffer.readUInt32LE(4);
      if (magic !== FRAME_MAGIC || len > MAX_FRAME_SIZE) {
        log('bridge-frame-invalid');
        closeCoreSocket();
        scheduleCoreReconnect();
        return;
      }
      if (core.buffer.length < 8 + len) return;
      var payload = core.buffer.subarray(8, 8 + len);
      core.buffer = core.buffer.subarray(8 + len);
      var parsed;
      try { parsed = JSON.parse(payload.toString('utf8')); } catch (_) {
        log('bridge-frame-json-invalid');
        closeCoreSocket();
        scheduleCoreReconnect();
        return;
      }
      handleCoreMessage(parsed);
      if (!core.socket) return;
    }
  }

  function connectCore() {
    if (S.stopping || !S.confirmed || !S.admission.ok || !S.account) return;
    var core = S.core;
    if (core.socket || core.connecting) return;
    if (!ensureQQReady()) {
      if (!core.qqRetryTimer) {
        core.qqRetryTimer = setTimeout(function () {
          core.qqRetryTimer = null;
          connectCore();
        }, 500);
      }
      return;
    }
    var token;
    try { token = fs.readFileSync(tokenPath, 'utf8').trim(); } catch (_) {
      scheduleCoreReconnect();
      return;
    }
    if (!/^[0-9a-fA-F]{64}$/.test(token)) {
      scheduleCoreReconnect();
      return;
    }
    core.connecting = true;
    var socket;
    try {
      socket = net.createConnection({ path: socketPath });
    } catch (_) {
      core.connecting = false;
      scheduleCoreReconnect();
      return;
    }
    core.socket = socket;
    core.buffer = Buffer.alloc(0);
    socket.on('connect', function () {
      if (core.socket !== socket) return;
      core.connected = true;
      core.connecting = false;
      writeFrame({
        t: 'hello',
        d: {
          protocol_version: PROTOCOL_VERSION,
          business_protocol_revision: BUSINESS_REVISION,
          bridge_build: bridgeBuild,
          auth_token: token,
          role: 'bridge',
          session_generation: S.sessionGeneration,
          account: S.account,
          module_baseline: moduleBaseline,
          host_nonce: S.hostNonce,
          host_process_created_utc: S.hostCreatedUtc,
        },
      });
      core.helloAckTimer = setTimeout(function () {
        if (core.socket === socket && !core.accepted) {
          log('bridge-hello-timeout');
          closeCoreSocket();
          scheduleCoreReconnect();
        }
      }, 5000);
    });
    socket.on('data', function (chunk) {
      if (core.socket !== socket) return;
      feedCore(chunk);
    });
    socket.on('error', function () {});
    socket.on('close', function () {
      if (core.socket !== socket) return;
      closeCoreSocket();
      if (S.confirmed && !S.stopping) {
        scheduleCoreReconnect();
      }
    });
  }

  function notifyLoginOffline(detail) {
    if (coreReady() && S.core.scope) {
      S.loginRevision += 1;
      writeFrame({
        t: 'login_state',
        d: {
          scope: currentScope(),
          state: {
            revision: S.loginRevision,
            phase: 'offline',
            detail: detail === 'logout' ? 'logout' : 'disconnected',
          },
        },
      });
      closeCoreSocketGracefully();
      return;
    }
    closeCoreSocket();
  }

  function setLoginState(snapshot) {
    if (S.stopping) return;
    var confirmed = !!(snapshot && snapshot.phase === 'confirmed');
    var candidateAccount = snapshot && validAccount(snapshot.account)
      ? snapshot.account
      : (validAccount(G.__caligo_linux_account) ? G.__caligo_linux_account : S.account);
    if (confirmed) {
      if (!validAccount(candidateAccount)) return;
      if (S.account && S.account !== candidateAccount) {
        notifyLoginOffline('logout');
        S.sessionGeneration = randomNonce();
      }
      S.account = candidateAccount;
      if (!S.admission.ok) return;
      if (!S.confirmed) {
        S.confirmed = true;
        connectCore();
      }
      return;
    }
    if (S.confirmed || coreReady()) {
      S.confirmed = false;
      notifyLoginOffline(snapshot && snapshot.detail === 'logout' ? 'logout' : 'disconnected');
    }
  }

  function shutdown() {
    if (S.stopping) return;
    S.stopping = true;
    S.confirmed = false;
    var core = S.core;
    if (core.reconnectTimer) { clearTimeout(core.reconnectTimer); core.reconnectTimer = null; }
    if (core.qqRetryTimer) { clearTimeout(core.qqRetryTimer); core.qqRetryTimer = null; }
    S.pendingSends.forEach(function (pending) {
      if (pending.timer) clearTimeout(pending.timer);
      pending.timer = null;
    });
    S.pendingSends.clear();
    S.pendingResults.clear();
    closeCoreSocket();
    removeQQListenersOnStop();
    log('bridge-stopped');
  }

  G.__caligo_bridge_on_login_state = setLoginState;
  G.__caligo_bridge_stop = shutdown;

  function start() {
    log('bridge-start pid=' + process.pid + ' admission_ok=' + (S.admission.ok === true));
    if (!S.admission.ok) {
      log('bridge-admission-rejected');
      return;
    }
    if (initialSnapshot) {
      setLoginState(initialSnapshot);
    } else if (process.env.CALIGO_BRIDGE_TEST_CONFIRMED === '1' && validAccount(S.account)) {
      setLoginState({ phase: 'confirmed', account: S.account });
    }
  }

  try { start(); } catch (_) { log('bridge-start-failed'); }
})();
