function (args) {
  const reply = value => JSON.stringify(value);
  const failure = error => reply({err:error});
  const R = globalThis.__caligo_res;
  if (!R || R.stopped || !/^[1-9][0-9]{0,19}$/.test(args.account) || R.voiceAccount !== args.account)
    return failure('rich_profile_unavailable');
  const chatType = args.chatType;
  if ((chatType !== 1 && chatType !== 2) ||
      !/^[1-9][0-9]{0,19}$/.test(args.peerUin) || (chatType === 1 && args.peerUin === args.account) ||
      !/^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(args.requestId) ||
      !Number.isInteger(args.wireSeq) || args.wireSeq <= 0 ||
      !Number.isInteger(args.timeoutMs) || args.timeoutMs <= 0 ||
      !Array.isArray(args.segments) || args.segments.length < 1 || args.segments.length > 64)
    return failure('invalid_rich_request');
  if (Object.hasOwn(R.sends, args.requestId) || Object.hasOwn(R.sendResults, args.requestId) ||
      Object.keys(R.sends).length >= 128 || Object.keys(R.sendResults).length >= 128)
    return failure('send_capacity_or_duplicate');

  const deadline = Date.now() + args.timeoutMs;
  const forwardSegment = args.segments.length === 1 && args.segments[0] &&
    args.segments[0].type === 'forward' ? args.segments[0] : null;
  // Multi-forward callbacks carry no cookie; allow only one in flight so an
  // unrelated self-sent card cannot be mistaken for the requested receipt.
  if (forwardSegment && Object.values(R.sends).some(send => send && send.forward))
    return failure('forward_in_flight');
  let cookie, peerUid, elements = [], textBytes = 0;
  let forwardNodes = null, directSource = null;
  const positive = value => typeof value === 'string' && /^[1-9][0-9]{0,127}$/.test(value);
  const nativeUid = value => typeof value === 'string' && /^u_[A-Za-z0-9_-]{1,128}$/.test(value);
  function cloneList(value) {
    try { return JSON.parse(JSON.stringify(value)); } catch (_) { return null; }
  }
  function buildCustomElements(segments, budget) {
    if (!Array.isArray(segments) || segments.length < 1 || segments.length > 32)
      return null;
    const built = [];
    let jsonCount = 0;
    for (const segment of segments) {
      if (!segment || typeof segment !== 'object' || Array.isArray(segment)) return null;
      if (segment.type === 'text') {
        if (typeof segment.text !== 'string') return null;
        budget.bytes += Buffer.byteLength(segment.text, 'utf8');
        if (budget.bytes > 49152) return null;
        built.push({elementType:1, elementId:'', textElement:{
          content:segment.text, atType:0, atUid:'', atNtUid:'', atTinyId:''
        }});
      } else if (segment.type === 'face') {
        if (!Number.isInteger(segment.id) || segment.id < 0 || segment.id > 2147483647)
          return null;
        built.push({elementType:6, elementId:'', faceElement:{
          faceIndex:segment.id, faceType:1
        }});
      } else if (segment.type === 'json') {
        if (typeof segment.data !== 'string' || segment.data.length === 0) return null;
        let parsed;
        try { parsed = JSON.parse(segment.data); } catch (_) { return null; }
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
        budget.bytes += Buffer.byteLength(segment.data, 'utf8');
        if (budget.bytes > 49152) return null;
        built.push({elementType:10, elementId:'', arkElement:{bytesData:segment.data}});
        jsonCount++;
      } else {
        return null;
      }
    }
    if (built.length === 0 || (jsonCount > 0 && segments.length !== 1)) return null;
    return built;
  }
  try {
    peerUid = args.peerUin;
    if (chatType === 1) {
      const profile = R.session.getProfileService();
      const mapped = profile.getUidByUin('FriendsServiceImpl', [args.peerUin]);
      peerUid = mapped instanceof Map && Map.prototype.get.call(mapped, args.peerUin);
      if (!nativeUid(peerUid)) return failure('private_uid_mapping_unavailable');
    }
    if (forwardSegment) {
      const nodes = forwardSegment.nodes;
      if (!Array.isArray(nodes) || nodes.length < 1 || nodes.length > 100)
        return failure('invalid_forward');
      let source = null, sourceConsistent = true, allExisting = true;
      const budget = {bytes:0};
      forwardNodes = [];
      for (const node of nodes) {
        if (!node || typeof node !== 'object' || Array.isArray(node))
          return failure('invalid_forward');
        if (node.kind === 'existing') {
          if (!positive(node.native_id) || (node.chat_type !== 1 && node.chat_type !== 2) ||
              typeof node.peer_uid !== 'string' || node.peer_uid.length === 0 ||
              node.peer_uid.length > 128)
            return failure('invalid_forward');
          if (source === null) source = {chatType:node.chat_type, peerUid:node.peer_uid};
          else if (source.chatType !== node.chat_type || source.peerUid !== node.peer_uid)
            sourceConsistent = false;
          forwardNodes.push({kind:'existing', native_id:node.native_id,
            chat_type:node.chat_type, peer_uid:node.peer_uid});
        } else if (node.kind === 'custom') {
          allExisting = false;
          if (node.nickname !== undefined && (typeof node.nickname !== 'string' ||
              node.nickname.length === 0 || Buffer.byteLength(node.nickname, 'utf8') > 256))
            return failure('invalid_forward');
          const built = buildCustomElements(node.segments, budget);
          if (!built) return failure('invalid_forward');
          forwardNodes.push({kind:'custom', elements:built,
            nickname:typeof node.nickname === 'string' ? node.nickname : ''});
        } else {
          return failure('invalid_forward');
        }
      }
      if (budget.bytes > 49152) return failure('forward_text_too_large');
      directSource = allExisting && sourceConsistent ? source : null;
    } else {
    for (let i = 0; i < args.segments.length; i++) {
      const segment = args.segments[i];
      if (!segment || typeof segment !== 'object') return failure('invalid_rich_segment');
      if (segment.type === 'text') {
        if (typeof segment.text !== 'string') return failure('invalid_rich_segment');
        textBytes += Buffer.byteLength(segment.text, 'utf8');
        elements.push({elementType:1, elementId:'', textElement:{
          content:segment.text, atType:0, atUid:'', atTinyId:'', atNtUid:''
        }});
      } else if (segment.type === 'mention') {
        if (chatType !== 2 || typeof segment.name !== 'string' || segment.name.length === 0 ||
            typeof segment.qq !== 'string' || typeof segment.uid !== 'string')
          return failure('invalid_mention');
        if (segment.qq === 'all') {
          if (segment.uid !== 'all') return failure('invalid_mention');
          elements.push({elementType:1, elementId:'', textElement:{
            content:'@全体成员', atType:1, atUid:'all', atTinyId:'', atNtUid:'all'
          }});
        } else {
          if (!positive(segment.qq) || !nativeUid(segment.uid)) return failure('invalid_mention');
          textBytes += Buffer.byteLength('@' + segment.name, 'utf8');
          elements.push({elementType:1, elementId:'', textElement:{
            content:'@' + segment.name, atType:2, atUid:segment.qq,
            atTinyId:'', atNtUid:segment.uid
          }});
        }
      } else if (segment.type === 'reply') {
        const target = segment.target;
        if (!target || target.peer_chat_type !== chatType ||
            !positive(target.replay_msg_id) || !positive(target.replay_msg_seq) ||
            !positive(target.sender_uin) || typeof target.peer_uid !== 'string' ||
            (chatType === 1 ? !nativeUid(target.peer_uid) : !positive(target.peer_uid)))
          return failure('invalid_reply');
        const replyElement = {
          replayMsgSeq:target.replay_msg_seq, replayMsgId:target.replay_msg_id,
          senderUin:target.sender_uin, senderUinStr:target.sender_uin,
          _replyMsgPeer:{chatType:chatType, peerUid:target.peer_uid}
        };
        if (target.reply_msg_client_seq !== undefined && target.reply_msg_client_seq !== null) {
          if (typeof target.reply_msg_client_seq !== 'string' ||
              !/^[0-9]{1,20}$/.test(target.reply_msg_client_seq)) return failure('invalid_reply');
          replyElement.replyMsgClientSeq = target.reply_msg_client_seq;
        }
        elements.push({elementType:7, elementId:'', replyElement:replyElement});
      } else if (segment.type === 'face') {
        if (!Number.isInteger(segment.id) || segment.id < 0 || segment.id > 2147483647)
          return failure('invalid_face');
        elements.push({elementType:6, elementId:'', faceElement:{
          faceIndex:segment.id, faceType:1
        }});
      } else if (segment.type === 'json') {
        if (typeof segment.data !== 'string' || segment.data.length === 0)
          return failure('invalid_json');
        textBytes += Buffer.byteLength(segment.data, 'utf8');
        elements.push({elementType:10, elementId:'', arkElement:{bytesData:segment.data}});
      } else if (segment.type === 'markdown') {
        if (typeof segment.content !== 'string' || segment.content.length === 0)
          return failure('invalid_markdown');
        textBytes += Buffer.byteLength(segment.content, 'utf8');
        elements.push({elementType:14, elementId:'', markdownElement:{content:segment.content}});
      } else {
        return failure('unsupported_rich_segment');
      }
    }
    if (textBytes > 49152) return failure('rich_text_too_large');
    }
  } catch (_) {
    return failure('rich_preparation_failed');
  }
  if (R.stopped || Date.now() >= deadline) return failure('rich_preparation_expired');

  try {
    const serverTime = R.session.getMSFService().getServerTime();
    if (typeof serverTime !== 'string' || !serverTime || serverTime === '0')
      return failure('server_time_unavailable');
    cookie = R.ms.generateMsgUniqueId(chatType, serverTime);
    if (typeof cookie !== 'string' || !cookie || cookie === '0' ||
        Object.values(R.sends).some(send => send.cookie === cookie))
      return failure('invalid_cookie');
    const guardKey = '__caligo_rich_cookie_guard_v1';
    if (!Object.prototype.hasOwnProperty.call(globalThis, guardKey)) {
      const seenCookies = new Set();
      const claimCookie = value => {
        if (typeof value !== 'string' || !value || value === '0' || value.length > 256) return 'invalid_cookie';
        if (seenCookies.has(value)) return 'invalid_cookie';
        if (seenCookies.size >= 65536) return 'cookie_history_exhausted';
        seenCookies.add(value); return 'ok';
      };
      Object.defineProperty(globalThis, guardKey,
        {value:claimCookie, writable:false, configurable:false, enumerable:false});
    }
    const guard = Object.getOwnPropertyDescriptor(globalThis, guardKey);
    if (!guard || typeof guard.value !== 'function' || guard.writable !== false || guard.configurable !== false)
      return failure('cookie_history_unavailable');
    const claim = guard.value(cookie);
    if (claim !== 'ok') return failure(claim);
  } catch (_) {
    return failure('rich_preparation_failed');
  }

  const key = args.requestId;
  // Keep an owned copy for callback correlation: the native send binding may
  // consume or mutate the array handed to sendMsg before the add/update event.
  const expected = elements.map(function (element) {
    if (element.elementType === 1) {
      return {elementType:1, textElement:{
        content:element.textElement.content, atType:element.textElement.atType,
        atUid:element.textElement.atUid, atNtUid:element.textElement.atNtUid,
        atTinyId:element.textElement.atTinyId
      }};
    }
    if (element.elementType === 7) {
      return {elementType:7, replyElement:{
        replayMsgId:element.replyElement.replayMsgId,
        replayMsgSeq:element.replyElement.replayMsgSeq
      }};
    }
    if (element.elementType === 6) {
      return {elementType:6, faceElement:{
        faceIndex:element.faceElement.faceIndex, faceType:element.faceElement.faceType
      }};
    }
    if (element.elementType === 10) {
      return {elementType:10, arkElement:{bytesData:element.arkElement.bytesData}};
    }
    if (element.elementType === 14) {
      return {elementType:14, markdownElement:{content:element.markdownElement.content}};
    }
    return {elementType:element.elementType};
  });
  const pending = {cookie, chat:chatType, peer:peerUid, peerUin:args.peerUin,
    rich:forwardSegment ? null : expected, forward:!!forwardSegment,
    forwardExpected:null,
    selfUin:args.account, wireSeq:args.wireSeq,
    traceSeq:typeof R.allocateTextTrace === 'function' ? R.allocateTextTrace() : 0,
    deadline, addId:null, updateId:null, done:false};
  R.sends[key] = pending;
  R.sendResults[key] = {status:'pending'};
  if (R.noteTextSend) R.noteTextSend('registered', pending.traceSeq);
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
  function unknown(reason) {
    result('unknown', {status:'unknown',
      reason:typeof reason === 'string' ? reason : 'rich_submit_unknown'});
  }
  try {
    if (forwardSegment) {
      if (typeof R.ms.multiForwardMsgWithComment !== 'function') {
        unknown('forward_unavailable');
        return reply({fired:true, mid:key});
      }
      function sendForward(nodeIds, srcPeer, senderNames, forwardExpected) {
        pending.forwardExpected = forwardExpected;
        try {
          const msgInfos = nodeIds.map((id, index) => ({msgId:id,
            senderShowName:senderNames ? (senderNames[index] || 'QQ用户') : ''}));
          const promise = R.ms.multiForwardMsgWithComment(
            msgInfos, srcPeer, {chatType, peerUid}, [], new Map());
          Promise.resolve(promise).then(value => {
            if (value && value.result === 0) {
              result('accepted', {status:'accepted'});
            } else if (value && Number.isSafeInteger(value.result)) {
              unknown('forward_result_ambiguous=' + String(value.result));
            } else {
              result('accepted', {status:'accepted'});
            }
          }, () => unknown('forward_submit_unknown'));
        } catch (_) { unknown('forward_submit_unknown'); }
      }
      function fetchExpectedExisting(node, sourcePeer) {
        return new Promise(resolve => {
          try {
            if (typeof R.ms.getMsgsByMsgId !== 'function') { resolve(null); return; }
            Promise.resolve(R.ms.getMsgsByMsgId(sourcePeer, [node.native_id])).then(value => {
              try {
                if (!value || value.result !== 0 || !Array.isArray(value.msgList) ||
                    value.msgList.length !== 1) { resolve(null); return; }
                const record = value.msgList[0];
                if (!record || record.msgId !== node.native_id ||
                    typeof record.senderUin !== 'string' ||
                    !/^[1-9][0-9]{0,19}$/.test(record.senderUin) ||
                    !Array.isArray(record.elements) || record.elements.length < 1 ||
                    record.elements.length > 128) { resolve(null); return; }
                  const owned = cloneList(record.elements);
                  if (!owned) { resolve(null); return; }
                  resolve({kind:'existing', id:record.msgId,
                    senderUin:record.senderUin,
                    senderUid:typeof record.senderUid === 'string' ? record.senderUid : '',
                    elements:owned});
              } catch (_) { resolve(null); }
            }, () => resolve(null));
          } catch (_) { resolve(null); }
        });
      }
      if (directSource) {
        const expectedNodes = new Array(forwardNodes.length);
        const fetchNext = index => {
          if (R.stopped || R.sends[key] !== pending) return;
          if (Date.now() >= deadline) { unknown('forward_preparation_expired'); return; }
          if (index >= forwardNodes.length) {
            sendForward(forwardNodes.map(node => node.native_id), directSource, null, expectedNodes);
            return;
          }
          fetchExpectedExisting(forwardNodes[index], {
            chatType:directSource.chatType, peerUid:directSource.peerUid
          }).then(item => {
            if (R.stopped || R.sends[key] !== pending) return;
            if (!item) { unknown('forward_source_unavailable'); return; }
            expectedNodes[index] = item;
            fetchNext(index + 1);
          });
        };
        fetchNext(0);
      } else {
        R.selfSendWaiters = Array.isArray(R.selfSendWaiters) ? R.selfSendWaiters : [];
        function finishSelfSend(waiter, msgId) {
          if (!waiter || waiter.done) return;
          waiter.done = true;
          const index = R.selfSendWaiters.indexOf(waiter);
          if (index >= 0) R.selfSendWaiters.splice(index, 1);
          if (msgId) waiter.resolve(msgId); else waiter.reject();
        }
        function sendSelfElements(elements, selfUid) {
          return new Promise((resolve, reject) => {
            if (R.selfSendWaiters.length >= 128) { reject(); return; }
            let cookie;
            try {
              cookie = R.ms.generateMsgUniqueId(1, R.session.getMSFService().getServerTime());
            } catch (_) { reject(); return; }
            if (typeof cookie !== 'string' || !/^[1-9][0-9]{0,19}$/.test(cookie)) {
              reject(); return;
            }
            const waiter = {cookie, selfUid, resolve, reject, done:false};
            R.selfSendWaiters.push(waiter);
            try {
              const promise = R.ms.sendMsg('0', {chatType:1, peerUid:selfUid, guildId:cookie},
                elements, new Map());
              // The callback carrying this cookie is authoritative. A fulfilled
              // promise still waits for the update; a rejection is terminal.
              Promise.resolve(promise).then(() => {
                if (R.stopped || Date.now() >= deadline) finishSelfSend(waiter, null);
              }, () => finishSelfSend(waiter, null));
            } catch (_) { finishSelfSend(waiter, null); }
          });
        }
        function fetchCloneElements(node) {
          try {
            if (typeof R.ms.getMsgsByMsgId !== 'function') return Promise.resolve(null);
            return Promise.resolve(R.ms.getMsgsByMsgId(
              {chatType:node.chat_type, peerUid:node.peer_uid}, [node.native_id]
            )).then(value => {
              if (!value || value.result !== 0 || !Array.isArray(value.msgList) ||
                  value.msgList.length !== 1) return null;
              const record = value.msgList[0];
              if (!record || record.msgId !== node.native_id ||
                  !Array.isArray(record.elements) || record.elements.length === 0) return null;
              return record.elements;
            }, () => null);
          } catch (_) { return Promise.resolve(null); }
        }
        function resolveSelfUid() {
          try {
            const profile = R.session.getProfileService && R.session.getProfileService();
            if (!profile) return Promise.resolve(null);
            const mapping = () => {
              try {
                if (typeof profile.getUidByUin !== 'function') return Promise.resolve(null);
                return Promise.resolve(profile.getUidByUin('FriendsServiceImpl', [args.account]))
                  .then(value => value instanceof Map
                    ? Map.prototype.get.call(value, args.account) : null)
                  .then(value => nativeUid(value) ? value : null, () => null);
              } catch (_) { return Promise.resolve(null); }
            };
            if (typeof profile.getSelfStatus === 'function') {
              return Promise.resolve(profile.getSelfStatus()).then(value => {
                if (value && typeof value.uid === 'string' && nativeUid(value.uid)) return value.uid;
                return mapping();
              }, () => mapping());
            }
            return mapping();
          } catch (_) {}
          return Promise.resolve(null);
        }
        resolveSelfUid().then(selfUid => {
          if (!selfUid || R.stopped || R.sends[key] !== pending) {
            unknown('forward_self_uid_unavailable');
            return;
          }
          const selfPeer = {chatType:1, peerUid:selfUid};
          const sendNext = (index, ids, expectedNodes, names) => {
            if (R.stopped || R.sends[key] !== pending) return;
            if (Date.now() >= deadline) { unknown('forward_preparation_expired'); return; }
            if (index >= forwardNodes.length) {
              sendForward(ids, selfPeer, names, expectedNodes);
              return;
            }
            const node = forwardNodes[index];
            const displayName = node.kind === 'custom' ? (node.nickname || 'QQ用户') : 'QQ用户';
            if (node.kind === 'custom') {
              const expectedElements = cloneList(node.elements);
              const sendCopy = cloneList(node.elements);
              if (!expectedElements || !sendCopy) { unknown('forward_preparation_failed'); return; }
              sendSelfElements(sendCopy, selfUid).then(
                id => {
                  expectedNodes.push({kind:'custom', id, senderUin:args.account,
                    senderUid:selfUid, elements:expectedElements});
                  sendNext(index + 1, ids.concat([id]), expectedNodes, names.concat([displayName]));
                },
                () => unknown('forward_self_send_failed')
              );
              return;
            }
            fetchCloneElements(node).then(cloned => {
              if (!cloned) { unknown('forward_source_unavailable'); return; }
              const expectedElements = cloneList(cloned);
              const sendCopy = cloneList(cloned);
              if (!expectedElements || !sendCopy) { unknown('forward_preparation_failed'); return; }
              sendSelfElements(sendCopy, selfUid).then(
                id => {
                  expectedNodes.push({kind:'existing', id, senderUin:args.account,
                    senderUid:selfUid, elements:expectedElements});
                  sendNext(index + 1, ids.concat([id]), expectedNodes, names.concat([displayName]));
                },
                () => unknown('forward_clone_send_failed')
              );
            }, () => unknown('forward_source_unavailable'));
          };
          sendNext(0, [], [], []);
        }, () => unknown('forward_self_uid_unavailable'));
      }
    } else {
      const promise = R.ms.sendMsg('0', {chatType, peerUid, guildId:cookie}, elements, new Map());
      Promise.resolve(promise).then(value => {
        if (value && value.result === 0) {
          result('accepted', {status:'accepted'});
        } else if (value && Number.isSafeInteger(value.result)) {
          unknown('send_result_ambiguous=' + String(value.result));
        } else {
          unknown();
        }
      }, () => unknown());
    }
  } catch (_) {
    unknown(forwardSegment ? 'forward_submit_unknown' : undefined);
  }
  return reply({fired:true, mid:key});
}
