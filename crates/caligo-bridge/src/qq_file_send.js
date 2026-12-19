function (args) {
  const reply = value => JSON.stringify(value);
  const failure = error => reply({err:error});
  const R = globalThis.__caligo_res;
  if (!R || R.stopped || !/^[1-9][0-9]{0,19}$/.test(args.account) || R.voiceAccount !== args.account)
    return failure('file_profile_unavailable');
  const chatType = args.chatType;
  const hex64 = value => typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);
  const validName = value => {
    if (typeof value !== 'string' || value.length === 0) return false;
    const bytes = Buffer.byteLength(value, 'utf8');
    if (bytes < 1 || bytes > 255 || value !== value.trim() || value === '.' || value === '..' ||
        value.charAt(value.length - 1) === '.' || /[\/\\\u0000-\u001f\u007f]/.test(value)) return false;
    const dot = value.lastIndexOf('.');
    const stem = (dot >= 0 ? value.slice(0, dot) : value).toLowerCase();
    if (/^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/.test(stem)) return false;
    if (dot >= 0) {
      const ext = value.slice(dot + 1).toLowerCase();
      if (['exe','dll','com','bat','cmd','scr','pif','msi','msp','cpl','hta','vbs','vbe','js','jse','wsf','wsh','ps1','psm1','jar','reg','lnk','url','sys','drv','iso','img'].indexOf(ext) >= 0) return false;
    }
    return true;
  };
  if ((chatType !== 1 && chatType !== 2) ||
      !/^[1-9][0-9]{0,19}$/.test(args.peerUin) || (chatType === 1 && args.peerUin === args.account) ||
      !/^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(args.requestId) ||
      !Number.isInteger(args.wireSeq) || args.wireSeq <= 0 ||
      !Number.isInteger(args.timeoutMs) || args.timeoutMs <= 0 ||
      !validName(args.fileName) || !hex64(args.fileSha256) ||
      !Number.isInteger(args.size) || args.size < 1 || args.size > 8 * 1024 * 1024 ||
      typeof args.filePath !== 'string' || args.filePath.length === 0 || args.filePath.length > 1024)
    return failure('invalid_file_request');
  if (Object.hasOwn(R.sends, args.requestId) || Object.hasOwn(R.sendResults, args.requestId) ||
      Object.keys(R.sends).length >= 128 || Object.keys(R.sendResults).length >= 128)
    return failure('send_capacity_or_duplicate');

  const deadline = Date.now() + args.timeoutMs;
  let cookie, peerUid, element, file;
  const windows = process.platform === 'win32';
  const samePath = (left, right) => windows ? left.toLowerCase() === right.toLowerCase() : left === right;
  try {
    if (typeof process.getBuiltinModule !== 'function')
      return failure('builtin_module_unavailable');
    if (!R.ms || typeof R.ms.getRichMediaFilePathForGuild !== 'function' ||
        typeof R.ms.sendMsg !== 'function')
      return failure('native_file_api_unavailable');
    const fs = process.getBuiltinModule('node:fs');
    const path = process.getBuiltinModule('node:path');
    const crypto = process.getBuiltinModule('node:crypto');
    peerUid = args.peerUin;
    if (chatType === 1) {
      const profile = R.session.getProfileService();
      const mapped = profile.getUidByUin('FriendsServiceImpl', [args.peerUin]);
      peerUid = mapped instanceof Map && Map.prototype.get.call(mapped, args.peerUin);
      if (typeof peerUid !== 'string' || !/^u_[A-Za-z0-9_-]{1,128}$/.test(peerUid))
        return failure('private_uid_mapping_unavailable');
    }
    const serverTime = R.session.getMSFService().getServerTime();
    if (typeof serverTime !== 'string' || !serverTime || serverTime === '0')
      return failure('server_time_unavailable');
    cookie = R.ms.generateMsgUniqueId(chatType, serverTime);
    if (typeof cookie !== 'string' || !cookie || cookie === '0' ||
        Object.values(R.sends).some(send => send.cookie === cookie))
      return failure('invalid_cookie');

    // Shared with the image/video send paths so a native cookie cannot be
    // reused across media types after settlement or listener restart.
    const guardKey = '__caligo_image_cookie_guard_v1';
    if (!Object.prototype.hasOwnProperty.call(globalThis, guardKey)) {
      const seenCookies = new Set();
      const claimCookie = value => {
        if (typeof value !== 'string' || !value || value === '0' || value.length > 256) return 'invalid_cookie';
        if (seenCookies.has(value)) return 'invalid_cookie';
        if (seenCookies.size >= 65536) return 'cookie_history_exhausted';
        seenCookies.add(value); return 'ok';
      };
      Object.defineProperty(globalThis, guardKey, {value:claimCookie, writable:false, configurable:false, enumerable:false});
    }
    const guard = Object.getOwnPropertyDescriptor(globalThis, guardKey);
    if (!guard || typeof guard.value !== 'function' || guard.writable !== false || guard.configurable !== false)
      return failure('cookie_history_unavailable');
    const claim = guard.value(cookie);
    if (claim !== 'ok') return failure(claim);

    const normalizeSpool = asyncPath => {
      let value = path.normalize(asyncPath);
      if (!path.isAbsolute(value) || (windows && !/^[a-zA-Z]:[\\/]/.test(value))) return null;
      const base = path.basename(value);
      if (!/^[A-Za-z0-9._-]{1,128}$/.test(base)) return null;
      const stat = fs.lstatSync(value);
      if (stat.isSymbolicLink() || !stat.isFile()) return null;
      const real = fs.realpathSync(value);
      if (typeof real !== 'string' || !path.isAbsolute(real) ||
          (windows && !/^[a-zA-Z]:[\\/]/.test(real))) return null;
      return {value, real, stat};
    };
    const readExact = (filePath, expectedSize) => {
      const fd = fs.openSync(filePath, 'r');
      try {
        const opened = fs.fstatSync(fd);
        if (!opened.isFile() || opened.size !== expectedSize) return null;
        const bytes = Buffer.alloc(expectedSize);
        let offset = 0;
        while (offset < bytes.length) {
          const read = fs.readSync(fd, bytes, offset, bytes.length - offset, offset);
          if (!read) return null;
          offset += read;
        }
        if (fs.fstatSync(fd).size !== expectedSize) return null;
        return bytes;
      } finally {
        fs.closeSync(fd);
      }
    };
    const writeVerified = (dest, bytes, sha256) => {
      try {
        fs.writeFileSync(dest, bytes, {flag:'wx'});
      } catch (error) {
        if (error.code !== 'EEXIST') throw error;
      }
      const entry = fs.lstatSync(dest);
      if (!entry.isFile() || entry.size !== bytes.length || !samePath(fs.realpathSync(dest), dest))
        return false;
      const stored = readExact(dest, bytes.length);
      return !!stored && crypto.createHash('sha256').update(stored).digest('hex') === sha256;
    };

    const spool = normalizeSpool(args.filePath);
    if (!spool) return failure('invalid_file_spool_path');
    if (spool.stat.size !== args.size) return failure('file_spool_size_mismatch');
    const bytes = readExact(spool.real, args.size);
    if (!bytes) return failure('file_spool_size_mismatch');
    if (crypto.createHash('sha256').update(bytes).digest('hex') !== args.fileSha256)
      return failure('file_spool_hash_mismatch');
    if (bytes.length < 1) return failure('invalid_file_bytes');

    const md5 = crypto.createHash('md5').update(bytes).digest('hex');
    const name = args.fileName;
    const rawDest = R.ms.getRichMediaFilePathForGuild({
      md5HexStr: md5, fileName: name, elementType: 3, elementSubType: 0,
      thumbSize: 0, needCreate: true, downloadType: 1, file_uuid: ''
    });
    let rawPath = rawDest;
    if (rawDest && typeof rawDest === 'object') {
      const keys = ['filePath', 'path', 'file_path', 'filepath'];
      for (let i = 0; i < keys.length; i++) {
        if (typeof rawDest[keys[i]] === 'string') { rawPath = rawDest[keys[i]]; break; }
      }
    }
    if (typeof rawPath !== 'string') {
      const type = rawDest === null ? 'null' : typeof rawDest;
      let shape = 'none';
      if (rawDest && typeof rawDest === 'object') {
        const names = Object.keys(rawDest).slice(0, 16);
        shape = ['filePath', 'path', 'file_path', 'filepath'].find(k => names.indexOf(k) >= 0) || 'other';
      }
      return failure('invalid_file_storage_type_' + type + '_' + shape);
    }
    let dest = path.normalize(rawPath);
    if (!path.isAbsolute(dest) || (windows && !/^[a-zA-Z]:[\\/]/.test(dest)))
      return failure('invalid_file_storage_path_absolute');
    const basename = path.basename(dest);
    const ext = path.extname(name);
    if (!/^[^\/\\\u0000-\u001f\u007f]{1,255}$/.test(basename) ||
        !(samePath(basename, name) || samePath(basename, md5) ||
          (ext && samePath(basename, md5 + ext))))
      return failure('invalid_file_storage_basename');
    const parent = path.dirname(dest);
    fs.mkdirSync(parent, {recursive: true});
    const realParent = fs.realpathSync(parent);
    if (typeof realParent !== 'string' || !path.isAbsolute(realParent) ||
        (windows && !/^[a-zA-Z]:[\\/]/.test(realParent)))
      return failure('invalid_file_storage_parent');
    dest = path.join(realParent, basename);
    if (!writeVerified(dest, bytes, args.fileSha256))
      return failure('file_storage_mismatch');

    file = {size: args.size, md5, name};
    element = {elementType: 3, elementId: '', fileElement: {
      fileName: name, folderId: '', filePath: dest, fileSize: String(args.size)
    }};
  } catch (_) {
    return failure('file_preparation_failed');
  }
  if (R.stopped || Date.now() >= deadline) return failure('file_preparation_expired');

  const key = args.requestId;
  const pending = {cookie, chat: chatType, peer: peerUid, peerUin: args.peerUin, file, selfUin: args.account,
    wireSeq: args.wireSeq, deadline, addId: null, updateId: null, done: false};
  R.sends[key] = pending;
  R.sendResults[key] = {status: 'pending'};
  function result(status, detail) {
    if (R.stopped || R.sends[key] !== pending) return;
    pending.promiseDone = true;
    pending.promiseStatus = status;
    if (status === 'unknown') pending.unknownReason = detail.reason;
    if (pending.readback) {
      R.settleSendResult(R, key, pending);
    } else if (!pending.ambiguous && !pending.timedOut) {
      R.sendResults[key] = detail;
    }
    if (status !== 'accepted') pending.failed = true;
  }
  const unknown = reason => result('unknown', {status: 'unknown',
    reason: typeof reason === 'string' ? reason : 'file_submit_unknown'});
  try {
    const promise = R.ms.sendMsg('0', {chatType, peerUid, guildId: cookie}, [element], new Map());
    Promise.resolve(promise).then(value => {
      if (value && value.result === 0) {
        result('accepted', {status: 'accepted'});
      } else if (value && Number.isSafeInteger(value.result)) {
        unknown('send_result_ambiguous=' + String(value.result));
      } else {
        unknown();
      }
    }, () => unknown());
  } catch (_) {
    unknown();
  }
  return reply({fired: true, mid: key});
}
