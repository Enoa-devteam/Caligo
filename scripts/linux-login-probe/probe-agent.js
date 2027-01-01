// Caligo Linux headed-login research probe agent (research-only).
//
// Runs inside the official Linux QQ Electron main process after the loader has
// chained the official app entry. It observes NodeIKernelLoginService via the
// QQNT linked binding, records bounded callback shapes/order, and writes a
// local-evidence JSON file. Raw QR payloads, identity values and chat text are
// never written to the result.
(function () {
  'use strict';
  var fs = require('fs');
  var path = require('path');
  var os = require('os');
  var crypto = require('crypto');

  var dir = process.env.CALIGO_PROBE_DIR || '/probe';
  var resultPath = path.join(dir, 'probe-result.json');
  var controlPath = path.join(dir, 'control.txt');
  var logPath = path.join(dir, 'agent.log');
  var expected = process.env.CALIGO_PROBE_ACCOUNT || null;
  if (expected !== null && !/^[1-9][0-9]{0,19}$/.test(expected)) expected = null;
  var requestQrEnv = process.env.CALIGO_PROBE_REQUEST_QR === '1';
  var MAX_EVENTS = 128;

  function nowIso() { return new Date().toISOString(); }
  function log(msg) {
    try {
      fs.mkdirSync(dir, { recursive: true });
      var line = nowIso() + ' ' + String(msg).replace(/[\r\n]+/g, ' ').slice(0, 400) + '\n';
      fs.appendFileSync(logPath, line);
    } catch (_) {}
  }
  function errLabel(e) {
    try { return String((e && e.name) || 'error').replace(/[^A-Za-z0-9_]/g, '').slice(0, 32) || 'error'; }
    catch (_) { return 'error'; }
  }
  function errDetail(e) {
    try {
      var message = String((e && e.message) || '');
      return message.replace(/[\u0000-\u001f\u007f]+/g, ' ').slice(0, 160);
    } catch (_) { return ''; }
  }
  function keyNames(value, limit) {
    try {
      if (!value || (typeof value !== 'object' && typeof value !== 'function')) return [];
      var names = Object.keys(value);
      if (names.length > limit) names = names.slice(0, limit);
      var out = [];
      for (var i = 0; i < names.length; i++) {
        var name = String(names[i]).slice(0, 32);
        if (name.length > 0) out.push(name);
      }
      return out;
    } catch (_) { return []; }
  }
  function methodNames(owner, limit) {
    try {
      if (!owner || (typeof owner !== 'object' && typeof owner !== 'function')) return [];
      var raw = Object.getOwnPropertyNames(owner);
      var proto = Object.getPrototypeOf(owner);
      if (proto && proto !== Object.prototype) {
        try { raw = raw.concat(Object.getOwnPropertyNames(proto)); } catch (_) {}
      }
      var seen = {}, out = [];
      for (var i = 0; i < raw.length && out.length < limit; i++) {
        var name = raw[i];
        if (typeof name !== 'string' || name.length === 0 || name.length > 64 || seen[name]) continue;
        seen[name] = true;
        out.push(name);
      }
      return out;
    } catch (_) { return []; }
  }
  function methodEntry(owner, name) {
    try {
      var value = owner[name];
      if (typeof value === 'function') return { type: 'function', arity: value.length };
      return { type: value === null ? 'null' : typeof value };
    } catch (_) { return { type: 'error' }; }
  }
  function methodTable(owner, names) {
    var out = {};
    for (var i = 0; i < names.length && i < 96; i++) out[names[i]] = methodEntry(owner, names[i]);
    return out;
  }
  function shapeOfValue(v, maxShortString) {
    if (v === undefined) return { type: 'missing' };
    if (v === null) return { type: 'null' };
    var t = typeof v;
    if (t === 'number') {
      if (Number.isSafeInteger(v) && Math.abs(v) <= 2147483647) return { type: 'number', value: v };
      return { type: 'number', finite: Number.isFinite(v) };
    }
    if (t === 'boolean') return { type: 'boolean', value: v };
    if (t === 'string') {
      var out = { type: 'string', length: v.length };
      if (/^[1-9][0-9]{0,19}$/.test(v)) out.kind = 'decimal';
      else if (/^u_[A-Za-z0-9_-]{1,128}$/.test(v)) out.kind = 'uid';
      else if (v === '') out.kind = 'empty';
      else if (v.length <= (maxShortString || 0)) out.kind = 'short';
      return out;
    }
    if (t === 'object') return { type: 'object', keys: keyNames(v, 16) };
    if (t === 'function') return { type: 'function', arity: v.length };
    return { type: t };
  }
  function classifyUrl(url) {
    if (typeof url !== 'string') return { present: url !== undefined && url !== null, type: url === null ? 'null' : typeof url, length: 0, prefix: 'none' };
    var prefix = 'other';
    if (url.length === 0) prefix = 'empty';
    else if (url.toLowerCase().indexOf('https://') === 0) prefix = 'https';
    else if (url.toLowerCase().indexOf('http://') === 0) prefix = 'http';
    else if (url.indexOf('data:') === 0) prefix = 'data';
    return { present: true, type: 'string', length: url.length, prefix: prefix };
  }
  function decodeQr(png) {
    if (typeof png !== 'string' || png.length === 0 || png.length > 262144) return null;
    var raw = png;
    if (png.lastIndexOf('data:', 0) === 0) {
      var marker = ';base64,';
      var index = png.indexOf(marker);
      if (index < 0 || index > 96) return null;
      if (png.slice(0, index).toLowerCase() !== 'data:image/png') return null;
      raw = png.slice(index + marker.length);
    }
    if (raw.length < 16 || raw.length > 131072) return null;
    if (!/^[A-Za-z0-9+/]+={0,2}$/.test(raw)) return null;
    while (raw.length % 4 !== 0) raw += '=';
    if (raw.length > 131072) return null;
    var bytes;
    try { bytes = Buffer.from(raw, 'base64'); } catch (_) { return null; }
    if (!bytes || bytes.length < 8) return null;
    var pngSig = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    for (var i = 0; i < 8; i++) if (bytes[i] !== pngSig[i]) return null;
    return raw;
  }
  function pictureShape(arg) {
    if (!arg || typeof arg !== 'object') return shapeOfValue(arg, 0);
    var png = arg.pngBase64QrcodeData;
    var raw = decodeQr(png);
    var prefix = 'none';
    if (typeof png === 'string') {
      if (png.lastIndexOf('data:', 0) === 0) {
        var marker = ';base64,';
        var index = png.indexOf(marker);
        prefix = index >= 0 && png.slice(0, index).toLowerCase() === 'data:image/png' ? 'data_image_png_base64' : 'data_other';
      } else prefix = 'plain';
    }
    return {
      type: 'object',
      keys: keyNames(arg, 16),
      fields: {
        png_type: png === undefined ? 'missing' : png === null ? 'null' : typeof png,
        png_length: typeof png === 'string' ? png.length : null,
        png_prefix: prefix,
        png_bytes_valid: raw !== null,
        png_raw_length: raw === null ? null : raw.length,
        qrcode_url: classifyUrl(arg.qrcodeUrl),
        expire_time: shapeOfValue(arg.expireTime, 0),
        poll_time_interval: shapeOfValue(arg.pollTimeInterval, 0)
      }
    };
  }
  function identityShape(arg) {
    if (!arg || typeof arg !== 'object') return shapeOfValue(arg, 0);
    var uin = arg.uin;
    var uid = arg.uid;
    var uinText = typeof uin === 'string' ? uin : (typeof uin === 'number' && Number.isSafeInteger(uin) ? String(uin) : null);
    var uinValid = uinText !== null && /^[1-9][0-9]{0,19}$/.test(uinText);
    var uidValid = typeof uid === 'string' && /^u_[A-Za-z0-9_-]{1,128}$/.test(uid);
    return {
      type: 'object',
      keys: keyNames(arg, 16),
      fields: {
        uin: shapeOfValue(uin, 0),
        uid: shapeOfValue(uid, 0),
        account: shapeOfValue(arg.account, 0),
        main_account: shapeOfValue(arg.mainAccount, 0),
        nickname: shapeOfValue(arg.nickName, 0),
        uin_valid: uinValid,
        uid_valid: uidValid,
        expected_present: expected !== null,
        uin_matches_expected: expected === null ? null : (uinValid ? uinText === expected : false),
        identity_valid: uinValid && uidValid
      }
    };
  }
  function failedShape(args) {
    var shape = [];
    for (var i = 0; i < args.length && i < 4; i++) shape.push(shapeOfValue(args[i], 0));
    return shape;
  }
  function readProcMaps() {
    try { return fs.readFileSync('/proc/self/maps', 'utf8'); } catch (_) { return ''; }
  }
  function readTid() {
    try {
      var stat = fs.readFileSync('/proc/thread-self/stat', 'utf8');
      var i = stat.indexOf(' ');
      if (i <= 0) return null;
      var tid = parseInt(stat.slice(0, i), 10);
      return Number.isInteger(tid) && tid > 0 ? tid : null;
    } catch (_) { return null; }
  }
  function workerThreadId() {
    try {
      var wt = require('worker_threads');
      return typeof wt.threadId === 'number' ? wt.threadId : null;
    } catch (_) { return null; }
  }
  function safePackageVersion() {
    var candidates = ['/opt/QQ/resources/app/package.json'];
    for (var i = 0; i < candidates.length; i++) {
      try {
        var raw = fs.readFileSync(candidates[i], 'utf8');
        var parsed = JSON.parse(raw);
        if (parsed && typeof parsed.version === 'string' && parsed.version.length <= 64) return parsed.version;
      } catch (_) {}
    }
    return null;
  }
  function sha256Hex(text) {
    try { return crypto.createHash('sha256').update(String(text)).digest('hex'); } catch (_) { return null; }
  }
  function safeWriteAtomic(file, text) {
    try {
      var tmp = file + '.tmp';
      fs.writeFileSync(tmp, text);
      fs.renameSync(tmp, file);
      return true;
    } catch (_) {
      try { fs.writeFileSync(file, text); return true; } catch (_) { return false; }
    }
  }

  var S = {
    schema: 1,
    kind: 'linux-headed-login-probe',
    stage: 'starting',
    startedAt: Date.now(),
    armed: false,
    stopped: false,
    expectedAccount: expected,
    requestQrEnv: requestQrEnv,
    autoRefreshDone: false,
    phase: 'starting',
    detail: null,
    revision: 1,
    qrSeen: false,
    qrShape: null,
    events: [],
    eventOverflow: false,
    eventOrder: 0,
    callbackCounts: {},
    listenerRegistration: 'none',
    listenerIdShape: null,
    removeResult: null,
    stopProbe: null,
    postStopCallbacks: 0,
    controls: [],
    controlOffset: 0,
    refreshRequested: false,
    refreshResult: null,
    loginList: { requested: false, result: null },
    machineGuid: { requested: false, result: null },
    service: null,
    listener: null,
    listenerId: null,
    acquisition: null,
    surface: null,
    lastWriteAt: 0
  };

  function bump() { if (S.revision < 9007199254740991) S.revision++; }
  function clearQr() { S.qrShape = null; }
  function setPhase(phase, detail) {
    if (S.phase !== phase || S.detail !== detail) {
      S.phase = phase;
      S.detail = detail;
      bump();
    }
  }
  function record(kind, args, phaseBefore) {
    if (S.stopped) {
      S.postStopCallbacks = Math.min(S.postStopCallbacks + 1, 4294967295);
      return null;
    }
    S.eventOrder = Math.min(S.eventOrder + 1, 9007199254740991);
    S.callbackCounts[kind] = Math.min((S.callbackCounts[kind] || 0) + 1, 4294967295);
    var row = {
      order: S.eventOrder,
      kind: kind,
      at_unix_ms: Date.now(),
      tid: readTid(),
      worker_thread_id: workerThreadId(),
      phase_before: phaseBefore,
      phase_after: phaseBefore,
      args: []
    };
    if (kind === 'onQRCodeGetPicture') row.args.push(pictureShape(args[0]));
    else if (kind === 'onQRCodeLoginSucceed') row.args.push(identityShape(args[0]));
    else row.args = failedShape(args);
    if (S.events.length < MAX_EVENTS) S.events.push(row);
    else S.eventOverflow = true;
    return row;
  }
  function dispatch(kind, args) {
    if (S.stopped) {
      S.postStopCallbacks = Math.min(S.postStopCallbacks + 1, 4294967295);
      return null;
    }
    var before = S.phase;
    var row = record(kind, args, before);
    try {
      if (kind === 'onQRCodeGetPicture') {
        var raw = decodeQr(args[0] && args[0].pngBase64QrcodeData);
        if (raw === null) {
          clearQr();
          S.qrSeen = false;
          S.phase = 'failed';
          S.detail = 'invalid_qr_picture';
          bump();
        } else {
          S.qrSeen = true;
          S.qrShape = pictureShape(args[0]).fields;
          S.phase = 'waiting_qr';
          S.detail = null;
          bump();
        }
      } else if (kind === 'onQRCodeSessionUserScaned') {
        if (S.phase === 'waiting_qr' || S.phase === 'scanned') {
          if (S.phase !== 'scanned') {
            S.phase = 'scanned';
            S.detail = null;
            bump();
          }
        }
      } else if (kind === 'onQRCodeLoginSucceed') {
        var ident = identityShape(args[0]);
        var fields = ident.fields || {};
        clearQr();
        if (!fields.identity_valid) {
          S.phase = 'failed';
          S.detail = 'invalid_identity';
          bump();
        } else if (expected !== null && fields.uin_matches_expected !== true) {
          S.phase = 'failed';
          S.detail = 'account_mismatch';
          bump();
        } else {
          S.phase = 'confirmed';
          S.detail = null;
          bump();
        }
      } else if (kind === 'onQRCodeSessionFailed') {
        var errType = args.length > 0 && typeof args[0] === 'number' ? args[0] : null;
        var errCode = args.length > 1 && typeof args[1] === 'number' ? args[1] : null;
        clearQr();
        if (errType === 1 && errCode === 3) {
          S.phase = 'expired';
          S.detail = 'qr_expired';
        } else {
          S.phase = 'failed';
          S.detail = 'qr_session_failed';
        }
        bump();
      } else if (kind === 'onLoginFailed') {
        clearQr();
        S.phase = 'failed';
        S.detail = 'login_failed';
        bump();
      } else if (kind === 'onLoginDisConnected') {
        clearQr();
        S.phase = 'offline';
        S.detail = 'disconnected';
        bump();
      } else if (kind === 'onLogoutSucceed') {
        // Keep confirmed login audit-only; official headed shell may emit this
        // after a normal QR login. Before confirmation, drop pending QR.
        if (S.phase !== 'confirmed') {
          clearQr();
          S.phase = 'offline';
          S.detail = 'logout';
          bump();
        }
      } else if (kind === 'onLoginConnecting') {
        if (S.phase !== 'waiting_qr' && S.phase !== 'scanned' && S.phase !== 'confirmed') {
          clearQr();
          setPhase('connecting', null);
        }
      } else if (kind === 'onLoginConnected') {
        if (S.phase === 'connecting' || S.phase === 'offline' || S.phase === 'failed' || S.phase === 'expired') {
          clearQr();
          S.phase = 'connecting';
          S.detail = 'connected';
          bump();
        }
      } else if (kind === 'onLoginState') {
        var stateValue = args.length > 0 && typeof args[0] === 'number' && Number.isInteger(args[0]) ? args[0] : null;
        if (stateValue === 0) {
          if (S.phase === 'confirmed') {
            clearQr();
            setPhase('offline', 'logout');
          }
        } else if (stateValue === 1) {
          if (S.phase === 'offline' || S.phase === 'failed' || S.phase === 'expired') {
            clearQr();
            setPhase('connecting', null);
          }
        } else if (stateValue === 2) {
          clearQr();
          setPhase('failed', 'login_failed');
        }
      }
    } catch (e) {
      clearQr();
      S.phase = 'failed';
      S.detail = 'login_failed';
      bump();
    }
    if (row) row.phase_after = S.phase;
    scheduleWrite();
    return row;
  }

  function resultDocument() {
    var maps = readProcMaps();
    var wrapperMapped = maps.indexOf('/opt/QQ/resources/app/wrapper.node') >= 0;
    var majorMapped = maps.indexOf('/opt/QQ/resources/app/major.node') >= 0;
    return {
      schema: 1,
      kind: 'linux-headed-login-probe',
      captured_at: nowIso(),
      pid: process.pid,
      process: {
        platform: process.platform,
        arch: process.arch,
        exec_path: process.execPath,
        hostname: (function () { try { return os.hostname(); } catch (_) { return null; } })(),
        qq_version: safePackageVersion(),
        wrapper_node_mapped: wrapperMapped,
        major_node_mapped: majorMapped,
        electron_version: process.versions.electron || null,
        node_version: process.versions.node || null,
        worker_thread_id: workerThreadId()
      },
      expected_account_configured: expected !== null,
      request_qr_env: requestQrEnv,
      status: S.stopped ? 'stopped' : (S.armed ? 'running' : (S.stage === 'start_failed' ? 'start_failed' : 'starting')),
      stage: S.stage,
      acquisition: S.acquisition,
      surface: S.surface,
      listener: {
        registration: S.listenerRegistration,
        listener_id_shape: S.listenerIdShape,
        remove_result: S.removeResult,
        post_stop_callbacks: S.postStopCallbacks,
        stop_probe: S.stopProbe
      },
      refresh: { requested: S.refreshRequested, result: S.refreshResult },
      login_list: S.loginList,
      machine_guid: S.machineGuid,
      controls: S.controls,
      state: {
        phase: S.phase,
        detail: S.detail,
        revision: S.revision,
        listener_registration: S.listenerRegistration,
        qr_seen: S.qrSeen,
        qr_shape: S.qrShape,
        event_count: S.eventOrder
      },
      events: S.events,
      event_overflow: S.eventOverflow,
      callback_counts: S.callbackCounts,
      stop: {
        attempted: S.stopped,
        ok: S.stopped && S.listenerRegistration === 'removed' && S.stopProbe === 'pass'
      },
      raw_qr_written: false,
      raw_identity_written: false,
      raw_chat_text_written: false
    };
  }
  function writeResult(force) {
    var now = Date.now();
    if (!force && now - S.lastWriteAt < 500) return;
    S.lastWriteAt = now;
    var doc = resultDocument();
    var bytes = Buffer.byteLength(JSON.stringify(doc));
    if (bytes > 512 * 1024) {
      S.events = S.events.slice(-32);
      S.eventOverflow = true;
      doc = resultDocument();
    }
    safeWriteAtomic(resultPath, JSON.stringify(doc, null, 2));
  }
  var writeTimer = null;
  function scheduleWrite() {
    if (writeTimer) return;
    writeTimer = setTimeout(function () {
      writeTimer = null;
      writeResult(true);
    }, 100);
    if (writeTimer && typeof writeTimer.unref === 'function') writeTimer.unref();
  }

  function promiseAware(value, onSettled) {
    var kind = value && typeof value.then === 'function' ? 'promise' : typeof value;
    if (kind === 'promise') {
      try {
        value.then(function (v) { onSettled('resolved', v); }, function (e) { onSettled('rejected', e); });
      } catch (e) { onSettled('rejected', e); }
    }
    return kind;
  }

  function doRefresh(source) {
    if (S.stopped || !S.service) return;
    S.refreshRequested = true;
    var out = { op: 'refresh', source: source || 'control', at_unix_ms: Date.now() };
    try {
      var value = S.service.getQRCodePicture();
      var kind = promiseAware(value, function (settled, v) {
        out.promise = { status: settled, value: shapeOfValue(v, 0) };
        S.controls.push({ op: 'refresh_promise', source: source || 'control', result: out.promise });
        scheduleWrite();
      });
      S.refreshResult = { type: kind };
      if (kind === 'boolean') S.refreshResult.value = value;
      out.result = S.refreshResult;
    } catch (e) {
      S.refreshResult = { type: 'error', error: errLabel(e) };
      out.result = S.refreshResult;
    }
    S.controls.push(out);
    log('refresh result=' + JSON.stringify(out.result));
    scheduleWrite();
  }

  function summarizeLoginItem(item) {
    if (!item || typeof item !== 'object') return shapeOfValue(item, 0);
    var keys = keyNames(item, 24);
    var fields = {};
    var matchedKeys = [];
    for (var i = 0; i < keys.length && i < 24; i++) {
      var key = keys[i];
      var v;
      try { v = item[key]; } catch (_) { fields[key] = { type: 'error' }; continue; }
      fields[key] = shapeOfValue(v, 0);
      var text = typeof v === 'string' ? v : (typeof v === 'number' && Number.isSafeInteger(v) ? String(v) : null);
      if (expected !== null && text === expected) matchedKeys.push(key);
    }
    return { type: 'object', keys: keys, fields: fields, matched_expected_keys: matchedKeys };
  }
  function summarizeLoginArray(list) {
    var items = [];
    var matched = 0;
    for (var i = 0; i < list.length && i < 16; i++) {
      var item = list[i];
      var summary = summarizeLoginItem(item);
      items.push(summary);
      if (summary && summary.matched_expected_keys && summary.matched_expected_keys.length > 0) matched++;
    }
    return { type: 'array', length: list.length, items: items, matched_expected_count: expected === null ? null : matched };
  }
  function summarizeLoginList(value) {
    if (value === undefined) return { type: 'missing' };
    if (value === null) return { type: 'null' };
    if (Array.isArray(value)) return summarizeLoginArray(value);
    if (typeof value === 'object') {
      var keys = keyNames(value, 24);
      var fields = {};
      for (var i = 0; i < keys.length && i < 24; i++) {
        var key = keys[i];
        var v;
        try { v = value[key]; } catch (_) { fields[key] = { type: 'error' }; continue; }
        if (Array.isArray(v)) fields[key] = summarizeLoginArray(v);
        else if (v && typeof v === 'object') {
          fields[key] = { type: 'object', keys: keyNames(v, 16) };
        } else fields[key] = shapeOfValue(v, 0);
      }
      return { type: 'object', keys: keys, fields: fields };
    }
    return shapeOfValue(value, 0);
  }

  function doLoginList() {
    if (S.stopped || !S.service) return;
    S.loginList.requested = true;
    var out = { op: 'login-list', at_unix_ms: Date.now() };
    try {
      var value = S.service.getLoginList();
      var kind = promiseAware(value, function (settled, v) {
        S.loginList.result = settled === 'resolved' ? summarizeLoginList(v) : { type: 'rejected', error: errLabel(v) };
        S.loginList.promise_status = settled;
        scheduleWrite();
      });
      S.loginList.result = kind === 'promise' ? { type: 'promise', pending: true } : summarizeLoginList(value);
      out.result = S.loginList.result;
    } catch (e) {
      S.loginList.result = { type: 'error', error: errLabel(e) };
      out.result = S.loginList.result;
    }
    S.controls.push(out);
    log('login-list ' + JSON.stringify(out.result));
    scheduleWrite();
  }

  function doMachineGuid() {
    if (S.stopped || !S.service) return;
    S.machineGuid.requested = true;
    var out = { op: 'machine-guid', at_unix_ms: Date.now() };
    function summarize(v) {
      if (typeof v === 'string') return { type: 'string', length: v.length, sha256: sha256Hex(v) };
      return shapeOfValue(v, 0);
    }
    try {
      var value = S.service.getMachineGuid();
      var kind = promiseAware(value, function (settled, v) {
        S.machineGuid.result = settled === 'resolved' ? summarize(v) : { type: 'rejected', error: errLabel(v) };
        S.machineGuid.promise_status = settled;
        scheduleWrite();
      });
      S.machineGuid.result = kind === 'promise' ? { type: 'promise', pending: true } : summarize(value);
      out.result = S.machineGuid.result;
    } catch (e) {
      S.machineGuid.result = { type: 'error', error: errLabel(e) };
      out.result = S.machineGuid.result;
    }
    S.controls.push(out);
    log('machine-guid ' + JSON.stringify(out.result));
    scheduleWrite();
  }

  function doStop() {
    if (S.stopped) return;
    if (!S.service || typeof S.service.removeKernelLoginListener !== 'function') {
      S.listenerRegistration = 'remove_surface_missing';
      S.stopped = true;
      S.stopProbe = 'fail';
      scheduleWrite();
      return;
    }
    var before = {
      revision: S.revision, phase: S.phase, detail: S.detail,
      qrSeen: S.qrSeen, qrShape: S.qrShape, eventOrder: S.eventOrder, eventsLen: S.events.length
    };
    try {
      S.removeResult = shapeOfValue(S.service.removeKernelLoginListener(S.listenerId), 0);
      S.listenerRegistration = 'removed';
    } catch (e) {
      S.listenerRegistration = 'remove_failed';
      S.removeResult = { type: 'error', error: errLabel(e) };
      S.stopProbe = 'fail';
      S.stopped = true;
      log('remove failed ' + errLabel(e));
      scheduleWrite();
      return;
    }
    S.stopped = true;
    S.postStopCallbacks = 0;
    try {
      if (S.listener && typeof S.listener.onQRCodeGetPicture === 'function') S.listener.onQRCodeGetPicture({});
      if (S.listener && typeof S.listener.onQRCodeSessionUserScaned === 'function') S.listener.onQRCodeSessionUserScaned();
      if (S.listener && typeof S.listener.onQRCodeLoginSucceed === 'function') S.listener.onQRCodeLoginSucceed({});
    } catch (_) {}
    var unchanged = S.revision === before.revision && S.phase === before.phase &&
      S.detail === before.detail && S.qrSeen === before.qrSeen &&
      S.qrShape === before.qrShape && S.eventOrder === before.eventOrder &&
      S.events.length === before.eventsLen;
    S.stopProbe = unchanged ? 'pass' : 'fail';
    S.controls.push({ op: 'stop', at_unix_ms: Date.now(), result: { stop_probe: S.stopProbe, listener: S.listenerRegistration } });
    log('stopped stop_probe=' + S.stopProbe + ' post_stop=' + S.postStopCallbacks);
    writeResult(true);
    if (pollTimer) { clearInterval(pollTimer); pollTimer = null; }
    if (autoTimer) { clearTimeout(autoTimer); autoTimer = null; }
  }

  function processControls() {
    if (!fs.existsSync(controlPath)) return;
    var buf;
    try { buf = fs.readFileSync(controlPath); } catch (_) { return; }
    if (buf.length < S.controlOffset) S.controlOffset = 0;
    if (buf.length <= S.controlOffset) return;
    var slice = buf.slice(S.controlOffset);
    var nl = slice.lastIndexOf(0x0a);
    if (nl < 0) return;
    var complete = slice.slice(0, nl + 1).toString('utf8');
    S.controlOffset += nl + 1;
    var lines = complete.split(/\r?\n/);
    for (var i = 0; i < lines.length; i++) {
      var cmd = String(lines[i] || '').trim().toLowerCase();
      if (!cmd || cmd.charAt(0) === '#') continue;
      if (cmd === 'refresh') doRefresh('control');
      else if (cmd === 'stop') { doStop(); return; }
      else if (cmd === 'login-list') doLoginList();
      else if (cmd === 'machine-guid') doMachineGuid();
      else {
        S.controls.push({ op: 'unknown', command: cmd.slice(0, 32), at_unix_ms: Date.now() });
        scheduleWrite();
      }
      if (S.stopped) return;
    }
  }

  function finishStartFailure(stage, error) {
    S.stage = 'start_failed';
    S.phase = 'failed';
    S.detail = stage;
    S.listenerRegistration = stage;
    S.acquisition = S.acquisition || {};
    S.acquisition.error = { stage: stage, error: error };
    log('start-failed stage=' + stage + ' ' + error);
    writeResult(true);
  }

  function tryAcquire() {
    var acquisition = {
      route: "process._linkedBinding('QQNT').NodeIKernelLoginService.get()",
      binding_present: false,
      binding_keys_count: 0,
      binding_sample_keys: [],
      class_type: null,
      class_keys: [],
      static_get: { type: 'missing' },
      service_type: null,
      service_keys: [],
      service_proto_keys: [],
      wrapper_node_mapped: readProcMaps().indexOf('/opt/QQ/resources/app/wrapper.node') >= 0
    };
    var binding;
    try {
      binding = process._linkedBinding('QQNT');
    } catch (e) {
      acquisition.binding_error = errLabel(e);
      S.acquisition = acquisition;
      return { retry: true, stage: 'bind', error: errLabel(e) };
    }
    if (!binding) {
      S.acquisition = acquisition;
      return { retry: true, stage: 'bind', error: 'missing' };
    }
    acquisition.binding_present = true;
    var bKeys = methodNames(binding, 512);
    acquisition.binding_keys_count = bKeys.length;
    acquisition.binding_sample_keys = bKeys.slice(0, 24);
    var cls = binding.NodeIKernelLoginService;
    acquisition.class_type = shapeOfValue(cls, 0);
    acquisition.class_keys = methodNames(cls, 64);
    acquisition.static_get = cls ? methodEntry(cls, 'get') : { type: 'missing' };
    if (!cls || typeof cls.get !== 'function') {
      S.acquisition = acquisition;
      return { retry: true, stage: 'class', error: 'login_service_missing' };
    }
    var svc;
    try {
      svc = cls.get();
    } catch (e) {
      acquisition.get_error = errLabel(e);
      S.acquisition = acquisition;
      return { retry: true, stage: 'get', error: errLabel(e) };
    }
    if (!svc || (typeof svc !== 'object' && typeof svc !== 'function')) {
      S.acquisition = acquisition;
      return { retry: true, stage: 'get', error: 'login_service_unavailable' };
    }
    acquisition.service_type = shapeOfValue(svc, 0);
    acquisition.service_keys = methodNames(svc, 96);
    acquisition.service_proto_keys = methodNames(svc && Object.getPrototypeOf(svc), 96);
    S.acquisition = acquisition;
    S.surface = {
      class_type: acquisition.class_type,
      class_keys: acquisition.class_keys,
      static_get: acquisition.static_get,
      class_methods: cls ? methodTable(cls, acquisition.class_keys) : {},
      service_type: acquisition.service_type,
      service_keys: acquisition.service_keys,
      service_proto_keys: acquisition.service_proto_keys,
      instance_methods: methodTable(svc, acquisition.service_keys.concat(acquisition.service_proto_keys))
    };
    S.service = svc;
    return { retry: false, service: svc };
  }

  function registerListener(svc) {
    var callbacks = {
      onQRCodeGetPicture: 1,
      onQRCodeSessionUserScaned: 1,
      onQRCodeLoginSucceed: 1,
      onQRCodeSessionFailed: 1,
      onLoginConnected: 1,
      onLoginDisConnected: 1,
      onLoginConnecting: 1,
      onLoginState: 1,
      onLoginFailed: 1,
      onLogoutSucceed: 1,
      onLogoutFailed: 1,
      onUserLoggedIn: 1,
      onQRCodeSessionQuickLoginFailed: 1,
      onPasswordLoginFailed: 1,
      onQQLoginNumLimited: 1,
      onQRCodeLoginPollingStarted: 1,
      onLoginRecordUpdate: 1
    };
    var listener = new Proxy({}, {
      get: function (target, key) {
        if (typeof key !== 'string' || callbacks[key] !== 1) return undefined;
        if (!Object.prototype.hasOwnProperty.call(target, key)) {
          target[key] = function () { return dispatch(key, arguments); };
        }
        return target[key];
      },
      set: function (target, key, value) {
        if (typeof key === 'string') target[key] = value;
        return true;
      }
    });
    S.listener = listener;
    try {
      var id = svc.addKernelLoginListener(listener);
      S.listenerId = id;
      S.listenerIdShape = shapeOfValue(id, 128);
      S.listenerRegistration = 'registered';
      S.armed = true;
      S.stage = 'armed';
      S.phase = 'connecting';
      return true;
    } catch (e) {
      S.listenerRegistration = 'add_failed';
      S.listenerIdShape = null;
      S.stage = 'start_failed';
      finishStartFailure('add', errLabel(e) + ':' + errDetail(e));
      return false;
    }
  }

  log('agent-start pid=' + process.pid + ' expected=' + (expected !== null) + ' requestQr=' + requestQrEnv);
  try { fs.mkdirSync(dir, { recursive: true }); } catch (_) {}

  var pollTimer = null;
  var autoTimer = null;
  var attempt = 0;
  var acquireTimer = setInterval(function () {
    if (S.stopped) return;
    attempt++;
    var result = tryAcquire();
    if (result.retry) {
      if (attempt === 1 || attempt % 20 === 0) {
        log('acquire retry#' + attempt + ' stage=' + result.stage + ' err=' + result.error);
      }
      if (attempt >= 120) {
        clearInterval(acquireTimer);
        finishStartFailure('acquire_timeout', 'binding/service not available');
      }
      return;
    }
    clearInterval(acquireTimer);
    acquireTimer = null;
    if (!registerListener(result.service)) return;
    log('listener-armed id=' + JSON.stringify(S.listenerIdShape));
    writeResult(true);
    pollTimer = setInterval(function () {
      processControls();
      if (!S.stopped) writeResult(false);
    }, 500);
    if (requestQrEnv) {
      autoTimer = setTimeout(function () {
        autoTimer = null;
        if (!S.stopped && S.armed && !S.qrSeen && !S.refreshRequested) {
          log('request-qr env: no QR callback in initial window, explicit getQRCodePicture once');
          doRefresh('auto_env');
        }
      }, 5000);
    }
  }, 500);
  if (acquireTimer && typeof acquireTimer.unref === 'function') acquireTimer.unref();
})();
