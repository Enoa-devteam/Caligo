//! Per-format image admission tests against synthetic Node hosts; never loads QQ.
use caligo_bridge::qq_v8::{build_image_send_js, D8_POLL_JS, D8_START_JS};
use caligo_model::image::ImageFormat;
use caligo_model::wrapper_message::WrapperBinding;
use serde_json::json;

const PNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63105432fe0f000214016604e0de7f0000000049454e44ae426082";
const JPEG_HEX: &str = concat!(
    "ffd8ffe000104a46494600010100000100010000ffdb004300",
    "281c1e231e19282321232d2b28303c64413c37373c7b585d49",
    "64918099968f808c8aa0b4e6c3a0aadaad8a8cc8ffcbdaeef5",
    "ffffff9bc1fffffffaffe6fdfff8ffdb0043012b2d2d3c353c",
    "76414176f8a58ca5f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8",
    "f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8f8",
    "f8f8f8f8f8f8f8f8ffc0001108000100010301220002110103",
    "1101ffc4001500010100000000000000000000000000000004",
    "ffc40014100100000000000000000000000000000000ffc400",
    "1501010100000000000000000000000000000405ffc4001411",
    "0100000000000000000000000000000000ffda000c03010002",
    "110311003f009401d61fffd9"
);
const GIF_HEX: &str = "474946383761010001008000000000000000002c000000000100010000080400010404003b";
const WEBP_HEX: &str = "524946461c000000574542505650384c0f0000002f000000000710fd8ffe0722a2ff0100";

fn hex(value: &str) -> Vec<u8> {
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
        .collect()
}

fn run_node(script: &str) -> String {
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
    String::from_utf8(output.stdout).unwrap()
}

fn listener_script(caps: serde_json::Value) -> String {
    format!(
        "(function(caligoVoiceAccount, caligoSendTrace, caligoImageCapabilities) {{ return ({}); }})({}, false, {})",
        D8_START_JS,
        serde_json::to_string("10001").unwrap(),
        caps
    )
}

#[test]
fn d8_inbound_images_are_admitted_per_format_and_chat() {
    let all = serde_json::to_value(caligo_model::image::ImageCapabilities::all()).unwrap();
    let start = listener_script(all);
    let script = format!(
        "const start={},poll={};\n",
        serde_json::to_string(&start).unwrap(),
        serde_json::to_string(D8_POLL_JS).unwrap()
    ) + r#"
const assert=require('node:assert/strict');let listener;
const service={sendMsg(){},addKernelMsgListener(v){listener=v;return 7;}};
const session={getSessionId:()=>1,getMsgService:()=>service};
process._linkedBinding=()=>({NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}});
assert.ok(eval(start).startsWith('ARMED'));
const formats=[['png',1001,70],['jpeg',1000,287],['gif',2000,37],['webp',1002,36]];
let counter=0;const rows=[];
for (const chatType of [1,2]) for (const [fmt,picType,size] of formats) for (let i=0;i<5;i++) {
  counter++;
  const pic = picType === 1000 && i === 4 ? 1003 : picType;
  const md5 = (counter.toString(16).padStart(8,'0')).repeat(4);
  rows.push({msgId:'900719925474'+String(1000+counter),msgSeq:'1',msgRandom:'2',
    msgTime:'1794567890',guildId:'',chatType,msgType:2,subMsgType:0,
    peerUid:chatType===1?'u_friend':'30003',peerUin:chatType===1?'20002':'30003',
    senderUid:chatType===1?'u_friend':'u_member',senderUin:'20002',
    elements:[{elementType:2,elementId:'900719925474'+String(2000+counter),
      picElement:{picType:pic,picSubType:0,fileSize:String(size+i),picWidth:i+1,picHeight:i+1,
        md5HexStr:md5.toUpperCase(),filePath:'SECRET-path',fileUuid:'uuid-'+counter}}]});
}
for (const badType of [1005,2001,1004]) {
  counter++;
  rows.push({msgId:'900719925474'+String(1000+counter),msgSeq:'1',msgRandom:'2',
    msgTime:'1794567890',guildId:'',chatType:1,msgType:2,subMsgType:0,
    peerUid:'u_friend',peerUin:'20002',senderUid:'u_friend',senderUin:'20002',
    elements:[{elementType:2,elementId:'900719925474'+String(2000+counter),
      picElement:{picType:badType,picSubType:0,fileSize:'70',picWidth:1,picHeight:1,
        md5HexStr:'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'}}]});
}
listener.onRecvMsg(rows);
const result=eval(poll);
assert.ok(!result.includes('SECRET'));
process.stdout.write(result);
"#;
    let json = run_node(&script);
    let binding = WrapperBinding {
        account: "10001".into(),
        session_generation: 1,
        host_nonce: 9,
        wrapper_session: "nt_0".into(),
    };
    let drain = caligo_model::wrapper_message::decode_d8_batch(&json, &binding).unwrap();
    assert_eq!(drain.stats.rejected, 3);
    assert_eq!(drain.events.len(), 40);
    let mut counts = [[0u32; 4]; 2];
    for event in drain.events {
        let image = event.image().unwrap();
        assert!(matches!(event.record.chat_type, 1 | 2));
        let format = image.format;
        let index = match format {
            ImageFormat::Png => 0,
            ImageFormat::Jpeg => 1,
            ImageFormat::Gif => 2,
            ImageFormat::Webp => 3,
        };
        assert!(format.accepts_inbound_pic_type(image.pic_type));
        counts[(event.record.chat_type - 1) as usize][index] += 1;
    }
    assert_eq!(counts, [[5, 5, 5, 5], [5, 5, 5, 5]]);
}

#[test]
fn d8_inbound_formats_are_gated_independently_per_direction_and_chat() {
    let caps = json!({
        "private_inbound": ["jpeg"],
        "group_inbound": ["gif"],
        "private_outbound": [],
        "group_outbound": []
    });
    let start = listener_script(caps);
    let script = format!(
        "const start={},poll={};\n",
        serde_json::to_string(&start).unwrap(),
        serde_json::to_string(D8_POLL_JS).unwrap()
    ) + r#"
const assert=require('node:assert/strict');let listener;
const service={sendMsg(){},addKernelMsgListener(v){listener=v;return 7;}};
const session={getSessionId:()=>1,getMsgService:()=>service};
process._linkedBinding=()=>({NIQQNTWrapperSession:{},NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}});
assert.ok(eval(start).startsWith('ARMED'));
const formats=[['png',1001],['jpeg',1000],['gif',2000],['webp',1002]];
const rows=[];let counter=0;
for (const chatType of [1,2]) for (const [,picType] of formats) {
  counter++;
  rows.push({msgId:'900719925474'+String(1000+counter),msgSeq:'1',msgRandom:'2',
    msgTime:'1794567890',guildId:'',chatType,msgType:2,subMsgType:0,
    peerUid:chatType===1?'u_friend':'30003',peerUin:chatType===1?'20002':'30003',
    senderUid:chatType===1?'u_friend':'u_member',senderUin:'20002',
    elements:[{elementType:2,elementId:'900719925474'+String(2000+counter),
      picElement:{picType,picSubType:0,fileSize:'70',picWidth:1,picHeight:1,
        md5HexStr:'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'}}]});
}
listener.onRecvMsg(rows);
const batch=JSON.parse(eval(poll));
assert.equal(batch.items.length,2);
assert.equal(batch.rejected,6);
assert.deepEqual(batch.items.map(item=>[item.record.chatType,item.record.elements[0].image.format]),
  [[1,'jpeg'],[2,'gif']]);
process.stdout.write(JSON.stringify(batch));
"#;
    let output = run_node(&script);
    assert!(output.contains("\"rejected\":6"));
}

#[test]
fn d9_outbound_images_use_detected_format_cache_extension_and_readback() {
    let all = serde_json::to_value(caligo_model::image::ImageCapabilities::all()).unwrap();
    let start = listener_script(all);
    let fixtures = [
        ("png", PNG_HEX, 1000u32, "png"),
        ("jpeg", JPEG_HEX, 1000, "jpg"),
        ("gif", GIF_HEX, 2000, "gif"),
        ("webp", WEBP_HEX, 1002, "webp"),
    ];
    let bytes: Vec<(&str, Vec<u8>, u32, &str)> = fixtures
        .iter()
        .map(|(name, value, pic_type, extension)| {
            (*name, hex(value), *pic_type, *extension)
        })
        .collect();
    for (format, image, pic_type, extension) in bytes {
        for chat_type in [1u32, 2u32] {
            let peer = if chat_type == 1 { "20002" } else { "30003" };
            let mut sends = Vec::new();
            for index in 0..5 {
                let request_id = format!("image-{format}-{chat_type}-{index}");
                let script = build_image_send_js(
                    chat_type,
                    "10001",
                    peer,
                    &request_id,
                    index + 1,
                    5000,
                    &image,
                )
                .unwrap();
                sends.push(serde_json::json!({
                    "id": request_id,
                    "script": script,
                }));
            }
            let fixture = format!(
                "const start={},poll={},sends={};\n",
                serde_json::to_string(&start).unwrap(),
                serde_json::to_string(D8_POLL_JS).unwrap(),
                serde_json::to_string(&sends).unwrap()
            ) + &r#"
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path'),
  os=require('node:os'),crypto=require('node:crypto');
const format=__FORMAT__, extension=__EXTENSION__, picType=__PIC_TYPE__, chatType=__CHAT__;
const bytes=Buffer.from(__IMAGE__,'hex'),md5=crypto.createHash('md5').update(bytes).digest('hex');
const root=fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()),'caligo-image-formats-'));
let listener,current,cookieCounter=0,sendCalls=0,reads=0,storage=0,dest;
const pendingElement=[];
const service={
  addKernelMsgListener(v){listener=v;return 9;},
  removeKernelMsgListener(){return true;},
  generateMsgUniqueId(chat,time){assert.equal(chat,chatType);return 'cookie-'+(++cookieCounter);},
  getRichMediaFilePathForGuild(args){
    storage++;
    assert.equal(args.fileName,md5+'.'+extension);
    assert.equal(args.md5HexStr,md5);
    assert.equal(args.elementType,2);
    dest=path.join(root,'case-'+cookieCounter,args.fileName);
    return dest;
  },
  sendMsg(id,peer,[element],options){
    sendCalls++;
    assert.equal(id,'0');
    assert.deepEqual(peer,{chatType,peerUid:chatType===1?'u_peer':peerUidFor(chatType),guildId:'cookie-'+cookieCounter});
    assert.equal(element.elementType,2);
    assert.equal(element.picElement.fileName,md5+'.'+extension);
    assert.equal(element.picElement.picType,picType);
    assert.equal(element.picElement.fileSize,String(bytes.length));
    assert.equal(element.picElement.md5HexStr,md5);
    assert.equal(element.picElement.sourcePath,dest);
    assert.deepEqual(fs.readFileSync(dest),bytes);
    pendingElement.push({elementId:'900719925474'+String(5000+cookieCounter)});
    return Promise.resolve({result:0});
  },
  getMsgsByMsgId(peer,ids){
    reads++;
    assert.equal(ids.length,1);
    const elementId=pendingElement.pop().elementId;
    const msgId=ids[0];
    return Promise.resolve({result:0,msgList:[{
      msgId,msgSeq:'1',msgRandom:'2',msgTime:'1794567890',guildId:'cookie-'+cookieCounter,
      chatType,msgType:2,subMsgType:0,
      peerUid:chatType===1?'u_peer':peerUid,peerUin:peerUidFor(chatType),
      senderUid:'u_self',senderUin:'10001',sendStatus:2,
      elements:[{elementType:2,elementId,picElement:{fileSize:String(bytes.length),
        md5HexStr:md5,picWidth:1,picHeight:1,picType,picSubType:0,fileUuid:'uuid-'+cookieCounter}}]
    }]});
  }
};
function peerUidFor(chat){return chat===1?'20002':'30003';}
const peerUid=peerUidFor(chatType);
const session={getSessionId:()=>1,getMsgService:()=>service,
  getMSFService:()=>({getServerTime:()=> 'qq-time'}),
  getProfileService:()=>({getUidByUin(source,ids){
    assert.equal(chatType,1);assert.equal(source,'FriendsServiceImpl');
    assert.deepEqual(ids,['20002']);return new Map([['20002','u_peer']]);
  }})};
process._linkedBinding=()=>({NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}});
const tick=()=>new Promise(resolve=>setImmediate(resolve));
(async()=>{
  assert.ok(eval(start).startsWith('ARMED'));
  for (const item of sends) {
    current=item.id;
    const out=JSON.parse(eval(item.script));
    assert.equal(out.fired,true);
    await tick();
    const msgId='900719925474'+String(7000+cookieCounter);
    const elementId=pendingElement[pendingElement.length-1].elementId;
    const row={msgId,msgSeq:'1',msgRandom:'2',msgTime:'1794567890',guildId:'cookie-'+cookieCounter,
      chatType,msgType:2,subMsgType:0,peerUid:chatType===1?'u_peer':peerUid,
      peerUin:peerUidFor(chatType),senderUid:'u_self',senderUin:'10001',sendStatus:2,
      elements:[{elementType:2,elementId,picElement:{fileSize:String(bytes.length),
        md5HexStr:md5,picWidth:1,picHeight:1,picType,picSubType:0}}]};
    listener.onAddSendMsg({...row,sendStatus:1,guildId:'wrong'});
    listener.onAddSendMsg({...row,sendStatus:1});
    listener.onMsgInfoListUpdate([row]);
    await tick();await tick();
    const polled=JSON.parse(eval(poll));
    assert.deepEqual(polled.sendResults[current],{status:'done',msgId});
    const itemRow=polled.items.find(entry=>entry.source==='add_send');
    assert.ok(itemRow);
    assert.equal(itemRow.record.elements[0].image.format,format);
    assert.equal(itemRow.record.elements[0].image.pic_type,picType);
    assert.ok(!JSON.stringify(polled).includes('sourcePath'));
  }
  assert.equal(sendCalls,5);assert.equal(reads,5);assert.equal(storage,5);
  fs.rmSync(root,{recursive:true,force:true});
})().catch(error=>{console.error(error);process.exitCode=1;});
"#
            .replace("__FORMAT__", &serde_json::to_string(format).unwrap())
            .replace("__EXTENSION__", &serde_json::to_string(extension).unwrap())
            .replace("__PIC_TYPE__", &pic_type.to_string())
            .replace("__CHAT__", &chat_type.to_string())
            .replace("__IMAGE__", &serde_json::to_string(&hex_to_string(&image)).unwrap());
            let output = run_node(&fixture);
            assert!(output.is_empty(), "{output}");
        }
    }
}

fn hex_to_string(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(out, "{byte:02x}").unwrap();
    }
    out
}

#[test]
fn image_download_queries_bind_format_extension_bytes_and_failures() {
    use caligo_bridge::qq_query;
    use caligo_model::capability::{HostQuery, QueryScope};
    use caligo_model::image::ImageFormat;
    let scope = QueryScope {
        account: "10001".into(),
        host_nonce: 7,
        session_generation: 8,
        connection_epoch: 9,
    };
    let all = serde_json::to_value(caligo_model::image::ImageCapabilities::all()).unwrap();
    let listener = format!(
        "(function(caligoVoiceAccount, caligoSendTrace, caligoImageCapabilities) {{ return ({}); }})({}, false, {})",
        D8_START_JS,
        serde_json::to_string("10001").unwrap(),
        all
    );
    let formats = [
        (ImageFormat::Png, PNG_HEX, 1001, "png"),
        (ImageFormat::Jpeg, JPEG_HEX, 1000, "jpg"),
        (ImageFormat::Gif, GIF_HEX, 2000, "gif"),
        (ImageFormat::Webp, WEBP_HEX, 1002, "webp"),
    ];
    let mut cases = Vec::new();
    for (format, hex_bytes, pic_type, extension) in formats {
        for chat in [1u32, 2u32] {
            let peer = if chat == 1 { "u_peer" } else { "30003" };
            let query = HostQuery::ImageDownload {
                chat_type: chat,
                peer_uid: peer.into(),
                sender_uin: "20002".into(),
                message_id: "90071992547409939999".into(),
                element_id: "9007199254740994".into(),
                format,
            };
            let request_id = format!("image-{}-{chat}", format.as_str());
            let start = qq_query::build_query_start_js(&request_id, &scope, &query, 5000);
            let poll = qq_query::build_query_poll_js(&request_id, &scope);
            cases.push(json!({
                "id": request_id,
                "start": start,
                "poll": poll,
                "format": format.as_str(),
                "chat": chat,
                "peer": peer,
                "picType": pic_type,
                "extension": extension,
                "bytesHex": hex_to_string(&hex(hex_bytes)),
            }));
        }
    }
    let fixture = format!(
        "const start={},cases={};\n",
        serde_json::to_string(&listener).unwrap(),
        serde_json::to_string(&cases).unwrap()
    ) + r#"
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path'),
  os=require('node:os'),crypto=require('node:crypto');
const root=fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()),'caligo-image-query-'));
const realRoot=path.join(root,'real');fs.mkdirSync(realRoot,{recursive:true});
const linkRoot=path.join(root,'link');fs.symlinkSync(realRoot,linkRoot,'junction');
let listener,current,mode='good',cachePath;
const service={
  sendMsg(){},
  addKernelMsgListener(value){listener=value;return 7;},
  removeKernelMsgListener(){return true;},
  getMsgsByMsgId(peer,ids){
    assert.deepEqual(peer,{chatType:current.chat,peerUid:current.peer,guildId:''});
    assert.deepEqual(ids,['90071992547409939999']);
    if(mode==='missing')return Promise.resolve({result:0,msgList:[]});
    const picType=mode==='wrong_pictype'?1005:current.picType;
    return Promise.resolve({result:0,msgList:[{
      msgId:'90071992547409939999',chatType:current.chat,peerUid:current.peer,
      peerUin:current.chat===1?'20002':'30003',senderUid:current.chat===1?'u_peer':'u_member',
      senderUin:'20002',sendStatus:2,
      elements:[{elementType:2,elementId:'9007199254740994',
        picElement:{fileSize:String(Buffer.from(current.bytesHex,'hex').length),picWidth:1,picHeight:1,
          picType,picSubType:0,md5HexStr:current.md5,sourcePath:'SECRET-path',filePath:'SECRET-path'}}]
    }]});
  },
  getRichMediaFilePathForGuild(args){
    assert.equal(args.fileName,current.md5+'.'+current.extension);
    assert.equal(args.md5HexStr,current.md5);
    assert.equal(args.elementType,2);
    return cachePath;
  },
  downloadRichMedia(args){
    assert.ok(path.isAbsolute(args.filePath));
    const data=Buffer.from(current.bytesHex,'hex');
    if(mode==='wrong_format')data[0]^=0xff;
    fs.writeFileSync(cachePath,data);
    listener.onRichMediaDownloadComplete({msgId:'90071992547409939999',
      msgElementId:'9007199254740994',chatType:current.chat,fileErrCode:'0',filePath:cachePath});
    return Promise.resolve({result:0});
  }
};
const session={getSessionId:()=>1,getMsgService:()=>service};
process._linkedBinding=()=>({NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}});
const tick=()=>new Promise(resolve=>setImmediate(resolve));
(async()=>{
  assert.ok(eval(start).startsWith('ARMED'));
  for (const c of cases) {
    current=c;
    current.md5=crypto.createHash('md5').update(Buffer.from(c.bytesHex,'hex')).digest('hex');
    cachePath=path.join(linkRoot,c.format+'-'+c.chat,current.md5+'.'+c.extension);
    fs.mkdirSync(path.dirname(cachePath),{recursive:true});
    mode='good';
    assert.equal(JSON.parse(eval(c.start)).status,'pending');await tick();
    const result=JSON.parse(eval(c.poll));
    assert.equal(result.status,'success',JSON.stringify(result));
    assert.equal(result.data.data.info.format,c.format);
    assert.equal(result.data.data.info.pic_type,c.picType);
    assert.equal(result.data.data.image_hex,c.bytesHex);
    assert.equal(fs.existsSync(cachePath),true);
    mode='wrong_format';
    assert.equal(JSON.parse(eval(c.start)).status,'pending');await tick();
    assert.equal(JSON.parse(eval(c.poll)).status,'invalid_response');
    mode='wrong_pictype';
    assert.equal(JSON.parse(eval(c.start)).status,'pending');await tick();
    assert.equal(JSON.parse(eval(c.poll)).code,404);
    mode='missing';
    assert.equal(JSON.parse(eval(c.start)).status,'pending');await tick();
    assert.equal(JSON.parse(eval(c.poll)).code,404);
  }
  current=cases.find(c=>c.format==='jpeg');
  current.md5=crypto.createHash('md5').update(Buffer.from(current.bytesHex,'hex')).digest('hex');
  cachePath=path.join(linkRoot,'timeout',current.md5+'.'+current.extension);
  mode='good';
  assert.equal(JSON.parse(eval(current.start)).status,'pending');
  globalThis.__caligo_d8.queryPending.get(current.id).deadline=Date.now()-1;
  assert.equal(JSON.parse(eval(current.poll)).status,'timeout');
  fs.rmSync(root,{recursive:true,force:true});
})().catch(error=>{console.error(error);process.exitCode=1;});
"#;
    run_node(&fixture);
}

#[test]
fn d9_outbound_capabilities_are_independent_and_bad_inputs_are_rejected() {
    let png = hex(PNG_HEX);
    let jpeg = hex(JPEG_HEX);
    let gif = hex(GIF_HEX);
    let webp = hex(WEBP_HEX);
    for bytes in [&png, &jpeg, &gif, &webp] {
        assert!(build_image_send_js(1, "10001", "20002", "ok", 1, 5000, bytes).is_some());
        assert!(build_image_send_js(1, "10001", "20002", "cut", 1, 5000, &bytes[..bytes.len() - 1]).is_none());
        let mut oversized = bytes.clone();
        oversized.resize(caligo_model::image::MAX_SEND_BYTES + 1, 0);
        assert!(build_image_send_js(1, "10001", "20002", "big", 1, 5000, &oversized).is_none());
    }
    assert!(build_image_send_js(1, "10001", "20002", "bmp", 1, 5000, b"BM\0\0\0\0").is_none());
    assert!(build_image_send_js(1, "10001", "20002", "bad", 1, 5000, b"not-image").is_none());
    let jpeg_send = build_image_send_js(1, "10001", "20002", "image-jpeg", 1, 5000, &jpeg).unwrap();
    let jpeg_group = build_image_send_js(2, "10001", "30003", "image-jpeg-group", 2, 5000, &jpeg).unwrap();
    let gif_send = build_image_send_js(2, "10001", "30003", "image-gif", 2, 5000, &gif).unwrap();
    let caps = json!({
        "private_inbound": ["png"],
        "group_inbound": ["png"],
        "private_outbound": ["jpeg"],
        "group_outbound": ["gif"]
    });
    let start = listener_script(caps);
    let fixture = format!(
        "const start={},sendJpeg={},sendJpegGroup={},sendGif={};\n",
        serde_json::to_string(&start).unwrap(),
        serde_json::to_string(&jpeg_send).unwrap(),
        serde_json::to_string(&jpeg_group).unwrap(),
        serde_json::to_string(&gif_send).unwrap()
    ) + r#"
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path'),os=require('node:os');
const root=fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()),'caligo-image-caps-'));
let calls=0,storage=0;
let cookie=0;
const service={sendMsg(){calls++;return Promise.resolve({result:0});},addKernelMsgListener(){return 1;},removeKernelMsgListener(){return true;},
  generateMsgUniqueId(){return 'cookie-'+(++cookie);},
  getRichMediaFilePathForGuild(args){storage++;return path.join(root,args.fileName);}};
const session={getSessionId:()=>1,getMsgService:()=>service,
  getMSFService:()=>({getServerTime:()=> 'time'}),
  getProfileService:()=>({getUidByUin:()=>new Map([['20002','u_peer']])})};
process._linkedBinding=()=>({NodeIQQNTWrapperSession:{getNTWrapperSession:()=>session}});
assert.ok(eval(start).startsWith('ARMED'));
assert.deepEqual(JSON.parse(eval(sendJpeg)),{fired:true,mid:'image-jpeg'});
assert.equal(calls,1);assert.equal(storage,1);
assert.deepEqual(JSON.parse(eval(sendJpegGroup)),{err:'image_format_unavailable'});
assert.equal(calls,1);assert.equal(storage,1);
// group_outbound accepts gif; private_outbound rejects gif.
assert.deepEqual(JSON.parse(eval(sendGif)),{fired:true,mid:'image-gif'});
assert.equal(calls,2);assert.equal(storage,2);
fs.rmSync(root,{recursive:true,force:true});
"#;
    run_node(&fixture);
}
