use std::io::Write;
use std::process::{Command, Stdio};

const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==";

fn node_stdin(fixture: &str) -> std::process::Output {
    let mut child = Command::new("node")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("node available");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(fixture.as_bytes())
        .expect("write fixture");
    child.wait_with_output().expect("node exit")
}

#[test]
fn login_observer_tracks_qr_scan_confirm_failure_and_stop_without_leaking_secrets() {
    let js = include_str!("../src/login_observer.js");
    let fixture = format!(
        r#"
const vm = require('node:vm');
const assert = require('node:assert/strict');
const observer = {js};
const PNG = {PNG};
const calls = [];
let listener = null;
let qrRequests = 0;
let failRemove = false;
let tid = 100;
const service = {{
  addKernelLoginListener(value) {{ listener = value; calls.push('add'); return '42'; }},
  removeKernelLoginListener(id) {{
    assert.equal(id, '42');
    calls.push('remove');
    if (failRemove) throw new Error('PRIVATE_REMOVE');
    return 'ok';
  }},
  getQRCodePicture() {{
    qrRequests++;
    listener.onQRCodeGetPicture({{pngBase64QrcodeData:'data:image/png;base64,' + PNG,
      qrcodeUrl:'https://example.invalid/PRIVATE_QR_URL?token=SECRET'}});
    return true;
  }},
}};
const loginClass = function NodeIKernelLoginService() {{}};
loginClass.get = function () {{ return service; }};
loginClass.connect = function () {{ calls.push('connect'); }};
loginClass.initConfig = function () {{ calls.push('initConfig'); }};
const context = vm.createContext({{
  Buffer,
  __caligo_current_tid: () => tid++,
  process: {{_linkedBinding: () => ({{NodeIKernelLoginService: loginClass, NodeIKernelQQ: 1}})}},
}});
const config = null;
function run(action, extra) {{
  const value = Object.assign({{action}}, extra || {{}});
  return vm.runInContext('(' + observer + ')(' + JSON.stringify(value) + ')', context);
}}
function poll() {{ return JSON.parse(run('poll')); }}
function assertNoSecrets(value, label) {{
  const text = JSON.stringify(value);
  for (const secret of ['PRIVATE', 'SECRET', PNG, 'https://example.invalid']) {{
    assert.equal(text.includes(secret), false, label + ' leaked ' + secret);
  }}
}}

assert.equal(run('start', {{mode:'observer', expected_account:'10001'}}), 'ARMED mode=observer listener=string');
assert.equal(calls.join(','), 'add');
assert.deepEqual(calls.filter(x => x === 'initConfig' || x === 'connect'), []);
let snap = poll();
assert.equal(snap.phase, 'connecting');
assert.equal(snap.surface.class_available, true);
assert.equal(snap.surface.static_get.arity, 0);
assert.equal(snap.surface.instance_methods.addKernelLoginListener.arity, 1);
assert.equal(snap.surface.instance_methods.removeKernelLoginListener.arity, 1);
assert.equal(snap.surface.instance_methods.getQRCodePicture.arity, 0);
assert.equal(snap.listener_id_shape.kind, 'decimal');

listener.onQRCodeGetPicture({{pngBase64QrcodeData:'data:image/png;base64,' + PNG,
  qrcodeUrl:'https://example.invalid/PRIVATE_QR_URL?token=SECRET'}});
snap = poll();
assert.equal(snap.phase, 'waiting_qr');
assert.equal(snap.qr_png_base64, PNG);
assert.equal(snap.qr_present, true);
assert.equal(snap.qr_shape.png_bytes_valid, true);
assert.equal(snap.qr_shape.qrcode_url.prefix, 'https');
assert.equal(snap.events.length, 1);
assert.equal(snap.events[0].kind, 'onQRCodeGetPicture');
assert.equal(snap.events[0].tid, 100);
assert.equal(snap.events[0].order, 1);
assertNoSecrets(snap.events, 'event');

listener.onQRCodeSessionUserScaned();
snap = poll();
assert.equal(snap.phase, 'scanned');
assert.equal(snap.events[0].phase_before, 'waiting_qr');
assert.equal(snap.events[0].phase_after, 'scanned');

listener.onQRCodeLoginSucceed({{uin:'10002', uid:'u_other', nickName:'PRIVATE_NICK'}});
snap = poll();
assert.equal(snap.phase, 'failed');
assert.equal(snap.detail, 'account_mismatch');
assert.equal(snap.qr_png_base64, null);
assertNoSecrets(snap, 'mismatch');
listener.onQRCodeSessionUserScaned();
assert.equal(poll().events[0].phase_after, 'failed');
listener.onQRCodeGetPicture({{pngBase64QrcodeData:'data:image/png;base64,' + PNG, qrcodeUrl:''}});
snap = poll();
assert.equal(snap.phase, 'waiting_qr');
assert.equal(snap.events[0].phase_before, 'failed');
const beforeConfirmRevision = snap.revision;
listener.onQRCodeLoginSucceed({{uin:'10001', uid:'u_self', nickName:'PRIVATE_NICK'}});
snap = poll();
assert.equal(snap.phase, 'confirmed');
assert.equal(snap.detail, null);
assert.equal(snap.qr_png_base64, null);
assert.ok(snap.revision > beforeConfirmRevision);
assertNoSecrets(snap, 'confirmed');

// The headed shell may emit onLogoutSucceed right after a successful QR login
// while the main window stays logged in; it is audit-only.
listener.onLogoutSucceed();
snap = poll();
assert.equal(snap.phase, 'confirmed');
assert.equal(snap.events[0].kind, 'onLogoutSucceed');
assert.equal(snap.events[0].phase_after, 'confirmed');

// Expired QR clears the credential; a new QR callback is a tracked refresh.
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:'https://example.invalid/x'}});
listener.onQRCodeSessionFailed(1, 3);
snap = poll();
assert.equal(snap.phase, 'expired');
assert.equal(snap.detail, 'qr_expired');
assert.equal(snap.qr_png_base64, null);
assert.equal(snap.events.some(e => e.args.some(a => a.value === 1) && e.args.some(a => a.value === 3)), true);
listener.onQRCodeGetPicture({{pngBase64QrcodeData:'data:image/png;base64,' + PNG, qrcodeUrl:''}});
snap = poll();
assert.equal(snap.phase, 'waiting_qr');
assert.ok(snap.events[0].phase_before === 'expired');
listener.onLoginState({{code:7, text:'PRIVATE_STATE'}});
snap = poll();
assert.equal(snap.phase, 'waiting_qr');
assert.equal(snap.events[0].kind, 'onLoginState');
assertNoSecrets(snap.events, 'login-state');
// WTLogin state values are conservative: pending QR/scan/confirmed survive
// NotLoggedIn(0)/LoggingIn(1), state 2 aborts, state 3/4/unknown never bind.
listener.onLoginState(0);
listener.onLoginState(1);
snap = poll();
assert.equal(snap.phase, 'waiting_qr');
assert.equal(snap.qr_png_base64, PNG);
assert.deepEqual(snap.events.map(e => e.kind), ['onLoginState', 'onLoginState']);
listener.onQRCodeSessionUserScaned();
listener.onLoginState(0);
listener.onLoginState(1);
snap = poll();
assert.equal(snap.phase, 'scanned');
listener.onLoginState(3);
listener.onLoginState(4);
listener.onLoginState(99);
snap = poll();
assert.equal(snap.phase, 'scanned');
assert.deepEqual(snap.events.map(e => e.kind), ['onLoginState', 'onLoginState', 'onLoginState']);
listener.onLoginState(2);
snap = poll();
assert.equal(snap.phase, 'failed');
assert.equal(snap.detail, 'login_failed');
assert.equal(snap.qr_png_base64, null);
// onLoginConnecting moves failed/offline back to connecting, but does not
// disturb a pending scan or an already confirmed account.
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:''}});
listener.onQRCodeSessionUserScaned();
listener.onLoginConnecting();
snap = poll();
assert.equal(snap.phase, 'scanned');
assert.equal(snap.qr_png_base64, PNG);
listener.onLoginDisConnected();
listener.onLoginConnecting();
snap = poll();
assert.equal(snap.phase, 'connecting');
assert.equal(snap.detail, null);
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:''}});
listener.onQRCodeSessionUserScaned();
listener.onQRCodeSessionFailed(9, 9);
assert.equal(poll().phase, 'failed');
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:''}});
listener.onLoginFailed('PRIVATE_ERROR');
snap = poll();
assert.equal(snap.phase, 'failed');
assert.equal(snap.detail, 'login_failed');
assert.equal(snap.qr_png_base64, null);
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:''}});
listener.onLoginDisConnected();
snap = poll();
assert.equal(snap.phase, 'offline');
assert.equal(snap.detail, 'disconnected');
assert.equal(snap.qr_png_base64, null);
listener.onLoginConnected();
snap = poll();
assert.equal(snap.phase, 'connecting');
assert.equal(snap.detail, 'connected');

// A logout/destroy before confirmation must discard a pending QR credential.
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:''}});
snap = poll();
assert.equal(snap.phase, 'waiting_qr');
assert.equal(snap.qr_png_base64, PNG);
listener.onLogoutSucceed();
snap = poll();
assert.equal(snap.phase, 'offline');
assert.equal(snap.detail, 'logout');
assert.equal(snap.qr_png_base64, null);
// Confirmed account revocation paths: NotLoggedIn(0) -> offline/logout and
// LoginAbort(2) -> failed/login_failed; connecting stays confirmed.
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:''}});
listener.onQRCodeSessionUserScaned();
listener.onQRCodeLoginSucceed({{uin:'10001', uid:'u_self'}});
snap = poll();
assert.equal(snap.phase, 'confirmed');
listener.onLoginConnecting();
snap = poll();
assert.equal(snap.phase, 'confirmed');
listener.onLoginState(0);
snap = poll();
assert.equal(snap.phase, 'offline');
assert.equal(snap.detail, 'logout');
assert.equal(snap.qr_png_base64, null);
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:''}});
listener.onQRCodeSessionUserScaned();
listener.onQRCodeLoginSucceed({{uin:'10001', uid:'u_self'}});
listener.onLoginState(1);
snap = poll();
assert.equal(snap.phase, 'confirmed');
listener.onLoginState(2);
snap = poll();
assert.equal(snap.phase, 'failed');
assert.equal(snap.detail, 'login_failed');

// Malformed picture/identity are rejected without clearing the failure code.
listener.onQRCodeGetPicture({{pngBase64QrcodeData:'data:image/png;base64,AAAA', qrcodeUrl:''}});
snap = poll();
assert.equal(snap.phase, 'failed');
assert.equal(snap.detail, 'invalid_qr_picture');
listener.onQRCodeLoginSucceed({{uin:'10001', uid:'not-a-uid'}});
assert.equal(poll().detail, 'invalid_identity');

const stop = run('stop');
assert.equal(stop.startsWith('STOPPED stop_probe=pass'), true);
assert.equal(qrRequests, 0);
assert.equal(calls.filter(x => x === 'initConfig' || x === 'connect').length, 0);
assert.equal(vm.runInContext('globalThis.__caligo_login', context), undefined);

// Probe mode never returns the raw QR in poll output and can request one QR.
const probeContext = vm.createContext({{
  Buffer,
  process: {{_linkedBinding: () => ({{NodeIKernelLoginService: loginClass}})}},
}});
function probeRun(action, extra) {{
  const value = Object.assign({{action}}, extra || {{}});
  return vm.runInContext('(' + observer + ')(' + JSON.stringify(value) + ')', probeContext);
}}
assert.equal(probeRun('start', {{mode:'probe'}}), 'ARMED mode=probe listener=string');
listener.onQRCodeGetPicture({{pngBase64QrcodeData:'data:image/png;base64,' + PNG,
  qrcodeUrl:'https://example.invalid/PRIVATE_QR_URL'}});
let probe = JSON.parse(probeRun('poll'));
assert.equal(probe.phase, 'waiting_qr');
assert.equal(probe.qr_png_base64, null);
assert.equal(probe.qr_present, true);
assert.equal(probe.qr_shape.png_bytes_valid, true);
assert.equal(JSON.stringify(probe).includes(PNG), false);
assert.equal(JSON.stringify(probe).includes('PRIVATE'), false);
assert.equal(probeRun('request_qr'), 'REQUESTED:boolean');
assert.equal(qrRequests, 1);
assert.equal(probeRun('request_qr'), 'ALREADY_REQUESTED');
probe = JSON.parse(probeRun('poll'));
assert.equal(probe.refresh_requested, true);
assert.equal(probe.refresh_result.type, 'boolean');
assert.ok(probe.events.some(e => e.kind === 'onQRCodeGetPicture' && e.order > 1));
// Probe mode keeps the field-observed audit-only logout semantics; it never
// exposes QR bytes and only records bounded callback shapes.
listener.onLogoutSucceed();
probe = JSON.parse(probeRun('poll'));
assert.equal(probe.phase, 'waiting_qr');
assert.equal(probe.events[0].kind, 'onLogoutSucceed');
assert.equal(probe.events[0].phase_after, 'waiting_qr');
const probeStop = probeRun('stop');
assert.equal(probeStop.startsWith('STOPPED stop_probe=pass'), true);

// A failed native removal is explicit and late callbacks still cannot mutate.
failRemove = true;
const failContext = vm.createContext({{
  Buffer,
  process: {{_linkedBinding: () => ({{NodeIKernelLoginService: loginClass}})}},
}});
const failRun = (action, extra) => vm.runInContext('(' + observer + ')(' + JSON.stringify(Object.assign({{action}}, extra || {{}})) + ')', failContext);
assert.equal(failRun('start', {{mode:'probe'}}), 'ARMED mode=probe listener=string');
const failedStop = failRun('stop');
assert.equal(failedStop.startsWith('ERR:listener_remove_failed'), true);
const before = JSON.stringify(JSON.parse(failRun('poll')));
listener.onQRCodeGetPicture({{pngBase64QrcodeData:PNG, qrcodeUrl:''}});
listener.onQRCodeLoginSucceed({{uin:'1', uid:'u_x'}});
assert.equal(JSON.stringify(JSON.parse(failRun('poll'))), before);

// Observer mode also allows repeated explicit refresh requests (verified safe
// in field 2026-12-26); probe mode keeps the single-request experiment guard.
const refreshContext = vm.createContext({{
  Buffer,
  process: {{_linkedBinding: () => ({{NodeIKernelLoginService: loginClass}})}},
}});
const refreshRun = (action, extra) => vm.runInContext('(' + observer + ')(' + JSON.stringify(Object.assign({{action}}, extra || {{}})) + ')', refreshContext);
failRemove = false;
assert.equal(refreshRun('start', {{mode:'observer', expected_account:'10001'}}), 'ARMED mode=observer listener=string');
const qrBefore = qrRequests;
assert.equal(refreshRun('request_qr'), 'REQUESTED:boolean');
assert.equal(refreshRun('request_qr'), 'REQUESTED:boolean');
assert.equal(qrRequests - qrBefore, 2);
assert.equal(JSON.parse(refreshRun('poll')).phase, 'waiting_qr');
assert.equal(refreshRun('stop').startsWith('STOPPED stop_probe=pass'), true);

// The native binding may return a non-token value; the exact value is still
// passed back to removeKernelLoginListener as its single argument.
let voidRemoveCalls = 0;
const voidService = {{
  addKernelLoginListener(candidate) {{ listener = candidate; return undefined; }},
  removeKernelLoginListener() {{
    voidRemoveCalls++;
    assert.equal(arguments.length, 1);
    assert.equal(arguments[0], undefined);
    return undefined;
  }},
  getQRCodePicture() {{ return false; }}
}};
const voidClass = function FakeVoidLogin() {{}};
voidClass.get = () => voidService;
const voidContext = vm.createContext({{
  Buffer,
  process: {{_linkedBinding: () => ({{NodeIKernelLoginService: voidClass}})}},
}});
const voidRun = (action, extra) => vm.runInContext('(' + observer + ')(' + JSON.stringify(Object.assign({{action}}, extra || {{}})) + ')', voidContext);
assert.equal(voidRun('start', {{mode:'probe'}}), 'ARMED mode=probe listener=missing');
assert.equal(JSON.parse(voidRun('poll')).listener_id_shape.type, 'missing');
const voidStop = voidRun('stop');
assert.equal(voidStop.startsWith('STOPPED stop_probe=pass'), true);
assert.ok(voidStop.includes('remove=missing listener_id=missing'));
assert.equal(voidRemoveCalls, 1);

// Controlled native method experiment is research-only and shape-bounded.
const controlCalls = [];
const controlService = {{
  addKernelLoginListener(candidate) {{ listener = candidate; return undefined; }},
  removeKernelLoginListener() {{ return undefined; }},
  getQRCodePicture() {{ return false; }},
  getMsfStatus() {{ controlCalls.push('status'); return 0; }},
  connect() {{ controlCalls.push('connect'); return true; }},
  cancel() {{ controlCalls.push('cancel'); return undefined; }}
}};
const controlClass = function FakeControlLogin() {{}};
controlClass.get = () => controlService;
const sessionCalls = [];
const deviceInfo = {{guid:'PRIVATE_GUID', buildVer:'', localId:0, devName:'PRIVATE_DEVICE',
  devType:'', vendorName:'', osVer:'', vendorOsName:'', setMute:false, vendorType:0}};
const wrapperSession = {{
  offLineSync(value) {{ sessionCalls.push(['sync', value]); return value; }},
  offLine(arg) {{ sessionCalls.push(['offline', !!arg && arg.deviceInfo === deviceInfo]); return Promise.resolve(); }},
  onLine(arg) {{
    sessionCalls.push(['online', !!arg && arg.userTrigger === true && arg.deviceInfo === deviceInfo &&
      arg.onLineBusinessInfo !== null && typeof arg.onLineBusinessInfo === 'object']);
    return Promise.resolve();
  }}
}};
const controlContext = vm.createContext({{
  Buffer,
  process: {{_linkedBinding: () => ({{
    NodeIKernelLoginService: controlClass,
    NodeIQQNTWrapperSession: {{getNTWrapperSession(id) {{ assert.equal(id, 'nt_1'); return wrapperSession; }}}},
    NodeIQQNTWrapperEngine: {{get() {{ return {{getDeviceInfo() {{ return deviceInfo; }}}}; }}}}
  }})}},
}});
const controlRun = (action, extra) => vm.runInContext('(' + observer + ')(' + JSON.stringify(Object.assign({{action}}, extra || {{}})) + ')', controlContext);
assert.equal(controlRun('start', {{mode:'probe'}}), 'ARMED mode=probe listener=missing');
const connected = JSON.parse(controlRun('control', {{op:'connect'}}));
assert.equal(connected.op, 'connect');
assert.equal(connected.before.value, 0);
assert.equal(connected.value.value, true);
assert.equal(connected.after.value, 0);
assert.deepEqual(controlCalls, ['status', 'connect', 'status']);
const cancelled = JSON.parse(controlRun('control', {{op:'cancel'}}));
assert.equal(cancelled.value.type, 'missing');
const syncOn = JSON.parse(controlRun('control', {{op:'session-offline-sync-true'}}));
assert.equal(syncOn.value.value, true);
const syncOff = JSON.parse(controlRun('control', {{op:'session-offline-sync-false'}}));
assert.equal(syncOff.value.value, false);
const offline = JSON.parse(controlRun('control', {{op:'session-offline'}}));
assert.equal(offline.value.type, 'promise');
const online = JSON.parse(controlRun('control', {{op:'session-online'}}));
assert.equal(online.value.type, 'promise');
assert.deepEqual(sessionCalls, [['sync', true], ['sync', false], ['offline', true], ['online', true]]);
assert.equal(JSON.stringify([syncOn, syncOff, offline, online]).includes('PRIVATE'), false);
assert.equal(controlRun('stop').startsWith('STOPPED stop_probe=pass'), true);
console.log('LOGIN_OBSERVER_OK');
"#,
        js = js,
        PNG = serde_json::to_string(PNG_B64).unwrap()
    );
    let output = node_stdin(&fixture);
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("LOGIN_OBSERVER_OK"));
}
