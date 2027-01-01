function (config) {
  var G = globalThis;
  function errLabel(e) {
    try {
      return String((e && e.name) || 'error').replace(/[^A-Za-z0-9_]/g, '').slice(0, 32) || 'error';
    } catch (_) { return 'error'; }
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
      if (typeof value === 'function') return {type: 'function', arity: value.length};
      return {type: value === null ? 'null' : typeof value};
    } catch (_) { return {type: 'error'}; }
  }
  function methodTable(owner, names) {
    var out = {};
    for (var i = 0; i < names.length && i < 96; i++) out[names[i]] = methodEntry(owner, names[i]);
    return out;
  }
  function serviceSurface(cls, svc) {
    var classKeys = methodNames(cls, 64);
    var instanceKeys = methodNames(svc, 96);
    var out = {
      class_available: !!cls && (typeof cls === 'function' || typeof cls === 'object'),
      class_keys: classKeys,
      class_proto: methodNames(cls && Object.getPrototypeOf(cls), 64),
      static_get: cls ? methodEntry(cls, 'get') : {type: 'missing'},
      static_methods: cls && (typeof cls === 'function' || typeof cls === 'object') ? methodTable(cls, classKeys) : {},
      instance_keys: instanceKeys,
      instance_proto: methodNames(svc && Object.getPrototypeOf(svc), 96),
      instance_methods: methodTable(svc, instanceKeys)
    };
    return out;
  }
  function safeString(v, limit) {
    if (typeof v !== 'string') return null;
    return v.length <= limit ? v : null;
  }
  function shapeOfValue(v, maxStringLength) {
    if (v === undefined) return {type: 'missing'};
    if (v === null) return {type: 'null'};
    var t = typeof v;
    if (t === 'number') {
      if (Number.isSafeInteger(v) && Math.abs(v) <= 2147483647) return {type: 'number', value: v};
      return {type: 'number', finite: Number.isFinite(v)};
    }
    if (t === 'boolean') return {type: 'boolean', value: v};
    if (t === 'string') {
      var out = {type: 'string', length: v.length};
      if (/^[1-9][0-9]{0,19}$/.test(v)) out.kind = 'decimal';
      else if (/^u_[A-Za-z0-9_-]{1,128}$/.test(v)) out.kind = 'uid';
      else if (v === '') out.kind = 'empty';
      else if (v.length <= (maxStringLength || 0)) out.kind = 'short';
      return out;
    }
    if (t === 'object') return {type: 'object', keys: keyNames(v, 16)};
    return {type: t};
  }
  function classifyUrl(url) {
    if (typeof url !== 'string') return {present: url !== undefined && url !== null, type: url === null ? 'null' : typeof url, length: 0, prefix: 'none'};
    var prefix = 'other';
    if (url.length === 0) prefix = 'empty';
    else if (url.toLowerCase().indexOf('https://') === 0) prefix = 'https';
    else if (url.toLowerCase().indexOf('http://') === 0) prefix = 'http';
    else if (url.indexOf('data:') === 0) prefix = 'data';
    return {present: true, type: 'string', length: url.length, prefix: prefix};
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
        qrcode_url: classifyUrl(arg.qrcodeUrl)
      }
    };
  }
  function identityShape(arg) {
    if (!arg || typeof arg !== 'object') return shapeOfValue(arg, 0);
    var uin = arg.uin;
    var uid = arg.uid;
    var uinText = typeof uin === 'string' ? uin : (typeof uin === 'number' && Number.isSafeInteger(uin) ? String(uin) : null);
    var expected = S.expectedAccount;
    return {
      type: 'object',
      keys: keyNames(arg, 16),
      fields: {
        uin: shapeOfValue(uin, 0),
        uid: shapeOfValue(uid, 0),
        account: shapeOfValue(arg.account, 0),
        main_account: shapeOfValue(arg.mainAccount, 0),
        nickname: shapeOfValue(arg.nickName, 0),
        expected_present: expected !== null,
        uin_matches_expected: expected === null ? null :
          (uinText !== null && /^[1-9][0-9]{0,19}$/.test(uinText) ? uinText === expected : false)
      }
    };
  }
  function failedShape(args) {
    var shape = [];
    for (var i = 0; i < args.length && i < 4; i++) shape.push(shapeOfValue(args[i], 0));
    return shape;
  }
  var S = G.__caligo_login;
  if (config.action === 'start') {
    var startStage = 'init';
    try {
      if (S) {
        if (S.stopped) return 'ERR:stopped_listener_retained';
        return 'ALREADY ' + S.mode;
      }
      var mode = config.mode === 'probe' ? 'probe' : 'observer';
      var expected = null;
      if (config.expected_account !== undefined && config.expected_account !== null) {
        if (typeof config.expected_account !== 'string' ||
            !/^[1-9][0-9]{0,19}$/.test(config.expected_account)) return 'ERR:invalid_expected_account';
        expected = config.expected_account;
      }
      if (mode === 'observer' && expected === null) return 'ERR:missing_expected_account';
      startStage = 'bind';
      var q = process._linkedBinding('QQNT');
      startStage = 'class';
      var cls = q && q.NodeIKernelLoginService;
      if (!cls || typeof cls.get !== 'function') return 'ERR:login_service_missing';
      startStage = 'get';
      var svc = cls.get();
      if (!svc || (typeof svc !== 'object' && typeof svc !== 'function')) return 'ERR:login_service_unavailable';
      startStage = 'surface';
      var surface = serviceSurface(cls, svc);
      S = {
        schema: 1,
        mode: mode,
        expectedAccount: expected,
        stopped: false,
        armed: true,
        phase: 'connecting',
        detail: null,
        revision: 1,
        qrBase64: null,
        qrShape: null,
        events: [],
        eventOverflow: false,
        eventOrder: 0,
        callbackCounts: {},
        listenerRegistration: 'registered',
        listenerIdShape: null,
        removeResult: null,
        stopProbe: null,
        refreshRequested: false,
        refreshResult: null,
        controlPromise: null,
        postStopCallbacks: 0,
        surface: surface,
        service: svc,
        listener: null,
        listenerId: null
      };
      function tid() {
        try {
          if (typeof G.__caligo_current_tid === 'function') {
            var value = G.__caligo_current_tid();
            if (Number.isInteger(value) && value > 0 && value <= 4294967295) return value;
          }
        } catch (_) {}
        return null;
      }
      function bump() {
        if (S.revision < 9007199254740991) S.revision++;
      }
      function clearQr() { S.qrBase64 = null; S.qrShape = null; }
      function setPhase(phase, detail) {
        if (S.phase !== phase || S.detail !== detail) {
          S.phase = phase;
          S.detail = detail;
          bump();
        }
      }
      function record(kind, args, phaseBefore) {
        if (S.stopped || G.__caligo_login !== S) {
          if (S.stopped) S.postStopCallbacks = Math.min(S.postStopCallbacks + 1, 4294967295);
          return null;
        }
        S.eventOrder = Math.min(S.eventOrder + 1, 9007199254740991);
        S.callbackCounts[kind] = Math.min((S.callbackCounts[kind] || 0) + 1, 4294967295);
        var row = {order: S.eventOrder, kind: kind, tid: tid(), phase_before: phaseBefore, phase_after: phaseBefore, args: []};
        if (kind === 'onQRCodeGetPicture') row.args.push(pictureShape(args[0]));
        else if (kind === 'onQRCodeLoginSucceed') row.args.push(identityShape(args[0]));
        else row.args = failedShape(args);
        if (S.events.length < (S.mode === 'probe' ? 64 : 8)) S.events.push(row);
        else S.eventOverflow = true;
        return row;
      }
      function dispatch(kind, args) {
        if (S.stopped || G.__caligo_login !== S) {
          if (S.stopped) S.postStopCallbacks = Math.min(S.postStopCallbacks + 1, 4294967295);
          return null;
        }
        var before = S.phase;
        var row = record(kind, args, before);
        try {
          if (kind === 'onQRCodeGetPicture') {
            var raw = decodeQr(args[0] && args[0].pngBase64QrcodeData);
            if (raw === null) {
              clearQr();
              S.phase = 'failed';
              S.detail = 'invalid_qr_picture';
              bump();
            } else {
              S.qrBase64 = raw;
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
            var arg = args[0];
            var uin = arg && typeof arg === 'object' ? arg.uin : undefined;
            var uid = arg && typeof arg === 'object' ? arg.uid : undefined;
            var uinText = typeof uin === 'string' ? uin : (typeof uin === 'number' && Number.isSafeInteger(uin) ? String(uin) : null);
            var valid = uinText !== null && /^[1-9][0-9]{0,19}$/.test(uinText) &&
              typeof uid === 'string' && /^u_[A-Za-z0-9_-]{1,128}$/.test(uid);
            clearQr();
            if (!valid) {
              S.phase = 'failed';
              S.detail = 'invalid_identity';
              bump();
            } else if (S.expectedAccount !== null && uinText !== S.expectedAccount) {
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
            // Field 2026-12-26 (PID 17976): the headed shell can emit this
            // immediately after a successful QR login while the main window
            // stays logged in. Keep confirmed login audit-only and never feed
            // revocation from this callback alone. Before confirmation a QR
            // is still a short-lived credential; observer mode must drop it
            // and move out of the pending phases on logout/destroy.
            if (S.mode === 'observer' && S.phase !== 'confirmed' &&
                (S.qrBase64 !== null || S.phase !== 'offline' || S.detail !== 'logout')) {
              clearQr();
              S.phase = 'offline';
              S.detail = 'logout';
              bump();
            }
          } else if (kind === 'onLoginConnecting') {
            // Connecting means the login service is (re)connecting; keep
            // pending QR and confirmed account binding intact.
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
            // Fixed 9.9.36-53644 still carries the same WTLogin state
            // literals; 52230 bytecode fixes 0..4 as NotLoggedIn/LoggingIn/
            // LoginAbort/LoginSucceeded/OneClickVerify. Map conservatively:
            // never bind identity from state alone and never disturb pending QR.
            var stateValue = args.length > 0 && typeof args[0] === 'number' &&
              Number.isInteger(args[0]) ? args[0] : null;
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
        } catch (_) {
          clearQr();
          S.phase = 'failed';
          S.detail = 'login_failed';
          bump();
        }
        if (row) row.phase_after = S.phase;
        return row;
      }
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
      G.__caligo_login = S;
      var listenerId;
      startStage = 'add';
      try {
        listenerId = svc.addKernelLoginListener(listener);
      } catch (e) {
        S.armed = false;
        S.listenerRegistration = 'add_failed';
        delete G.__caligo_login;
        return 'ERR:listener_add_' + errLabel(e) + ':' + errDetail(e);
      }
      // The real binding's return type is recorded rather than assumed:
      // pass the exact returned value back to removeKernelLoginListener.
      S.listenerId = listenerId;
      S.listenerIdShape = shapeOfValue(listenerId, 128);
      return 'ARMED mode=' + S.mode + ' listener=' + S.listenerIdShape.type;
    } catch (e) { return 'ERR:' + startStage + '_' + errLabel(e) + ':' + errDetail(e); }
  }
  if (!S) return 'NOT_ARMED';
  if (config.action === 'poll') {
    try {
      var out = {
        phase: S.phase,
        detail: S.detail,
        revision: S.revision,
        stopped: S.stopped,
        listener_registration: S.listenerRegistration,
        qr_png_base64: S.mode === 'observer' ? S.qrBase64 : null,
        qr_present: S.qrBase64 !== null,
        qr_shape: S.qrShape,
        events: S.events,
        event_overflow: S.eventOverflow,
        callback_counts: S.callbackCounts,
        refresh_requested: S.refreshRequested,
        refresh_result: S.refreshResult,
        control_promise: S.controlPromise,
        listener_id_shape: S.listenerIdShape,
        surface: S.surface
      };
      S.events = [];
      S.eventOverflow = false;
      return JSON.stringify(out);
    } catch (e) { return 'ERR:poll_' + errLabel(e); }
  }
  if (config.action === 'request_qr') {
    try {
      if (S.stopped) return 'ERR:stopped';
      if (S.mode === 'probe' && S.refreshRequested) return 'ALREADY_REQUESTED';
      S.refreshRequested = true;
      var value = S.service.getQRCodePicture();
      var kind = value && typeof value.then === 'function' ? 'promise' : typeof value;
      S.refreshResult = {type: kind};
      if (kind === 'boolean') S.refreshResult.value = value;
      if (kind === 'promise') {
        try { value.then(function () {}, function () {}); } catch (_) {}
      }
      return 'REQUESTED:' + kind;
    } catch (e) {
      S.refreshRequested = true;
      S.refreshResult = {type: 'error', error: errLabel(e)};
      return 'ERR:refresh_' + errLabel(e);
    }
  }
  if (config.action === 'control') {
    if (S.stopped) return 'ERR:stopped';
    var op = config.op;
    var serviceOps = op === 'connect' || op === 'cancel' || op === 'abort-polling' ||
      op === 'msf-status' || op === 'destroy';
    var sessionOps = op === 'session-offline-sync-true' || op === 'session-offline-sync-false' ||
      op === 'session-offline' || op === 'session-online';
    var msfOps = op === 'msf-offline' || op === 'msf-online';
    var loginOps = op === 'quick-login' || op === 'password-login-empty' ||
      op === 'init-config-empty';
    if (!serviceOps && !sessionOps && !msfOps && !loginOps) {
      return 'ERR:unknown_control';
    }
    var before = null;
    try { before = S.service.getMsfStatus(); } catch (e) { before = 'error:' + errLabel(e); }
    var msfBefore = null;
    try {
      var msfQ = process._linkedBinding('QQNT');
      var msfSession = msfQ.NodeIQQNTWrapperSession.getNTWrapperSession('nt_1');
      msfBefore = msfSession.getMSFService().getMsfStatus();
    } catch (e) { msfBefore = 'error:' + errLabel(e); }
    var value;
    try {
      if (serviceOps) {
        if (op === 'connect') value = S.service.connect();
        else if (op === 'cancel') value = S.service.cancel();
        else if (op === 'abort-polling') value = S.service.abortPolling();
        else if (op === 'destroy') value = S.service.destroy();
        else value = before;
      } else if (loginOps) {
        if (op === 'quick-login') value = S.service.quickLoginWithUin('1');
        else if (op === 'password-login-empty') value = S.service.passwordLogin({});
        else value = S.service.initConfig({});
      } else {
        var q = process._linkedBinding('QQNT');
        var sessions = q && q.NodeIQQNTWrapperSession;
        if (!sessions || typeof sessions.getNTWrapperSession !== 'function') {
          return 'ERR:session_binding_missing';
        }
        var session = sessions.getNTWrapperSession('nt_1');
        if (!session || (typeof session !== 'object' && typeof session !== 'function')) {
          return 'ERR:session_unavailable';
        }
        if (msfOps) {
          if (typeof session.getMSFService !== 'function') return 'ERR:msf_getter_missing';
          var msf = session.getMSFService();
          if (!msf || (typeof msf !== 'object' && typeof msf !== 'function')) return 'ERR:msf_service_unavailable';
          if (op === 'msf-offline') {
            if (typeof msf.offline !== 'function') return 'ERR:msf_offline_missing';
            value = msf.offline();
          } else {
            if (typeof msf.online !== 'function') return 'ERR:msf_online_missing';
            value = msf.online();
          }
        } else if (op === 'session-offline-sync-true' || op === 'session-offline-sync-false') {
          if (typeof session.offLineSync !== 'function') return 'ERR:session_offline_sync_missing';
          value = session.offLineSync(op === 'session-offline-sync-true');
        } else {
          var engine = q.NodeIQQNTWrapperEngine;
          var e = engine && typeof engine.get === 'function' ? engine.get() : null;
          var device = e && typeof e.getDeviceInfo === 'function' ? e.getDeviceInfo() : null;
          if (!device) return 'ERR:device_info_missing';
          if (op === 'session-offline') {
            if (typeof session.offLine !== 'function') return 'ERR:session_offline_missing';
            value = session.offLine({deviceInfo: device});
          } else {
            if (typeof session.onLine !== 'function') return 'ERR:session_online_missing';
            value = session.onLine({userTrigger: true, deviceInfo: device, onLineBusinessInfo: {}});
          }
        }
      }
    } catch (e) {
      return 'ERR:' + op + '_' + errLabel(e) + ':' + errDetail(e);
    }
    var after = null;
    try { after = S.service.getMsfStatus(); } catch (e) { after = 'error:' + errLabel(e); }
    var msfAfter = null;
    try {
      var msfQ2 = process._linkedBinding('QQNT');
      var msfSession2 = msfQ2.NodeIQQNTWrapperSession.getNTWrapperSession('nt_1');
      msfAfter = msfSession2.getMSFService().getMsfStatus();
    } catch (e) { msfAfter = 'error:' + errLabel(e); }
    var promise = value && typeof value.then === 'function';
    if (promise) {
      var pendingOp = op;
      S.controlPromise = {op: pendingOp, status: 'pending'};
      try {
        value.then(function () {
          if (S.controlPromise && S.controlPromise.op === pendingOp) {
            S.controlPromise.status = 'resolved';
          }
        }, function (e) {
          if (S.controlPromise && S.controlPromise.op === pendingOp) {
            S.controlPromise.status = 'rejected';
            S.controlPromise.error = errLabel(e);
          }
        });
      } catch (_) {}
    }
    return JSON.stringify({
      op: op,
      before: shapeOfValue(before, 64),
      msf_before: shapeOfValue(msfBefore, 64),
      value: promise ? {type: 'promise'} : shapeOfValue(value, 64),
      after: shapeOfValue(after, 64),
      msf_after: shapeOfValue(msfAfter, 64)
    });
  }
  if (config.action === 'stop') {
    try {
      if (S.stopped) return 'ALREADY_STOPPED';
      if (!S.service || typeof S.service.removeKernelLoginListener !== 'function') {
        return 'ERR:listener_remove_surface_missing';
      }
      S.stopped = true;
      var removed;
      try {
        removed = S.service.removeKernelLoginListener(S.listenerId);
      } catch (e) {
        S.listenerRegistration = 'remove_unknown';
        return 'ERR:listener_remove_failed_' + errLabel(e);
      }
      S.listenerRegistration = 'removed';
      S.removeResult = shapeOfValue(removed, 0);
      var before = [S.revision, S.phase, S.detail, S.qrBase64, S.eventOrder, S.events.length];
      try {
        if (S.listener && typeof S.listener.onQRCodeGetPicture === 'function') S.listener.onQRCodeGetPicture({});
        if (S.listener && typeof S.listener.onQRCodeSessionUserScaned === 'function') S.listener.onQRCodeSessionUserScaned();
        if (S.listener && typeof S.listener.onQRCodeLoginSucceed === 'function') S.listener.onQRCodeLoginSucceed({});
      } catch (_) {}
      var unchanged = S.revision === before[0] && S.phase === before[1] && S.detail === before[2] &&
        S.qrBase64 === before[3] && S.eventOrder === before[4] && S.events.length === before[5];
      S.stopProbe = unchanged ? 'pass' : 'fail';
      S.qrBase64 = null;
      S.qrShape = null;
      delete G.__caligo_login;
      return 'STOPPED stop_probe=' + S.stopProbe + ' post_stop=' + S.postStopCallbacks +
        ' remove=' + S.removeResult.type + ' listener_id=' + (S.listenerIdShape ? S.listenerIdShape.type : 'none');
    } catch (e) { return 'ERR:stop_' + errLabel(e); }
  }
  return 'ERR:unknown_action';
}
