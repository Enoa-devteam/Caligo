// Caligo Linux in-process bridge agent (issue #43 P3; media/rich port).
//
// Runs in the official Linux QQ Electron main process after login-agent.js.
// Admission is computed synchronously by login-agent before any native call;
// this agent registers one message listener and speaks the shared v3 bridge
// IPC to the Rust core over a private Unix-domain socket. It owns:
// - login/profile, friend/group list, group info/members/member-uid,
//   uin/uid mapping, exact message readback, voice/image info+download,
//   merged-forward expansion and forward expansion;
// - inbound text/mention/reply/face/ark/markdown/forward/image/voice events
//   and explicit rejection of unsupported inbound video/file elements;
// - outbound text/rich/voice/image/video/file/forward sends with exact
//   readback, durable event projection and unknown-on-ambiguity (never a
//   second native send);
// - bounded event/result retry windows across core reconnects, and listener
//   cleanup on login loss/stop.
(function () {
  'use strict';
  var fs = require('fs');
  var os = require('os');
  var path = require('path');
  var net = require('net');
  var crypto = require('crypto');
  var G = globalThis;

  var socketPath = process.env.CALIGO_BRIDGE_SOCKET || '/run/caligo/core-bridge';
  var tokenPath = process.env.CALIGO_CORE_TOKEN_FILE ||
    process.env.CALIGO_AGENT_TOKEN_FILE || '/var/lib/caligo/agent.token';
  var moduleBaseline = process.env.CALIGO_BRIDGE_MODULE_BASELINE || 'qq-linux-3.2.36-55723';
  var bridgeBuild = process.env.CALIGO_BRIDGE_BUILD || 'caligo-linux-bridge 0.6.0';
  var PROTOCOL_VERSION = 3;
  var BUSINESS_REVISION = 4;
  var CAPABILITY_QUERY_REVISION = 1;
  var FRAME_MAGIC = 0x314c4743;
  var MAX_FRAME_SIZE = 1024 * 1024;
  var MAX_QUERY_BYTES = 512 * 1024;
  var MAX_TEXT_BYTES = 49152;
  var MAX_RICH_SEGMENTS = 64;
  var MAX_FORWARD_MESSAGES = 100;
  var MAX_FORWARD_NODES = 500;
  var MAX_FORWARD_NODE_SEGMENTS = 32;
  var MAX_PENDING_EVENTS = 128;
  var MAX_PENDING_EVENT_BYTES = 384 * 1024;
  var MAX_PENDING_SENDS = 32;
  var MAX_ACTIVE_QUERIES = 32;
  var MAX_IMAGE_SEND_BYTES = 128 * 1024;
  var MAX_IMAGE_BYTES = 16 * 1024 * 1024;
  var MAX_IMAGE_DOWNLOAD_BYTES = 128 * 1024;
  var MAX_VOICE_BYTES = 16 * 1024 * 1024;
  var MAX_VOICE_DOWNLOAD_BYTES = 128 * 1024;
  var MAX_VIDEO_BYTES = 8 * 1024 * 1024;
  var MAX_VIDEO_THUMB_BYTES = 1024 * 1024;
  var MAX_FILE_BYTES = 8 * 1024 * 1024;
  var MAX_FILE_NAME_BYTES = 255;
  var QUERY_CAPABILITIES = [
    'login_info', 'self_profile', 'friend_list', 'group_list',
    'group_info', 'group_members', 'group_member_uid',
    'uin_to_uid', 'uid_to_uin', 'messages_by_id',
    'voice_info', 'voice_download', 'exact_voice_download',
    'image_info', 'image_download', 'forward_messages',
  ];
  var IMAGE_FORMATS = ['png', 'jpeg', 'gif', 'webp'];
  var IMAGE_CAPS = {
    private_inbound: ['png', 'jpeg', 'gif', 'webp'],
    group_inbound: ['png', 'jpeg', 'gif', 'webp'],
    private_outbound: ['png', 'jpeg', 'gif', 'webp'],
    group_outbound: ['png', 'jpeg', 'gif', 'webp'],
  };
  var IMAGE_SEND_SPEC = {
    png: { extension: 'png', picType: 1000 },
    jpeg: { extension: 'jpg', picType: 1000 },
    gif: { extension: 'gif', picType: 2000 },
    webp: { extension: 'webp', picType: 1002 },
  };
  var UNSUPPORTED_FILE_EXTENSIONS = [
    'exe', 'dll', 'com', 'bat', 'cmd', 'scr', 'pif', 'msi', 'msp', 'cpl',
    'hta', 'vbs', 'vbe', 'js', 'jse', 'wsf', 'wsh', 'ps1', 'psm1', 'jar',
    'reg', 'lnk', 'url', 'sys', 'drv', 'iso', 'img',
  ];
  var RESERVED_FILE_STEMS = [
    'con', 'prn', 'aux', 'nul',
    'com1', 'com2', 'com3', 'com4', 'com5', 'com6', 'com7', 'com8', 'com9',
    'lpt1', 'lpt2', 'lpt3', 'lpt4', 'lpt5', 'lpt6', 'lpt7', 'lpt8', 'lpt9',
  ];

  function log(message) {
    try {
      process.stderr.write('[caligo-bridge-agent] ' +
        String(message).replace(/[\r\n]+/g, ' ').slice(0, 200) + '\n');
    } catch (_) {}
  }

  function sleep(ms) {
    return new Promise(function (resolve) { setTimeout(resolve, Math.max(0, ms)); });
  }

  function utf8Bytes(value) {
    return Buffer.byteLength(value, 'utf8');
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

  function validUin(value) {
    return validAccount(value) && BigInt(value) <= 18446744073709551615n;
  }

  function nativeMessageId(value) {
    return typeof value === 'string' && value.length > 0 && value.length <= 128 &&
      /^[0-9]+$/.test(value) && /[1-9]/.test(value);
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

  function parseTimeout(value) {
    if (!Number.isInteger(value) || value <= 0) return 30000;
    return Math.min(value, 30000);
  }

  function validRequestId(value) {
    return typeof value === 'string' && value.length > 0 && value.length <= 128;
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
    queryAborts: new Set(),
    cookieGuard: new Set(),
    selfSendWaiters: [],
    mediaDownload: null,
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

  function bounded(promise, deadline) {
    var remaining = Math.max(1, deadline - Date.now());
    return new Promise(function (resolve) {
      var done = false;
      var timer = setTimeout(function () {
        if (!done) { done = true; resolve({ timedOut: true }); }
      }, remaining);
      Promise.resolve(promise).then(function (value) {
        if (done) return;
        done = true; clearTimeout(timer); resolve({ value: value });
      }, function (error) {
        if (done) return;
        done = true; clearTimeout(timer); resolve({ rejected: true, error: error });
      });
    });
  }

  function bytesFromJsonArray(value, maxBytes) {
    if (!Array.isArray(value) || value.length > maxBytes) return null;
    var bytes = Buffer.allocUnsafe(value.length);
    for (var i = 0; i < value.length; i++) {
      var item = value[i];
      if (!Number.isInteger(item) || item < 0 || item > 255) return null;
      bytes[i] = item;
    }
    return bytes;
  }

  function hex64(value) {
    return typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);
  }

  function samePath(left, right) {
    return process.platform === 'win32'
      ? String(left).toLowerCase() === String(right).toLowerCase()
      : left === right;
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
      onRichMediaDownloadComplete: function (result) {
        try {
          if (S.confirmed && !S.stopping && S.mediaDownload && typeof S.mediaDownload.complete === 'function') {
            S.mediaDownload.complete(result);
          }
        } catch (_) {}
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

  function normalizeTextValue(text) {
    if (!text || typeof text !== 'object' || Array.isArray(text) ||
        typeof text.content !== 'string') return null;
    var atType = text.atType === undefined ? 0 : text.atType;
    if (!Number.isInteger(atType) || atType < 0 || atType > 2) return null;
    var atUid = '';
    var atNtUid = '';
    var atTinyId = '';
    if (atType === 0) {
      function emptyField(value) {
        return value === undefined || value === null || value === '' || value === '0';
      }
      if (!emptyField(text.atUid) || !emptyField(text.atNtUid) || !emptyField(text.atTinyId)) {
        return null;
      }
    } else if (atType === 1) {
      atUid = 'all';
      atNtUid = 'all';
    } else {
      var atUidString = typeof text.atUid === 'number' && Number.isSafeInteger(text.atUid) && text.atUid > 0
        ? String(text.atUid) : text.atUid;
      if (!validUin(atUidString) || !validUid(text.atNtUid)) return null;
      var tinyValue = text.atTinyId;
      if (tinyValue === undefined || tinyValue === null) {
        atTinyId = '';
      } else if (typeof tinyValue === 'number' && Number.isSafeInteger(tinyValue) && tinyValue >= 0) {
        atTinyId = tinyValue === 0 ? '' : String(tinyValue);
      } else if (typeof tinyValue === 'string') {
        if (!(tinyValue === '' || tinyValue === '0' || validUin(tinyValue))) return null;
        atTinyId = tinyValue === '0' ? '' : tinyValue;
      } else {
        return null;
      }
      if (atTinyId !== '' && !validUin(atTinyId)) return null;
      atUid = atUidString;
      atNtUid = text.atNtUid;
    }
    return { content: text.content, atType: atType, atUid: atUid, atNtUid: atNtUid, atTinyId: atTinyId };
  }

  function normalizeTextElement(element) {
    if (!element || element.elementType !== 1) return null;
    var normalized = normalizeTextValue(element.textElement);
    if (!normalized) return null;
    return { elementType: 1, textElement: normalized };
  }

  function imageFormatFromPicType(picType) {
    if (picType === 1001) return 'png';
    if (picType === 1000 || picType === 1003) return 'jpeg';
    if (picType === 2000) return 'gif';
    if (picType === 1002) return 'webp';
    return null;
  }

  function imagePicTypeAllowed(format, picType, selfSent) {
    if (format === 'png') return selfSent ? (picType === 1000 || picType === 1001) : picType === 1001;
    if (format === 'jpeg') return picType === 1000 || picType === 1003;
    if (format === 'gif') return picType === 2000;
    if (format === 'webp') return picType === 1002;
    return false;
  }

  function imageExtension(format) {
    if (format === 'png') return 'png';
    if (format === 'jpeg') return 'jpg';
    if (format === 'gif') return 'gif';
    if (format === 'webp') return 'webp';
    return null;
  }

  function imageMinBytes(format) {
    if (format === 'png') return 33;
    if (format === 'jpeg') return 4;
    if (format === 'gif') return 14;
    if (format === 'webp') return 20;
    return 1;
  }

  function imageFormatAllowedInbound(chatType, format) {
    if (chatType !== 1 && chatType !== 2) return false;
    return IMAGE_CAPS[(chatType === 1 ? 'private_' : 'group_') + 'inbound'].indexOf(format) >= 0;
  }

  function imageFormatAllowedOutbound(chatType, format) {
    if (chatType !== 1 && chatType !== 2) return false;
    return IMAGE_CAPS[(chatType === 1 ? 'private_' : 'group_') + 'outbound'].indexOf(format) >= 0;
  }

  function isMapLike(value) {
    return value instanceof Map;
  }

  function validFileName(name) {
    if (typeof name !== 'string' || name.length === 0 || utf8Bytes(name) > MAX_FILE_NAME_BYTES ||
        name !== name.trim() || name === '.' || name === '..' ||
        name.charAt(name.length - 1) === '.' ||
        /[\/\\\u0000-\u001f\u007f]/.test(name)) return false;
    var dot = name.lastIndexOf('.');
    var stem = (dot >= 0 ? name.slice(0, dot) : name);
    var firstDot = name.indexOf('.');
    var shorterStem = firstDot >= 0 ? name.slice(0, firstDot) : name;
    if (RESERVED_FILE_STEMS.indexOf(shorterStem.toLowerCase()) >= 0) return false;
    if (dot >= 0) {
      var ext = name.slice(dot + 1).toLowerCase();
      if (UNSUPPORTED_FILE_EXTENSIONS.indexOf(ext) >= 0) return false;
    }
    return stem.length >= 0;
  }

  function validFileExtensionAllowed(name) {
    var dot = name.lastIndexOf('.');
    if (dot < 0) return true;
    var ext = name.slice(dot + 1).toLowerCase();
    return UNSUPPORTED_FILE_EXTENSIONS.indexOf(ext) < 0;
  }

  function normalizeReplyElement(element, textBudget) {
    var reply = element.replyElement;
    if (!reply || typeof reply !== 'object' || Array.isArray(reply)) return null;
    if (typeof reply.replayMsgId !== 'string' || !/^[0-9]{1,128}$/.test(reply.replayMsgId)) return null;
    if (typeof reply.replayMsgSeq !== 'string' || !/^[0-9]{1,128}$/.test(reply.replayMsgSeq)) return null;
    if (reply.sourceMsgText !== undefined && typeof reply.sourceMsgText !== 'string') return null;
    var sourceText = typeof reply.sourceMsgText === 'string' ? reply.sourceMsgText : '';
    if (utf8Bytes(sourceText) > 4096) return null;
    var out = {
      elementType: 7,
      reply: {
        replayMsgId: reply.replayMsgId,
        replayMsgSeq: reply.replayMsgSeq,
        sourceMsgText: sourceText,
      },
    };
    if (typeof reply.sourceMsgIdInRecords === 'string' &&
        /^[0-9]{1,128}$/.test(reply.sourceMsgIdInRecords)) {
      out.reply.sourceMsgIdInRecords = reply.sourceMsgIdInRecords;
    }
    if (element.textElement !== undefined && element.textElement !== null) {
      var normalizedText = normalizeTextValue(element.textElement);
      if (!normalizedText) return null;
      textBudget.bytes += utf8Bytes(normalizedText.content);
      if (textBudget.bytes > MAX_TEXT_BYTES) return null;
      if (normalizedText.content.length > 0 || normalizedText.atType !== 0) {
        out.textElement = normalizedText;
      }
    }
    return out;
  }

  function normalizeFaceElement(element) {
    var face = element.faceElement;
    var faceType = face && face.faceType === undefined ? 1 : face && face.faceType;
    if (element.textElement !== undefined && element.textElement !== null) return null;
    if (element.replyElement) return null;
    if (!face || typeof face !== 'object' || Array.isArray(face)) return null;
    if (!Number.isInteger(face.faceIndex) || face.faceIndex < 0 || face.faceIndex > 2147483647) return null;
    if (!Number.isInteger(faceType) || faceType < 0 || faceType > 6) return null;
    return { elementType: 6, face: { faceIndex: face.faceIndex, faceType: faceType } };
  }

  function normalizeArkElement(element) {
    var ark = element.arkElement;
    if (element.textElement !== undefined && element.textElement !== null) return null;
    if (!ark || typeof ark !== 'object' || Array.isArray(ark)) return null;
    if (typeof ark.bytesData !== 'string' || ark.bytesData.length === 0) return null;
    if (utf8Bytes(ark.bytesData) > MAX_TEXT_BYTES) return null;
    var parsed;
    try { parsed = JSON.parse(ark.bytesData); } catch (_) { return null; }
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
    return { elementType: 10, ark: { bytesData: ark.bytesData } };
  }

  function normalizeMarkdownElement(element) {
    var markdown = element.markdownElement;
    if (element.textElement !== undefined && element.textElement !== null) return null;
    if (!markdown || typeof markdown !== 'object' || Array.isArray(markdown)) return null;
    if (typeof markdown.content !== 'string' || markdown.content.length === 0) return null;
    if (utf8Bytes(markdown.content) > MAX_TEXT_BYTES) return null;
    return { elementType: 14, markdown: { content: markdown.content } };
  }

  function normalizeForwardCardElement(element) {
    var forward = element.multiForwardMsgElement;
    if (element.textElement !== undefined && element.textElement !== null) return null;
    if (element.replyElement) return null;
    if (!forward || typeof forward !== 'object' || Array.isArray(forward)) return null;
    if (typeof forward.resId !== 'string' || forward.resId.length === 0 ||
        forward.resId.length > 512 || /\s/.test(forward.resId)) return null;
    if (forward.fileName !== undefined && typeof forward.fileName !== 'string') return null;
    if (forward.xmlContent !== undefined && typeof forward.xmlContent !== 'string') return null;
    return {
      elementType: 16,
      multiForward: {
        resId: forward.resId,
        fileName: typeof forward.fileName === 'string' ? forward.fileName : '',
        xmlContent: typeof forward.xmlContent === 'string' ? forward.xmlContent : '',
      },
    };
  }

  function normalizeBaseRecord(raw) {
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
        ? raw.peerUid : raw.peerUin, true);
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
    };
  }

  function rawSizeValue(value, maximum) {
    if (typeof value === 'string') {
      if (!/^[1-9][0-9]{0,7}$/.test(value)) return null;
      var parsed = Number(value);
      return parsed <= maximum ? parsed : null;
    }
    if (typeof value === 'number' && Number.isSafeInteger(value) && value > 0 && value <= maximum) {
      return value;
    }
    return null;
  }

  function mediaDirectionAllowed(base) {
    if (base.chatType === 1) {
      return base.senderUid === base.peerUid && base.senderUin === base.peerUin;
    }
    return base.peerUid === base.peerUin;
  }

  function normalizeImageElement(element, base, mode) {
    var pic = element.picElement;
    if (element.textElement !== undefined && element.textElement !== null) return null;
    if (!pic || typeof pic !== 'object' || Array.isArray(pic)) return null;
    var elementId = element.elementId;
    if (!nativeMessageId(elementId)) return null;
    if (!Number.isInteger(pic.picSubType) || pic.picSubType !== 0) return null;
    var size = rawSizeValue(pic.fileSize, MAX_IMAGE_BYTES);
    if (size === null) return null;
    if (!Number.isInteger(pic.picWidth) || pic.picWidth < 1 || pic.picWidth > 32768 ||
        !Number.isInteger(pic.picHeight) || pic.picHeight < 1 || pic.picHeight > 32768 ||
        pic.picWidth * pic.picHeight > 100000000) return null;
    if (typeof pic.md5HexStr !== 'string' || !/^[0-9a-fA-F]{32}$/.test(pic.md5HexStr)) return null;
    if (!Number.isInteger(pic.picType)) return null;
    var selfSent = base.senderUin === S.account;
    var format;
    if (mode === 'query') {
      if (selfSent && typeof pic.imageFormat === 'string' && IMAGE_FORMATS.indexOf(pic.imageFormat) >= 0) {
        format = pic.imageFormat;
      } else {
        format = imageFormatFromPicType(pic.picType);
      }
      if (!format) return null;
      if (selfSent) {
        if (base.chatType === 1 && base.peerUin === S.account) return null;
        if (!imageFormatAllowedOutbound(base.chatType, format) ||
            !imagePicTypeAllowed(format, pic.picType, true)) return null;
      } else {
        if (!mediaDirectionAllowed(base) || !imageFormatAllowedInbound(base.chatType, format) ||
            !imagePicTypeAllowed(format, pic.picType, false)) return null;
      }
    } else {
      if (selfSent || !mediaDirectionAllowed(base)) return null;
      format = imageFormatFromPicType(pic.picType);
      if (!format || !imageFormatAllowedInbound(base.chatType, format) ||
          !imagePicTypeAllowed(format, pic.picType, false)) return null;
    }
    if (size < imageMinBytes(format) || size > MAX_IMAGE_BYTES) return null;
    if (!validUin(base.senderUin) || !validUin(base.peerUin)) return null;
    var info = {
      chat_type: base.chatType,
      peer_uid: base.peerUid,
      sender_uin: base.senderUin,
      message_id: base.msgId,
      element_id: elementId,
      size: size,
      md5: pic.md5HexStr.toLowerCase(),
      width: pic.picWidth,
      height: pic.picHeight,
      pic_type: pic.picType,
      format: format,
    };
    if (typeof pic.fileUuid === 'string' && pic.fileUuid.length > 0 && pic.fileUuid.length <= 256) {
      info.file_uuid = pic.fileUuid;
    }
    return { elementType: 2, image: info };
  }

  function normalizeVoiceElement(element, base, mode) {
    var ptt = element.pttElement;
    if (element.textElement !== undefined && element.textElement !== null) return null;
    if (!ptt || typeof ptt !== 'object' || Array.isArray(ptt)) return null;
    var elementId = element.elementId;
    if (!nativeMessageId(elementId)) return null;
    var size = rawSizeValue(ptt.fileSize, MAX_VOICE_BYTES);
    if (size === null) return null;
    if (typeof ptt.md5HexStr !== 'string' || !/^[0-9a-fA-F]{32}$/.test(ptt.md5HexStr)) return null;
    if (mode !== 'query') {
      if (base.senderUin === S.account || !mediaDirectionAllowed(base)) return null;
    }
    return {
      elementType: 4,
      voice: { element_id: elementId, size: size, md5: ptt.md5HexStr.toLowerCase() },
    };
  }

  function normalizeVideoElement(element, base) {
    var video = element.videoElement;
    if (element.textElement !== undefined && element.textElement !== null) return null;
    if (!video || typeof video !== 'object' || Array.isArray(video)) return null;
    var elementId = element.elementId;
    if (!nativeMessageId(elementId)) return null;
    var size = rawSizeValue(video.fileSize, MAX_VIDEO_BYTES);
    if (size === null) return null;
    if (typeof video.videoMd5 !== 'string' || !/^[0-9a-fA-F]{32}$/.test(video.videoMd5)) return null;
    var width = video.fileWidth;
    var height = video.fileHeight;
    if (!Number.isInteger(width) || width < 1 || width > 32768 ||
        !Number.isInteger(height) || height < 1 || height > 32768 ||
        width * height > 100000000) return null;
    var durationMs = typeof video.fileTime === 'number' ? Math.round(video.fileTime * 1000) : 0;
    if (!Number.isInteger(durationMs) || durationMs < 1 || durationMs > 3600000) return null;
    if (!validUin(base.senderUin) || !validUin(base.peerUin)) return null;
    var info = {
      chat_type: base.chatType,
      peer_uid: base.peerUid,
      sender_uin: base.senderUin,
      message_id: base.msgId,
      element_id: elementId,
      size: size,
      md5: video.videoMd5.toLowerCase(),
      width: width,
      height: height,
      duration_ms: durationMs,
    };
    if (typeof video.fileUuid === 'string' && video.fileUuid.length > 0 && video.fileUuid.length <= 256) {
      info.file_uuid = video.fileUuid;
    }
    return { elementType: 5, video: info };
  }

  function normalizeFileElement(element, base) {
    var file = element.fileElement;
    if (element.textElement !== undefined && element.textElement !== null) return null;
    if (!file || typeof file !== 'object' || Array.isArray(file)) return null;
    var elementId = element.elementId;
    if (!nativeMessageId(elementId)) return null;
    if (!validFileName(file.fileName) || !validFileExtensionAllowed(file.fileName)) return null;
    var size = rawSizeValue(file.fileSize, MAX_FILE_BYTES);
    if (size === null) return null;
    if (typeof file.fileMd5 !== 'string' || !/^[0-9a-fA-F]{32}$/.test(file.fileMd5)) return null;
    if (!validUin(base.senderUin) || !validUin(base.peerUin)) return null;
    var info = {
      chat_type: base.chatType,
      peer_uid: base.peerUid,
      sender_uin: base.senderUin,
      message_id: base.msgId,
      element_id: elementId,
      name: file.fileName,
      size: size,
      md5: file.fileMd5.toLowerCase(),
    };
    if (typeof file.fileUuid === 'string' && file.fileUuid.length > 0 && file.fileUuid.length <= 256) {
      info.file_uuid = file.fileUuid;
    }
    return { elementType: 3, file: info };
  }

  function normalizeElements(rawElements, base, mode) {
    if (!Array.isArray(rawElements) || rawElements.length < 1 || rawElements.length > 128) return null;
    var mediaTypes = { 2: true, 3: true, 4: true, 5: true };
    var hasMedia = false;
    for (var m = 0; m < rawElements.length; m++) {
      var candidate = rawElements[m];
      if (candidate && typeof candidate === 'object' && mediaTypes[candidate.elementType]) {
        hasMedia = true;
        break;
      }
    }
    if (hasMedia) {
      if (rawElements.length !== 1) return null;
      var mediaElement = rawElements[0];
      if (!mediaElement || typeof mediaElement !== 'object' || Array.isArray(mediaElement)) return null;
      if (mode === 'none') return null;
      if (mediaElement.elementType === 2) {
        var image = normalizeImageElement(mediaElement, base, mode);
        return image ? [image] : null;
      }
      if (mediaElement.elementType === 4) {
        var voice = normalizeVoiceElement(mediaElement, base, mode);
        return voice ? [voice] : null;
      }
      if (mode === 'query') {
        if (mediaElement.elementType === 5) {
          var video = normalizeVideoElement(mediaElement, base);
          return video ? [video] : null;
        }
        if (mediaElement.elementType === 3) {
          var file = normalizeFileElement(mediaElement, base);
          return file ? [file] : null;
        }
      }
      return null;
    }
    var elements = [];
    var textBudget = { bytes: 0 };
    for (var i = 0; i < rawElements.length; i++) {
      var element = rawElements[i];
      if (!element || typeof element !== 'object' || Array.isArray(element)) return null;
      var type = element.elementType;
      var normalized;
      if (type === 1) {
        normalized = normalizeTextElement(element);
        if (!normalized) return null;
        textBudget.bytes += utf8Bytes(normalized.textElement.content);
      } else if (type === 7) {
        normalized = normalizeReplyElement(element, textBudget);
      } else if (type === 6) {
        normalized = normalizeFaceElement(element);
      } else if (type === 10) {
        normalized = normalizeArkElement(element);
      } else if (type === 14) {
        normalized = normalizeMarkdownElement(element);
      } else if (type === 16) {
        normalized = normalizeForwardCardElement(element);
      } else {
        return null;
      }
      if (!normalized) return null;
      if (textBudget.bytes > MAX_TEXT_BYTES) return null;
      elements.push(normalized);
    }
    if (elements.length === 0) return null;
    return elements;
  }

  function normalizeRecord(raw, mode) {
    var base = normalizeBaseRecord(raw);
    if (!base) return null;
    var elements = normalizeElements(raw.elements, base, mode || 'none');
    if (!elements) return null;
    base.elements = elements;
    return base;
  }

  function recordText(record) {
    var out = '';
    for (var i = 0; i < record.elements.length; i++) {
      var element = record.elements[i];
      if (element && element.textElement && typeof element.textElement.content === 'string') {
        out += element.textElement.content;
      }
    }
    return out;
  }

  function recordHasMedia(record) {
    return record.elements.some(function (element) {
      return !!(element && (element.voice || element.image || element.video || element.file));
    });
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

  function trackQueryAbort(abort) {
    S.queryAborts.add(abort);
    return function () { S.queryAborts.delete(abort); };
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
          if (isMapLike(info)) {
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
    if (!isMapLike(info)) return queryOutcome('invalid_response');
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
      var untrack = null;
      function finish(outcome) {
        if (done) return;
        done = true;
        clearTimeout(timer);
        if (untrack) untrack();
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
              if (utf8Bytes(g.groupName) > 4096) throw new Error('group name');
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
      untrack = trackQueryAbort(function () { finish(queryOutcome('disconnected')); });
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

  function validGroupMemberSnapshot(result) {
    return !!(result && result.finish === true && isMapLike(result.infos) &&
      Array.isArray(result.ids) && result.infos.size <= 2048 &&
      result.ids.length === result.infos.size);
  }

  function memberTimestamp(value) {
    if (typeof value === 'string') {
      if (!/^[0-9]{1,20}$/.test(value)) return null;
      if (BigInt(value) > 18446744073709551615n) return null;
      return value;
    }
    if (typeof value === 'number' && Number.isSafeInteger(value) && value >= 0) {
      return String(value);
    }
    return null;
  }

  function memberCount(value) {
    if (typeof value !== 'number' || !Number.isSafeInteger(value) ||
        value < 0 || value > 4294967295) return null;
    return value;
  }

  function memberText(value) {
    if (typeof value !== 'string' || utf8Bytes(value) > 4096) return null;
    return value;
  }

  async function queryGroupMembers(params, timeoutMs, uidOnly) {
    if (!ensureQQReady() || !S.QQ.session) return queryOutcome('not_ready');
    var group = typeof S.QQ.session.getGroupService === 'function'
      ? S.QQ.session.getGroupService() : null;
    if (!group || typeof group.getAllMemberList !== 'function') return queryOutcome('unsupported');
    var groupId = params.group_id;
    if (!validUin(groupId)) return queryOutcome('invalid_response');
    var deadline = deadlineIn(timeoutMs, 15000);
    var call;
    try {
      call = group.getAllMemberList(groupId, uidOnly ? true : params.force_refresh === true);
    } catch (_) {
      return queryOutcome('not_ready');
    }
    var response = await bounded(Promise.resolve(call), deadline);
    if (response.timedOut) return queryOutcome('timeout');
    if (response.rejected) return queryOutcome('invalid_response');
    var value = response.value;
    if (!value || !Number.isInteger(value.errCode)) return queryOutcome('invalid_response');
    if (value.errCode !== 0) {
      return queryOutcomeRejected(value.errCode, 'native member query rejected');
    }
    var result = value.result;
    if (!validGroupMemberSnapshot(result)) return queryOutcome('invalid_response');
    var ids = new Set();
    var uins = new Set();
    var members = [];
    var found = null;
    for (var i = 0; i < result.ids.length; i++) {
      var id = result.ids[i];
      if (!id || !validUid(id.uid) || ids.has(id.uid)) return queryOutcome('invalid_response');
      ids.add(id.uid);
      var member = Map.prototype.get.call(result.infos, id.uid);
      if (!member || member.uid !== id.uid || typeof member.uin !== 'string' ||
          !validUin(member.uin) || uins.has(member.uin) || member.isDelete !== false ||
          typeof member.isRobot !== 'boolean') {
        return queryOutcome('invalid_response');
      }
      uins.add(member.uin);
      var role = ({ 2: 'member', 3: 'admin', 4: 'owner' })[member.role];
      if (!role) return queryOutcome('invalid_response');
      if (uidOnly) {
        if (member.uin === params.user_id) found = member;
        continue;
      }
      var level = member.memberRealLevel === undefined ? 0 : memberCount(member.memberRealLevel);
      if (level === null) return queryOutcome('invalid_response');
      var qqLevel = 0;
      if (member.qqLevel !== undefined) {
        if (!member.qqLevel || typeof member.qqLevel !== 'object') return queryOutcome('invalid_response');
        var crown = memberCount(member.qqLevel.crownNum === undefined ? 0 : member.qqLevel.crownNum);
        var sun = memberCount(member.qqLevel.sunNum === undefined ? 0 : member.qqLevel.sunNum);
        var moon = memberCount(member.qqLevel.moonNum === undefined ? 0 : member.qqLevel.moonNum);
        var star = memberCount(member.qqLevel.starNum === undefined ? 0 : member.qqLevel.starNum);
        if (crown === null || sun === null || moon === null || star === null) return queryOutcome('invalid_response');
        qqLevel = crown * 64 + sun * 16 + moon * 4 + star;
        if (qqLevel > 4294967295) return queryOutcome('invalid_response');
      }
      var age = member.age === undefined ? 0 : memberCount(member.age);
      if (age === null) return queryOutcome('invalid_response');
      var joinTime = memberTimestamp(member.joinTime);
      var lastSentTime = memberTimestamp(member.lastSpeakTime);
      if (joinTime === null || lastSentTime === null) return queryOutcome('invalid_response');
      var shutUp = member.shutUpTime === undefined ? 0 : memberCount(member.shutUpTime);
      if (shutUp === null) return queryOutcome('invalid_response');
      var nickname = memberText(member.nick);
      var card = memberText(member.cardName);
      var title = member.memberSpecialTitle === undefined ? '' : memberText(member.memberSpecialTitle);
      if (nickname === null || card === null || title === null) return queryOutcome('invalid_response');
      var sex = member.sex === 1 ? 'male' : member.sex === 2 ? 'female' : 'unknown';
      members.push({
        user_id: member.uin,
        nickname: nickname,
        card: card,
        sex: sex,
        age: age,
        level: String(level),
        qq_level: qqLevel,
        join_time: joinTime,
        last_sent_time: lastSentTime,
        role: role,
        title: title,
        is_robot: member.isRobot,
        shut_up_timestamp: shutUp,
      });
    }
    if (uidOnly) {
      if (!found) return queryOutcomeRejected(404, 'group member not found');
      var name = '';
      if (typeof found.nick === 'string' && utf8Bytes(found.nick) <= 4096) name = found.nick;
      if (!name && typeof found.cardName === 'string' && utf8Bytes(found.cardName) <= 4096) name = found.cardName;
      return queryOutcomeSuccess({
        kind: 'group_member_uid',
        data: { group_id: groupId, user_id: params.user_id, uid: found.uid, name: name },
      });
    }
    return queryOutcomeSuccess({
      kind: 'group_members',
      data: { group_id: groupId, members: members },
    });
  }

  function queryGroupInfo(params, timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session) return Promise.resolve(queryOutcome('not_ready'));
    var group = typeof S.QQ.session.getGroupService === 'function'
      ? S.QQ.session.getGroupService() : null;
    if (!group || typeof group.getGroupDetailInfo !== 'function' ||
        typeof group.addKernelGroupListener !== 'function' ||
        typeof group.removeKernelGroupListener !== 'function') {
      return Promise.resolve(queryOutcome('unsupported'));
    }
    var groupId = params.group_id;
    if (!validUin(groupId)) return Promise.resolve(queryOutcome('invalid_response'));
    var deadline = deadlineIn(timeoutMs, 15000);
    return new Promise(function (resolve) {
      var done = false;
      var listenerId = null;
      var added = false;
      var timer = null;
      var untrack = null;
      var accepted = false;
      var resultData = null;
      function finish(outcome) {
        if (done) return;
        done = true;
        clearTimeout(timer);
        if (untrack) untrack();
        if (added) {
          try { group.removeKernelGroupListener(listenerId); } catch (_) {}
        }
        resolve(outcome);
      }
      function maybeComplete() {
        if (!done && accepted && resultData) finish(queryOutcomeSuccess(resultData));
      }
      var listener = {
        onGroupDetailInfoChange: function (detail) {
          if (done) return;
          try {
            if (!detail || typeof detail !== 'object' || detail.groupCode !== groupId) return;
            if (typeof detail.groupName !== 'string' ||
                !Number.isInteger(detail.memberNum) ||
                !Number.isInteger(detail.maxMemberNum) ||
                detail.memberNum < 0 || detail.maxMemberNum < 0 ||
                detail.memberNum > detail.maxMemberNum ||
                utf8Bytes(detail.groupName) > 4096) {
              finish(queryOutcome('invalid_response'));
              return;
            }
            resultData = {
              kind: 'group_info',
              data: {
                group_id: detail.groupCode,
                group_name: detail.groupName,
                member_count: detail.memberNum,
                max_member_count: detail.maxMemberNum,
              },
            };
            maybeComplete();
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
      timer = setTimeout(function () { finish(queryOutcome('timeout')); }, Math.max(1, deadline - Date.now()));
      untrack = trackQueryAbort(function () { finish(queryOutcome('disconnected')); });
      var call;
      try {
        call = group.getGroupDetailInfo(groupId, 2);
      } catch (_) {
        finish(queryOutcome('not_ready'));
        return;
      }
      Promise.resolve(call).then(function (result) {
        if (done) return;
        if (!result || !Number.isSafeInteger(result.result)) {
          finish(queryOutcome('invalid_response'));
          return;
        }
        if (result.result !== 0) {
          finish(queryOutcomeRejected(result.result, 'native group detail rejected'));
          return;
        }
        accepted = true;
        maybeComplete();
      }, function () {
        if (!done) finish(queryOutcome('invalid_response'));
      });
    });
  }

  async function queryMapping(kind, params, timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session || !S.QQ.profile) return queryOutcome('not_ready');
    var profile = S.QQ.profile;
    var methodName = kind === 'uin_to_uid' ? 'getUidByUin' : 'getUinByUid';
    if (typeof profile[methodName] !== 'function') return queryOutcome('unsupported');
    var key = kind === 'uin_to_uid' ? params.uin : params.uid;
    if (kind === 'uin_to_uid' ? !validUin(key) : !validUid(key)) {
      return queryOutcome('invalid_response');
    }
    var deadline = deadlineIn(timeoutMs, 10000);
    var call;
    try {
      call = profile[methodName]('FriendsServiceImpl', [key]);
    } catch (_) {
      return queryOutcome('invalid_response');
    }
    var result = await bounded(Promise.resolve(call), deadline);
    if (result.timedOut) return queryOutcome('timeout');
    if (result.rejected) return queryOutcome('invalid_response');
    var map = result.value;
    if (!isMapLike(map)) return queryOutcome('invalid_response');
    var value = Map.prototype.get.call(map, key);
    if (kind === 'uin_to_uid') {
      if (!validUid(value)) return queryOutcome('invalid_response');
      return queryOutcomeSuccess({ kind: 'uid', data: value });
    }
    var uin = typeof value === 'number' && Number.isSafeInteger(value) && value > 0
      ? String(value) : value;
    if (!validUin(uin)) return queryOutcome('invalid_response');
    return queryOutcomeSuccess({ kind: 'uin', data: uin });
  }

  async function queryMessagesById(params, timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session || !S.QQ.msg) return queryOutcome('not_ready');
    var msg = S.QQ.msg;
    if (typeof msg.getMsgsByMsgId !== 'function') return queryOutcome('unsupported');
    var deadline = deadlineIn(timeoutMs, 15000);
    var call;
    try {
      call = msg.getMsgsByMsgId({
        chatType: params.chat_type,
        peerUid: params.peer_uid,
        guildId: '',
      }, params.message_ids);
    } catch (_) {
      return queryOutcome('invalid_response');
    }
    var result = await bounded(Promise.resolve(call), deadline);
    if (result.timedOut) return queryOutcome('timeout');
    if (result.rejected) return queryOutcome('invalid_response');
    var value = result.value;
    if (!value || (value.result !== undefined && value.result !== 0) ||
        (value.errCode !== undefined && value.errCode !== 0) ||
        !Array.isArray(value.msgList)) {
      return queryOutcome('invalid_response');
    }
    var records = [];
    for (var i = 0; i < value.msgList.length; i++) {
      var record = normalizeRecord(value.msgList[i], 'query');
      if (!record) return queryOutcome('invalid_response');
      records.push(record);
    }
    return queryOutcomeSuccess({ kind: 'messages', data: records });
  }

  function imageInspectHeader(data) {
    try {
      function be16(o) { return (data[o] << 8) | data[o + 1]; }
      function le16(o) { return data[o] | (data[o + 1] << 8); }
      function le32(o) {
        return (data[o] | (data[o + 1] << 8) | (data[o + 2] << 16) | (data[o + 3] << 24)) >>> 0;
      }
      if (data.length >= 24 && data.subarray(0, 8).toString('hex') === '89504e470d0a1a0a' &&
          data.subarray(12, 16).toString('ascii') === 'IHDR') {
        return { format: 'png', width: data.readUInt32BE(16), height: data.readUInt32BE(20) };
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
            return { format: 'jpeg', height: be16(at + 3), width: be16(at + 5) };
          }
          at += len;
        }
        return null;
      }
      if (data.length >= 10 && (data.subarray(0, 6).toString('ascii') === 'GIF87a' ||
          data.subarray(0, 6).toString('ascii') === 'GIF89a')) {
        return { format: 'gif', width: le16(6), height: le16(8) };
      }
      if (data.length >= 20 && data.subarray(0, 4).toString('ascii') === 'RIFF' &&
          data.subarray(8, 12).toString('ascii') === 'WEBP') {
        var chunk = data.subarray(12, 16).toString('ascii');
        if (chunk === 'VP8 ' && data.length >= 30) {
          return { format: 'webp', width: le16(26) & 0x3fff, height: le16(28) & 0x3fff };
        }
        if (chunk === 'VP8L' && data.length >= 25) {
          var bits = le32(21);
          return { format: 'webp', width: 1 + (bits & 0x3fff), height: 1 + ((bits >>> 14) & 0x3fff) };
        }
        if (chunk === 'VP8X' && data.length >= 30) {
          return {
            format: 'webp',
            width: 1 + (data[24] | (data[25] << 8) | (data[26] << 16)),
            height: 1 + (data[27] | (data[28] << 8) | (data[29] << 16)),
          };
        }
      }
    } catch (_) {}
    return null;
  }

  function voiceCacheCandidate(filePath, info) {
    if (typeof filePath !== 'string' || filePath.length === 0 || filePath.length > 1024) return null;
    var normalized = path.normalize(filePath);
    if (!path.isAbsolute(normalized) || normalized !== filePath) return null;
    var base = path.basename(normalized);
    if (base.indexOf(info.md5) !== 0) return null;
    if (!/\.(amr|silk)$/i.test(base)) return null;
    return normalized;
  }

  function startMediaDownload(service, info, chatType, options) {
    // options: { image:boolean, maxBytes:number, deadline:number, voicePath?:string,
    //            selfSent:boolean }
    return new Promise(function (resolve) {
      if (S.mediaDownload) {
        resolve(queryOutcomeRejected(409, 'media download already in flight'));
        return;
      }
      var image = options.image === true;
      var kindLabel = image ? 'image' : 'voice';
      var directory = null;
      var file = null;
      var cacheFile = null;
      var done = false;
      var timer = null;
      var untrack = null;
      var lastDiag = '';
      try {
        var root = fs.realpathSync(os.tmpdir());
        if (typeof root !== 'string' || !path.isAbsolute(root)) throw new Error('temp root');
        directory = fs.mkdtempSync(path.join(root, 'caligo-media-'));
        var extension = image ? imageExtension(info.format) : 'silk';
        if (!extension) throw new Error('format');
        file = path.join(directory, image ? 'image.' + extension : 'voice.silk');
        if (image && typeof service.getRichMediaFilePathForGuild === 'function') {
          var cacheName = info.md5 + '.' + extension;
          var rawCacheFile = service.getRichMediaFilePathForGuild({
            md5HexStr: info.md5,
            fileName: cacheName,
            elementType: 2,
            elementSubType: 0,
            thumbSize: 0,
            needCreate: true,
            downloadType: 1,
            file_uuid: '',
          });
          if (typeof rawCacheFile !== 'string') throw new Error('cache path');
          if (!path.isAbsolute(rawCacheFile) || rawCacheFile !== path.normalize(rawCacheFile) ||
              !samePath(path.basename(rawCacheFile), cacheName)) throw new Error('cache path');
          var cacheParent = fs.realpathSync(path.dirname(rawCacheFile));
          if (typeof cacheParent !== 'string' || !path.isAbsolute(cacheParent)) throw new Error('cache parent');
          cacheFile = path.join(cacheParent, cacheName);
        }
        if (!image && options.voicePath) {
          var candidate = voiceCacheCandidate(options.voicePath, info);
          if (candidate) {
            try {
              if (samePath(fs.realpathSync(path.dirname(candidate)), path.dirname(candidate))) {
                cacheFile = candidate;
              }
            } catch (_) {}
          }
        }
      } catch (_) {
        if (directory) {
          try { fs.rmSync(directory, { recursive: true, force: true }); } catch (_) {}
        }
        resolve(queryOutcome('invalid_response'));
        return;
      }

      function pttCallbackPath(value) {
        if (image || !options.voicePath) return false;
        var candidate = voiceCacheCandidate(value, info);
        if (!candidate) return false;
        var parts = candidate.split(path.sep);
        if (parts.indexOf('nt_data') < 0 || parts.indexOf('Ptt') < 0) return false;
        try {
          return samePath(fs.realpathSync(path.dirname(candidate)), path.dirname(candidate));
        } catch (_) {
          return false;
        }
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
        if (samePath(normalized, file) || samePath(canonical, file)) return file;
        if (cacheFile && (samePath(canonical, cacheFile) || samePath(normalized, cacheFile))) return cacheFile;
        return null;
      }

      function cachedSelfChat(result, sourceFile) {
        if (!(image && (chatType === 1 || chatType === 2) &&
            result && result.chatType === null && cacheFile !== null && sourceFile === cacheFile)) {
          return false;
        }
        // Linux QQ can report chatType=null when the exact md5 cache file is
        // already present (including an inbound copy of a cached image); the
        // exact message/element identity and content verification still gate it.
        if (!options.selfSent) return true;
        return info.format !== 'png' || info.pic_type === 1000;
      }

      function cachedVoice(result, sourceFile) {
        return !image && result && result.chatType === null && result.fileErrCode === '0' &&
          sourceFile !== null && ((cacheFile !== null && sourceFile === cacheFile) ||
            pttCallbackPath(sourceFile));
      }

      function cleanup() {
        if (S.mediaDownload && S.mediaDownload.complete === complete) S.mediaDownload = null;
        var dir = directory;
        directory = null;
        if (!dir) return;
        try {
          var entry = fs.lstatSync(dir);
          if (!entry.isSymbolicLink() && fs.realpathSync(dir) === dir) {
            try { fs.unlinkSync(file); } catch (_) {}
            fs.rmdirSync(dir);
          }
        } catch (_) {}
      }

      function finish(outcome) {
        if (done) return;
        done = true;
        clearTimeout(timer);
        if (untrack) untrack();
        cleanup();
        resolve(outcome);
      }

      function complete(result) {
        if (done) return;
        if (!result || typeof result !== 'object') { lastDiag = 'shape'; return; }
        if (result.msgId !== info.message_id) { lastDiag = 'msg'; return; }
        if (result.msgElementId !== info.element_id) { lastDiag = 'element'; return; }
        var sourceFile = callbackFile(result);
        if (result.chatType !== chatType && !cachedSelfChat(result, sourceFile) &&
            !cachedVoice(result, sourceFile)) {
          lastDiag = 'chat_' + typeof result.chatType;
          return;
        }
        if (typeof result.fileErrCode !== 'string') { lastDiag = 'errcode_type'; return; }
        if (sourceFile === null) { lastDiag = 'path'; return; }
        if (result.fileErrCode !== '0') {
          lastDiag = 'errcode';
          finish(queryOutcomeRejected(502, 'native ' + kindLabel + ' download rejected'));
          return;
        }
        var descriptor;
        try {
          var stats = fs.lstatSync(sourceFile);
          var resolvedFile = fs.realpathSync(sourceFile);
          var resolvedMatches = image ? samePath(resolvedFile, sourceFile) : true;
          if (!stats.isFile() || !resolvedMatches || stats.size !== info.size) {
            throw new Error('media output shape');
          }
          descriptor = fs.openSync(sourceFile, 'r');
          var opened = fs.fstatSync(descriptor);
          if (!opened.isFile() || opened.dev !== stats.dev || opened.ino !== stats.ino ||
              opened.size !== info.size) throw new Error('media output changed');
          var data = Buffer.alloc(info.size);
          var offset = 0;
          while (offset < data.length) {
            var count = fs.readSync(descriptor, data, offset, data.length - offset, offset);
            if (!count) throw new Error('media output truncated');
            offset += count;
          }
          if (fs.fstatSync(descriptor).size !== info.size ||
              crypto.createHash('md5').update(data).digest('hex') !== info.md5) {
            throw new Error('media output integrity');
          }
          if (image) {
            var header = imageInspectHeader(data);
            if (!header || header.format !== info.format ||
                header.width !== info.width || header.height !== info.height) {
              throw new Error('image output format');
            }
            finish(queryOutcomeSuccess({
              kind: 'image_download',
              data: { info: info, image_hex: data.toString('hex') },
            }));
          } else {
            if (data.subarray(0, 9).toString('ascii') !== '#!SILK_V3' &&
                !(data[0] === 2 && data.subarray(1, 10).toString('ascii') === '#!SILK_V3')) {
              throw new Error('voice output format');
            }
            finish(queryOutcomeSuccess({
              kind: 'voice_download',
              data: { info: info, silk_hex: data.toString('hex') },
            }));
          }
        } catch (_) {
          if (!done) finish(queryOutcome('invalid_response'));
        } finally {
          if (descriptor !== undefined) {
            try { fs.closeSync(descriptor); } catch (_) {}
          }
        }
      }

      S.mediaDownload = { complete: complete, cancel: function () { finish(queryOutcome('disconnected')); } };
      var remaining = Math.max(1, options.deadline - Date.now());
      timer = setTimeout(function () {
        log('media-download-timeout kind=' + kindLabel + ' diag=' + (lastDiag || 'none'));
        finish(queryOutcome('timeout'));
      }, remaining);
      untrack = trackQueryAbort(function () { finish(queryOutcome('disconnected')); });
      try {
        var call = service.downloadRichMedia({
          msgId: info.message_id,
          elementId: info.element_id,
          peerUid: info.peer_uid,
          chatType: chatType,
          fileModelId: '0',
          downSourceType: 0,
          downloadSourceType: 0,
          triggerType: 1,
          thumbSize: 0,
          downloadType: 1,
          filePath: file,
        });
        Promise.resolve(call).then(function (value) {
          if (done) return;
          if (value && typeof value.result === 'number' && value.result !== 0) {
            finish(queryOutcome('invalid_response'));
          }
        }, function () {
          if (!done) finish(queryOutcome('invalid_response'));
        });
      } catch (_) {
        finish(queryOutcome('invalid_response'));
      }
    });
  }

  function imageDownloadLimit(options) {
    return options === 'download' ? MAX_IMAGE_DOWNLOAD_BYTES : MAX_IMAGE_BYTES;
  }

  async function queryImage(kind, params, timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session || !S.QQ.msg) return queryOutcome('not_ready');
    var service = S.QQ.msg;
    if (typeof service.getMsgsByMsgId !== 'function') return queryOutcome('unsupported');
    var download = kind === 'image_download';
    var format = params.format;
    if (IMAGE_FORMATS.indexOf(format) < 0) return queryOutcome('unsupported');
    if (download && typeof service.downloadRichMedia !== 'function') return queryOutcome('unsupported');
    if (download && S.mediaDownload) return queryOutcomeRejected(409, 'media download already in flight');
    var selfSent = params.sender_uin === S.account;
    if (!imageFormatAllowedInbound(params.chat_type, format) &&
        !imageFormatAllowedOutbound(params.chat_type, format)) return queryOutcome('unsupported');
    var deadline = deadlineIn(timeoutMs, 15000);
    var call;
    try {
      call = service.getMsgsByMsgId({
        chatType: params.chat_type,
        peerUid: params.peer_uid,
        guildId: '',
      }, [params.message_id]);
    } catch (_) {
      return queryOutcome('invalid_response');
    }
    var boundedResult = await bounded(Promise.resolve(call), deadline);
    if (boundedResult.timedOut) return queryOutcome('timeout');
    if (boundedResult.rejected) return queryOutcome('invalid_response');
    var value = boundedResult.value;
    if (value && (value.result !== 0 || (Array.isArray(value.msgList) && value.msgList.length === 0))) {
      return queryOutcomeRejected(404, 'image message unavailable');
    }
    if (!value || !Array.isArray(value.msgList) || value.msgList.length !== 1) {
      return queryOutcome('invalid_response');
    }
    var m = value.msgList[0];
    if (!m || m.msgId !== params.message_id || m.chatType !== params.chat_type ||
        m.peerUid !== params.peer_uid || m.senderUin !== params.sender_uin ||
        (m.senderUin === S.account && m.sendStatus !== 2) ||
        (params.chat_type === 1 && m.senderUin !== S.account && m.senderUid !== params.peer_uid) ||
        (params.chat_type === 2 && m.peerUin !== params.peer_uid) ||
        !Array.isArray(m.elements) || m.elements.length !== 1) {
      return queryOutcomeRejected(404, 'image message unavailable');
    }
    var element = m.elements[0];
    if (!element || element.elementId !== params.element_id || element.elementType !== 2 ||
        !element.picElement) {
      return queryOutcomeRejected(404, 'image message unavailable');
    }
    var pic = element.picElement;
    if (!imagePicTypeAllowed(format, pic.picType, selfSent) || pic.picSubType !== 0) {
      return queryOutcomeRejected(404, 'image message unavailable');
    }
    var maxBytes = imageDownloadLimit(download ? 'download' : 'info');
    var size = rawSizeValue(pic.fileSize, maxBytes);
    if (size === null || size < imageMinBytes(format) ||
        !Number.isInteger(pic.picWidth) || pic.picWidth < 1 || pic.picWidth > 32768 ||
        !Number.isInteger(pic.picHeight) || pic.picHeight < 1 || pic.picHeight > 32768 ||
        pic.picWidth * pic.picHeight > 100000000 ||
        typeof pic.md5HexStr !== 'string' || !/^[0-9a-fA-F]{32}$/.test(pic.md5HexStr)) {
      return queryOutcomeRejected(404, 'image message unavailable');
    }
    var info = {
      chat_type: params.chat_type,
      peer_uid: params.peer_uid,
      sender_uin: params.sender_uin,
      message_id: params.message_id,
      element_id: params.element_id,
      size: size,
      md5: pic.md5HexStr.toLowerCase(),
      width: pic.picWidth,
      height: pic.picHeight,
      pic_type: pic.picType,
      format: format,
    };
    if (typeof pic.fileUuid === 'string' && pic.fileUuid.length > 0 && pic.fileUuid.length <= 256) {
      info.file_uuid = pic.fileUuid;
    }
    if (!download) return queryOutcomeSuccess({ kind: 'image_info', data: info });
    if (S.mediaDownload) return queryOutcomeRejected(409, 'media download already in flight');
    return await startMediaDownload(service, info, params.chat_type, {
      image: true,
      maxBytes: maxBytes,
      deadline: deadline,
      selfSent: selfSent,
    });
  }

  async function queryVoice(kind, params, timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session || !S.QQ.msg) return queryOutcome('not_ready');
    var service = S.QQ.msg;
    if (typeof service.getMsgsByMsgId !== 'function') return queryOutcome('unsupported');
    var exact = kind === 'exact_voice_download';
    var download = kind !== 'voice_info';
    if (download && typeof service.downloadRichMedia !== 'function') return queryOutcome('unsupported');
    if (download && S.mediaDownload) return queryOutcomeRejected(409, 'media download already in flight');
    var chatType = exact ? params.chat_type : 1;
    if (chatType !== 1 && chatType !== 2) return queryOutcome('invalid_response');
    var maxBytes = download ? MAX_VOICE_DOWNLOAD_BYTES : MAX_VOICE_BYTES;
    var deadline = deadlineIn(timeoutMs, 15000);
    var call;
    try {
      call = service.getMsgsByMsgId({
        chatType: chatType,
        peerUid: params.peer_uid,
        guildId: '',
      }, [params.message_id]);
    } catch (_) {
      return queryOutcome('invalid_response');
    }
    var boundedResult = await bounded(Promise.resolve(call), deadline);
    if (boundedResult.timedOut) return queryOutcome('timeout');
    if (boundedResult.rejected) return queryOutcome('invalid_response');
    var value = boundedResult.value;
    if (!value || value.result !== 0 || !Array.isArray(value.msgList)) {
      if (value && value.result === 0 && Array.isArray(value.msgList) && value.msgList.length === 0) {
        return queryOutcomeRejected(404, 'voice message unavailable');
      }
      return queryOutcome('invalid_response');
    }
    if (value.msgList.length !== 1) {
      if (value.msgList.length === 0) return queryOutcomeRejected(404, 'voice message unavailable');
      return queryOutcome('invalid_response');
    }
    var message = value.msgList[0];
    if (!message || message.msgId !== params.message_id || message.chatType !== chatType ||
        message.peerUid !== params.peer_uid ||
        typeof message.senderUin !== 'string' || !validUin(message.senderUin) ||
        (exact && (message.senderUin !== params.sender_uin ||
          (chatType === 2 && message.peerUin !== params.peer_uid) ||
          (message.senderUin === S.account && message.sendStatus !== 2))) ||
        (chatType === 1 && message.senderUin !== S.account && message.senderUid !== params.peer_uid) ||
        (!exact && message.senderUin === S.account) ||
        !Array.isArray(message.elements) || message.elements.length > 128) {
      return queryOutcome('invalid_response');
    }
    var matches = message.elements.filter(function (item) {
      return item && item.elementId === params.element_id;
    });
    if (matches.length !== 1 || matches[0].elementType !== 4 || !matches[0].pttElement) {
      return queryOutcome('invalid_response');
    }
    var voice = matches[0].pttElement;
    var size = rawSizeValue(voice.fileSize, maxBytes);
    if (size === null || typeof voice.md5HexStr !== 'string' ||
        !/^[0-9a-fA-F]{32}$/.test(voice.md5HexStr)) {
      return queryOutcome('invalid_response');
    }
    var info = {
      peer_uid: params.peer_uid,
      message_id: params.message_id,
      element_id: params.element_id,
      size: size,
      md5: voice.md5HexStr.toLowerCase(),
    };
    if (!download) return queryOutcomeSuccess({ kind: 'voice_info', data: info });
    if (S.mediaDownload) return queryOutcomeRejected(409, 'media download already in flight');
    return await startMediaDownload(service, info, chatType, {
      image: false,
      maxBytes: maxBytes,
      deadline: deadline,
      voicePath: typeof voice.filePath === 'string' ? voice.filePath : null,
      selfSent: message.senderUin === S.account,
    });
  }

  function forwardDec(value) {
    return typeof value === 'string' && /^[0-9]{1,128}$/.test(value);
  }

  function forwardPosDec(value) {
    return forwardDec(value) && /[1-9]/.test(value);
  }

  function forwardTextElement(t) {
    if (!t || typeof t !== 'object' || Array.isArray(t) || typeof t.content !== 'string') {
      throw new Error('forward text shape');
    }
    var at = t.atType === undefined ? 0 : t.atType;
    if (!Number.isInteger(at) || at < 0 || at > 2) throw new Error('forward mention shape');
    var uid = '';
    var nt = '';
    var tiny = '';
    if (at === 1) {
      uid = 'all';
      nt = 'all';
    } else if (at === 2) {
      uid = typeof t.atUid === 'string' ? t.atUid : '';
      nt = typeof t.atNtUid === 'string' ? t.atNtUid : '';
      tiny = typeof t.atTinyId === 'string' ? t.atTinyId : '';
      if (!forwardPosDec(uid) || !validUid(nt) ||
          !(tiny === '' || tiny === '0' || forwardPosDec(tiny))) {
        throw new Error('forward mention identity');
      }
    }
    return { content: t.content, atType: at, atUid: uid, atNtUid: nt, atTinyId: tiny };
  }

  function forwardUnsupported(message) {
    var error = new Error(message);
    error.forwardUnsupported = true;
    return error;
  }

  function forwardElement(element, state) {
    if (!element || typeof element !== 'object' || Array.isArray(element)) {
      throw new Error('forward element shape');
    }
    var t = element.textElement;
    function count(text) {
      state.bytes += utf8Bytes(text);
      if (state.bytes > MAX_TEXT_BYTES) throw new Error('forward text too large');
    }
    if (element.elementType === 1) {
      if (!t) throw new Error('forward text missing');
      var text = forwardTextElement(t);
      count(text.content);
      return { elementType: 1, textElement: text };
    }
    if (element.elementType === 6) {
      var face = element.faceElement;
      var faceType = face && face.faceType === undefined ? 1 : face && face.faceType;
      if (t || element.replyElement || !face || !Number.isInteger(face.faceIndex) ||
          face.faceIndex < 0 || face.faceIndex > 2147483647 ||
          !Number.isInteger(faceType) || faceType < 0 || faceType > 6) {
        throw new Error('forward face shape');
      }
      return { elementType: 6, face: { faceIndex: face.faceIndex, faceType: faceType } };
    }
    if (element.elementType === 7) {
      var reply = element.replyElement;
      if (!reply || typeof reply !== 'object' || Array.isArray(reply)) {
        throw new Error('forward_reply_shape_object');
      }
      function replyDec(value) {
        if (typeof value === 'string' && /^[0-9]{1,128}$/.test(value)) return value;
        if (typeof value === 'number' && Number.isSafeInteger(value) && value >= 0) return String(value);
        if (value === undefined || value === null || value === '') return '0';
        return null;
      }
      var replayId = replyDec(reply.replayMsgId);
      var replaySeq = replyDec(reply.replayMsgSeq);
      if (replayId === null || replaySeq === null) {
        throw new Error('forward_reply_identity_' + (replayId === null ? 'id' : 'seq'));
      }
      if (reply.sourceMsgText !== undefined && reply.sourceMsgText !== null &&
          typeof reply.sourceMsgText !== 'string') {
        throw new Error('forward_reply_text_type');
      }
      var sourceText = typeof reply.sourceMsgText === 'string' ? reply.sourceMsgText : '';
      if (utf8Bytes(sourceText) > 4096) throw new Error('forward_reply_text_size');
      var out = {
        elementType: 7,
        reply: {
          replayMsgId: replayId,
          replayMsgSeq: replaySeq,
          sourceMsgText: sourceText,
        },
      };
      if (typeof reply.sourceMsgIdInRecords === 'string' &&
          /^[0-9]{1,128}$/.test(reply.sourceMsgIdInRecords)) {
        out.reply.sourceMsgIdInRecords = reply.sourceMsgIdInRecords;
      }
      if (t !== undefined && t !== null) {
        var replyText = forwardTextElement(t);
        count(replyText.content);
        out.textElement = replyText;
      }
      return out;
    }
    if (element.elementType === 10) {
      var ark = element.arkElement;
      if (t || !ark || typeof ark.bytesData !== 'string' || ark.bytesData.length === 0) {
        throw new Error('forward ark shape');
      }
      if (utf8Bytes(ark.bytesData) > MAX_TEXT_BYTES) throw new Error('forward text too large');
      var parsed;
      try { parsed = JSON.parse(ark.bytesData); } catch (_) { throw new Error('forward ark shape'); }
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
        throw new Error('forward ark shape');
      }
      count(ark.bytesData);
      return { elementType: 10, ark: { bytesData: ark.bytesData } };
    }
    if (element.elementType === 14) {
      var markdown = element.markdownElement;
      if (t || !markdown || typeof markdown.content !== 'string' || markdown.content.length === 0) {
        throw new Error('forward markdown shape');
      }
      count(markdown.content);
      return { elementType: 14, markdown: { content: markdown.content } };
    }
    if (element.elementType === 16) {
      var forward = element.multiForwardMsgElement;
      if (t || element.replyElement || !forward || typeof forward.resId !== 'string' ||
          forward.resId.length === 0 || forward.resId.length > 512 || /\s/.test(forward.resId) ||
          (forward.fileName !== undefined && typeof forward.fileName !== 'string') ||
          (forward.xmlContent !== undefined && typeof forward.xmlContent !== 'string') ||
          (typeof forward.fileName === 'string' && utf8Bytes(forward.fileName) > 4096) ||
          (typeof forward.xmlContent === 'string' && utf8Bytes(forward.xmlContent) > 4096)) {
        throw new Error('forward card shape');
      }
      return {
        elementType: 16,
        multiForward: {
          resId: forward.resId,
          fileName: typeof forward.fileName === 'string' ? forward.fileName : '',
          xmlContent: typeof forward.xmlContent === 'string' ? forward.xmlContent : '',
        },
      };
    }
    throw forwardUnsupported('forward unsupported element');
  }

  function forwardRecord(m) {
    if (!m || typeof m !== 'object' || Array.isArray(m)) throw new Error('forward_record_shape');
    function typeLabel(value) {
      return value === undefined ? 'undefined' : value === null ? 'null' : typeof value;
    }
    function decimalField(name, positive, maxDigits) {
      var value = m[name];
      if (typeof value === 'string' && forwardDec(value) && value.length <= (maxDigits || 128) &&
          (!positive || /[1-9]/.test(value))) return value;
      if (typeof value === 'number' && Number.isSafeInteger(value) &&
          (positive ? value > 0 : value >= 0)) return String(value);
      throw new Error('forward_field_' + name + '_' + typeLabel(value));
    }
    function uinField(name, value) {
      if (typeof value === 'string' && validUin(value)) return value;
      if (typeof value === 'number' && Number.isSafeInteger(value) && value > 0) return String(value);
      throw new Error('forward_field_' + name + '_' + typeLabel(value));
    }
    if (typeof m.msgId !== 'string') throw new Error('forward_field_msgId_' + typeLabel(m.msgId));
    if (!nativeMessageId(m.msgId)) throw new Error('forward_field_msgId_format');
    var msgSeq = decimalField('msgSeq', false);
    var msgRandom = decimalField('msgRandom', false);
    var msgTime = decimalField('msgTime', false, 20);
    if (!/^[0-9]{1,20}$/.test(msgTime)) throw new Error('forward_field_msgTime_format');
    var guildId = m.guildId === undefined || m.guildId === null ? '' : m.guildId;
    if (typeof guildId !== 'string' || guildId.length > 128) {
      throw new Error('forward_field_guildId_' + typeLabel(m.guildId));
    }
    if (typeof m.senderUid !== 'string' || !validUid(m.senderUid)) {
      throw new Error('forward_field_senderUid_' + typeLabel(m.senderUid));
    }
    var senderUin = uinField('senderUin', m.senderUin);
    if (!Number.isInteger(m.chatType) || (m.chatType !== 1 && m.chatType !== 2) ||
        !Number.isInteger(m.msgType) || m.msgType < 0 ||
        !Number.isInteger(m.subMsgType) || m.subMsgType < 0) {
      throw new Error('forward_fields_shape_chat_' + typeLabel(m.chatType) +
        '_msg_' + typeLabel(m.msgType) + '_sub_' + typeLabel(m.subMsgType));
    }
    var peerUid = m.peerUid;
    if (m.chatType === 1) {
      if (typeof peerUid !== 'string' || !validUid(peerUid)) {
        throw new Error('forward_field_peerUid_' + typeLabel(peerUid));
      }
      if (typeof m.peerUin !== 'string' && typeof m.peerUin !== 'number') {
        throw new Error('forward_field_peerUin_' + typeLabel(m.peerUin));
      }
    } else {
      if (typeof peerUid === 'number' && Number.isSafeInteger(peerUid) && peerUid > 0) {
        peerUid = String(peerUid);
      }
      if (typeof peerUid !== 'string' || !forwardPosDec(peerUid)) {
        throw new Error('forward_field_peerUid_' + typeLabel(m.peerUid));
      }
    }
    var peerUin = uinField('peerUin', m.peerUin);
    if (m.chatType === 2 && peerUid !== peerUin) throw new Error('forward_field_peer_mismatch');
    var clientSeq = null;
    if (m.clientSeq !== undefined && m.clientSeq !== null) {
      if (typeof m.clientSeq === 'string' && forwardDec(m.clientSeq)) clientSeq = m.clientSeq;
      else if (typeof m.clientSeq === 'number' && Number.isSafeInteger(m.clientSeq) &&
          m.clientSeq >= 0) clientSeq = String(m.clientSeq);
      else throw new Error('forward_field_clientSeq_' + typeLabel(m.clientSeq));
    }
    var sendStatus = null;
    if (m.sendStatus !== undefined && m.sendStatus !== null) {
      if (!Number.isInteger(m.sendStatus) || m.sendStatus < 0 || m.sendStatus > 3) {
        throw new Error('forward_field_sendStatus_' + typeLabel(m.sendStatus));
      }
      sendStatus = m.sendStatus;
    }
    var nickname = '';
    if (m.sendNickName !== undefined && m.sendNickName !== null) {
      if (typeof m.sendNickName !== 'string') throw new Error('forward_field_sendNickName_' + typeLabel(m.sendNickName));
      nickname = m.sendNickName;
    }
    if (m.sendMemberName !== undefined && m.sendMemberName !== null) {
      if (typeof m.sendMemberName !== 'string') throw new Error('forward_field_sendMemberName_' + typeLabel(m.sendMemberName));
      if (!nickname) nickname = m.sendMemberName;
    }
    if (utf8Bytes(nickname) > 4096 || /[\u0000-\u001f\u007f]/.test(nickname)) {
      throw new Error('forward_field_nickname_shape');
    }
    if (!Array.isArray(m.elements) || m.elements.length < 1 || m.elements.length > 128) {
      throw new Error('forward_elements_shape_' + (Array.isArray(m.elements) ? String(m.elements.length) : typeLabel(m.elements)));
    }
    var state = { bytes: 0 };
    var elements = [];
    for (var j = 0; j < m.elements.length; j++) {
      var rawElement = m.elements[j];
      try {
        elements.push(forwardElement(rawElement, state));
      } catch (error) {
        var elementType = rawElement && Number.isInteger(rawElement.elementType)
          ? String(rawElement.elementType) : typeLabel(rawElement && rawElement.elementType);
        if (error && error.forwardUnsupported) {
          error.forwardElementType = elementType;
          throw error;
        }
        throw new Error('forward_element_' + elementType + '_' + (error && error.message ? error.message : 'shape'));
      }
    }
    return {
      message: {
        msgId: m.msgId,
        msgSeq: msgSeq,
        msgRandom: msgRandom,
        msgTime: msgTime,
        clientSeq: clientSeq,
        guildId: guildId,
        chatType: m.chatType,
        msgType: m.msgType,
        subMsgType: m.subMsgType,
        peerUid: peerUid,
        peerUin: peerUin,
        senderUid: m.senderUid,
        senderUin: senderUin,
        sendStatus: sendStatus,
        elements: elements,
      },
      sender_nickname: nickname,
    };
  }

  async function queryForwardMessages(params, timeoutMs) {
    if (!ensureQQReady() || !S.QQ.session || !S.QQ.msg) return queryOutcome('not_ready');
    var msg = S.QQ.msg;
    if (typeof msg.getMultiMsg !== 'function') return queryOutcome('unsupported');
    var deadline = deadlineIn(timeoutMs, 15000);
    function diag(text) {
      try { log('bridge-forward-diag ' + safeLogToken(text)); } catch (_) {}
    }
    var call;
    try {
      call = msg.getMultiMsg({
        chatType: params.chat_type,
        peerUid: params.peer_uid,
        guildId: '',
      }, params.root_message_id, params.parent_message_id);
    } catch (_) {
      diag('getMultiMsg_threw');
      return queryOutcome('invalid_response');
    }
    var boundedResult = await bounded(Promise.resolve(call), deadline);
    if (boundedResult.timedOut) return queryOutcome('timeout');
    if (boundedResult.rejected) {
      diag('getMultiMsg_rejected');
      return queryOutcome('invalid_response');
    }
    var value = boundedResult.value;
    if (value && (value.result === 0 || value.result === undefined) &&
        Array.isArray(value.msgList) && value.msgList.length === 0) {
      return queryOutcomeRejected(404, 'forward message unavailable');
    }
    if (!value || value.result !== 0 || !Array.isArray(value.msgList)) {
      var resultShape = value ? (typeof value.result === 'number' && Number.isSafeInteger(value.result)
        ? String(value.result) : (value.result === undefined ? 'undefined' : typeof value.result)) : 'none';
      diag('result_' + resultShape + '_list_' + (value && Array.isArray(value.msgList)
        ? String(value.msgList.length) : 'no'));
      return queryOutcome('invalid_response');
    }
    if (value.msgList.length < 1 || value.msgList.length > MAX_FORWARD_NODES) {
      diag('result_size_' + String(value.msgList.length));
      return queryOutcome('invalid_response');
    }
    var missing = [];
    var seen = {};
    function rawUinValid(value) {
      return (typeof value === 'string' && validUin(value)) ||
        (typeof value === 'number' && Number.isSafeInteger(value) && value > 0);
    }
    function needUid(uid) {
      if (!validUid(uid) || Object.prototype.hasOwnProperty.call(seen, uid)) return;
      seen[uid] = true;
      missing.push(uid);
    }
    for (var k = 0; k < value.msgList.length; k++) {
      var raw = value.msgList[k];
      if (!raw || typeof raw !== 'object' || Array.isArray(raw)) continue;
      if (!rawUinValid(raw.senderUin) && typeof raw.senderUid === 'string') needUid(raw.senderUid);
      if (raw.chatType === 1 && !rawUinValid(raw.peerUin) &&
          typeof raw.peerUid === 'string') needUid(raw.peerUid);
    }
    function completeRaw(rawMessage, uinFor) {
      if (!rawMessage || typeof rawMessage !== 'object' || Array.isArray(rawMessage)) return rawMessage;
      var out = rawMessage;
      var copied = false;
      function copy() { if (!copied) { out = Object.assign({}, rawMessage); copied = true; } }
      if (!rawUinValid(rawMessage.senderUin) && typeof rawMessage.senderUid === 'string') {
        var su = uinFor(rawMessage.senderUid);
        if (validUin(su)) { copy(); out.senderUin = su; }
      }
      if (rawMessage.chatType === 1) {
        if (!rawUinValid(rawMessage.peerUin) && typeof rawMessage.peerUid === 'string') {
          var pu = uinFor(rawMessage.peerUid);
          if (validUin(pu)) { copy(); out.peerUin = pu; }
        }
      } else if (rawMessage.chatType === 2 &&
          (typeof rawMessage.peerUid === 'number' ? Number.isSafeInteger(rawMessage.peerUid) &&
            rawMessage.peerUid > 0 : forwardPosDec(rawMessage.peerUid))) {
        if (typeof rawMessage.peerUid === 'number') {
          copy();
          out.peerUid = String(rawMessage.peerUid);
          out.peerUin = String(rawMessage.peerUid);
        } else if (!rawUinValid(rawMessage.peerUin)) {
          copy();
          out.peerUin = rawMessage.peerUid;
        }
      }
      return out;
    }
    var resolvedList;
    if (missing.length === 0) {
      resolvedList = value.msgList.map(function (rawMessage) {
        return completeRaw(rawMessage, function () { return ''; });
      });
    } else {
      if (!S.QQ.profile || typeof S.QQ.profile.getUinByUid !== 'function') {
        diag('uin_map_unavailable');
        return queryOutcome('invalid_response');
      }
      var mappingCall;
      try {
        mappingCall = S.QQ.profile.getUinByUid('FriendsServiceImpl', missing);
      } catch (_) {
        diag('uin_map_threw');
        return queryOutcome('invalid_response');
      }
      var mapped = await bounded(Promise.resolve(mappingCall), deadline);
      if (mapped.timedOut) return queryOutcome('timeout');
      if (mapped.rejected || !isMapLike(mapped.value)) {
        diag('uin_map_shape');
        return queryOutcome('invalid_response');
      }
      var mapValue = mapped.value;
      resolvedList = value.msgList.map(function (rawMessage) {
        return completeRaw(rawMessage, function (uid) {
          var found = Map.prototype.get.call(mapValue, uid);
          if (typeof found === 'string') return found;
          if (typeof found === 'number' && Number.isSafeInteger(found) && found > 0) {
            return String(found);
          }
          return '';
        });
      });
    }
    var records = [];
    for (var r = 0; r < resolvedList.length; r++) {
      try {
        records.push(forwardRecord(resolvedList[r]));
      } catch (error) {
        if (error && error.forwardUnsupported) {
          diag('rejected_unsupported_element_' + String(error.forwardElementType || 'unknown'));
          return queryOutcomeRejected(422, 'forward contains unsupported element');
        }
        diag('record_' + String(error && error.message ? error.message : 'shape'));
        return queryOutcome('invalid_response');
      }
    }
    return queryOutcomeSuccess({ kind: 'forward_messages', data: records });
  }

  async function executeQuery(kind, params, timeoutMs) {
    if (kind === 'login_info') return queryLogin('login_info', timeoutMs);
    if (kind === 'self_profile') return queryLogin('self_profile', timeoutMs);
    if (kind === 'friend_list') return queryFriendList(timeoutMs);
    if (kind === 'group_list') return queryGroupList(timeoutMs);
    if (kind === 'group_info') return queryGroupInfo(params || {}, timeoutMs);
    if (kind === 'group_members') return queryGroupMembers(params || {}, timeoutMs, false);
    if (kind === 'group_member_uid') return queryGroupMembers(params || {}, timeoutMs, true);
    if (kind === 'uin_to_uid' || kind === 'uid_to_uin') return queryMapping(kind, params || {}, timeoutMs);
    if (kind === 'messages_by_id') return queryMessagesById(params || {}, timeoutMs);
    if (kind === 'voice_info' || kind === 'voice_download' || kind === 'exact_voice_download') {
      return queryVoice(kind, params || {}, timeoutMs);
    }
    if (kind === 'image_info' || kind === 'image_download') {
      return queryImage(kind, params || {}, timeoutMs);
    }
    if (kind === 'forward_messages') return queryForwardMessages(params || {}, timeoutMs);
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
    var params = d.query.params && typeof d.query.params === 'object' ? d.query.params : {};
    var timeoutMs = Number.isInteger(d.timeout_ms) ? d.timeout_ms : 5000;
    var scope = d.scope;
    Promise.resolve().then(function () {
      return executeQuery(kind, params, timeoutMs);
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

  function claimCookie(value) {
    if (typeof value !== 'string' || !value || value === '0' || value.length > 256) {
      return 'invalid_cookie';
    }
    if (S.cookieGuard.has(value)) return 'invalid_cookie';
    if (S.cookieGuard.size >= 65536) return 'cookie_history_exhausted';
    S.cookieGuard.add(value);
    return 'ok';
  }

  function generateCookie(chatType, required) {
    try {
      var session = S.QQ.session;
      var msg = S.QQ.msg;
      var msf = session && typeof session.getMSFService === 'function' ? session.getMSFService() : null;
      var serverTime = msf && typeof msf.getServerTime === 'function' ? msf.getServerTime() : null;
      if (typeof serverTime !== 'string' || !serverTime || serverTime === '0') {
        return required ? { error: 'server_time_unavailable' } : { value: '' };
      }
      if (!msg || typeof msg.generateMsgUniqueId !== 'function') {
        return required ? { error: 'invalid_cookie' } : { value: '' };
      }
      var generated = msg.generateMsgUniqueId(chatType, serverTime);
      var claim = claimCookie(generated);
      if (claim !== 'ok') return required ? { error: claim } : { value: '' };
      return { value: generated };
    } catch (_) {
      return required ? { error: 'cookie_preparation_failed' } : { value: '' };
    }
  }

  function safeLogToken(value) {
    return String(value === undefined || value === null ? '' : value)
      .replace(/[^A-Za-z0-9_=:+.-]/g, '_').slice(0, 160);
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
        log('bridge-send kind=' + pending.kind + ' status=unknown reason=event_backpressure' +
          (pending.fileCorr ? ' diag=' + safeLogToken(pending.fileCorr) : ''));
        return;
      }
    }
    queueSendResult(pending.requestId, outcome, true);
    var reason = outcome.d && typeof outcome.d.reason === 'string' ? outcome.d.reason : '';
    log('bridge-send kind=' + pending.kind + ' status=' + String(outcome.t || 'unknown') +
      (reason ? ' reason=' + safeLogToken(reason) : '') +
      (pending.fileCorr ? ' diag=' + safeLogToken(pending.fileCorr) : ''));
  }

  function failPending(pending, reason) {
    if (pending.settled) return;
    if (pending.nativeInvoked) {
      settlePendingSend(pending, outcomeUnknown(reason));
    } else {
      settlePendingSend(pending, outcomeFailure(reason));
    }
  }

  function matchesRichNormalized(gotElements, expected) {
    if (!Array.isArray(gotElements) || gotElements.length !== expected.length) return false;
    for (var i = 0; i < expected.length; i++) {
      var want = expected[i];
      var got = gotElements[i];
      if (!want || !got || got.elementType !== want.elementType) return false;
      if (want.elementType === 1) {
        var gotText = got.textElement;
        if (!gotText || gotText.atType !== want.atType) return false;
        if (want.atType === 0) {
          if (gotText.content !== want.content) return false;
          if (gotText.atUid !== '' || gotText.atNtUid !== '' || gotText.atTinyId !== '') return false;
        } else if (want.atType === 2) {
          if (gotText.atUid !== want.atUid || gotText.atNtUid !== want.atNtUid) return false;
        }
      } else if (want.elementType === 7) {
        if (!got.reply || got.reply.replayMsgId !== want.replayMsgId ||
            got.reply.replayMsgSeq !== want.replayMsgSeq) return false;
      } else if (want.elementType === 6) {
        if (!got.face || got.face.faceIndex !== want.faceIndex ||
            got.face.faceType !== want.faceType) return false;
      } else if (want.elementType === 10) {
        if (!got.ark || got.ark.bytesData !== want.bytesData) return false;
      } else if (want.elementType === 14) {
        if (!got.markdown || got.markdown.content !== want.content) return false;
      } else {
        return false;
      }
    }
    return true;
  }

  function emptyRichMention(value) {
    return value === undefined || value === null || value === '' || value === '0';
  }

  function matchesRichRaw(rawElements, expected) {
    if (!Array.isArray(rawElements) || rawElements.length !== expected.length) return false;
    for (var i = 0; i < expected.length; i++) {
      var want = expected[i];
      var got = rawElements[i];
      if (!want || !got || got.elementType !== want.elementType) return false;
      if (want.elementType === 1) {
        var text = got.textElement;
        if (!text || typeof text !== 'object') return false;
        var atType = text.atType === undefined ? 0 : text.atType;
        if (atType !== want.atType) return false;
        if (want.atType === 0) {
          if (text.content !== want.content) return false;
          if (!emptyRichMention(text.atUid) || !emptyRichMention(text.atNtUid) ||
              !emptyRichMention(text.atTinyId)) return false;
        } else if (want.atType === 2) {
          if (text.atUid !== want.atUid || text.atNtUid !== want.atNtUid) return false;
        }
      } else if (want.elementType === 7) {
        var reply = got.replyElement;
        if (!reply || reply.replayMsgId !== want.replayMsgId ||
            reply.replayMsgSeq !== want.replayMsgSeq) return false;
      } else if (want.elementType === 6) {
        var face = got.faceElement;
        if (!face) return false;
        var faceType = face.faceType === undefined ? 1 : face.faceType;
        if (face.faceIndex !== want.faceIndex || faceType !== want.faceType) return false;
      } else if (want.elementType === 10) {
        if (!got.arkElement || got.arkElement.bytesData !== want.bytesData) return false;
      } else if (want.elementType === 14) {
        if (!got.markdownElement || got.markdownElement.content !== want.content) return false;
      } else {
        return false;
      }
    }
    return true;
  }

  function isForwardElement(element) {
    if (!element || typeof element !== 'object') return false;
    if (element.elementType === 16 && element.multiForwardMsgElement) {
      var resId = element.multiForwardMsgElement.resId;
      return typeof resId === 'string' && resId.length > 0 && resId.length <= 512 && !/\s/.test(resId);
    }
    if (element.elementType === 10 && element.arkElement &&
        typeof element.arkElement.bytesData === 'string') {
      try {
        var forwardJson = JSON.parse(element.arkElement.bytesData);
        return forwardJson && forwardJson.app === 'com.tencent.multimsg' &&
          forwardJson.meta && forwardJson.meta.detail &&
          typeof forwardJson.meta.detail.resid === 'string' &&
          forwardJson.meta.detail.resid.length > 0 &&
          forwardJson.meta.detail.resid.length <= 512 &&
          !/\s/.test(forwardJson.meta.detail.resid);
      } catch (_) {
        return false;
      }
    }
    return false;
  }

  function matchesMediaRaw(raw, pending) {
    if (!Array.isArray(raw.elements) || raw.elements.length !== 1) return false;
    var element = raw.elements[0];
    if (!element || typeof element !== 'object') return false;
    if (pending.kind === 'file') {
      return element.elementType === 3 && !element.textElement &&
        !!element.fileElement && typeof element.fileElement === 'object';
    }
    var elementId = element.elementId;
    if (!nativeMessageId(elementId)) return false;
    if (pending.addElementId && pending.addElementId !== elementId) return false;
    if (pending.kind === 'image') {
      var pic = element.picElement;
      if (element.elementType !== 2 || element.textElement || !pic ||
          !imagePicTypeAllowed(pending.image.format, pic.picType, true) ||
          !Number.isInteger(pic.picSubType) || pic.picSubType !== 0) return false;
      var size = rawSizeValue(pic.fileSize, MAX_IMAGE_BYTES);
      if (size !== pending.image.size) return false;
      if (pic.picWidth !== pending.image.width || pic.picHeight !== pending.image.height) return false;
      return typeof pic.md5HexStr === 'string' &&
        pic.md5HexStr.toLowerCase() === pending.image.md5;
    }
    if (pending.kind === 'video') {
      var video = element.videoElement;
      if (element.elementType !== 5 || element.textElement || !video) return false;
      var vSize = rawSizeValue(video.fileSize, MAX_VIDEO_BYTES);
      if (vSize !== pending.video.size) return false;
      if (typeof video.videoMd5 !== 'string' ||
          video.videoMd5.toLowerCase() !== pending.video.md5) return false;
      if (video.fileWidth !== undefined && video.fileWidth !== pending.video.width) return false;
      if (video.fileHeight !== undefined && video.fileHeight !== pending.video.height) return false;
      return true;
    }
    if (pending.kind === 'voice') {
      var ptt = element.pttElement;
      if (element.elementType !== 4 || element.textElement || !ptt) return false;
      var pttSize = rawSizeValue(ptt.fileSize, MAX_VOICE_BYTES);
      if (pttSize !== pending.voice.size) return false;
      return typeof ptt.md5HexStr === 'string' &&
        ptt.md5HexStr.toLowerCase() === pending.voice.md5;
    }
    return false;
  }

  function matchesPendingNoticeElements(raw, pending) {
    if (!Array.isArray(raw.elements)) return false;
    if (pending.kind === 'forward') {
      return raw.elements.length === 1 && isForwardElement(raw.elements[0]);
    }
    if (pending.kind === 'text') {
      if (raw.elements.length !== 1) return false;
      var only = raw.elements[0];
      return !!(only && only.elementType === 1 && only.textElement &&
        only.textElement.content === pending.text);
    }
    if (pending.kind === 'rich') return matchesRichRaw(raw.elements, pending.expectedElements);
    if (pending.kind === 'image' || pending.kind === 'video' ||
        pending.kind === 'file' || pending.kind === 'voice') {
      return matchesMediaRaw(raw, pending);
    }
    return false;
  }

  function positiveElementId(raw) {
    var element = raw && Array.isArray(raw.elements) && raw.elements[0];
    var id = element && typeof element.elementId === 'string' ? element.elementId : '';
    return nativeMessageId(id) ? id : '';
  }

  function buildReadbackRecord(pending, raw) {
    if (pending.kind === 'text' || pending.kind === 'rich') {
      var richRecord = normalizeRecord(raw, 'none');
      if (!richRecord) return null;
      if (pending.kind === 'text') {
        if (!Array.isArray(richRecord.elements) || richRecord.elements.length !== 1) return null;
        var element = richRecord.elements[0];
        if (!element || element.elementType !== 1 || !element.textElement ||
            element.textElement.atType !== 0 || element.textElement.content !== pending.text) {
          return null;
        }
        return richRecord;
      }
      if (!matchesRichNormalized(richRecord.elements, pending.expectedElements)) return null;
      return richRecord;
    }
    if (!matchesMediaRaw(raw, pending)) return null;
    var base = normalizeBaseRecord(raw);
    if (!base) return null;
    var rawElement = raw.elements[0];
    var elementId = positiveElementId(raw);
    if (!elementId) return null;
    if (pending.kind === 'image') {
      var pic = rawElement.picElement;
      var info = {
        chat_type: base.chatType,
        peer_uid: base.peerUid,
        sender_uin: base.senderUin,
        message_id: base.msgId,
        element_id: elementId,
        size: pending.image.size,
        md5: pending.image.md5,
        width: pending.image.width,
        height: pending.image.height,
        pic_type: pic.picType,
        format: pending.image.format,
      };
      if (typeof pic.fileUuid === 'string' && pic.fileUuid.length > 0 && pic.fileUuid.length <= 256) {
        info.file_uuid = pic.fileUuid;
      }
      base.elements = [{ elementType: 2, image: info }];
      return base;
    }
    if (pending.kind === 'video') {
      var video = rawElement.videoElement || {};
      var videoInfo = {
        chat_type: base.chatType,
        peer_uid: base.peerUid,
        sender_uin: base.senderUin,
        message_id: base.msgId,
        element_id: elementId,
        size: pending.video.size,
        md5: pending.video.md5,
        width: pending.video.width,
        height: pending.video.height,
        duration_ms: pending.video.durationMs,
      };
      if (typeof video.fileUuid === 'string' && video.fileUuid.length > 0 && video.fileUuid.length <= 256) {
        videoInfo.file_uuid = video.fileUuid;
      }
      base.elements = [{ elementType: 5, video: videoInfo }];
      return base;
    }
    if (pending.kind === 'file') {
      var file = rawElement.fileElement || {};
      var fileInfo = {
        chat_type: base.chatType,
        peer_uid: base.peerUid,
        sender_uin: base.senderUin,
        message_id: base.msgId,
        element_id: elementId,
        name: pending.file.name,
        size: pending.file.size,
        md5: pending.file.md5,
      };
      if (typeof file.fileUuid === 'string' && file.fileUuid.length > 0 && file.fileUuid.length <= 256) {
        fileInfo.file_uuid = file.fileUuid;
      }
      base.elements = [{ elementType: 3, file: fileInfo }];
      return base;
    }
    if (pending.kind === 'voice') {
      base.elements = [{
        elementType: 4,
        voice: { element_id: elementId, size: pending.voice.size, md5: pending.voice.md5 },
      }];
      return base;
    }
    return null;
  }

  function startReadback(pending) {
    if (pending.readbackStarted || pending.settled) return;
    pending.readbackStarted = true;
    var msg = S.QQ.msg;
    if (!msg || typeof msg.getMsgsByMsgId !== 'function' || !pending.addId) {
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
        if (pending.kind === 'file') pending.fileCorr = (pending.fileCorr || '') + '|readback_miss';
        settlePendingSend(pending, outcomeUnknown('exact_query_miss'));
        return;
      }
      var raw = value.msgList[0];
      var base = normalizeBaseRecord(raw);
      var record = base && base.msgId === pending.addId && base.chatType === pending.chat &&
        base.peerUid === pending.peerUid && base.senderUin === pending.selfUin &&
        base.sendStatus === 2 ? buildReadbackRecord(pending, raw) : null;
      if (!record || record.msgId !== pending.addId || record.chatType !== pending.chat ||
          record.peerUid !== pending.peerUid || record.senderUin !== pending.selfUin) {
        if (pending.kind === 'file') pending.fileCorr = (pending.fileCorr || '') + '|readback_identity';
        settlePendingSend(pending, outcomeUnknown('exact_query_identity_mismatch'));
        return;
      }
      pending.readbackRecord = record;
      if (pending.kind === 'file') pending.fileCorr = (pending.fileCorr || '') + '|readback_hit';
      if (pending.promiseDone) {
        if (pending.promiseAccepted) {
          settlePendingSend(pending, outcomeSuccess(record.msgId));
        } else {
          settlePendingSend(pending, outcomeUnknown(pending.unknownReason || 'promise_rejected'));
        }
      } else if (pending.kind === 'file') {
        // Linux QQ may leave sendMsg pending after the native file message is
        // already persisted; the exact readback is the confirmed receipt.
        settlePendingSend(pending, outcomeSuccess(record.msgId));
      }
    }, function () {
      if (!pending.settled) settlePendingSend(pending, outcomeUnknown('exact_query_rejected'));
    });
  }

  function normalizeForwardElement(element) {
    if (!element || typeof element !== 'object') return null;
    var type = element.elementType;
    if (type === 1) {
      var t = element.textElement;
      if (!t || typeof t.content !== 'string') return null;
      var at = t.atType === undefined ? 0 : t.atType;
      if (at === 0) return { t: 1, at: 0, content: t.content };
      if (at === 1) return { t: 1, at: 1 };
      if (at === 2) return { t: 1, at: 2, uid: String(t.atUid), nt: String(t.atNtUid) };
      return null;
    }
    if (type === 6) {
      var face = element.faceElement;
      if (!face || !Number.isInteger(face.faceIndex)) return null;
      return { t: 6, index: face.faceIndex, ft: face.faceType === undefined ? 1 : face.faceType };
    }
    if (type === 7) {
      var reply = element.replyElement;
      if (!reply || typeof reply.replayMsgId !== 'string' ||
          typeof reply.replayMsgSeq !== 'string') return null;
      var out = { t: 7, id: reply.replayMsgId, seq: reply.replayMsgSeq };
      if (element.textElement && typeof element.textElement.content === 'string' &&
          element.textElement.content.length > 0) {
        out.text = element.textElement.content;
      }
      return out;
    }
    if (type === 10) {
      if (!element.arkElement || typeof element.arkElement.bytesData !== 'string') return null;
      try {
        var ark = JSON.parse(element.arkElement.bytesData);
        if (ark && typeof ark === 'object' && !Array.isArray(ark) &&
            ark.app === 'com.tencent.multimsg' && ark.meta && ark.meta.detail &&
            typeof ark.meta.detail.resid === 'string' && ark.meta.detail.resid.length > 0) {
          return { t: 16 };
        }
        return { t: 10, data: JSON.stringify(ark) };
      } catch (_) {
        return { t: 10, data: element.arkElement.bytesData };
      }
    }
    if (type === 14) {
      return element.markdownElement && typeof element.markdownElement.content === 'string'
        ? { t: 14, content: element.markdownElement.content } : null;
    }
    if (type === 16) {
      return element.multiForwardMsgElement &&
        typeof element.multiForwardMsgElement.resId === 'string' &&
        element.multiForwardMsgElement.resId.length > 0
        ? { t: 16 } : null;
    }
    if (type === 2) {
      var pic = element.picElement;
      return pic && typeof pic.md5HexStr === 'string' && pic.fileSize !== undefined &&
        Number.isInteger(pic.picWidth) && Number.isInteger(pic.picHeight)
        ? {
          t: 2, md5: pic.md5HexStr.toLowerCase(), size: String(pic.fileSize),
          w: pic.picWidth, h: pic.picHeight,
        } : null;
    }
    if (type === 4) {
      var ptt = element.pttElement;
      return ptt && typeof ptt.md5HexStr === 'string' && ptt.fileSize !== undefined
        ? { t: 4, md5: ptt.md5HexStr.toLowerCase(), size: String(ptt.fileSize) } : null;
    }
    if (type === 5) {
      var video = element.videoElement;
      return video && typeof video.videoMd5 === 'string' && video.fileSize !== undefined
        ? {
          t: 5, md5: video.videoMd5.toLowerCase(), size: String(video.fileSize),
          w: video.fileWidth === undefined ? null : video.fileWidth,
          h: video.fileHeight === undefined ? null : video.fileHeight,
        } : null;
    }
    if (type === 3) {
      var file = element.fileElement;
      return file && typeof file.fileName === 'string' && typeof file.fileMd5 === 'string' &&
        file.fileSize !== undefined
        ? {
          t: 3, name: file.fileName, md5: file.fileMd5.toLowerCase(),
          size: String(file.fileSize),
        } : null;
    }
    return null;
  }

  function forwardElementsReason(expected, got, index) {
    if (!Array.isArray(expected) || !Array.isArray(got)) {
      return 'forward_element_count_' + index;
    }
    if (expected.length !== got.length) {
      return 'forward_element_count_' + index + '_' + got.length + '_' + expected.length;
    }
    for (var j = 0; j < expected.length; j++) {
      var left = normalizeForwardElement(expected[j]);
      var right = normalizeForwardElement(got[j]);
      if (!left) return 'forward_expected_shape_' + index + '_' + j;
      if (!right) return 'forward_actual_shape_' + index + '_' + j;
      if (JSON.stringify(left) !== JSON.stringify(right)) {
        return 'forward_element_mismatch_' + index + '_' + j + '_' + left.t + '_' + right.t + '_' +
          (left.t === right.t ? 'value' : 'type');
      }
    }
    return null;
  }

  function verifyForwardSend(pending, rawCard) {
    if (pending.settled) return;
    if (!Array.isArray(pending.forwardExpected) || pending.forwardExpected.length === 0 ||
        !pending.forwardExpected.every(function (item) {
          return item && typeof item.id === 'string' && typeof item.senderUin === 'string' &&
            Array.isArray(item.elements);
        })) {
      settlePendingSend(pending, outcomeUnknown('forward_expectation_missing'));
      return;
    }
    var msg = S.QQ.msg;
    if (!msg || typeof msg.getMultiMsg !== 'function') {
      settlePendingSend(pending, outcomeUnknown('forward_expand_unavailable'));
      return;
    }
    try {
      Promise.resolve().then(function () {
        if (pending.settled || !pending.addId) return null;
        return msg.getMultiMsg({
          chatType: pending.chat,
          peerUid: pending.peerUid,
          guildId: '',
        }, pending.addId, pending.addId);
      }).then(function (value) {
        if (pending.settled) return;
        var list = value && value.result === 0 && Array.isArray(value.msgList) ? value.msgList : null;
        var reason = null;
        if (!list) reason = 'forward_result_shape';
        else if (list.length !== pending.forwardExpected.length) reason = 'forward_count_mismatch';
        if (!reason) {
          for (var i = 0; i < list.length; i++) {
            var expected = pending.forwardExpected[i];
            var node = list[i];
            if (!node || typeof node !== 'object') { reason = 'forward_node_missing_' + i; break; }
            if (typeof node.msgId !== 'string' || !node.msgId || node.msgId === '0') {
              reason = 'forward_node_identity_' + i; break;
            }
            var senderOk = node.senderUin === expected.senderUin ||
              ((node.senderUin === '0' || node.senderUin === '' || node.senderUin === undefined ||
                node.senderUin === null) &&
                typeof expected.senderUid === 'string' && expected.senderUid.length > 0 &&
                node.senderUid === expected.senderUid);
            if (!senderOk) { reason = 'forward_sender_mismatch_' + i; break; }
            var elementReason = forwardElementsReason(expected.elements, node.elements, i);
            if (elementReason) { reason = elementReason; break; }
          }
        }
        if (reason === null) {
          var cardRecord = normalizeRecord(rawCard, 'none');
          if (!cardRecord) {
            settlePendingSend(pending, outcomeUnknown('forward_card_shape'));
            return;
          }
          pending.readbackRecord = cardRecord;
          if (pending.promiseDone) {
            if (pending.promiseAccepted) {
              settlePendingSend(pending, outcomeSuccess(cardRecord.msgId));
            } else {
              settlePendingSend(pending, outcomeUnknown(pending.unknownReason || 'promise_rejected'));
            }
          }
          return;
        }
        settlePendingSend(pending, outcomeUnknown(reason));
      }, function () {
        if (!pending.settled) settlePendingSend(pending, outcomeUnknown('forward_expand_failed'));
      });
    } catch (_) {
      settlePendingSend(pending, outcomeUnknown('forward_expand_failed'));
    }
  }

  function resolveSelfSendWaiter(raw, source) {
    if (!raw || typeof raw !== 'object' || raw.chatType !== 1) return false;
    if (!Array.isArray(raw.elements) || raw.elements.length === 0) return false;
    if (typeof raw.peerUid !== 'string' || raw.senderUid !== raw.peerUid) return false;
    if (!nativeMessageId(raw.msgId)) return false;
    if (typeof raw.guildId !== 'string' || !raw.guildId) return false;
    if (raw.sendStatus !== 2 && raw.sendStatus !== 3) return false;
    if (!validUid(raw.peerUid)) return false;
    for (var i = 0; i < S.selfSendWaiters.length; i++) {
      var waiter = S.selfSendWaiters[i];
      if (waiter && !waiter.done && waiter.selfUid === raw.peerUid &&
          waiter.cookie === raw.guildId) {
        waiter.done = true;
        clearTimeout(waiter.timer);
        S.selfSendWaiters.splice(i, 1);
        waiter.resolve(raw.msgId);
        return true;
      }
    }
    return false;
  }

  function handleSendNotice(source, rawList) {
    var list = Array.isArray(rawList) ? rawList : [rawList];
    for (var n = 0; n < list.length && n < 128; n++) {
      var raw = list[n];
      if (!raw || typeof raw !== 'object') continue;
      var rawSenderUin = decimalString(raw.senderUin, true);
      if (!rawSenderUin || rawSenderUin !== S.account) continue;
      resolveSelfSendWaiter(raw, source);
      var rawChatType = raw.chatType;
      var rawPeerUid = rawChatType === 1 ? raw.peerUid : decimalString(raw.peerUid, true);
      var rawMsgId = decimalString(raw.msgId, true);
      if (!rawMsgId || (rawChatType !== 1 && rawChatType !== 2)) continue;
      S.pendingSends.forEach(function (pending) {
        if (pending.settled) return;
        if (rawChatType !== pending.chat || rawPeerUid !== pending.peerUid) return;
        if (!pending.forward) {
          if (pending.cookie && raw.guildId !== pending.cookie) {
            if (pending.kind === 'file' && !pending.fileCorr) pending.fileCorr = 'cookie';
            return;
          }
        }
        if (!matchesPendingNoticeElements(raw, pending)) {
          if (pending.kind === 'file' && !pending.fileCorr) pending.fileCorr = 'element_' + source;
          return;
        }
        if (pending.kind === 'file' && !pending.fileCorr) pending.fileCorr = 'matched_' + source;
        if (pending.forward) {
          if (source === 'add_send' || source === 'recv') {
            if (pending.addId && pending.addId !== rawMsgId) {
              settlePendingSend(pending, outcomeUnknown('multiple_add_send_ids'));
              return;
            }
            if (!pending.addId) pending.addId = rawMsgId;
            return;
          }
          if (source === 'update' &&
              (raw.sendStatus === 2 || raw.sendStatus === 3) &&
              !pending.readbackStarted) {
            if (!pending.addId) pending.addId = rawMsgId;
            if (pending.addId !== rawMsgId) return;
            pending.updateId = rawMsgId;
            pending.readbackStarted = true;
            verifyForwardSend(pending, raw);
          }
          return;
        }
        if (source === 'add_send' || source === 'recv') {
          if (pending.kind === 'image' || pending.kind === 'video' ||
              pending.kind === 'file' || pending.kind === 'voice') {
            var addElementId = positiveElementId(raw) || '';
            if (pending.kind !== 'file' && !addElementId) return;
            if (pending.addId) {
              if (pending.addId !== rawMsgId ||
                  (pending.kind !== 'file' && pending.addElementId &&
                    pending.addElementId !== addElementId)) {
                if (pending.kind === 'file') pending.fileCorr = 'multiple_add_send_ids';
                settlePendingSend(pending, outcomeUnknown('multiple_add_send_ids'));
                return;
              }
            } else {
              pending.addId = rawMsgId;
              pending.addElementId = addElementId;
            }
            if (pending.kind === 'file') pending.fileCorr = 'add_' + source;
          } else {
            if (pending.addId && pending.addId !== rawMsgId) {
              settlePendingSend(pending, outcomeUnknown('multiple_add_send_ids'));
              return;
            }
            if (!pending.addId) pending.addId = rawMsgId;
          }
          if (raw.sendStatus === 2 || raw.sendStatus === undefined || raw.sendStatus === null) {
            if (!pending.readbackStarted) startReadback(pending);
          }
        } else if (source === 'update') {
          if (raw.sendStatus !== 2) return;
          if (pending.kind !== 'file' && pending.addId && pending.addId !== rawMsgId) return;
          if (pending.kind === 'image' || pending.kind === 'video' ||
              pending.kind === 'file' || pending.kind === 'voice') {
            var updateElementId = positiveElementId(raw) || '';
            if (pending.kind !== 'file' && !updateElementId) return;
            if (pending.kind !== 'file' && pending.addElementId &&
                pending.addElementId !== updateElementId) return;
            if (pending.kind === 'file') pending.addId = rawMsgId;
            else if (!pending.addId) pending.addId = rawMsgId;
            if (!pending.addElementId) pending.addElementId = updateElementId;
            if (pending.kind === 'file') pending.fileCorr = 'update';
          } else if (!pending.addId) {
            pending.addId = rawMsgId;
          }
          if (!pending.readbackStarted) startReadback(pending);
        }
      });
    }
  }

  function handleIncomingList(source, rawList) {
    if (rawList === null || rawList === undefined) return;
    var list = Array.isArray(rawList) ? rawList : [rawList];
    if (source !== 'recv' && source !== 'update') return;
    for (var i = 0; i < list.length && i < 128; i++) {
      var raw = list[i];
      if (!raw || typeof raw !== 'object') continue;
      var selfSent = decimalString(raw.senderUin, true) === S.account;
      if (selfSent) {
        handleSendNotice(source, [raw]);
        continue;
      }
      var record = normalizeRecord(raw, 'inbound');
      if (!record) continue;
      if (source === 'update') {
        if (recordHasMedia(record)) continue;
        publishEvent(record, 'update', 'update', 'incoming');
      } else {
        publishEvent(record, 'recv', 'recv', 'incoming');
      }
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

  function parseDispatchText(d) {
    if (!d || typeof d !== 'object') return { ok: false, reason: 'invalid_dispatch' };
    if (!validRequestId(d.request_id)) return { ok: false, reason: 'invalid_dispatch' };
    var timeoutMs = parseTimeout(d.timeout_ms);
    var target = parseTarget(d.target, d.request_id);
    if (!target.ok) return { ok: false, request_id: d.request_id, reason: target.reason };
    if (typeof d.text !== 'string' || d.text.length === 0 ||
        utf8Bytes(d.text) > MAX_TEXT_BYTES) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_text' };
    }
    return {
      ok: true,
      request_id: d.request_id,
      kind: 'text',
      chat_type: target.kind === 'group' ? 2 : 1,
      peer_uin: target.peer,
      text: d.text,
      timeoutMs: timeoutMs,
    };
  }

  function parseRichTarget(d) {
    if (!validRequestId(d.request_id)) return { ok: false, reason: 'invalid_dispatch' };
    if (!d.scope || typeof d.scope !== 'object' || !scopeMatches(d.scope)) {
      return { ok: false, stale: true, request_id: d.request_id, reason: 'stale_scope' };
    }
    var chatType = d.chat_type;
    if ((chatType !== 1 && chatType !== 2) ||
        (d.peer_uin !== undefined && typeof d.peer_uin !== 'string')) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_target' };
    }
    var peerUin = decimalString(d.peer_uin, true);
    if (!peerUin || (chatType === 1 && peerUin === S.account)) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_target' };
    }
    return { ok: true, request_id: d.request_id, chat_type: chatType, peer_uin: peerUin };
  }

  function buildCustomForwardElements(segments, budget) {
    if (!Array.isArray(segments) || segments.length < 1 || segments.length > MAX_FORWARD_NODE_SEGMENTS) {
      return null;
    }
    var built = [];
    var jsonCount = 0;
    for (var i = 0; i < segments.length; i++) {
      var segment = segments[i];
      if (!segment || typeof segment !== 'object' || Array.isArray(segment)) return null;
      if (segment.type === 'text') {
        if (typeof segment.text !== 'string') return null;
        budget.bytes += utf8Bytes(segment.text);
        if (budget.bytes > MAX_TEXT_BYTES) return null;
        built.push({
          elementType: 1,
          elementId: '',
          textElement: { content: segment.text, atType: 0, atUid: '', atNtUid: '', atTinyId: '' },
        });
      } else if (segment.type === 'face') {
        if (!Number.isInteger(segment.id) || segment.id < 0 || segment.id > 2147483647) return null;
        built.push({ elementType: 6, elementId: '', faceElement: { faceIndex: segment.id, faceType: 1 } });
      } else if (segment.type === 'json') {
        if (typeof segment.data !== 'string' || segment.data.length === 0) return null;
        var parsed;
        try { parsed = JSON.parse(segment.data); } catch (_) { return null; }
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
        budget.bytes += utf8Bytes(segment.data);
        if (budget.bytes > MAX_TEXT_BYTES) return null;
        built.push({ elementType: 10, elementId: '', arkElement: { bytesData: segment.data } });
        jsonCount += 1;
      } else {
        return null;
      }
    }
    if (built.length === 0 || (jsonCount > 0 && segments.length !== 1)) return null;
    return built;
  }

  function parseDispatchRich(d) {
    if (!d || typeof d !== 'object') return { ok: false, reason: 'invalid_dispatch' };
    var target = parseRichTarget(d);
    if (!target.ok) return target;
    var timeoutMs = parseTimeout(d.timeout_ms);
    if (!Array.isArray(d.segments) || d.segments.length < 1 || d.segments.length > MAX_RICH_SEGMENTS) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_rich_request' };
    }
    var segments = d.segments;
    var forwardSegment = segments.length === 1 && segments[0] &&
      segments[0].type === 'forward' ? segments[0] : null;
    if (forwardSegment) {
      var nodes = forwardSegment.nodes;
      if (!Array.isArray(nodes) || nodes.length < 1 || nodes.length > MAX_FORWARD_MESSAGES) {
        return { ok: false, request_id: d.request_id, reason: 'invalid_forward' };
      }
      var source = null;
      var sourceConsistent = true;
      var allExisting = true;
      var budget = { bytes: 0 };
      var forwardNodes = [];
      for (var i = 0; i < nodes.length; i++) {
        var node = nodes[i];
        if (!node || typeof node !== 'object' || Array.isArray(node)) {
          return { ok: false, request_id: d.request_id, reason: 'invalid_forward' };
        }
        if (node.kind === 'existing') {
          if (!nativeMessageId(node.native_id) ||
              (node.chat_type !== 1 && node.chat_type !== 2) ||
              typeof node.peer_uid !== 'string' || node.peer_uid.length === 0 ||
              node.peer_uid.length > 128) {
            return { ok: false, request_id: d.request_id, reason: 'invalid_forward' };
          }
          if (source === null) source = { chatType: node.chat_type, peerUid: node.peer_uid };
          else if (source.chatType !== node.chat_type || source.peerUid !== node.peer_uid) {
            sourceConsistent = false;
          }
          forwardNodes.push({
            kind: 'existing',
            native_id: node.native_id,
            chat_type: node.chat_type,
            peer_uid: node.peer_uid,
          });
        } else if (node.kind === 'custom') {
          allExisting = false;
          if (node.nickname !== undefined &&
              (typeof node.nickname !== 'string' || node.nickname.length === 0 ||
                utf8Bytes(node.nickname) > 256 || /[\u0000-\u001f\u007f]/.test(node.nickname))) {
            return { ok: false, request_id: d.request_id, reason: 'invalid_forward' };
          }
          var built = buildCustomForwardElements(node.segments, budget);
          if (!built) return { ok: false, request_id: d.request_id, reason: 'invalid_forward' };
          forwardNodes.push({
            kind: 'custom',
            elements: built,
            nickname: typeof node.nickname === 'string' ? node.nickname : '',
          });
        } else {
          return { ok: false, request_id: d.request_id, reason: 'invalid_forward' };
        }
      }
      if (budget.bytes > MAX_TEXT_BYTES) {
        return { ok: false, request_id: d.request_id, reason: 'forward_text_too_large' };
      }
      return {
        ok: true,
        request_id: d.request_id,
        kind: 'forward',
        chat_type: target.chat_type,
        peer_uin: target.peer_uin,
        timeoutMs: timeoutMs,
        forwardNodes: forwardNodes,
        directSource: allExisting && sourceConsistent ? source : null,
      };
    }
    var plainTextOnly = segments.every(function (segment) {
      return segment && typeof segment === 'object' && segment.type === 'text' &&
        typeof segment.text === 'string';
    });
    if (plainTextOnly) {
      var plain = '';
      for (var p = 0; p < segments.length; p++) plain += segments[p].text;
      if (plain.length === 0 || utf8Bytes(plain) > MAX_TEXT_BYTES) {
        return { ok: false, request_id: d.request_id, reason: 'invalid_text' };
      }
      return {
        ok: true,
        request_id: d.request_id,
        kind: 'rich',
        chat_type: target.chat_type,
        peer_uin: target.peer_uin,
        timeoutMs: timeoutMs,
        elements: [{
          elementType: 1,
          elementId: '',
          textElement: { content: plain, atType: 0, atUid: '', atNtUid: '', atTinyId: '' },
        }],
        expectedElements: [{ elementType: 1, atType: 0, content: plain }],
      };
    }
    var elements = [];
    var expected = [];
    var textBytes = 0;
    var jsonCount = 0;
    var forwardCount = 0;
    for (var s = 0; s < segments.length; s++) {
      var segment = segments[s];
      if (!segment || typeof segment !== 'object' || Array.isArray(segment)) {
        return { ok: false, request_id: d.request_id, reason: 'invalid_rich_segment' };
      }
      if (segment.type === 'text') {
        if (typeof segment.text !== 'string') {
          return { ok: false, request_id: d.request_id, reason: 'invalid_rich_segment' };
        }
        textBytes += utf8Bytes(segment.text);
        elements.push({
          elementType: 1,
          elementId: '',
          textElement: { content: segment.text, atType: 0, atUid: '', atNtUid: '', atTinyId: '' },
        });
        expected.push({ elementType: 1, atType: 0, content: segment.text });
      } else if (segment.type === 'mention') {
        if (target.chat_type !== 2 || typeof segment.name !== 'string' ||
            segment.name.length === 0 || typeof segment.qq !== 'string' ||
            typeof segment.uid !== 'string') {
          return { ok: false, request_id: d.request_id, reason: 'invalid_mention' };
        }
        if (segment.qq === 'all') {
          if (segment.uid !== 'all') {
            return { ok: false, request_id: d.request_id, reason: 'invalid_mention' };
          }
          elements.push({
            elementType: 1,
            elementId: '',
            textElement: {
              content: '@全体成员', atType: 1, atUid: 'all', atNtUid: 'all', atTinyId: '',
            },
          });
          expected.push({ elementType: 1, atType: 1 });
        } else {
          if (!validUin(segment.qq) || !validUid(segment.uid)) {
            return { ok: false, request_id: d.request_id, reason: 'invalid_mention' };
          }
          textBytes += utf8Bytes('@' + segment.name);
          elements.push({
            elementType: 1,
            elementId: '',
            textElement: {
              content: '@' + segment.name, atType: 2, atUid: segment.qq,
              atNtUid: segment.uid, atTinyId: '',
            },
          });
          expected.push({
            elementType: 1, atType: 2, atUid: segment.qq, atNtUid: segment.uid,
          });
        }
      } else if (segment.type === 'reply') {
        var replyTarget = segment.target;
        if (!replyTarget || typeof replyTarget !== 'object' ||
            replyTarget.peer_chat_type !== target.chat_type ||
            replyTarget.peer_uin !== target.peer_uin ||
            !forwardPosDec(replyTarget.replay_msg_id) ||
            !forwardPosDec(replyTarget.replay_msg_seq) ||
            !validUin(replyTarget.sender_uin) ||
            typeof replyTarget.peer_uid !== 'string' ||
            (target.chat_type === 1 ? !validUid(replyTarget.peer_uid) :
              !forwardPosDec(replyTarget.peer_uid))) {
          return { ok: false, request_id: d.request_id, reason: 'invalid_reply' };
        }
        var replyElement = {
          replayMsgSeq: replyTarget.replay_msg_seq,
          replayMsgId: replyTarget.replay_msg_id,
          senderUin: replyTarget.sender_uin,
          senderUinStr: replyTarget.sender_uin,
          _replyMsgPeer: { chatType: target.chat_type, peerUid: replyTarget.peer_uid },
        };
        if (replyTarget.reply_msg_client_seq !== undefined &&
            replyTarget.reply_msg_client_seq !== null) {
          if (typeof replyTarget.reply_msg_client_seq !== 'string' ||
              !/^[0-9]{1,20}$/.test(replyTarget.reply_msg_client_seq)) {
            return { ok: false, request_id: d.request_id, reason: 'invalid_reply' };
          }
          replyElement.replyMsgClientSeq = replyTarget.reply_msg_client_seq;
        } else if (target.chat_type === 1) {
          return { ok: false, request_id: d.request_id, reason: 'invalid_reply' };
        }
        elements.push({ elementType: 7, elementId: '', replyElement: replyElement });
        expected.push({
          elementType: 7,
          replayMsgId: replyTarget.replay_msg_id,
          replayMsgSeq: replyTarget.replay_msg_seq,
        });
      } else if (segment.type === 'face') {
        if (!Number.isInteger(segment.id) || segment.id < 0 || segment.id > 2147483647) {
          return { ok: false, request_id: d.request_id, reason: 'invalid_face' };
        }
        elements.push({
          elementType: 6,
          elementId: '',
          faceElement: { faceIndex: segment.id, faceType: 1 },
        });
        expected.push({ elementType: 6, faceIndex: segment.id, faceType: 1 });
      } else if (segment.type === 'json') {
        if (typeof segment.data !== 'string' || segment.data.length === 0) {
          return { ok: false, request_id: d.request_id, reason: 'invalid_json' };
        }
        var parsedJson;
        try { parsedJson = JSON.parse(segment.data); } catch (_) {
          return { ok: false, request_id: d.request_id, reason: 'invalid_json' };
        }
        if (!parsedJson || typeof parsedJson !== 'object' || Array.isArray(parsedJson)) {
          return { ok: false, request_id: d.request_id, reason: 'invalid_json' };
        }
        textBytes += utf8Bytes(segment.data);
        elements.push({
          elementType: 10,
          elementId: '',
          arkElement: { bytesData: segment.data },
        });
        expected.push({ elementType: 10, bytesData: segment.data });
        jsonCount += 1;
      } else if (segment.type === 'markdown') {
        return { ok: false, request_id: d.request_id, reason: 'unsupported_rich_segment' };
      } else if (segment.type === 'forward') {
        forwardCount += 1;
        return { ok: false, request_id: d.request_id, reason: 'invalid_forward' };
      } else {
        return { ok: false, request_id: d.request_id, reason: 'unsupported_rich_segment' };
      }
    }
    if (textBytes > MAX_TEXT_BYTES) {
      return { ok: false, request_id: d.request_id, reason: 'rich_text_too_large' };
    }
    if ((jsonCount > 0 || forwardCount > 0) && segments.length !== 1) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_rich_segment' };
    }
    return {
      ok: true,
      request_id: d.request_id,
      kind: 'rich',
      chat_type: target.chat_type,
      peer_uin: target.peer_uin,
      timeoutMs: timeoutMs,
      elements: elements,
      expectedElements: expected,
    };
  }

  function parseDispatchVoice(d, group) {
    if (!d || typeof d !== 'object') return { ok: false, reason: 'invalid_dispatch' };
    if (!validRequestId(d.request_id)) return { ok: false, reason: 'invalid_dispatch' };
    if (!d.scope || typeof d.scope !== 'object' || !scopeMatches(d.scope)) {
      return { ok: false, stale: true, request_id: d.request_id, reason: 'stale_scope' };
    }
    var timeoutMs = parseTimeout(d.timeout_ms);
    var peerUin = decimalString(group ? d.group_id : d.peer_uin, true);
    if (!peerUin || (!group && peerUin === S.account)) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_voice_request' };
    }
    var silk = bytesFromJsonArray(d.silk, 128 * 1024);
    if (!silk || silk.length === 0) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_voice_request' };
    }
    return {
      ok: true,
      request_id: d.request_id,
      kind: 'voice',
      chat_type: group ? 2 : 1,
      peer_uin: peerUin,
      timeoutMs: timeoutMs,
      voiceBytes: silk,
    };
  }

  function parseDispatchImage(d) {
    if (!d || typeof d !== 'object') return { ok: false, reason: 'invalid_dispatch' };
    if (!validRequestId(d.request_id)) return { ok: false, reason: 'invalid_dispatch' };
    if (!d.scope || typeof d.scope !== 'object' || !scopeMatches(d.scope)) {
      return { ok: false, stale: true, request_id: d.request_id, reason: 'stale_scope' };
    }
    var timeoutMs = parseTimeout(d.timeout_ms);
    var target = parseRichTarget(d);
    if (!target.ok) return target;
    var bytes = bytesFromJsonArray(d.png, MAX_IMAGE_SEND_BYTES);
    if (!bytes || bytes.length < 1) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_image_request' };
    }
    var meta = imageInspectHeader(bytes);
    if (!meta || !IMAGE_SEND_SPEC[meta.format] ||
        bytes.length < imageMinBytes(meta.format) ||
        bytes.length > MAX_IMAGE_SEND_BYTES ||
        !imageFormatAllowedOutbound(target.chat_type, meta.format)) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_image_request' };
    }
    if (!Number.isInteger(meta.width) || meta.width < 1 || meta.width > 32768 ||
        !Number.isInteger(meta.height) || meta.height < 1 || meta.height > 32768 ||
        meta.width * meta.height > 100000000) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_image_request' };
    }
    var spec = IMAGE_SEND_SPEC[meta.format];
    return {
      ok: true,
      request_id: d.request_id,
      kind: 'image',
      chat_type: target.chat_type,
      peer_uin: target.peer_uin,
      timeoutMs: timeoutMs,
      image: {
        bytes: bytes,
        format: meta.format,
        width: meta.width,
        height: meta.height,
        extension: spec.extension,
        picType: spec.picType,
        size: bytes.length,
        md5: crypto.createHash('md5').update(bytes).digest('hex'),
        sha256: crypto.createHash('sha256').update(bytes).digest('hex'),
      },
    };
  }

  function parseDispatchVideo(d) {
    if (!d || typeof d !== 'object') return { ok: false, reason: 'invalid_dispatch' };
    if (!validRequestId(d.request_id)) return { ok: false, reason: 'invalid_dispatch' };
    if (!d.scope || typeof d.scope !== 'object' || !scopeMatches(d.scope)) {
      return { ok: false, stale: true, request_id: d.request_id, reason: 'stale_scope' };
    }
    var timeoutMs = parseTimeout(d.timeout_ms);
    var target = parseRichTarget(d);
    if (!target.ok) return target;
    if (!hex64(d.video_sha256) || !hex64(d.thumb_sha256) ||
        !Number.isInteger(d.size) || d.size < 24 || d.size > MAX_VIDEO_BYTES ||
        !Number.isInteger(d.thumb_size) || d.thumb_size < 33 || d.thumb_size > MAX_VIDEO_THUMB_BYTES ||
        !Number.isInteger(d.width) || d.width < 1 || d.width > 32768 ||
        !Number.isInteger(d.height) || d.height < 1 || d.height > 32768 ||
        d.width * d.height > 100000000 ||
        !Number.isInteger(d.duration_ms) || d.duration_ms < 1 || d.duration_ms > 3600000 ||
        typeof d.video_path !== 'string' || typeof d.thumb_path !== 'string' ||
        d.video_path.length === 0 || d.video_path.length > 1024 ||
        d.thumb_path.length === 0 || d.thumb_path.length > 1024) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_video_request' };
    }
    return {
      ok: true,
      request_id: d.request_id,
      kind: 'video',
      chat_type: target.chat_type,
      peer_uin: target.peer_uin,
      timeoutMs: timeoutMs,
      video: {
        videoPath: d.video_path,
        thumbPath: d.thumb_path,
        videoSha256: d.video_sha256,
        thumbSha256: d.thumb_sha256,
        size: d.size,
        thumbSize: d.thumb_size,
        width: d.width,
        height: d.height,
        durationMs: d.duration_ms,
      },
    };
  }

  function parseDispatchFile(d) {
    if (!d || typeof d !== 'object') return { ok: false, reason: 'invalid_dispatch' };
    if (!validRequestId(d.request_id)) return { ok: false, reason: 'invalid_dispatch' };
    if (!d.scope || typeof d.scope !== 'object' || !scopeMatches(d.scope)) {
      return { ok: false, stale: true, request_id: d.request_id, reason: 'stale_scope' };
    }
    var timeoutMs = parseTimeout(d.timeout_ms);
    var target = parseRichTarget(d);
    if (!target.ok) return target;
    if (typeof d.file_name !== 'string' || !validFileName(d.file_name) ||
        !validFileExtensionAllowed(d.file_name) ||
        !hex64(d.file_sha256) ||
        !Number.isInteger(d.size) || d.size < 1 || d.size > MAX_FILE_BYTES ||
        typeof d.file_path !== 'string' || d.file_path.length === 0 || d.file_path.length > 1024) {
      return { ok: false, request_id: d.request_id, reason: 'invalid_file_request' };
    }
    return {
      ok: true,
      request_id: d.request_id,
      kind: 'file',
      chat_type: target.chat_type,
      peer_uin: target.peer_uin,
      timeoutMs: timeoutMs,
      file: {
        filePath: d.file_path,
        name: d.file_name,
        sha256: d.file_sha256,
        size: d.size,
      },
    };
  }

  function normalizeSpoolPath(value) {
    if (typeof value !== 'string' || value.length === 0 || value.length > 1024) return null;
    var normalized = path.normalize(value);
    if (!path.isAbsolute(normalized)) return null;
    var base = path.basename(normalized);
    if (!/^[A-Za-z0-9._-]{1,128}$/.test(base)) return null;
    var stat = fs.lstatSync(normalized);
    if (stat.isSymbolicLink() || !stat.isFile()) return null;
    var real = fs.realpathSync(normalized);
    if (typeof real !== 'string' || !path.isAbsolute(real)) return null;
    return { value: normalized, real: real, stat: stat };
  }

  function readExactFile(filePath, expectedSize) {
    var fd = fs.openSync(filePath, 'r');
    try {
      var opened = fs.fstatSync(fd);
      if (!opened.isFile() || opened.size !== expectedSize) return null;
      var bytes = Buffer.alloc(expectedSize);
      var offset = 0;
      while (offset < bytes.length) {
        var count = fs.readSync(fd, bytes, offset, bytes.length - offset, offset);
        if (!count) return null;
        offset += count;
      }
      if (fs.fstatSync(fd).size !== expectedSize) return null;
      return bytes;
    } finally {
      fs.closeSync(fd);
    }
  }

  function writeVerifiedFile(dest, bytes, sha256Hex) {
    try {
      fs.writeFileSync(dest, bytes, { flag: 'wx' });
    } catch (error) {
      if (!error || error.code !== 'EEXIST') throw error;
    }
    var entry = fs.lstatSync(dest);
    if (!entry.isFile() || entry.size !== bytes.length || !samePath(fs.realpathSync(dest), dest)) {
      return false;
    }
    var stored = readExactFile(dest, bytes.length);
    return !!stored && crypto.createHash('sha256').update(stored).digest('hex') === sha256Hex;
  }

  function rawCachePath(service, request) {
    if (!service || typeof service.getRichMediaFilePathForGuild !== 'function') {
      throw new Error('native_media_api_unavailable');
    }
    var rawDest = service.getRichMediaFilePathForGuild(request);
    var rawPath = rawDest;
    if (rawDest && typeof rawDest === 'object') {
      var keys = ['filePath', 'path', 'file_path', 'filepath'];
      for (var i = 0; i < keys.length; i++) {
        if (typeof rawDest[keys[i]] === 'string') { rawPath = rawDest[keys[i]]; break; }
      }
    }
    if (typeof rawPath !== 'string') throw new Error('invalid_media_storage');
    var dest = path.normalize(rawPath);
    if (!path.isAbsolute(dest)) throw new Error('invalid_media_storage');
    return dest;
  }

  function prepareParentDirectory(dest) {
    var parent = path.dirname(dest);
    fs.mkdirSync(parent, { recursive: true });
    var realParent = fs.realpathSync(parent);
    if (typeof realParent !== 'string' || !path.isAbsolute(realParent)) {
      throw new Error('invalid_media_storage');
    }
    return realParent;
  }

  function prepareImageElement(pending) {
    var image = pending.image;
    var msg = S.QQ.msg;
    var name = image.md5 + '.' + image.extension;
    var rawDest = rawCachePath(msg, {
      md5HexStr: image.md5,
      fileName: name,
      elementType: 2,
      elementSubType: 0,
      thumbSize: 0,
      needCreate: true,
      downloadType: 1,
      file_uuid: '',
    });
    if (!samePath(path.basename(rawDest), name)) throw new Error('invalid_image_storage_basename');
    var realParent = prepareParentDirectory(rawDest);
    var dest = path.join(realParent, name);
    if (!writeVerifiedFile(dest, image.bytes, image.sha256)) {
      throw new Error('image_storage_mismatch');
    }
    pending.element = {
      elementType: 2,
      elementId: '',
      picElement: {
        md5HexStr: image.md5,
        fileSize: String(image.size),
        picWidth: image.width,
        picHeight: image.height,
        fileName: name,
        sourcePath: dest,
        original: true,
        picType: image.picType,
        picSubType: 0,
        fileUuid: '',
        fileSubId: '',
        thumbFileSize: 0,
        summary: '',
      },
    };
  }

  function prepareVoiceElement(pending) {
    var voice = pending.voice;
    var bytes = voice.bytes;
    var md5 = crypto.createHash('md5').update(bytes).digest('hex');
    var sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
    voice.md5 = md5;
    voice.size = bytes.length;
    var name = md5 + '.silk';
    var rawDest = rawCachePath(S.QQ.msg, {
      md5HexStr: md5,
      fileName: name,
      elementType: 4,
      elementSubType: 0,
      thumbSize: 0,
      needCreate: true,
      downloadType: 1,
      file_uuid: '',
    });
    if (!samePath(path.basename(rawDest), name)) throw new Error('invalid_voice_storage_basename');
    var realParent = prepareParentDirectory(rawDest);
    var dest = path.join(realParent, name);
    if (!writeVerifiedFile(dest, bytes, sha256)) throw new Error('voice_storage_mismatch');
    pending.element = {
      elementType: 4,
      elementId: '',
      pttElement: {
        fileName: name,
        filePath: dest,
        md5HexStr: md5,
        fileSize: String(bytes.length),
        duration: 1,
        formatType: 1,
        voiceType: 1,
        voiceChangeType: 0,
        canConvert2Text: true,
        waveAmplitudes: [0, 18, 9, 23, 16, 17, 16, 15, 44, 17, 24, 20, 14, 15, 17],
        fileSubId: '',
        playState: 1,
        autoConvertText: 0,
        storeID: 0,
        otherBusinessInfo: { aiVoiceType: 0 },
      },
    };
  }

  function prepareFileElement(pending) {
    var file = pending.file;
    var spool = null;
    try { spool = normalizeSpoolPath(file.filePath); } catch (_) { spool = null; }
    if (!spool) throw new Error('invalid_file_spool_path');
    if (spool.stat.size !== file.size) throw new Error('file_spool_size_mismatch');
    var bytes = readExactFile(spool.real, file.size);
    if (!bytes || bytes.length < 1) throw new Error('file_spool_size_mismatch');
    if (crypto.createHash('sha256').update(bytes).digest('hex') !== file.sha256) {
      throw new Error('file_spool_hash_mismatch');
    }
    var md5 = crypto.createHash('md5').update(bytes).digest('hex');
    file.md5 = md5;
    var name = file.name;
    var rawDest = rawCachePath(S.QQ.msg, {
      md5HexStr: md5,
      fileName: name,
      elementType: 3,
      elementSubType: 0,
      thumbSize: 0,
      needCreate: true,
      downloadType: 1,
      file_uuid: '',
    });
    var basename = path.basename(rawDest);
    var ext = path.extname(name);
    if (!/^[^\/\\\u0000-\u001f\u007f]{1,255}$/.test(basename) ||
        !(samePath(basename, name) || samePath(basename, md5) ||
          (ext && samePath(basename, md5 + ext)))) {
      throw new Error('invalid_file_storage_basename');
    }
    var realParent = prepareParentDirectory(rawDest);
    var dest = path.join(realParent, basename);
    if (!writeVerifiedFile(dest, bytes, file.sha256)) throw new Error('file_storage_mismatch');
    pending.element = {
      elementType: 3,
      elementId: '',
      fileElement: {
        fileName: name,
        folderId: '',
        filePath: dest,
        fileSize: String(file.size),
      },
    };
  }

  function prepareVideoElement(pending) {
    var video = pending.video;
    var videoSpool = null;
    var thumbSpool = null;
    try {
      videoSpool = normalizeSpoolPath(video.videoPath);
      thumbSpool = normalizeSpoolPath(video.thumbPath);
    } catch (_) {
      videoSpool = null;
      thumbSpool = null;
    }
    if (!videoSpool || !thumbSpool) throw new Error('invalid_video_spool_path');
    if (videoSpool.stat.size !== video.size || thumbSpool.stat.size !== video.thumbSize) {
      throw new Error('video_spool_size_mismatch');
    }
    var videoBytes = readExactFile(videoSpool.real, video.size);
    var thumbBytes = readExactFile(thumbSpool.real, video.thumbSize);
    if (!videoBytes || !thumbBytes) throw new Error('video_spool_size_mismatch');
    if (crypto.createHash('sha256').update(videoBytes).digest('hex') !== video.videoSha256 ||
        crypto.createHash('sha256').update(thumbBytes).digest('hex') !== video.thumbSha256) {
      throw new Error('video_spool_hash_mismatch');
    }
    if (videoBytes.length < 24 || videoBytes.subarray(4, 8).toString('ascii') !== 'ftyp') {
      throw new Error('invalid_video_file');
    }
    if (thumbBytes.subarray(0, 8).toString('hex') !== '89504e470d0a1a0a') {
      throw new Error('invalid_video_thumbnail');
    }
    var md5 = crypto.createHash('md5').update(videoBytes).digest('hex');
    var thumbMd5 = crypto.createHash('md5').update(thumbBytes).digest('hex');
    var name = md5 + '.mp4';
    var rawDest = rawCachePath(S.QQ.msg, {
      md5HexStr: md5,
      fileName: name,
      elementType: 5,
      elementSubType: 0,
      thumbSize: 0,
      needCreate: true,
      downloadType: 1,
      file_uuid: '',
    });
    if (!samePath(path.basename(rawDest), name)) throw new Error('invalid_video_storage_basename');
    var realParent = prepareParentDirectory(rawDest);
    var dest = path.join(realParent, name);
    if (!writeVerifiedFile(dest, videoBytes, video.videoSha256)) {
      throw new Error('video_storage_mismatch');
    }
    var thumbDirRaw = path.basename(realParent).toLowerCase() === 'ori'
      ? path.join(path.dirname(realParent), 'Thumb')
      : realParent;
    fs.mkdirSync(thumbDirRaw, { recursive: true });
    var realThumbDir = fs.realpathSync(thumbDirRaw);
    if (typeof realThumbDir !== 'string' || !path.isAbsolute(realThumbDir)) {
      throw new Error('invalid_video_thumb_parent');
    }
    var thumbName = md5 + '_0.png';
    var thumbDest = path.join(realThumbDir, thumbName);
    if (!writeVerifiedFile(thumbDest, thumbBytes, video.thumbSha256)) {
      throw new Error('video_thumb_storage_mismatch');
    }
    video.md5 = md5;
    video.thumbMd5 = thumbMd5;
    pending.element = {
      elementType: 5,
      elementId: '',
      videoElement: {
        fileName: name,
        filePath: dest,
        videoMd5: md5,
        thumbMd5: thumbMd5,
        fileTime: video.durationMs / 1000,
        thumbPath: new Map([[0, thumbDest]]),
        thumbSize: video.thumbSize,
        thumbWidth: video.width,
        thumbHeight: video.height,
        fileSize: String(video.size),
      },
    };
  }

  function resolveMemberUid(profile, peerUin, deadline) {
    return new Promise(function (resolve) {
      var call;
      try {
        call = profile.getUidByUin('FriendsServiceImpl', [peerUin]);
      } catch (_) {
        resolve({ error: 'private_uid_mapping_failed' });
        return;
      }
      bounded(Promise.resolve(call), deadline).then(function (result) {
        if (result.timedOut) { resolve({ error: 'private_uid_mapping_timeout' }); return; }
        if (result.rejected) { resolve({ error: 'private_uid_mapping_failed' }); return; }
        var mapped = result.value;
        if (!isMapLike(mapped) || !Map.prototype.has.call(mapped, peerUin)) {
          resolve({ error: 'private_uid_mapping_missing' });
          return;
        }
        var peerUid = Map.prototype.get.call(mapped, peerUin);
        if (!validUid(peerUid)) { resolve({ error: 'private_uid_mapping_invalid' }); return; }
        resolve({ uid: peerUid });
      });
    });
  }

  async function resolveSelfUid(deadline) {
    var profile = S.QQ.profile;
    if (!profile) return null;
    try {
      if (typeof profile.getSelfStatus === 'function') {
        var selfResult = await bounded(Promise.resolve(profile.getSelfStatus()), deadline);
        if (!selfResult.timedOut && !selfResult.rejected && selfResult.value &&
            validUid(selfResult.value.uid)) {
          return selfResult.value.uid;
        }
      }
    } catch (_) {}
    if (typeof profile.getUidByUin !== 'function') return null;
    try {
      var mapping = await bounded(
        Promise.resolve(profile.getUidByUin('FriendsServiceImpl', [S.account])), deadline);
      if (mapping.timedOut || mapping.rejected || !isMapLike(mapping.value)) return null;
      var uid = Map.prototype.get.call(mapping.value, S.account);
      return validUid(uid) ? uid : null;
    } catch (_) {
      return null;
    }
  }

  function sendSelfElements(pending, elements, selfUid, deadline) {
    return new Promise(function (resolve, reject) {
      if (S.selfSendWaiters.length >= 128) { reject(new Error('waiter_capacity')); return; }
      var cookie;
      try {
        var msf = S.QQ.session && typeof S.QQ.session.getMSFService === 'function'
          ? S.QQ.session.getMSFService() : null;
        var serverTime = msf && typeof msf.getServerTime === 'function' ? msf.getServerTime() : null;
        if (typeof serverTime !== 'string' || !serverTime || serverTime === '0') {
          reject(new Error('server_time_unavailable')); return;
        }
        cookie = S.QQ.msg.generateMsgUniqueId(1, serverTime);
        if (claimCookie(cookie) !== 'ok') { reject(new Error('invalid_cookie')); return; }
      } catch (_) {
        reject(new Error('cookie_preparation_failed')); return;
      }
      var waiter = { cookie: cookie, selfUid: selfUid, resolve: resolve, reject: reject, done: false };
      var remaining = Math.max(1, deadline - Date.now());
      waiter.timer = setTimeout(function () {
        if (waiter.done) return;
        waiter.done = true;
        var index = S.selfSendWaiters.indexOf(waiter);
        if (index >= 0) S.selfSendWaiters.splice(index, 1);
        reject(new Error('self_send_timeout'));
      }, remaining);
      S.selfSendWaiters.push(waiter);
      try {
        var promise = S.QQ.msg.sendMsg('0', { chatType: 1, peerUid: selfUid, guildId: cookie },
          elements, new Map());
        Promise.resolve(promise).then(function () {
          if (waiter.done) return;
          if (S.stopping || Date.now() >= deadline) {
            waiter.done = true;
            clearTimeout(waiter.timer);
            var index = S.selfSendWaiters.indexOf(waiter);
            if (index >= 0) S.selfSendWaiters.splice(index, 1);
            reject(new Error('self_send_stopped'));
          }
        }, function () {
          if (waiter.done) return;
          waiter.done = true;
          clearTimeout(waiter.timer);
          var index = S.selfSendWaiters.indexOf(waiter);
          if (index >= 0) S.selfSendWaiters.splice(index, 1);
          reject(new Error('self_send_rejected'));
        });
      } catch (_) {
        waiter.done = true;
        clearTimeout(waiter.timer);
        var index = S.selfSendWaiters.indexOf(waiter);
        if (index >= 0) S.selfSendWaiters.splice(index, 1);
        reject(new Error('self_send_threw'));
      }
    });
  }

  function fetchExistingExpected(node, sourcePeer) {
    return new Promise(function (resolve) {
      try {
        if (!S.QQ.msg || typeof S.QQ.msg.getMsgsByMsgId !== 'function') { resolve(null); return; }
        Promise.resolve(S.QQ.msg.getMsgsByMsgId({
          chatType: sourcePeer.chatType,
          peerUid: sourcePeer.peerUid,
          guildId: '',
        }, [node.native_id])).then(function (value) {
          try {
            if (!value || value.result !== 0 || !Array.isArray(value.msgList) ||
                value.msgList.length !== 1) { resolve(null); return; }
            var record = value.msgList[0];
            if (!record || record.msgId !== node.native_id ||
                typeof record.senderUin !== 'string' || !validUin(record.senderUin) ||
                !Array.isArray(record.elements) || record.elements.length < 1 ||
                record.elements.length > 128) { resolve(null); return; }
            var owned;
            try { owned = JSON.parse(JSON.stringify(record.elements)); } catch (_) { owned = null; }
            if (!owned) { resolve(null); return; }
            resolve({
              kind: 'existing',
              id: record.msgId,
              senderUin: record.senderUin,
              senderUid: typeof record.senderUid === 'string' ? record.senderUid : '',
              elements: owned,
            });
          } catch (_) { resolve(null); }
        }, function () { resolve(null); });
      } catch (_) { resolve(null); }
    });
  }

  function fetchCloneElements(node) {
    return new Promise(function (resolve) {
      try {
        if (!S.QQ.msg || typeof S.QQ.msg.getMsgsByMsgId !== 'function') { resolve(null); return; }
        Promise.resolve(S.QQ.msg.getMsgsByMsgId({
          chatType: node.chat_type,
          peerUid: node.peer_uid,
          guildId: '',
        }, [node.native_id])).then(function (value) {
          if (!value || value.result !== 0 || !Array.isArray(value.msgList) ||
              value.msgList.length !== 1) { resolve(null); return; }
          var record = value.msgList[0];
          if (!record || record.msgId !== node.native_id ||
              !Array.isArray(record.elements) || record.elements.length === 0) {
            resolve(null); return;
          }
          var owned;
          try { owned = JSON.parse(JSON.stringify(record.elements)); } catch (_) { owned = null; }
          resolve(owned);
        }, function () { resolve(null); });
      } catch (_) { resolve(null); }
    });
  }

  function sendForwardCard(pending, ids, srcPeer, names, expectedNodes) {
    if (pending.settled) return;
    if (!S.QQ.msg || typeof S.QQ.msg.multiForwardMsgWithComment !== 'function') {
      settlePendingSend(pending, outcomeUnknown('forward_unavailable'));
      return;
    }
    pending.forwardExpected = expectedNodes;
    pending.nativeInvoked = true;
    var msgInfos = ids.map(function (id, index) {
      return {
        msgId: id,
        senderShowName: names ? (names[index] || 'QQ用户') : '',
      };
    });
    try {
      var promise = S.QQ.msg.multiForwardMsgWithComment(
        msgInfos, srcPeer,
        { chatType: pending.chat, peerUid: pending.peerUid },
        [], new Map());
      Promise.resolve(promise).then(function (value) {
        if (pending.settled) return;
        pending.promiseDone = true;
        if (value && value.result === 0) {
          pending.promiseAccepted = true;
        } else if (value && Number.isSafeInteger(value.result)) {
          pending.promiseAccepted = false;
          pending.unknownReason = 'forward_result_ambiguous=' + String(value.result);
          settlePendingSend(pending, outcomeUnknown(pending.unknownReason));
          return;
        } else {
          pending.promiseAccepted = true;
        }
        if (pending.promiseAccepted && pending.readbackRecord) {
          settlePendingSend(pending, outcomeSuccess(pending.readbackRecord.msgId));
        }
      }, function () {
        if (!pending.settled) {
          pending.promiseDone = true;
          pending.promiseAccepted = false;
          pending.unknownReason = 'forward_submit_unknown';
          settlePendingSend(pending, outcomeUnknown('forward_submit_unknown'));
        }
      });
    } catch (_) {
      settlePendingSend(pending, outcomeUnknown('forward_submit_unknown'));
    }
  }

  async function startForward(pending, parsed, deadline) {
    var forwardNodes = parsed.forwardNodes;
    if (parsed.directSource) {
      var expectedNodes = new Array(forwardNodes.length);
      for (var i = 0; i < forwardNodes.length; i++) {
        if (pending.settled || S.stopping) return;
        if (Date.now() >= deadline) {
          settlePendingSend(pending, outcomeUnknown('forward_preparation_expired'));
          return;
        }
        var item = await fetchExistingExpected(forwardNodes[i], parsed.directSource);
        if (pending.settled || S.stopping) return;
        if (!item) {
          settlePendingSend(pending, outcomeUnknown('forward_source_unavailable'));
          return;
        }
        expectedNodes[i] = item;
      }
      var directIds = forwardNodes.map(function (node) { return node.native_id; });
      sendForwardCard(pending, directIds, parsed.directSource, null, expectedNodes);
      return;
    }
    var selfUid = await resolveSelfUid(deadline);
    if (!selfUid || pending.settled || S.stopping) {
      if (!pending.settled) settlePendingSend(pending, outcomeUnknown('forward_self_uid_unavailable'));
      return;
    }
    var selfPeer = { chatType: 1, peerUid: selfUid };
    var ids = [];
    var expectedNodes = [];
    var names = [];
    for (var n = 0; n < forwardNodes.length; n++) {
      if (pending.settled || S.stopping) return;
      if (Date.now() >= deadline) {
        settlePendingSend(pending, outcomeUnknown('forward_preparation_expired'));
        return;
      }
      var node = forwardNodes[n];
      var displayName = node.kind === 'custom' ? (node.nickname || 'QQ用户') : 'QQ用户';
      var expectedElements;
      var sendCopy;
      if (node.kind === 'custom') {
        try {
          expectedElements = JSON.parse(JSON.stringify(node.elements));
          sendCopy = JSON.parse(JSON.stringify(node.elements));
        } catch (_) {
          settlePendingSend(pending, outcomeUnknown('forward_preparation_failed'));
          return;
        }
      } else {
        var cloned = await fetchCloneElements(node);
        if (pending.settled || S.stopping) return;
        if (!cloned) {
          settlePendingSend(pending, outcomeUnknown('forward_source_unavailable'));
          return;
        }
        try {
          expectedElements = JSON.parse(JSON.stringify(cloned));
          sendCopy = JSON.parse(JSON.stringify(cloned));
        } catch (_) {
          settlePendingSend(pending, outcomeUnknown('forward_preparation_failed'));
          return;
        }
      }
      var msgId;
      try {
        msgId = await sendSelfElements(pending, sendCopy, selfUid, deadline);
      } catch (_) {
        if (!pending.settled) {
          settlePendingSend(pending, outcomeUnknown(node.kind === 'custom'
            ? 'forward_self_send_failed' : 'forward_clone_send_failed'));
        }
        return;
      }
      if (pending.settled || S.stopping) return;
      expectedNodes.push({
        kind: node.kind,
        id: msgId,
        senderUin: pending.selfUin,
        senderUid: selfUid,
        elements: expectedElements,
      });
      ids.push(msgId);
      names.push(displayName);
    }
    sendForwardCard(pending, ids, selfPeer, names, expectedNodes);
  }

  function invokeSendMsg(pending, peer, elements) {
    pending.nativeInvoked = true;
    var call;
    try {
      call = S.QQ.msg.sendMsg('0', peer, elements, new Map());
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
        pending.unknownReason = 'send_result_ambiguous=' + String(result.result);
      } else {
        pending.promiseAccepted = false;
        pending.unknownReason = 'send_result_missing';
      }
      if (!pending.promiseAccepted) {
        settlePendingSend(pending, outcomeUnknown(pending.unknownReason));
        return;
      }
      if (pending.readbackRecord) {
        settlePendingSend(pending, outcomeSuccess(pending.readbackRecord.msgId));
      }
    }, function () {
      if (pending.settled) return;
      pending.promiseDone = true;
      pending.promiseAccepted = false;
      pending.unknownReason = 'promise_rejected';
      settlePendingSend(pending, outcomeUnknown('promise_rejected'));
    });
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
    if (S.pendingSends.has(requestId)) return;
    var pending = {
      requestId: requestId,
      kind: parsed.kind,
      chat: parsed.chat_type,
      peerUin: parsed.peer_uin,
      peerUid: parsed.peer_uin,
      timeoutMs: parsed.timeoutMs,
      selfUin: S.account,
      cookie: '',
      text: parsed.kind === 'text' ? parsed.text : null,
      expectedElements: parsed.expectedElements || null,
      elements: parsed.elements || null,
      image: parsed.image || null,
      voice: parsed.voice || null,
      video: parsed.video || null,
      file: parsed.file || null,
      forwardNodes: parsed.forwardNodes || null,
      directSource: parsed.directSource || null,
      forward: parsed.kind === 'forward',
      forwardExpected: null,
      element: null,
      addId: null,
      addElementId: '',
      updateId: null,
      promiseDone: false,
      promiseAccepted: false,
      unknownReason: null,
      readbackStarted: false,
      readbackRecord: null,
      nativeStarted: false,
      nativeInvoked: false,
      settled: false,
      timer: null,
    };
    if (parsed.kind === 'voice') {
      pending.voice = { bytes: parsed.voiceBytes, size: 0, md5: '' };
    }
    S.pendingSends.set(requestId, pending);
    pending.timer = setTimeout(function () {
      if (!pending.settled) settlePendingSend(pending, outcomeUnknown('timeout'));
    }, Math.min(30000, parsed.timeoutMs + 1500));
    markNativeStarted(requestId, pending);
    var deadline = Date.now() + Math.min(30000, parsed.timeoutMs);
    try {
      var profile = S.QQ.profile;
      var peerUid = parsed.peer_uin;
      if (parsed.chat_type === 1) {
        if (!profile || typeof profile.getUidByUin !== 'function') {
          failPending(pending, 'private_uid_mapping_unavailable');
          return;
        }
        var mapped = await resolveMemberUid(profile, parsed.peer_uin, deadline);
        if (pending.settled || S.stopping || !S.confirmed) return;
        if (!mapped.uid) {
          failPending(pending, mapped.error || 'private_uid_mapping_failed');
          return;
        }
        peerUid = mapped.uid;
      }
      if (pending.settled || S.stopping || !S.confirmed) return;
      pending.peerUid = peerUid;
      var cookieResult = generateCookie(parsed.chat_type, parsed.kind !== 'text');
      if (cookieResult.error) {
        failPending(pending, cookieResult.error);
        return;
      }
      pending.cookie = cookieResult.value;
      if (parsed.kind === 'text') {
        var textElement = {
          elementType: 1,
          textElement: { content: parsed.text },
        };
        invokeSendMsg(pending, { chatType: parsed.chat_type, guildId: pending.cookie, peerUid: peerUid },
          [textElement]);
        return;
      }
      if (parsed.kind === 'rich') {
        invokeSendMsg(pending, { chatType: parsed.chat_type, guildId: pending.cookie, peerUid: peerUid },
          pending.elements);
        return;
      }
      if (parsed.kind === 'forward') {
        await startForward(pending, parsed, deadline);
        return;
      }
      try {
        if (parsed.kind === 'voice') {
          prepareVoiceElement(pending);
        } else if (parsed.kind === 'image') {
          prepareImageElement(pending);
        } else if (parsed.kind === 'file') {
          prepareFileElement(pending);
        } else if (parsed.kind === 'video') {
          prepareVideoElement(pending);
        } else {
          failPending(pending, 'invalid_dispatch');
          return;
        }
      } catch (error) {
        failPending(pending, String(error && error.message || 'media_preparation_failed'));
        return;
      }
      if (pending.settled || S.stopping || !S.confirmed) return;
      invokeSendMsg(pending, { chatType: parsed.chat_type, guildId: pending.cookie, peerUid: peerUid },
        [pending.element]);
    } catch (_) {
      failPending(pending, 'dispatch_failed');
    }
  }

  function dispatchImmediateFailure(parsed) {
    if (parsed && parsed.request_id && !parsed.stale) {
      sendImmediateFailure(parsed.request_id, parsed.reason || 'invalid_dispatch');
    } else if (parsed && parsed.stale) {
      log('bridge-dispatch-stale-scope');
    }
  }

  function handleDispatch(d, kind) {
    var parsed;
    if (kind === 'text') parsed = parseDispatchText(d);
    else if (kind === 'rich') parsed = parseDispatchRich(d);
    else if (kind === 'image') parsed = parseDispatchImage(d);
    else if (kind === 'video') parsed = parseDispatchVideo(d);
    else if (kind === 'file') parsed = parseDispatchFile(d);
    else if (kind === 'voice_private') parsed = parseDispatchVoice(d, false);
    else if (kind === 'voice_group') parsed = parseDispatchVoice(d, true);
    else return;
    if (!parsed.ok) {
      dispatchImmediateFailure(parsed);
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
        capabilities: QUERY_CAPABILITIES,
      },
    });
    writeFrame({
      t: 'send_capabilities',
      d: {
        scope: scope,
        private_text: true,
        group_text: true,
        private_voice: true,
        group_voice: true,
        private_image: true,
        group_image: true,
        private_reply: true,
        group_reply: true,
        group_mention: true,
        private_face: true,
        group_face: true,
        private_json: true,
        group_json: true,
        private_markdown: false,
        group_markdown: false,
        private_forward: true,
        group_forward: true,
        private_video: true,
        group_video: true,
        private_file: true,
        group_file: true,
      },
    });
    writeFrame({
      t: 'image_capabilities',
      d: { scope: scope, capabilities: IMAGE_CAPS },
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
    if (message.t === 'dispatch') { handleDispatch(d, 'text'); return; }
    if (message.t === 'dispatch_rich') { handleDispatch(d, 'rich'); return; }
    if (message.t === 'dispatch_private_voice') { handleDispatch(d, 'voice_private'); return; }
    if (message.t === 'dispatch_group_voice') { handleDispatch(d, 'voice_group'); return; }
    if (message.t === 'dispatch_image') { handleDispatch(d, 'image'); return; }
    if (message.t === 'dispatch_video') { handleDispatch(d, 'video'); return; }
    if (message.t === 'dispatch_file') { handleDispatch(d, 'file'); return; }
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
      clearTimeout(pending.timer);
      pending.timer = null;
    });
    S.pendingSends.clear();
    S.pendingResults.clear();
    Array.from(S.queryAborts).forEach(function (abort) {
      try { abort(); } catch (_) {}
    });
    S.queryAborts.clear();
    if (S.mediaDownload && typeof S.mediaDownload.cancel === 'function') {
      try { S.mediaDownload.cancel(); } catch (_) {}
    }
    S.mediaDownload = null;
    for (var i = 0; i < S.selfSendWaiters.length; i++) {
      var waiter = S.selfSendWaiters[i];
      if (waiter && !waiter.done) {
        waiter.done = true;
        clearTimeout(waiter.timer);
        try { waiter.reject(new Error('stopped')); } catch (_) {}
      }
    }
    S.selfSendWaiters = [];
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
