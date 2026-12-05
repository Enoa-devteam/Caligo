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
