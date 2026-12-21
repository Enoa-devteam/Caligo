use caligo_bridge::qq_v8::{build_rich_send_js, D8_POLL_JS, D8_START_JS, D8_STOP_JS};
use caligo_model::onebot_traits::{ReplyReference, SendSegment};

fn reply(target_peer: &str, chat_type: u32, peer_uid: &str) -> SendSegment {
    SendSegment::Reply {
        target: ReplyReference {
            replay_msg_id: "9007199254740993".into(),
            replay_msg_seq: "7".into(),
            sender_uin: "20002".into(),
            reply_msg_client_seq: None,
            peer_chat_type: chat_type,
            peer_uid: peer_uid.into(),
            peer_uin: target_peer.into(),
        },
    }
}

#[test]
fn rich_send_builds_ordered_reference_elements_and_requires_exact_readback() {
    let group = vec![
        reply("30003", 2, "30003"),
        SendSegment::Mention {
            qq: "20002".into(),
            uid: "u_member".into(),
            name: "member".into(),
        },
        SendSegment::Text { text: " hi".into() },
    ];
    let script = build_rich_send_js(2, "10001", "30003", "rich-7", 42, 5000, &group).unwrap();
    let private = vec![
        SendSegment::Reply {
            target: ReplyReference {
                replay_msg_id: "9007199254740994".into(),
                replay_msg_seq: "8".into(),
                sender_uin: "20002".into(),
                reply_msg_client_seq: Some("5".into()),
                peer_chat_type: 1,
                peer_uid: "u_peer".into(),
                peer_uin: "20002".into(),
            },
        },
        SendSegment::Text {
            text: "reply".into(),
        },
    ];
    let private_script =
        build_rich_send_js(1, "10001", "20002", "rich-8", 43, 5000, &private).unwrap();
    let wrong_script =
        build_rich_send_js(2, "10001", "30003", "rich-10", 45, 5000, &group).unwrap();
    let at_all = vec![
        SendSegment::Mention { qq: "all".into(), uid: "all".into(), name: "全体成员".into() },
        SendSegment::Text { text: " all".into() },
    ];
    let at_all_script = build_rich_send_js(2, "10001", "30003", "rich-atall", 46, 5000, &at_all).unwrap();
    assert!(build_rich_send_js(
        1,
        "10001",
        "20002",
        "rich-9",
        44,
        5000,
        &[SendSegment::Mention {
            qq: "20002".into(),
            uid: "u_member".into(),
            name: "member".into()
        }]
    )
    .is_none());
    assert!(build_rich_send_js(
        2,
        "10001",
        "30003",
        "rich-9",
        44,
        5000,
        &[SendSegment::Mention {
            qq: "20002".into(),
            uid: String::new(),
            name: "member".into()
        }]
    )
    .is_none());
    assert!(build_rich_send_js(
        2,
        "10001",
        "30003",
        "rich-9",
        44,
        5000,
        &[reply("40004", 2, "40004")]
    )
    .is_none());

    let fixture = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
const start=__START__,poll=__POLL__,stop=__STOP__,send=__SEND__,privateSend=__PRIVATE__,wrongSend=__WRONG__,atAllSend=__ATALL__,caligoVoiceAccount='10001';
let listener,cookie='',promiseResolve,wrongReadback=false,readbackElements=null;
const msgId='9007199254740995';
const groupElements=()=>[
  {elementType:7,elementId:'',replyElement:{replayMsgSeq:'7',replayMsgId:'9007199254740993',
    senderUin:'20002',senderUinStr:'20002',_replyMsgPeer:{chatType:2,peerUid:'30003'}}},
  {elementType:1,elementId:'',textElement:{content:'@member',atType:2,atUid:'20002',atNtUid:'u_member',atTinyId:''}},
  {elementType:1,elementId:'',textElement:{content:' hi',atType:0,atUid:'',atNtUid:'',atTinyId:''}}
];
const normalizedGroupElements=()=>{
  const e=groupElements();
  e[1].textElement.content='@card';
  e[1].textElement.atTinyId='0';
  e[2].textElement.atUid='0';
  return e;
};
const privateElements=()=>[
  {elementType:7,elementId:'',replyElement:{replayMsgSeq:'8',replayMsgId:'9007199254740994',
    senderUin:'20002',senderUinStr:'20002',replyMsgClientSeq:'5',
    _replyMsgPeer:{chatType:1,peerUid:'u_peer'}}},
  {elementType:1,elementId:'',textElement:{content:'reply',atType:0,atUid:'',atNtUid:'',atTinyId:''}}
];
let activeChat=2,activePeer='30003',activeElements=null;
function record(status, elements) {
  return {msgId,msgSeq:'7',msgRandom:'8',msgTime:'1794567890',clientSeq:activeChat===1?'5':undefined,
    guildId:cookie,chatType:activeChat,msgType:2,subMsgType:0,
    peerUid:activeChat===2?activePeer:'u_peer',peerUin:activePeer,
    senderUid:'u_self',senderUin:'10001',sendStatus:status,elements:elements};
}
const service={
  addKernelMsgListener(value){listener=value;return 9;},
  removeKernelMsgListener(){return true;},
  generateMsgUniqueId(){return cookie;},
  sendMsg(id,peer,elements,options){
    const canon=v=>Array.isArray(v)?'['+v.map(canon).join(',')+']':v&&typeof v==='object'?'{'+Object.keys(v).sort().map(k=>JSON.stringify(k)+':'+canon(v[k])).join(',')+'}':JSON.stringify(v);
    assert.equal(id,'0');assert.equal(options.size,0);
    assert.equal(peer.chatType,activeChat);assert.equal(peer.guildId,cookie);
    assert.equal(canon(elements),canon(activeElements));
    // Simulate a native binding that consumes the caller's array before the
    // asynchronous add/update callback. Correlation must use its owned copy.
    elements.length = 0;
    return new Promise(resolve=>{promiseResolve=resolve;});
  },
  getMsgsByMsgId(peer,ids){
    assert.equal(ids.length,1);assert.equal(ids[0],msgId);assert.equal(peer.guildId,cookie);
    return {result:0,msgList:[record(2,wrongReadback?[
      {elementType:1,elementId:'',textElement:{content:'wrong',atType:0,atUid:'',atNtUid:'',atTinyId:''}}
    ]:readbackElements)]};
  }
};
const session={getSessionId:()=>1,getMsgService:()=>service,getMSFService:()=>({getServerTime:()=> 'time'}),
  getProfileService:()=>({getUidByUin:()=>new Map([['20002','u_peer']])})};
const proc={_linkedBinding:()=>({NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}})};
const c={process:proc,Buffer,Promise,Date,Map,Set,JSON,String,Object,Array,Number,caligoVoiceAccount:'10001'};
vm.createContext(c);const run=x=>vm.runInContext(x,c),tick=()=>new Promise(r=>setImmediate(r));
(async()=>{
  assert.match(run(start),/^ARMED/);
  cookie='rich-cookie';activeChat=2;activePeer='30003';activeElements=groupElements();
  assert.equal(JSON.parse(run(send)).fired,true);
  listener.onRecvMsg([record(1,normalizedGroupElements())]);
  listener.onMsgInfoListUpdate([record(2,normalizedGroupElements())]);
  promiseResolve({result:0});readbackElements=normalizedGroupElements();
  await tick();await tick();await tick();
  let result=JSON.parse(run(poll)).sendResults['rich-7'];
  assert.equal(result.status,'done');assert.equal(result.msgId,msgId);

  cookie='private-cookie';activeChat=1;activePeer='20002';activeElements=privateElements();
  assert.equal(JSON.parse(run(privateSend)).fired,true);
  listener.onAddSendMsg(record(1,privateElements()));
  listener.onMsgInfoListUpdate([record(2,privateElements())]);
  promiseResolve({result:0});readbackElements=privateElements();
  await tick();await tick();await tick();
  result=JSON.parse(run(poll)).sendResults['rich-8'];
  assert.equal(result.status,'done');assert.equal(result.msgId,msgId);

  cookie='wrong-cookie';activeChat=2;activePeer='30003';activeElements=groupElements();
  assert.equal(JSON.parse(run(wrongSend)).fired,true);
  listener.onRecvMsg([record(1,normalizedGroupElements())]);
  listener.onMsgInfoListUpdate([record(2,normalizedGroupElements())]);
  promiseResolve({result:0});wrongReadback=true;
  await tick();await tick();await tick();
  result=JSON.parse(run(poll)).sendResults['rich-10'];
  assert.equal(result.status,'unknown');
  assert.equal(result.reason,'exact_query_identity_mismatch');

  cookie='atall-cookie';activeChat=2;activePeer='30003';wrongReadback=false;
  const atAllSent=[
    {elementType:1,elementId:'',textElement:{content:'@全体成员',atType:1,atUid:'all',atNtUid:'all',atTinyId:''}},
    {elementType:1,elementId:'',textElement:{content:' all',atType:0,atUid:'',atNtUid:'',atTinyId:''}}
  ];
  const atAllRaw=[
    {elementType:1,elementId:'',textElement:{content:'@全体成员',atType:1,atUid:'0',atNtUid:'all',atTinyId:'0'}},
    {elementType:1,elementId:'',textElement:{content:' all',atType:0,atUid:'0',atNtUid:'',atTinyId:''}}
  ];
  activeElements=atAllSent;
  assert.equal(JSON.parse(run(atAllSend)).fired,true);
  listener.onRecvMsg([record(1,atAllRaw)]);
  listener.onMsgInfoListUpdate([record(2,atAllRaw)]);
  promiseResolve({result:0});readbackElements=atAllRaw;
  await tick();await tick();await tick();
  result=JSON.parse(run(poll)).sendResults['rich-atall'];
  assert.equal(result.status,'done');assert.equal(result.msgId,msgId);
})().catch(e=>{console.error(e);process.exitCode=1;});
"#
    .replace("__START__", &serde_json::to_string(D8_START_JS).unwrap())
    .replace("__POLL__", &serde_json::to_string(D8_POLL_JS).unwrap())
    .replace("__STOP__", &serde_json::to_string(D8_STOP_JS).unwrap())
    .replace("__SEND__", &serde_json::to_string(&script).unwrap())
    .replace("__PRIVATE__", &serde_json::to_string(&private_script).unwrap())
    .replace("__WRONG__", &serde_json::to_string(&wrong_script).unwrap())
        .replace("__ATALL__", &serde_json::to_string(&at_all_script).unwrap());

    use std::io::Write;
    let mut child = std::process::Command::new("node")
        .arg("--unhandled-rejections=strict")
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(fixture.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn rich_send_builds_face_ark_and_markdown_and_requires_exact_readback() {
    let face = vec![SendSegment::Face { id: 14 }];
    let json = vec![SendSegment::Json { data: "{\"app\":\"x\"}".into() }];
    let markdown = vec![SendSegment::Markdown { content: "# title".into() }];
    let face_script = build_rich_send_js(2, "10001", "30003", "face-1", 51, 5000, &face).unwrap();
    let json_script = build_rich_send_js(2, "10001", "30003", "json-1", 52, 5000, &json).unwrap();
    let markdown_script =
        build_rich_send_js(1, "10001", "20002", "md-1", 53, 5000, &markdown).unwrap();
    let face_bad_script =
        build_rich_send_js(2, "10001", "30003", "face-bad", 58, 5000, &face).unwrap();
    assert!(build_rich_send_js(
        2,
        "10001",
        "30003",
        "mix-1",
        54,
        5000,
        &[SendSegment::Json { data: "{\"app\":\"x\"}".into() }, SendSegment::Text { text: "x".into() }]
    )
    .is_none());
    assert!(build_rich_send_js(
        2,
        "10001",
        "30003",
        "mix-2",
        55,
        5000,
        &[SendSegment::Markdown { content: "# x".into() }, SendSegment::Face { id: 1 }]
    )
    .is_none());
    assert!(build_rich_send_js(
        2,
        "10001",
        "30003",
        "bad-1",
        56,
        5000,
        &[SendSegment::Json { data: "[]".into() }]
    )
    .is_none());
    assert!(build_rich_send_js(
        2,
        "10001",
        "30003",
        "bad-2",
        57,
        5000,
        &[SendSegment::Face { id: caligo_model::onebot_traits::MAX_FACE_INDEX + 1 }]
    )
    .is_none());

    let fixture = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
const start=__START__,poll=__POLL__,faceSend=__FACE__,jsonSend=__JSON__,mdSend=__MD__,faceBadSend=__FACEBAD__,caligoVoiceAccount='10001';
let listener,cookie='',promiseResolve,readbackElements=null;
const msgId='9007199254740999';
let activeChat=2,activePeer='30003',activeElements=null;
function record(status, elements) {
  return {msgId,msgSeq:'7',msgRandom:'8',msgTime:'1794567890',clientSeq:undefined,
    guildId:cookie,chatType:activeChat,msgType:2,subMsgType:0,
    peerUid:activeChat===2?activePeer:'u_peer',peerUin:activePeer,
    senderUid:'u_self',senderUin:'10001',sendStatus:status,elements:elements};
}
const faceEls=()=>[{elementType:6,elementId:'',faceElement:{faceIndex:14,faceType:1}}];
const jsonEls=()=>[{elementType:10,elementId:'',arkElement:{bytesData:'{"app":"x"}'}}];
const mdEls=()=>[{elementType:14,elementId:'',markdownElement:{content:'# title'}}];
const service={
  addKernelMsgListener(value){listener=value;return 9;},
  removeKernelMsgListener(){return true;},
  generateMsgUniqueId(){return cookie;},
  sendMsg(id,peer,elements,options){
    const canon=v=>Array.isArray(v)?'['+v.map(canon).join(',')+']':v&&typeof v==='object'?'{'+Object.keys(v).sort().map(k=>JSON.stringify(k)+':'+canon(v[k])).join(',')+'}':JSON.stringify(v);
    assert.equal(id,'0');assert.equal(options.size,0);
    assert.equal(peer.chatType,activeChat);assert.equal(peer.guildId,cookie);
    assert.equal(canon(elements),canon(activeElements));
    elements.length=0;
    return new Promise(resolve=>{promiseResolve=resolve;});
  },
  getMsgsByMsgId(peer,ids){
    assert.equal(ids.length,1);assert.equal(ids[0],msgId);assert.equal(peer.guildId,cookie);
    return {result:0,msgList:[record(2,readbackElements)]};
  }
};
const session={getSessionId:()=>1,getMsgService:()=>service,getMSFService:()=>({getServerTime:()=> 'time'}),
  getProfileService:()=>({getUidByUin:()=>new Map([['20002','u_peer']])})};
const proc={_linkedBinding:()=>({NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}})};
const c={process:proc,Buffer,Promise,Date,Map,Set,JSON,String,Object,Array,Number,caligoVoiceAccount:'10001'};
vm.createContext(c);const run=x=>vm.runInContext(x,c),tick=()=>new Promise(r=>setImmediate(r));
(async()=>{
  assert.match(run(start),/^ARMED/);
  async function send(script, requestId, chat, peer, elements) {
    cookie='cookie-'+requestId;activeChat=chat;activePeer=peer;activeElements=elements;
    assert.equal(JSON.parse(run(script)).fired,true);
    listener.onRecvMsg([record(1,elements)]);
    listener.onMsgInfoListUpdate([record(2,elements)]);
    promiseResolve({result:0});readbackElements=elements;
    await tick();await tick();await tick();
    return JSON.parse(run(poll)).sendResults[requestId];
  }
  let result=await send(faceSend,'face-1',2,'30003',faceEls());
  assert.equal(result.status,'done');assert.equal(result.msgId,msgId);
  result=await send(jsonSend,'json-1',2,'30003',jsonEls());
  assert.equal(result.status,'done');assert.equal(result.msgId,msgId);
  result=await send(mdSend,'md-1',1,'20002',mdEls());
  assert.equal(result.status,'done');assert.equal(result.msgId,msgId);

  cookie='cookie-bad';activeChat=2;activePeer='30003';activeElements=faceEls();
  assert.equal(JSON.parse(run(faceBadSend)).fired,true);
  listener.onRecvMsg([record(1,faceEls())]);
  listener.onMsgInfoListUpdate([record(2,faceEls())]);
  promiseResolve({result:0});
  readbackElements=[{elementType:6,elementId:'',faceElement:{faceIndex:15,faceType:1}}];
  await tick();await tick();await tick();
  result=JSON.parse(run(poll)).sendResults['face-bad'];
  assert.equal(result.status,'unknown');
  assert.equal(result.reason,'exact_query_identity_mismatch');
})().catch(e=>{console.error(e);process.exitCode=1;});
"#
    .replace("__START__", &serde_json::to_string(D8_START_JS).unwrap())
    .replace("__POLL__", &serde_json::to_string(D8_POLL_JS).unwrap())
    .replace("__FACE__", &serde_json::to_string(&face_script).unwrap())
    .replace("__JSON__", &serde_json::to_string(&json_script).unwrap())
    .replace("__MD__", &serde_json::to_string(&markdown_script).unwrap())
    .replace("__FACEBAD__", &serde_json::to_string(&face_bad_script).unwrap());

    use std::io::Write;
    let mut child = std::process::Command::new("node")
        .arg("--unhandled-rejections=strict")
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(fixture.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn rich_send_builds_forward_and_verifies_each_expanded_node() {
    use caligo_model::onebot_traits::ForwardNode;
    let forward = vec![SendSegment::Forward {
        nodes: vec![
            ForwardNode::Existing { native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into() },
            ForwardNode::Existing { native_id: "9002".into(), chat_type: 2, peer_uid: "30003".into() },
        ],
    }];
    let script = build_rich_send_js(2, "10001", "30003", "fwd-1", 61, 5000, &forward).unwrap();
    let ark_script = build_rich_send_js(2, "10001", "30003", "fwd-2", 62, 5000, &forward).unwrap();
    let bad_script = build_rich_send_js(2, "10001", "30003", "fwd-3", 63, 5000, &forward).unwrap();
    let cross_script = build_rich_send_js(2, "10001", "40004", "fwd-4", 64, 5000, &forward).unwrap();
    let missing_script = build_rich_send_js(2, "10001", "30003", "fwd-5", 65, 5000, &forward).unwrap();
    assert!(build_rich_send_js(2, "10001", "30003", "bad-1", 66, 5000,
        &[SendSegment::Forward { nodes: vec![] }]).is_none());
    assert!(build_rich_send_js(2, "10001", "30003", "bad-2", 67, 5000,
        &[SendSegment::Forward { nodes: vec![ForwardNode::Existing { native_id: "0".into(), chat_type: 2, peer_uid: "30003".into() }] }]).is_none());
    assert!(build_rich_send_js(2, "10001", "30003", "bad-3", 68, 5000,
        &[SendSegment::Forward { nodes: (0..101).map(|i| ForwardNode::Existing { native_id: (i + 1).to_string(), chat_type: 2, peer_uid: "30003".into() }).collect() }]).is_none());
    assert!(build_rich_send_js(2, "10001", "30003", "bad-4", 69, 5000,
        &[SendSegment::Forward { nodes: vec![ForwardNode::Existing { native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into() }] }, SendSegment::Text { text: "x".into() }]).is_none());

    let fixture = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
const start=__START__,poll=__POLL__,send=__SEND__,arkSend=__ARK__,badSend=__BAD__,crossSend=__CROSS__,missingSend=__MISSING__,caligoVoiceAccount='10001';
let listener,cookie='',cardSeq=0,cardId='',forwardCalls=0,sourceCalls=0,expandCalls=0;
let arkMode=false,badNodes=false,srcExpected='30003',dstExpected='30003';
function source(id, sender, text) {
  return {msgId:id,msgSeq:'7',msgRandom:'8',msgTime:'1794567890',clientSeq:undefined,
    guildId:'',chatType:2,msgType:2,subMsgType:0,peerUid:'30003',peerUin:'30003',
    senderUid:'u_'+id,senderUin:sender,sendStatus:2,
    elements:[{elementType:1,elementId:'',textElement:{content:text,atType:0,atUid:'',atTinyId:'',atNtUid:''}}]};
}
const sources={'9001':source('9001','20002','from-one'),'9002':source('9002','20003','from-two')};
function card(status) {
  const elements=arkMode
    ? [{elementType:10,elementId:'',arkElement:{bytesData:JSON.stringify({app:'com.tencent.multimsg',meta:{detail:{resid:'res-1'}}})}}]
    : [{elementType:16,elementId:'',multiForwardMsgElement:{resId:'res-1',fileName:'f',xmlContent:''}}];
  return {msgId:cardId,msgSeq:'7',msgRandom:'8',msgTime:'1794567890',clientSeq:undefined,
    guildId:cookie,chatType:2,msgType:2,subMsgType:0,peerUid:dstExpected,peerUin:dstExpected,
    senderUid:'u_self',senderUin:'10001',sendStatus:status,elements:elements};
}
const service={
  addKernelMsgListener(value){listener=value;return 9;},
  removeKernelMsgListener(){return true;},
  generateMsgUniqueId(){return cookie;},
  sendMsg(){throw new Error('sendMsg must not be used for existing-only forward');},
  getMsgsByMsgId(peer,ids){
    sourceCalls++;
    assert.equal(peer.chatType,2);assert.equal(peer.peerUid,srcExpected);
    assert.equal(ids.length,1);
    const record=sources[ids[0]];
    assert.ok(record);
    return {result:0,msgList:[JSON.parse(JSON.stringify(record))]};
  },
  multiForwardMsgWithComment(infos,src,dst,comments,map){
    forwardCalls++;
    assert.equal(infos.length,2);
    assert.equal(infos.map(i=>i.msgId).join(','),'9001,9002');
    assert.equal(infos[0].senderShowName,'');
    assert.equal(src.chatType,2);assert.equal(src.peerUid,srcExpected);
    assert.equal(dst.chatType,2);assert.equal(dst.peerUid,dstExpected);
    assert.equal(comments.length,0);assert.equal(map.size,0);
    cardId='900719925474099' + String(++cardSeq);
    listener.onRecvMsg([card(1)]);
    listener.onMsgInfoListUpdate([card(arkMode ? 3 : 2)]);
    return undefined;
  },
  getMultiMsg(peer,root,parent){
    expandCalls++;
    assert.equal(peer.chatType,2);assert.equal(peer.peerUid,dstExpected);
    assert.equal(peer.guildId,'');
    assert.equal(root,cardId);assert.equal(parent,cardId);
    const nodes=[JSON.parse(JSON.stringify(sources['9001'])),JSON.parse(JSON.stringify(sources['9002']))];
    nodes.forEach((node,index)=>{node.msgId='inner-'+(index+1);});
    return Promise.resolve({result:0,msgList:badNodes ? [nodes[1],nodes[0]] : nodes});
  }
};
const session={getSessionId:()=>1,getMsgService:()=>service,getMSFService:()=>({getServerTime:()=> 'time'}),
  getProfileService:()=>({getUidByUin:()=>new Map()})};
const proc={_linkedBinding:()=>({NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}})};
const c={process:proc,Buffer,Promise,Date,Map,Set,JSON,String,Object,Array,Number,caligoVoiceAccount:'10001'};
vm.createContext(c);const run=x=>vm.runInContext(x,c),tick=()=>new Promise(r=>setImmediate(r));
const ticks=async n=>{for(let i=0;i<n;i++)await tick();};
(async()=>{
  assert.match(run(start),/^ARMED/);
  cookie='fwd-cookie1';srcExpected=dstExpected='30003';arkMode=false;
  assert.equal(JSON.parse(run(send)).fired,true);
  await ticks(12);
  let result=JSON.parse(run(poll)).sendResults['fwd-1'];
  assert.equal(result.status,'done');assert.equal(result.msgId,cardId);
  assert.equal(sourceCalls,2);assert.equal(expandCalls,1);

  cookie='fwd-cookie2';arkMode=true;
  assert.equal(JSON.parse(run(arkSend)).fired,true);
  await ticks(12);
  result=JSON.parse(run(poll)).sendResults['fwd-2'];
  assert.equal(result.status,'done');assert.equal(result.msgId,cardId);
  assert.equal(forwardCalls,2);

  cookie='fwd-cookie4';srcExpected='30003';dstExpected='40004';arkMode=false;
  assert.equal(JSON.parse(run(crossSend)).fired,true);
  await ticks(12);
  result=JSON.parse(run(poll)).sendResults['fwd-4'];
  assert.equal(result.status,'done');assert.equal(result.msgId,cardId);
  assert.equal(forwardCalls,3);

  cookie='fwd-cookie3';srcExpected=dstExpected='30003';badNodes=true;
  assert.equal(JSON.parse(run(badSend)).fired,true);
  await ticks(12);
  result=JSON.parse(run(poll)).sendResults['fwd-3'];
  assert.equal(result.status,'unknown');assert.equal(result.reason,'forward_sender_mismatch_0');

  cookie='fwd-cookie5';badNodes=false;service.getMultiMsg=null;
  assert.equal(JSON.parse(run(missingSend)).fired,true);
  await ticks(12);
  result=JSON.parse(run(poll)).sendResults['fwd-5'];
  assert.equal(result.status,'unknown');assert.equal(result.reason,'forward_expand_unavailable');
})().catch(e=>{console.error(e);process.exitCode=1;});
"#
    .replace("__START__", &serde_json::to_string(D8_START_JS).unwrap())
    .replace("__POLL__", &serde_json::to_string(D8_POLL_JS).unwrap())
    .replace("__SEND__", &serde_json::to_string(&script).unwrap())
    .replace("__ARK__", &serde_json::to_string(&ark_script).unwrap())
    .replace("__BAD__", &serde_json::to_string(&bad_script).unwrap())
    .replace("__CROSS__", &serde_json::to_string(&cross_script).unwrap())
    .replace("__MISSING__", &serde_json::to_string(&missing_script).unwrap());

    use std::io::Write;
    let mut child = std::process::Command::new("node")
        .arg("--unhandled-rejections=strict")
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(fixture.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn rich_send_self_sends_custom_nodes_with_non_text_segments_then_forwards() {
    use caligo_model::onebot_traits::{ForwardCustomSegment, ForwardNode};
    let custom = vec![SendSegment::Forward {
        nodes: vec![
            ForwardNode::Custom {
                segments: vec![ForwardCustomSegment::Text { text: "custom-node-1".into() }],
                nickname: Some("Alice".into()),
            },
            ForwardNode::Custom {
                segments: vec![
                    ForwardCustomSegment::Face { id: 14 },
                    ForwardCustomSegment::Text { text: " hi".into() },
                ],
                nickname: None,
            },
            ForwardNode::Custom {
                segments: vec![ForwardCustomSegment::Json { data: "{\"app\":\"x\"}".into() }],
                nickname: None,
            },
        ],
    }];
    let script = build_rich_send_js(2, "10001", "30003", "custom-1", 71, 5000, &custom).unwrap();
    let mixed = vec![SendSegment::Forward {
        nodes: vec![
            ForwardNode::Existing { native_id: "9001".into(), chat_type: 2, peer_uid: "30003".into() },
            ForwardNode::Custom {
                segments: vec![
                    ForwardCustomSegment::Face { id: 1 },
                    ForwardCustomSegment::Text { text: "mixed-custom".into() },
                ],
                nickname: Some("Bob".into()),
            },
        ],
    }];
    let mixed_script = build_rich_send_js(2, "10001", "30003", "mixed-1", 74, 5000, &mixed).unwrap();
    assert!(build_rich_send_js(2, "10001", "30003", "bad-1", 72, 5000,
        &[SendSegment::Forward { nodes: vec![ForwardNode::Custom {
            segments: vec![], nickname: None
        }] }]).is_none());
    assert!(build_rich_send_js(2, "10001", "30003", "bad-2", 73, 5000,
        &[SendSegment::Forward { nodes: vec![ForwardNode::Custom {
            segments: vec![ForwardCustomSegment::Text { text: String::new() }], nickname: None
        }] }]).is_none());
    assert!(build_rich_send_js(2, "10001", "30003", "bad-3", 75, 5000,
        &[SendSegment::Forward { nodes: vec![ForwardNode::Custom {
            segments: vec![
                ForwardCustomSegment::Text { text: "x".into() },
                ForwardCustomSegment::Json { data: "{\"app\":\"x\"}".into() },
            ],
            nickname: None,
        }] }]).is_none());
    assert!(build_rich_send_js(2, "10001", "30003", "bad-4", 76, 5000,
        &[SendSegment::Forward { nodes: vec![ForwardNode::Custom {
            segments: vec![ForwardCustomSegment::Face {
                id: caligo_model::onebot_traits::MAX_FACE_INDEX + 1
            }],
            nickname: None,
        }] }]).is_none());

    let fixture = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
const start=__START__,poll=__POLL__,send=__SEND__,mixedSend=__MIXED__,caligoVoiceAccount='10001';
let listener,cookie='',selfSends=0,selfCookieSeq=0,targetCookieSeq=0,forwardCalls=0,readbackCalls=0;
let cardSeq=0,cardId='';
const sent={};
function selfRecord(status, elements, id, guildId) {
  return {msgId:id,msgSeq:'7',msgRandom:'8',msgTime:'1794567890',clientSeq:undefined,
    guildId:guildId,chatType:1,msgType:2,subMsgType:0,peerUid:'u_self',peerUin:'10001',
    senderUid:'u_self',senderUin:'10001',sendStatus:status,elements:elements};
}
function card(status) {
  return {msgId:cardId,msgSeq:'7',msgRandom:'8',msgTime:'1794567890',clientSeq:undefined,
    guildId:cookie,chatType:2,msgType:2,subMsgType:0,peerUid:'30003',peerUin:'30003',
    senderUid:'u_self',senderUin:'10001',sendStatus:status,
    elements:[{elementType:16,elementId:'',multiForwardMsgElement:{resId:'res-custom',fileName:'f',xmlContent:''}}]};
}
const service={
  addKernelMsgListener(value){listener=value;return 9;},
  removeKernelMsgListener(){return true;},
  generateMsgUniqueId(chatType){return chatType === 1 ? '900719925474100' + String(++selfCookieSeq) : 'target-cookie-' + String(++targetCookieSeq);},
  sendMsg(id,peer,elements,options){
    assert.equal(id,'0');assert.equal(peer.chatType,1);assert.equal(peer.peerUid,'u_self');
    assert.equal(options.size,0);
    selfSends++;
    if (selfSends===1) { assert.equal(elements.length,1);assert.equal(elements[0].textElement.content,'custom-node-1'); }
    if (selfSends===2) { assert.equal(elements.length,2);assert.equal(elements[0].faceElement.faceIndex,14);
      assert.equal(elements[1].textElement.content,' hi'); }
    if (selfSends===3) { assert.equal(elements.length,1);assert.equal(elements[0].elementType,10);
      assert.equal(elements[0].arkElement.bytesData,'{"app":"x"}'); }
    if (selfSends===4) { assert.equal(elements.length,1);assert.equal(elements[0].textElement.content,'cloned-existing'); }
    if (selfSends===5) { assert.equal(elements.length,2);assert.equal(elements[0].faceElement.faceIndex,1);
      assert.equal(elements[1].textElement.content,'mixed-custom'); }
    const native='self-'+selfSends;
    sent[native]=JSON.parse(JSON.stringify(elements));
    listener.onRecvMsg([selfRecord(1,elements,native,peer.guildId)]);
    listener.onMsgInfoListUpdate([selfRecord(2,elements,native,peer.guildId)]);
    return {result:0};
  },
  multiForwardMsgWithComment(infos,src,dst,comments,map){
    forwardCalls++;
    assert.equal(src.chatType,1);assert.equal(src.peerUid,'u_self');
    assert.equal(dst.chatType,2);assert.equal(dst.peerUid,'30003');
    assert.equal(comments.length,0);assert.equal(map.size,0);
    if (forwardCalls===1) {
      assert.equal(infos.map(i=>i.msgId).join(','),'self-1,self-2,self-3');
      assert.equal(JSON.stringify(infos.map(i=>i.senderShowName)),JSON.stringify(['Alice','QQ用户','QQ用户']));
    } else {
      assert.equal(infos.map(i=>i.msgId).join(','),'self-4,self-5');
      assert.equal(JSON.stringify(infos.map(i=>i.senderShowName)),JSON.stringify(['QQ用户','Bob']));
    }
    cardId='900719925474099' + String(++cardSeq);
    listener.onRecvMsg([card(1)]);
    listener.onMsgInfoListUpdate([card(2)]);
    return undefined;
  },
  getMsgsByMsgId(peer,ids){
    readbackCalls++;
    assert.equal(peer.chatType,2);assert.equal(peer.peerUid,'30003');
    assert.equal(ids.length,1);assert.equal(ids[0],'9001');
    return {result:0,msgList:[{msgId:'9001',elements:[{elementType:1,elementId:'',textElement:{content:'cloned-existing',atType:0,atUid:'',atTinyId:'',atNtUid:''}}]}]};
  },
  getMultiMsg(peer,root,parent){
    assert.equal(peer.chatType,2);assert.equal(peer.peerUid,'30003');
    assert.equal(peer.guildId,'');
    assert.equal(root,cardId);assert.equal(parent,cardId);
    const ids=forwardCalls===1?['self-1','self-2','self-3']:['self-4','self-5'];
    return Promise.resolve({result:0,msgList:ids.map((id,index)=>({msgId:'inner-'+(index+1),
      senderUin:'0',senderUid:'u_self',elements:sent[id]}))});
  }
};
const session={getSessionId:()=>1,getMsgService:()=>service,getMSFService:()=>({getServerTime:()=> 'time'}),
  getProfileService:()=>({getSelfStatus:()=>({uid:'u_self',uin:'10001',status:10}),getUidByUin:()=>new Map()})};
const proc={_linkedBinding:()=>({NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}})};
const c={process:proc,Buffer,Promise,Date,Map,Set,JSON,String,Object,Array,Number,caligoVoiceAccount:'10001'};
vm.createContext(c);const run=x=>vm.runInContext(x,c),tick=()=>new Promise(r=>setImmediate(r));
const ticks=async n=>{for(let i=0;i<n;i++)await tick();};
(async()=>{
  assert.match(run(start),/^ARMED/);
  cookie='custom-cookie';
  assert.equal(JSON.parse(run(send)).fired,true);
  await ticks(30);
  const result=JSON.parse(run(poll)).sendResults['custom-1'];
  assert.equal(result.status,'done',JSON.stringify(result));assert.equal(result.msgId,cardId);
  assert.equal(selfSends,3);assert.equal(forwardCalls,1);assert.equal(readbackCalls,0);
  assert.equal(JSON.parse(run(mixedSend)).fired,true);
  await ticks(30);
  const mixedResult=JSON.parse(run(poll)).sendResults['mixed-1'];
  assert.equal(mixedResult.status,'done',JSON.stringify(mixedResult));assert.equal(mixedResult.msgId,cardId);
  assert.equal(selfSends,5);assert.equal(forwardCalls,2);assert.equal(readbackCalls,1);
})().catch(e=>{console.error(e);process.exitCode=1;});
"#
    .replace("__START__", &serde_json::to_string(D8_START_JS).unwrap())
    .replace("__POLL__", &serde_json::to_string(D8_POLL_JS).unwrap())
    .replace("__SEND__", &serde_json::to_string(&script).unwrap())
    .replace("__MIXED__", &serde_json::to_string(&mixed_script).unwrap());

    use std::io::Write;
    let mut child = std::process::Command::new("node")
        .arg("--unhandled-rejections=strict")
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(fixture.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}
