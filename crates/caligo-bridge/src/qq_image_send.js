function (args) {
  const reply = value => JSON.stringify(value);
  const failure = error => reply({err:error});
  const R = globalThis.__caligo_res;
  if (!R || R.stopped || !/^[1-9][0-9]{0,19}$/.test(args.account) || R.voiceAccount !== args.account)
    return failure('image_profile_unavailable');
  const chatType = args.chatType;
  const formatSpec = {
    png: {extension:'png', picType:1000},
    jpeg: {extension:'jpg', picType:1000},
    gif: {extension:'gif', picType:2000},
    webp: {extension:'webp', picType:1002}
  }[args.format];
  if ((chatType !== 1 && chatType !== 2) ||
      !/^[1-9][0-9]{0,19}$/.test(args.peerUin) || (chatType === 1 && args.peerUin === args.account) ||
      !/^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(args.requestId) ||
      !Number.isInteger(args.wireSeq) || args.wireSeq <= 0 ||
      !Number.isInteger(args.timeoutMs) || args.timeoutMs <= 0 ||
      !formatSpec || args.extension !== formatSpec.extension || args.picType !== formatSpec.picType ||
      !Number.isInteger(args.width) || args.width < 1 || args.width > 32768 ||
      !Number.isInteger(args.height) || args.height < 1 || args.height > 32768 ||
      args.width * args.height > 100000000 || typeof args.image !== 'string')
    return failure('invalid_image_request');
  const outbound = R.imageOutbound && (chatType === 1 ? R.imageOutbound[1] : R.imageOutbound[2]);
  const outboundAllowed = Array.isArray(outbound) ? outbound.indexOf(args.format) >= 0 : args.format === 'png';
  if (!outboundAllowed) return failure('image_format_unavailable');
  if (Object.hasOwn(R.sends, args.requestId) || Object.hasOwn(R.sendResults, args.requestId) ||
      Object.keys(R.sends).length >= 128 || Object.keys(R.sendResults).length >= 128)
    return failure('send_capacity_or_duplicate');

  const deadline = Date.now() + args.timeoutMs;
  let cookie, peerUid, element, image;
  try {
    if (typeof process.getBuiltinModule !== 'function')
      return failure('builtin_module_unavailable');
    if (!R.ms || typeof R.ms.getRichMediaFilePathForGuild !== 'function' ||
        typeof R.ms.sendMsg !== 'function')
      return failure('native_image_api_unavailable');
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

    // Keep image cookies for the lifetime of this JS environment, including
    // after settlement or listener restart; stale callbacks can arrive later.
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

    const bytes = Buffer.from(args.image, 'hex');
    if (bytes.length < 1 || bytes.length > 128 * 1024 || bytes.toString('hex') !== args.image)
      return failure('invalid_image_request');
    const md5 = crypto.createHash('md5').update(bytes).digest('hex');
    const sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
    image = {size:bytes.length, md5, width:args.width, height:args.height,
      format:args.format, extension:args.extension, picType:args.picType};
    const name = md5 + '.' + image.extension;
    const rawDest = R.ms.getRichMediaFilePathForGuild({
      md5HexStr:md5, fileName:name, elementType:2, elementSubType:0,
      thumbSize:0, needCreate:true, downloadType:1, file_uuid:''
    });
    const windows = process.platform === 'win32';
    const samePath = (left, right) => windows ? left.toLowerCase() === right.toLowerCase() : left === right;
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
      return failure('invalid_image_storage_type_' + type + '_' + shape);
    }
    let dest = path.normalize(rawPath);
    if (!path.isAbsolute(dest) || (windows && !/^[a-zA-Z]:[\\/]/.test(dest)))
      return failure('invalid_image_storage_path_absolute');
    if (!samePath(path.basename(dest), name)) {
      const base = path.basename(dest).toLowerCase();
      const ext = path.extname(base).slice(1);
      return failure('invalid_image_storage_basename_' +
        (base.startsWith(md5) ? 'md5' : 'other') + '_' +
        (['png', 'jpg', 'gif', 'webp'].indexOf(ext) >= 0 ? ext : 'other'));
    }
    const parent = path.dirname(dest);
    fs.mkdirSync(parent, {recursive:true});
    const realParent = fs.realpathSync(parent);
    if (typeof realParent !== 'string' || !path.isAbsolute(realParent) ||
        (windows && !/^[a-zA-Z]:[\\/]/.test(realParent)))
      return failure('invalid_image_storage_parent');
    dest = path.join(realParent, name);
    // Create exclusively. A preexisting cache entry can only be reused when
    // its bytes match, and files handed to QQ stay owned by its cache.
    try {
      fs.writeFileSync(dest, bytes, {flag:'wx'});
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
    }
    const entry = fs.lstatSync(dest);
    if (!entry.isFile() || entry.size !== image.size || !samePath(fs.realpathSync(dest), dest))
      return failure('image_storage_mismatch');
    const fd = fs.openSync(dest, 'r');
    try {
      const opened = fs.fstatSync(fd);
      if (!opened.isFile() || opened.dev !== entry.dev || opened.ino !== entry.ino ||
          opened.size !== image.size) return failure('image_storage_mismatch');
      const stored = Buffer.alloc(image.size);
      let offset = 0;
      while (offset < stored.length) {
        const read = fs.readSync(fd, stored, offset, stored.length - offset, offset);
        if (!read) return failure('image_storage_mismatch');
        offset += read;
      }
      if (fs.fstatSync(fd).size !== image.size ||
          crypto.createHash('sha256').update(stored).digest('hex') !== sha256)
        return failure('image_storage_mismatch');
    } finally {
      fs.closeSync(fd);
    }
    element = {elementType:2, elementId:'', picElement:{
      md5HexStr:md5, fileSize:String(image.size), picWidth:image.width, picHeight:image.height,
      fileName:name, sourcePath:dest, original:true, picType:image.picType, picSubType:0,
      fileUuid:'', fileSubId:'', thumbFileSize:0, summary:''
    }};
  } catch (_) {
    return failure('image_preparation_failed');
  }
  if (R.stopped || Date.now() >= deadline) return failure('image_preparation_expired');

  const key = args.requestId;
  const pending = {cookie, chat:chatType, peer:peerUid, peerUin:args.peerUin, image, selfUin:args.account,
    wireSeq:args.wireSeq, deadline, addId:null, updateId:null, done:false};
  R.sends[key] = pending;
  R.sendResults[key] = {status:'pending'};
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
  const unknown = reason => result('unknown', {status:'unknown',
    reason:typeof reason === 'string' ? reason : 'image_submit_unknown'});
  try {
    const promise = R.ms.sendMsg('0', {chatType, peerUid, guildId:cookie}, [element], new Map());
    Promise.resolve(promise).then(value => {
      if (value && value.result === 0) {
        result('accepted', {status:'accepted'});
      } else if (value && Number.isSafeInteger(value.result)) {
        unknown('send_result_ambiguous=' + String(value.result));
      } else {
        unknown();
      }
    }, () => unknown());
  } catch (_) {
    unknown();
  }
  return reply({fired:true, mid:key});
}
