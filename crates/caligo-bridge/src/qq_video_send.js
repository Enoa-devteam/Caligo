function (args) {
  const reply = value => JSON.stringify(value);
  const failure = error => reply({err:error});
  const R = globalThis.__caligo_res;
  if (!R || R.stopped || !/^[1-9][0-9]{0,19}$/.test(args.account) || R.voiceAccount !== args.account)
    return failure('video_profile_unavailable');
  const chatType = args.chatType;
  const hex64 = value => typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);
  if ((chatType !== 1 && chatType !== 2) ||
      !/^[1-9][0-9]{0,19}$/.test(args.peerUin) || (chatType === 1 && args.peerUin === args.account) ||
      !/^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(args.requestId) ||
      !Number.isInteger(args.wireSeq) || args.wireSeq <= 0 ||
      !Number.isInteger(args.timeoutMs) || args.timeoutMs <= 0 ||
      !hex64(args.videoSha256) || !hex64(args.thumbSha256) ||
      !Number.isInteger(args.size) || args.size < 24 || args.size > 8 * 1024 * 1024 ||
      !Number.isInteger(args.thumbSize) || args.thumbSize < 33 || args.thumbSize > 1024 * 1024 ||
      !Number.isInteger(args.width) || args.width < 1 || args.width > 32768 ||
      !Number.isInteger(args.height) || args.height < 1 || args.height > 32768 ||
      args.width * args.height > 100000000 ||
      !Number.isInteger(args.durationMs) || args.durationMs < 1 || args.durationMs > 3600000 ||
      typeof args.videoPath !== 'string' || typeof args.thumbPath !== 'string' ||
      args.videoPath.length === 0 || args.videoPath.length > 1024 ||
      args.thumbPath.length === 0 || args.thumbPath.length > 1024)
    return failure('invalid_video_request');
  if (Object.hasOwn(R.sends, args.requestId) || Object.hasOwn(R.sendResults, args.requestId) ||
      Object.keys(R.sends).length >= 128 || Object.keys(R.sendResults).length >= 128)
    return failure('send_capacity_or_duplicate');

  const deadline = Date.now() + args.timeoutMs;
  let cookie, peerUid, element, video;
  const windows = process.platform === 'win32';
  const samePath = (left, right) => windows ? left.toLowerCase() === right.toLowerCase() : left === right;
  try {
    if (typeof process.getBuiltinModule !== 'function')
      return failure('builtin_module_unavailable');
    if (!R.ms || typeof R.ms.getRichMediaFilePathForGuild !== 'function' ||
        typeof R.ms.sendMsg !== 'function')
      return failure('native_video_api_unavailable');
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

    // Shared with the image send path so a native cookie cannot be reused
    // across media types after settlement or listener restart.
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
    const readExact = (file, expectedSize) => {
      const fd = fs.openSync(file, 'r');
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

    const videoSpool = normalizeSpool(args.videoPath);
    const thumbSpool = normalizeSpool(args.thumbPath);
    if (!videoSpool || !thumbSpool) return failure('invalid_video_spool_path');
    if (videoSpool.stat.size !== args.size || thumbSpool.stat.size !== args.thumbSize)
      return failure('video_spool_size_mismatch');
    const videoBytes = readExact(videoSpool.real, args.size);
    const thumbBytes = readExact(thumbSpool.real, args.thumbSize);
    if (!videoBytes || !thumbBytes) return failure('video_spool_size_mismatch');
    if (crypto.createHash('sha256').update(videoBytes).digest('hex') !== args.videoSha256 ||
        crypto.createHash('sha256').update(thumbBytes).digest('hex') !== args.thumbSha256)
      return failure('video_spool_hash_mismatch');
    if (videoBytes.length < 24 || videoBytes.subarray(4, 8).toString('ascii') !== 'ftyp')
      return failure('invalid_video_file');
    if (thumbBytes.subarray(0, 8).toString('hex') !== '89504e470d0a1a0a')
      return failure('invalid_video_thumbnail');

    const md5 = crypto.createHash('md5').update(videoBytes).digest('hex');
    const thumbMd5 = crypto.createHash('md5').update(thumbBytes).digest('hex');
    const name = md5 + '.mp4';
    const rawDest = R.ms.getRichMediaFilePathForGuild({
      md5HexStr: md5, fileName: name, elementType: 5, elementSubType: 0,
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
      return failure('invalid_video_storage_type_' + type + '_' + shape);
    }
    let dest = path.normalize(rawPath);
    if (!path.isAbsolute(dest) || (windows && !/^[a-zA-Z]:[\\/]/.test(dest)))
      return failure('invalid_video_storage_path_absolute');
    if (!samePath(path.basename(dest), name)) {
      const base = path.basename(dest).toLowerCase();
      const ext = path.extname(base);
      return failure('invalid_video_storage_basename_' +
        (base.startsWith(md5) ? 'md5' : 'other') + '_' + (ext === '.mp4' ? 'mp4' : 'other'));
    }
    const parent = path.dirname(dest);
    fs.mkdirSync(parent, {recursive: true});
    const realParent = fs.realpathSync(parent);
    if (typeof realParent !== 'string' || !path.isAbsolute(realParent) ||
        (windows && !/^[a-zA-Z]:[\\/]/.test(realParent)))
      return failure('invalid_video_storage_parent');
    dest = path.join(realParent, name);
    if (!writeVerified(dest, videoBytes, args.videoSha256))
      return failure('video_storage_mismatch');

    const thumbDirRaw = path.basename(realParent).toLowerCase() === 'ori'
      ? path.join(path.dirname(realParent), 'Thumb')
      : realParent;
    fs.mkdirSync(thumbDirRaw, {recursive: true});
    const realThumbDir = fs.realpathSync(thumbDirRaw);
    if (typeof realThumbDir !== 'string' || !path.isAbsolute(realThumbDir) ||
        (windows && !/^[a-zA-Z]:[\\/]/.test(realThumbDir)))
      return failure('invalid_video_thumb_parent');
    const thumbName = md5 + '_0.png';
    const thumbDest = path.join(realThumbDir, thumbName);
    if (!writeVerified(thumbDest, thumbBytes, args.thumbSha256))
      return failure('video_thumb_storage_mismatch');

    video = {size: args.size, md5, thumbMd5, width: args.width, height: args.height,
      durationMs: args.durationMs, thumbSize: args.thumbSize};
    element = {elementType: 5, elementId: '', videoElement: {
      fileName: name, filePath: dest, videoMd5: md5, thumbMd5,
      fileTime: args.durationMs / 1000,
      thumbPath: new Map([[0, thumbDest]]),
      thumbSize: args.thumbSize,
      thumbWidth: args.width,
      thumbHeight: args.height,
      fileSize: String(args.size)
    }};
  } catch (_) {
    return failure('video_preparation_failed');
  }
  if (R.stopped || Date.now() >= deadline) return failure('video_preparation_expired');

  const key = args.requestId;
  const pending = {cookie, chat: chatType, peer: peerUid, peerUin: args.peerUin, video, selfUin: args.account,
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
    reason: typeof reason === 'string' ? reason : 'video_submit_unknown'});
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
