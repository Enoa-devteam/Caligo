#[path = "../src/qq_query.rs"]
mod qq_query;

use caligo_model::capability::{HostQuery, QueryCapability, QueryData, QueryOutcome, QueryScope};

fn scope() -> QueryScope {
    QueryScope {
        account: "10001".into(),
        host_nonce: 7,
        session_generation: 8,
        connection_epoch: 9,
    }
}

#[test]
fn forward_message_query_normalizes_nodes_and_rejects_bad_shapes() {
    let scope = scope();
    let query = HostQuery::ForwardMessages {
        chat_type: 2,
        peer_uid: "30003".into(),
        root_message_id: "9001".into(),
        parent_message_id: "9001".into(),
    };
    assert!(query.validate().is_ok());
    assert_eq!(query.capability(), QueryCapability::ForwardMessages);
    assert!(!qq_query::is_supported(&query));
    assert!(qq_query::SUPPORTED_CAPABILITIES.contains(&QueryCapability::ForwardMessages));

    let start = qq_query::build_profile_query_start_js("fwd-1", &scope, &query, 1000, true);
    let poll = qq_query::build_query_poll_js("fwd-1", &scope);
    let script = format!(
        "const start={}, poll={};\n",
        serde_json::to_string(&start).unwrap(),
        serde_json::to_string(&poll).unwrap()
    ) + r#"
const assert = require('node:assert/strict');
function msg(overrides = {}) {
  return Object.assign({
    msgId:'9001', msgSeq:'1', msgRandom:'2', msgTime:'1794567890', guildId:'',
    chatType:2, msgType:2, subMsgType:0, peerUid:'30003', peerUin:'30003',
    senderUid:'u_member', senderUin:'20002', sendNickName:'Member',
    elements:[{elementType:1,textElement:{content:'hi',atType:0,atUid:'',
      atNtUid:'',atTinyId:''}}]
  }, overrides);
}
const nodes = [
  msg(),
  msg({msgId:'9002', senderUid:'u_second', senderUin:'0', peerUin:'0',
    sendNickName:'', sendMemberName:'Card', elements:[
      {elementType:6,faceElement:{faceIndex:14}},
      {elementType:16,multiForwardMsgElement:{resId:'res-2',fileName:'f',xmlContent:'<x/>'}}
    ]})
];
let mode = 'ok', uinLookups = 0;
const profile = {
  getUinByUid(serviceKey, uids) {
    assert.equal(serviceKey, 'FriendsServiceImpl');
    assert.deepEqual(Array.from(uids), ['u_second']);
    uinLookups++;
    return new Map([['u_second', '20003']]);
  }
};
const service = {
  getMultiMsg(peer, root, parent) {
    assert.equal(this, service);
    assert.deepEqual(peer, {chatType:2, peerUid:'30003', guildId:''});
    assert.equal(root, '9001');
    assert.equal(parent, '9001');
    if (mode === 'ok') return Promise.resolve({result:0, msgList:nodes});
    if (mode === 'empty') return Promise.resolve({result:0, msgList:[]});
    if (mode === 'unsupported') return Promise.resolve({result:0, msgList:[msg({
      elements:[{elementType:2, elementId:'1', picElement:{fileSize:'10',md5HexStr:'0'.repeat(32),
        picWidth:1,picHeight:1,picType:1001}}]
    })]});
    if (mode === 'bad') return Promise.resolve({result:0, msgList:[msg({elements:[]})]});
    return Promise.resolve({result:7, msgList:[]});
  }
};
async function run(nextMode, missing) {
  mode = nextMode;
  globalThis.__caligo_d8 = {sid:'nt_1', session:{
    getMsgService:()=>missing ? {} : service,
    getProfileService:()=>profile,
  }};
  const initial = JSON.parse(eval(start));
  if (initial.status === 'unsupported') return initial;
  assert.equal(initial.status, 'pending');
  await new Promise(resolve => setImmediate(resolve));
  await new Promise(resolve => setImmediate(resolve));
  return JSON.parse(eval(poll));
}
(async () => {
  const results = {
    ok: await run('ok', false),
    empty: await run('empty', false),
    unsupported: await run('unsupported', false),
    bad: await run('bad', false),
    shape: await run('shape', false),
    missing: await run('ok', true),
  };
  assert.equal(uinLookups, 1);
  process.stdout.write(JSON.stringify(results));
})().catch(error => { console.error(error); process.exitCode = 1; });
"#;
    use std::io::Write;
    let mut child = std::process::Command::new("node")
        .args(["--unhandled-rejections=strict", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let body: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap();
    let decode = |key: &str| {
        qq_query::decode_query_result(
            &query,
            &scope,
            &serde_json::to_string(&body[key]).unwrap(),
        )
    };
    let QueryOutcome::Success(QueryData::ForwardMessages(records)) = decode("ok").unwrap()
    else {
        panic!("expected forward messages");
    };
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].sender_nickname, "Member");
    assert_eq!(records[0].message.msg_id, "9001");
    let text = records[0].message.elements[0].text_element.as_ref().unwrap();
    assert_eq!(text.content, "hi");
    assert_eq!(text.at_type, 0);
    assert!(text.at_uid.is_empty());
    assert_eq!(records[1].sender_nickname, "Card");
    assert_eq!(records[1].message.sender_uin, "20003");
    assert_eq!(records[1].message.peer_uin, "30003");
    assert_eq!(records[1].message.elements[0].face.as_ref().unwrap().face_index, 14);
    assert_eq!(
        records[1].message.elements[1].multi_forward.as_ref().unwrap().res_id,
        "res-2"
    );
    assert!(matches!(
        decode("empty").unwrap(),
        QueryOutcome::Rejected { code: 404, .. }
    ));
    let unsupported = decode("unsupported").unwrap();
    assert!(
        matches!(unsupported, QueryOutcome::Rejected { code: 422, .. }),
        "{unsupported:?} raw={}",
        body["unsupported"]
    );
    let bad = decode("bad").unwrap();
    assert!(matches!(bad, QueryOutcome::InvalidResponse), "{bad:?} raw={}", body["bad"]);
    let shape = decode("shape").unwrap();
    assert!(matches!(shape, QueryOutcome::InvalidResponse), "{shape:?} raw={}", body["shape"]);
    let missing = decode("missing").unwrap();
    assert!(matches!(missing, QueryOutcome::Unsupported), "{missing:?} raw={}", body["missing"]);
}
