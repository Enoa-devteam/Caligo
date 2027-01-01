// Caligo Linux headed-login agent (product P2).
//
// Runs inside the official Linux QQ Electron main process after the loader
// chains the official entry. It drives the shared login_observer.js state
// machine, reports ephemeral snapshots over a private Unix-domain socket with
// a per-run token, accepts explicit refresh/verify/rebind/stop commands, and
// never writes QR payloads, identity values, nicknames or credentials to disk
// or logs. Message bridge / send paths are out of scope (P3).
(function () {
  'use strict';
  var fs = require('fs');
  var net = require('net');
  var path = require('path');
  var crypto = require('crypto');
  // Electron patches fs for asar archives (application.asar appears as a
  // directory) and the P2 LD_PRELOAD shim redirects package.json reads to an
  // in-memory rewritten copy. Admission must hash the exact installed bytes:
  // original-fs bypasses the Electron asar patch and the package.json alias
  // below avoids the suffix match in caligo_loader.c.
  var rawFs = null;
  try { rawFs = require('original-fs'); } catch (_) { rawFs = null; }
  var sourceFs = rawFs || fs;

  var socketPath = process.env.CALIGO_AGENT_SOCKET || '/run/caligo/login.sock';
  var tokenPath = process.env.CALIGO_AGENT_TOKEN_FILE || '/var/lib/caligo/agent.token';
  var observerPath = process.env.CALIGO_LOGIN_OBSERVER_JS || '/opt/caligo/login_observer.js';
  var markerDir = process.env.CALIGO_AGENT_MARKER_DIR || path.dirname(socketPath);
  var wrapperPath = process.env.CALIGO_QQ_WRAPPER_PATH || '/opt/QQ/resources/app/wrapper.node';
  var qqRoot = process.env.CALIGO_QQ_ROOT || '/opt/QQ';
  var manifestPath = process.env.CALIGO_QQ_MANIFEST || '/opt/caligo/linux-qq-manifest.json';
  var MAX_LINE = 256 * 1024;
  var MAX_MANIFEST_BYTES = 64 * 1024;
  var MAX_MODULES = 32;

  function log(message) {
    try {
      process.stderr.write('[caligo-login-agent] ' + String(message).replace(/[\r\n]+/g, ' ').slice(0, 200) + '\n');
    } catch (_) {}
  }

  function safePackageVersion() {
    try {
      var raw = fs.readFileSync('/opt/QQ/resources/app/package.json', 'utf8');
      var parsed = JSON.parse(raw);
      if (parsed && typeof parsed.version === 'string' && parsed.version.length <= 64) return parsed.version;
    } catch (_) {}
    return null;
  }

  function writeMarker() {
    try {
      fs.mkdirSync(markerDir, { recursive: true });
      fs.writeFileSync(path.join(markerDir, 'agent-loaded'), 'pid=' + process.pid + '\n');
    } catch (_) {}
  }

  function loadObserver() {
    var source = fs.readFileSync(observerPath, 'utf8');
    var factory = new Function('return (' + source + ');')();
    if (typeof factory !== 'function') throw new Error('observer_not_function');
    return factory;
  }

  function validAccount(value) {
    return typeof value === 'string' && /^[1-9][0-9]{0,19}$/.test(value);
  }

  function validLabel(value, max) {
    return typeof value === 'string' && value.length > 0 && value.length <= max &&
      /^[A-Za-z0-9_.-]+$/.test(value);
  }

  function validSha256(value) {
    return typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);
  }

  function validRelativePath(value) {
    if (typeof value !== 'string' || value.length === 0 || value.length > 256) return false;
    if (value.indexOf('\\') >= 0 || value.indexOf('\u0000') >= 0) return false;
    if (value.charAt(0) === '/') return false;
    var parts = value.split('/');
    for (var i = 0; i < parts.length; i++) {
      if (parts[i] === '' || parts[i] === '.' || parts[i] === '..') return false;
    }
    return true;
  }

  function sha256File(file, expectedSize) {
    var fd;
    try {
      fd = sourceFs.openSync(file, 'r');
    } catch (_) {
      return { ok: false, reason: 'unreadable' };
    }
    try {
      var stat = sourceFs.fstatSync(fd);
      if (!stat || typeof stat.isFile !== 'function' || !stat.isFile()) {
        return { ok: false, reason: 'not_regular' };
      }
      if (typeof stat.size !== 'number' || stat.size !== expectedSize) {
        return { ok: false, reason: 'size_mismatch' };
      }
      var hash = crypto.createHash('sha256');
      var buffer = Buffer.alloc(1024 * 1024);
      var offset = 0;
      while (offset < expectedSize) {
        var want = Math.min(buffer.length, expectedSize - offset);
        var count = sourceFs.readSync(fd, buffer, 0, want, offset);
        if (!(count > 0)) return { ok: false, reason: 'short_read' };
        hash.update(buffer.subarray(0, count));
        offset += count;
      }
      return { ok: true, digest: hash.digest('hex') };
    } catch (_) {
      return { ok: false, reason: 'unreadable' };
    } finally {
      try { sourceFs.closeSync(fd); } catch (_) {}
    }
  }

  function manifestFilePath(root, relative) {
    // caligo_loader.c redirects any path ending resources/app/package.json;
    // the .. alias resolves to the same file without matching that suffix.
    // Plain concatenation is required: path.join would normalize the .. away.
    var base = String(root).replace(/\/+$/, '');
    if (relative === 'resources/app/package.json') {
      return base + '/resources/app/../app/package.json';
    }
    return base + '/' + relative;
  }

  // Exact-file SHA-256 admission. Runs before any QQNT binding, listener or
  // query. Unknown/tampered builds return ok=false with a fixed reason and
  // never touch process._linkedBinding.
  function evaluateAdmission() {
    var summary = { baseline_id: 'unknown', ok: false, reason: 'manifest_invalid', files_checked: 0, mismatch_roles: [] };
    var raw;
    try {
      raw = sourceFs.readFileSync(manifestPath, 'utf8');
    } catch (_) {
      summary.reason = 'manifest_missing';
      return summary;
    }
    if (typeof raw !== 'string' || raw.length === 0 || raw.length > MAX_MANIFEST_BYTES) {
      summary.reason = 'manifest_size';
      return summary;
    }
    var manifest;
    try { manifest = JSON.parse(raw); } catch (_) { return summary; }
    if (!manifest || typeof manifest !== 'object' || Array.isArray(manifest)) return summary;
    if (manifest.schema_version !== 1 || manifest.platform !== 'linux-x64') return summary;
    if (!validLabel(manifest.baseline_id, 64)) return summary;
    summary.baseline_id = manifest.baseline_id;
    var policy = manifest.policy;
    if (!policy || policy.on_mismatch !== 'reject_before_native_call' ||
        policy.auto_multi_version !== false || policy.recognition !== 'exact-file-sha256') {
      summary.reason = 'manifest_policy';
      return summary;
    }
    var qq = manifest.qq;
    if (!qq || typeof qq !== 'object' || typeof qq.root !== 'string' ||
        qq.root.length === 0 || qq.root.charAt(0) !== '/' || !validLabel(qq.package_version, 64) ||
        !validLabel(qq.deb_name, 128) || !validSha256(qq.deb_sha256)) {
      summary.reason = 'manifest_qq';
      return summary;
    }
    if (!Array.isArray(manifest.modules) || manifest.modules.length < 1 ||
        manifest.modules.length > MAX_MODULES) {
      summary.reason = 'manifest_modules';
      return summary;
    }
    var seenPaths = {}, seenRoles = {}, required = {
      'launcher': true, 'session-shell-wrapper': true, 'business-js-native': true, 'app-bundle': true
    };
    for (var i = 0; i < manifest.modules.length; i++) {
      var module = manifest.modules[i];
      if (!module || typeof module !== 'object' || !validLabel(module.role, 48) ||
          !validRelativePath(module.path) || !validSha256(module.sha256) ||
          !Number.isSafeInteger(module.size_bytes) || module.size_bytes <= 0) {
        summary.reason = 'manifest_module_shape';
        return summary;
      }
      if (seenPaths[module.path] || seenRoles[module.role]) {
        summary.reason = 'manifest_module_duplicate';
        return summary;
      }
      seenPaths[module.path] = true;
      seenRoles[module.role] = true;
    }
    if (!Object.keys(required).every(function (role) { return seenRoles[role] === true; })) {
      summary.reason = 'manifest_required_module';
      return summary;
    }
    var firstReason = null, checked = 0, mismatches = [];
    for (var j = 0; j < manifest.modules.length; j++) {
      var entry = manifest.modules[j];
      checked += 1;
      var full = manifestFilePath(qqRoot, entry.path);
      var stat;
      try { stat = sourceFs.lstatSync(full); } catch (_) {
        mismatches.push(entry.role);
        if (!firstReason) firstReason = 'module_missing';
        continue;
      }
      if (stat.isSymbolicLink() || !stat.isFile()) {
        mismatches.push(entry.role);
        if (!firstReason) firstReason = 'module_not_regular';
        continue;
      }
      var hashed = sha256File(full, entry.size_bytes);
      if (!hashed.ok) {
        mismatches.push(entry.role);
        if (!firstReason) firstReason = 'module_' + hashed.reason;
        continue;
      }
      if (hashed.digest !== entry.sha256) {
        mismatches.push(entry.role);
        if (!firstReason) firstReason = 'module_hash_mismatch';
      }
    }
    summary.files_checked = checked;
    summary.ok = mismatches.length === 0;
    summary.reason = summary.ok ? 'ok' : (firstReason || 'module_rejected');
    summary.mismatch_roles = mismatches.slice(0, 16);
    return summary;
  }

  var state = {
    observer: null,
    armed: false,
    admission: null,
    expectedAccount: null,
    epoch: 0,
    socket: null,
    connected: false,
    awaitingConfigure: false,
    configureTimer: null,
    reconnectTimer: null,
    reconnectDelay: 500,
    pollTimer: null,
    armTimer: null,
    armAttempts: 0,
    lineBuffer: '',
    lastSent: '',
    inventoryRequested: false,
    stopping: false,
  };

  function safeSend(message) {
    var socket = state.socket;
    if (!socket || !state.connected || socket.destroyed) return false;
    try {
      socket.write(JSON.stringify(message) + '\n');
      return true;
    } catch (_) {
      return false;
    }
  }

  function clearPoll() {
    if (state.pollTimer) {
      clearInterval(state.pollTimer);
      state.pollTimer = null;
    }
  }

  function clearArmTimer() {
    if (state.armTimer) {
      clearTimeout(state.armTimer);
      state.armTimer = null;
    }
  }

  function clearConfigureTimer() {
    if (state.configureTimer) {
      clearTimeout(state.configureTimer);
      state.configureTimer = null;
    }
  }

  function notifyBridge(snapshot) {
    try {
      if (snapshot) {
        globalThis.__caligo_linux_login_snapshot = {
          phase: snapshot.phase,
          detail: snapshot.detail,
          revision: snapshot.revision,
          account: state.expectedAccount,
        };
      } else {
        globalThis.__caligo_linux_login_snapshot = null;
      }
      if (state.expectedAccount) globalThis.__caligo_linux_account = state.expectedAccount;
      if (typeof globalThis.__caligo_bridge_on_login_state === 'function') {
        globalThis.__caligo_bridge_on_login_state(snapshot);
      }
    } catch (_) {}
  }

  function stopObserverLocally(sendStopProbe) {
    clearPoll();
    clearArmTimer();
    if (state.observer && state.armed) {
      try { state.observer({ action: 'stop' }); } catch (_) {}
    }
    var wasArmed = state.armed;
    state.armed = false;
    state.expectedAccount = null;
    state.lastSent = '';
    state.inventoryRequested = false;
    if (wasArmed) notifyBridge({ phase: 'offline', detail: 'logout', revision: null });
    if (sendStopProbe) log('observer-stopped');
  }

  function currentSnapshot() {
    if (!state.observer || !state.armed) return null;
    var output;
    try { output = state.observer({ action: 'poll' }); } catch (_) { return null; }
    if (typeof output !== 'string' || output === 'NOT_ARMED' || output.indexOf('ERR:') === 0) return null;
    var parsed;
    try { parsed = JSON.parse(output); } catch (_) { return null; }
    if (!parsed || typeof parsed !== 'object') return null;
    if (!Number.isSafeInteger(parsed.revision) || parsed.revision <= 0) return null;
    var allowed = { connecting: 1, waiting_qr: 1, scanned: 1, confirmed: 1, expired: 1, failed: 1, offline: 1 };
    if (typeof parsed.phase !== 'string' || allowed[parsed.phase] !== 1) return null;
    var detail = typeof parsed.detail === 'string' && parsed.detail.length <= 48 ? parsed.detail : null;
    var qr = typeof parsed.qr_png_base64 === 'string' && parsed.qr_png_base64.length > 0 ? parsed.qr_png_base64 : null;
    if (parsed.phase !== 'waiting_qr' && parsed.phase !== 'scanned') qr = null;
    return { revision: parsed.revision, phase: parsed.phase, detail: detail, qr_png_base64: qr };
  }

  function sendCurrentState(force) {
    var snapshot = currentSnapshot();
    if (!snapshot) return;
    var message = {
      type: 'state',
      epoch: state.epoch,
      revision: snapshot.revision,
      phase: snapshot.phase,
      detail: snapshot.detail,
      qr_png_base64: snapshot.qr_png_base64,
    };
    var encoded = JSON.stringify(message);
    if (!force && encoded === state.lastSent) return;
    if (safeSend(message)) state.lastSent = encoded;
    notifyBridge({
      phase: snapshot.phase,
      detail: snapshot.detail,
      revision: snapshot.revision,
      account: state.expectedAccount,
    });
  }

  function startPolling() {
    clearPoll();
    state.pollTimer = setInterval(function () {
      if (!state.armed) return;
      sendCurrentState(false);
    }, 200);
    if (state.pollTimer && typeof state.pollTimer.unref === 'function') state.pollTimer.unref();
  }

  function summarizeLoginList(value, expected) {
    var list = null;
    if (value && Array.isArray(value.LocalLoginInfoList)) list = value.LocalLoginInfoList;
    else if (Array.isArray(value)) list = value;
    if (!list) return { count: 0, matched: false };
    var count = Math.min(list.length, 64);
    var matched = false;
    for (var i = 0; i < count && !matched; i++) {
      var item = list[i];
      if (!item || typeof item !== 'object') continue;
      var keys = Object.keys(item).slice(0, 32);
      for (var k = 0; k < keys.length; k++) {
        var valueAtKey;
        try { valueAtKey = item[keys[k]]; } catch (_) { continue; }
        var text = typeof valueAtKey === 'string' ? valueAtKey
          : (typeof valueAtKey === 'number' && Number.isSafeInteger(valueAtKey) ? String(valueAtKey) : null);
        if (text === expected) { matched = true; break; }
      }
    }
    return { count: count, matched: matched };
  }

  function admissionAllowed() {
    return !!(state.admission && state.admission.ok === true);
  }

  function requestInventory() {
    if (!admissionAllowed()) return;
    if (state.inventoryRequested || !state.expectedAccount) return;
    state.inventoryRequested = true;
    var expected = state.expectedAccount;
    var service = null;
    try {
      var binding = process._linkedBinding('QQNT');
      var cls = binding && binding.NodeIKernelLoginService;
      if (cls && typeof cls.get === 'function') service = cls.get();
    } catch (_) {}
    if (!service) return;
    function summarizeGuid() {
      return Promise.resolve().then(function () { return service.getMachineGuid(); }).then(function (value) {
        if (typeof value !== 'string' || value.length === 0 || value.length > 256) return null;
        return crypto.createHash('sha256').update(value).digest('hex');
      }).catch(function () { return null; });
    }
    function summarizeList() {
      return Promise.resolve().then(function () { return service.getLoginList(); }).then(function (value) {
        return summarizeLoginList(value, expected);
      }).catch(function () { return { count: 0, matched: false }; });
    }
    Promise.all([summarizeGuid(), summarizeList()]).then(function (results) {
      if (state.expectedAccount !== expected) return;
      safeSend({
        type: 'inventory',
        saved_login_count: results[1].count,
        saved_login_matches_expected: results[1].matched,
        machine_guid_sha256: results[0],
      });
    }).catch(function () {});
  }

  function failUnavailable(detail) {
    var epoch = state.epoch > 0 ? state.epoch : 1;
    state.armed = false;
    clearPoll();
    safeSend({ type: 'state', epoch: epoch, revision: 1, phase: 'failed', detail: detail, qr_png_base64: null });
  }

  function attemptArm(account, rebind) {
    if (!admissionAllowed()) {
      failUnavailable('admission_rejected');
      log('observer-arm-refused reason=admission_rejected');
      return false;
    }
    if (!state.observer) {
      state.observer = loadObserver();
    }
    var result;
    try {
      result = state.observer({ action: 'start', mode: 'observer', expected_account: account });
    } catch (_) {
      result = 'ERR:start_threw';
    }
    var ok = typeof result === 'string' &&
      (result.indexOf('ARMED') === 0 || result.indexOf('ALREADY') === 0);
    if (!ok) {
      if (rebind) return false;
      state.armAttempts += 1;
      if (state.armAttempts >= 60) {
        log('observer-arm-timeout');
        failUnavailable('listener_unavailable');
      } else {
        clearArmTimer();
        state.armTimer = setTimeout(function () { attemptArm(account, false); }, 500);
        if (state.armTimer && typeof state.armTimer.unref === 'function') state.armTimer.unref();
      }
      return false;
    }
    clearArmTimer();
    state.armAttempts = 0;
    state.armed = true;
    state.expectedAccount = account;
    state.lastSent = '';
    state.inventoryRequested = false;
    if (typeof globalThis !== 'undefined') globalThis.__caligo_linux_account = account;
    startPolling();
    sendCurrentState(true);
    requestInventory();
    log('observer-armed epoch=' + state.epoch);
    return true;
  }

  function beginArm(account, rebind) {
    stopObserverLocally(false);
    state.epoch += 1;
    state.armAttempts = 0;
    if (rebind) {
      return attemptArm(account, true) ? state.epoch : 0;
    }
    attemptArm(account, false);
    return state.epoch;
  }

  function sleep(ms) {
    return new Promise(function (resolve) { setTimeout(resolve, ms); });
  }

  async function verifyLoginInfo() {
    if (!admissionAllowed()) {
      return { ok: false, status: 'unavailable', reason: 'admission_rejected' };
    }
    var expected = state.expectedAccount;
    if (!expected) return { ok: true, status: 'unavailable', reason: 'not_armed' };
    var surfaces = [];
    try { surfaces.push(process._linkedBinding('QQNT')); } catch (_) {}
    try { surfaces.push(require(wrapperPath)); } catch (_) {}
    var session = null;
    var profile = null;
    for (var i = 0; i < surfaces.length && !profile; i++) {
      var surface = surfaces[i];
      var sessions = surface && surface.NodeIQQNTWrapperSession;
      if (!sessions || typeof sessions.getNTWrapperSession !== 'function') continue;
      var candidates = ['nt_1', 'nt_0', 'nt_2', 'nt_3', 'nt_4', 'nt_5', 'nt_6', 'nt_7', 'nt_8', 'nt_9'];
      for (var j = 0; j < candidates.length && !profile; j++) {
        try {
          var candidateSession = sessions.getNTWrapperSession(candidates[j]);
          if (!candidateSession || typeof candidateSession !== 'object') continue;
          var sid = candidateSession.getSessionId();
          var sidValid = (typeof sid === 'string' && /^[A-Za-z0-9_-]{1,80}$/.test(sid) && sid !== '0') ||
            (Number.isSafeInteger(sid) && sid > 0);
          if (!sidValid) continue;
          if (typeof candidateSession.getProfileService !== 'function') continue;
          var candidateProfile = candidateSession.getProfileService();
          if (!candidateProfile ||
              typeof candidateProfile.getSelfStatus !== 'function' ||
              typeof candidateProfile.addKernelProfileListener !== 'function' ||
              typeof candidateProfile.removeKernelProfileListener !== 'function') continue;
          session = candidateSession;
          profile = candidateProfile;
        } catch (_) {}
      }
    }
    if (!profile) return { ok: true, status: 'unavailable', reason: 'profile_surface_unavailable' };
    var listenerId = null;
    try {
      var captured = null;
      var listener = new Proxy({
        onSelfStatusChanged: function (info) {
          if (captured || !info || typeof info !== 'object') return;
          try {
            var uid = info.uid;
            var uin = typeof info.uin === 'string' ? info.uin
              : (typeof info.uin === 'number' && Number.isSafeInteger(info.uin) ? String(info.uin) : null);
            if (typeof uid !== 'string' || !/^u_[A-Za-z0-9_-]{1,125}$/.test(uid)) return;
            if (uin === null || !/^[1-9][0-9]{0,19}$/.test(uin)) return;
            if (!Number.isSafeInteger(info.status) || info.status <= 0) return;
            captured = { uid: uid, uin: uin, status: info.status };
          } catch (_) {}
        }
      }, {
        get: function (target, key) {
          if (typeof key !== 'string') return undefined;
          if (key === 'onSelfStatusChanged') return target[key];
          return function () {};
        }
      });
      try {
        // The Linux binding may return undefined like the login listener; pass
        // the exact returned value back to removeKernelProfileListener.
        listenerId = profile.addKernelProfileListener(listener);
      } catch (_) {
        return { ok: true, status: 'unavailable', reason: 'profile_listener_add_failed' };
      }
      Promise.resolve().then(function () { return profile.getSelfStatus(); }).catch(function () {});
      var waited = 0;
      while (!captured && waited < 2500) {
        await sleep(50);
        waited += 50;
      }
      if (!captured) return { ok: true, status: 'unavailable', reason: 'self_status_timeout' };
      if (captured.status === 20) return { ok: true, status: 'unavailable', reason: 'self_status_offline' };
      if (captured.uin !== expected) return { ok: true, status: 'mismatch', reason: 'account_mismatch' };
      try {
        var currentSid = session.getSessionId();
        var currentValid = (typeof currentSid === 'string' && /^[A-Za-z0-9_-]{1,80}$/.test(currentSid) && currentSid !== '0') ||
          (Number.isSafeInteger(currentSid) && currentSid > 0);
        if (!currentValid) return { ok: true, status: 'invalid', reason: 'session_changed' };
      } catch (_) {
        return { ok: true, status: 'invalid', reason: 'session_unavailable' };
      }
      var nickname = null;
      if (typeof profile.getCoreAndBaseInfo === 'function') {
        try {
          var info = await Promise.resolve(profile.getCoreAndBaseInfo('nodeStore', [captured.uid]));
          if (info instanceof Map) {
            var item = Map.prototype.get.call(info, captured.uid);
            var core = item && item.coreInfo;
            if (core && core.uid === captured.uid && core.uin === captured.uin &&
                typeof core.nick === 'string' && core.nick.trim().length > 0 &&
                core.nick.length <= 128 && !/[\u0000-\u001f\u007f]/.test(core.nick)) {
              nickname = core.nick;
            }
          }
        } catch (_) {}
      }
      return { ok: true, status: 'verified', nickname: nickname };
    } catch (_) {
      return { ok: true, status: 'unavailable', reason: 'verify_threw' };
    } finally {
      if (listenerId !== null) {
        try { profile.removeKernelProfileListener(listenerId); } catch (_) {}
      }
    }
  }

  async function handleCommand(message) {
    var id = message && Number.isSafeInteger(message.id) ? message.id : null;
    var op = message && typeof message.op === 'string' ? message.op : '';
    if (id === null || !op) return;
    function reply(fields) {
      var out = { type: 'command_result', id: id, op: op, ok: fields.ok === true };
      if (fields.status !== undefined) out.status = fields.status;
      if (fields.nickname !== undefined && fields.nickname !== null) out.nickname = fields.nickname;
      if (fields.reason !== undefined && fields.reason !== null) out.reason = fields.reason;
      if (fields.epoch !== undefined) out.epoch = fields.epoch;
      safeSend(out);
    }
    if (op === 'refresh') {
      if (!admissionAllowed()) {
        reply({ ok: false, reason: 'admission_rejected' });
        log('command-refresh refused=admission_rejected');
        return;
      }
      if (!state.armed || !state.observer) {
        reply({ ok: false, reason: 'not_armed' });
        return;
      }
      var result;
      try { result = state.observer({ action: 'request_qr' }); } catch (_) { result = 'ERR:refresh_threw'; }
      var ok = typeof result === 'string' && result.indexOf('REQUESTED') === 0;
      reply({ ok: ok, reason: ok ? undefined : 'refresh_rejected' });
      log('command-refresh ok=' + ok);
      return;
    }
    if (op === 'verify') {
      var verification = await verifyLoginInfo();
      reply(verification);
      log('command-verify status=' + String(verification.status));
      return;
    }
    if (op === 'rebind') {
      if (!admissionAllowed()) {
        reply({ ok: false, reason: 'admission_rejected' });
        log('command-rebind refused=admission_rejected');
        return;
      }
      var account = state.expectedAccount;
      if (!account) {
        reply({ ok: false, reason: 'not_configured' });
        return;
      }
      var epoch = beginArm(account, true);
      if (!epoch) {
        reply({ ok: false, reason: 'observer_start_failed' });
        failUnavailable('listener_unavailable');
        return;
      }
      try { state.observer({ action: 'request_qr' }); } catch (_) {}
      reply({ ok: true, epoch: epoch });
      log('command-rebind epoch=' + epoch);
      return;
    }
    if (op === 'stop') {
      stopObserverLocally(true);
      try {
        if (typeof globalThis.__caligo_bridge_stop === 'function') globalThis.__caligo_bridge_stop();
      } catch (_) {}
      reply({ ok: true });
      log('command-stop');
      try { if (state.socket) state.socket.end(); } catch (_) {}
      return;
    }
    reply({ ok: false, reason: 'unknown_op' });
  }

  function handleLine(rawLine) {
    var line = String(rawLine || '').trim();
    if (!line) return;
    var message;
    try { message = JSON.parse(line); } catch (_) { return; }
    if (!message || typeof message !== 'object') return;
    if (message.type === 'configure') {
      clearConfigureTimer();
      state.awaitingConfigure = false;
      if (!validAccount(message.account)) {
        log('configure-invalid');
        return;
      }
      if (state.armed && state.expectedAccount === message.account) return;
      beginArm(message.account, false);
      return;
    }
    if (message.type === 'command') {
      Promise.resolve().then(function () { return handleCommand(message); }).catch(function () {
        if (Number.isSafeInteger(message.id)) {
          safeSend({ type: 'command_result', id: message.id, op: String(message.op || ''), ok: false, reason: 'command_failed' });
        }
      });
    }
  }

  function scheduleReconnect() {
    if (state.stopping || state.reconnectTimer) return;
    var delay = state.reconnectDelay;
    state.reconnectDelay = Math.min(state.reconnectDelay * 2, 2000);
    state.reconnectTimer = setTimeout(function () {
      state.reconnectTimer = null;
      connect();
    }, delay);
    if (state.reconnectTimer && typeof state.reconnectTimer.unref === 'function') state.reconnectTimer.unref();
  }

  function connect() {
    if (state.stopping) return;
    var token;
    try {
      token = fs.readFileSync(tokenPath, 'utf8').trim();
    } catch (_) {
      scheduleReconnect();
      return;
    }
    if (!/^[0-9a-fA-F]{64}$/.test(token)) {
      scheduleReconnect();
      return;
    }
    var socket = net.createConnection({ path: socketPath });
    state.socket = socket;
    state.connected = false;
    state.lineBuffer = '';
    socket.setEncoding('utf8');
    socket.on('connect', function () {
      if (state.socket !== socket) return;
      state.connected = true;
      state.awaitingConfigure = true;
      state.reconnectDelay = 500;
      clearConfigureTimer();
      state.configureTimer = setTimeout(function () {
        if (state.socket === socket && state.awaitingConfigure) {
          try { socket.destroy(); } catch (_) {}
        }
      }, 5000);
      if (state.configureTimer && typeof state.configureTimer.unref === 'function') state.configureTimer.unref();
      var hello = {
        type: 'hello',
        version: 1,
        token: token,
        pid: process.pid,
        qq_version: safePackageVersion(),
        admission: state.admission,
      };
      try { socket.write(JSON.stringify(hello) + '\n'); } catch (_) {}
    });
    socket.on('data', function (chunk) {
      if (state.socket !== socket) return;
      state.lineBuffer += chunk;
      if (state.lineBuffer.length > 512 * 1024) {
        try { socket.destroy(); } catch (_) {}
        return;
      }
      var index;
      while ((index = state.lineBuffer.indexOf('\n')) >= 0) {
        var line = state.lineBuffer.slice(0, index);
        state.lineBuffer = state.lineBuffer.slice(index + 1);
        if (line.length > MAX_LINE) {
          try { socket.destroy(); } catch (_) {}
          return;
        }
        handleLine(line);
      }
    });
    socket.on('error', function () {});
    socket.on('close', function () {
      if (state.socket !== socket) return;
      state.socket = null;
      state.connected = false;
      state.awaitingConfigure = false;
      clearConfigureTimer();
      stopObserverLocally(false);
      scheduleReconnect();
    });
  }

  function safeStart() {
    log('agent-start pid=' + process.pid);
    var startedAt = Date.now();
    try {
      state.admission = evaluateAdmission();
    } catch (_) {
      state.admission = {
        baseline_id: 'unknown', ok: false, reason: 'admission_error',
        files_checked: 0, mismatch_roles: []
      };
    }
    if (typeof globalThis !== 'undefined') globalThis.__caligo_linux_admission = state.admission;
    var elapsed = Math.min(Math.max(Date.now() - startedAt, 0), 60000);
    log('admission ok=' + (state.admission.ok === true) +
      ' baseline=' + state.admission.baseline_id +
      ' reason=' + state.admission.reason +
      ' files=' + state.admission.files_checked +
      ' ms=' + elapsed);
    if (!state.admission.ok) {
      log('admission-rejected roles=' + (state.admission.mismatch_roles || []).join(','));
    }
    writeMarker();
    connect();
  }

  process.on('beforeExit', function () {
    state.stopping = true;
    stopObserverLocally(false);
    try {
      if (typeof globalThis.__caligo_bridge_stop === 'function') globalThis.__caligo_bridge_stop();
    } catch (_) {}
  });

  try {
    safeStart();
  } catch (error) {
    log('agent-start-failed name=' + String((error && error.name) || 'error').slice(0, 64));
  }
})();
