import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import vm from 'node:vm';
import crypto from 'node:crypto';
import { EventEmitter } from 'node:events';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const AGENT_SOURCE = fs.readFileSync(path.join(ROOT, 'scripts/linux-login/login-agent.js'), 'utf8');
const OBSERVER_PATH = path.join(ROOT, 'crates/caligo-bridge/src/login_observer.js');
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQVDL+DwACFAFmBODefwAAAABJRU5ErkJggg==';
const TOKEN = 'b'.repeat(64);
const ACCOUNT = '1694717255';

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(predicate, page = 'condition') {
  const deadline = Date.now() + 4000;
  while (Date.now() < deadline) {
    const value = predicate();
    if (value) return value;
    await sleep(10);
  }
  throw new Error('timed out waiting for ' + page);
}

function sha256(bytes) {
  return crypto.createHash('sha256').update(bytes).digest('hex');
}

function makeQqFixture(temp, tamperRel = null) {
  const root = path.join(temp, 'qq-root');
  const manifestPath = path.join(temp, 'linux-qq-manifest.json');
  const roles = {
    'qq': 'launcher',
    'resources/app/wrapper.node': 'session-shell-wrapper',
    'resources/app/major.node': 'business-js-native',
    'resources/app/application.asar': 'app-bundle',
  };
  const modules = [];
  for (const [rel, role] of Object.entries(roles)) {
    const bytes = Buffer.from('synthetic-' + rel);
    const full = path.join(root, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, bytes);
    modules.push({ role, path: rel, sha256: sha256(bytes), size_bytes: bytes.length, hash_checked: true });
  }
  if (tamperRel) {
    const target = path.join(root, tamperRel);
    const size = fs.statSync(target).size;
    fs.writeFileSync(target, Buffer.alloc(size, 0x58));
  }
  const manifest = {
    schema_version: 1,
    baseline_id: 'qq-linux-3.2.36-55723',
    platform: 'linux-x64',
    qq: {
      package_version: '3.2.36-55723',
      deb_name: 'QQ_3.2.36_261216_amd64_01.deb',
      deb_sha256: 'a'.repeat(64),
      root: '/opt/QQ',
    },
    modules,
    policy: {
      on_mismatch: 'reject_before_native_call',
      auto_multi_version: false,
      recognition: 'exact-file-sha256',
    },
  };
  fs.writeFileSync(manifestPath, JSON.stringify(manifest));
  return { root, manifestPath };
}

function runAgent({ temp, tokenPath, markerDir, wrapperPath, env, binding, requireWrapperCount, fsModule = fs, originalFsModule = fs }) {
  const sockets = [];
  const logs = [];
  class FakeSocket extends EventEmitter {
    constructor() {
      super();
      this.destroyed = false;
      this.written = [];
    }
    setEncoding() { return this; }
    write(chunk) {
      const line = String(chunk);
      this.written.push(line);
      const message = JSON.parse(line.trim());
      if (message.type === 'hello') {
        setImmediate(() => this.emit('data', JSON.stringify({ type: 'configure', account: ACCOUNT }) + '\n'));
      }
      return true;
    }
    destroy() {
      if (this.destroyed) return;
      this.destroyed = true;
      setImmediate(() => this.emit('close'));
    }
    end() { this.destroy(); }
    messages() { return this.written.map((line) => JSON.parse(line.trim())); }
    lastMessage(type) {
      const rows = this.messages().filter((message) => message.type === type);
      return rows.length ? rows[rows.length - 1] : null;
    }
  }
  const net = {
    createConnection() {
      const socket = new FakeSocket();
      sockets.push(socket);
      setImmediate(() => socket.emit('connect'));
      return socket;
    },
  };
  const customRequire = (id) => {
    if (id === 'fs') return fsModule;
    if (id === 'original-fs') return originalFsModule;
    if (id === 'net') return net;
    if (id === 'path') return path;
    if (id === 'crypto') return crypto;
    if (id === wrapperPath || id.endsWith('wrapper.node')) {
      if (requireWrapperCount) requireWrapperCount.count += 1;
      throw new Error('wrapper require must not run');
    }
    throw new Error('unexpected require ' + id);
  };
  const fakeProcess = {
    pid: 4243,
    env,
    versions: process.versions,
    _linkedBinding: binding,
    stderr: { write: (chunk) => { logs.push(String(chunk)); } },
    on() {},
  };
  const sandbox = {
    require: customRequire,
    process: fakeProcess,
    Buffer,
    console,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    setImmediate,
    clearImmediate,
    Promise,
    Map,
    Set,
    Date,
    JSON,
    Math,
    Proxy,
    Reflect,
    Error,
  };
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(AGENT_SOURCE, sandbox, { filename: 'login-agent.js' });
  return { sockets, logs };
}

test('linux login agent rejects tampered build before any native call', async () => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'caligo-agent-reject-'));
  const requireWrapperCount = { count: 0 };
  try {
    const tokenPath = path.join(temp, 'agent.token');
    fs.writeFileSync(tokenPath, TOKEN);
    const markerDir = path.join(temp, 'run');
    const wrapperPath = path.join(temp, 'wrapper.node');
    const qq = makeQqFixture(temp, 'resources/app/wrapper.node');
    let bindingCalls = 0;
    const binding = () => {
      bindingCalls += 1;
      throw new Error('native binding must not be called');
    };
    const { sockets, logs } = runAgent({
      temp,
      tokenPath,
      markerDir,
      wrapperPath,
      env: {
        CALIGO_AGENT_SOCKET: path.join(temp, 'login.sock'),
        CALIGO_AGENT_TOKEN_FILE: tokenPath,
        CALIGO_LOGIN_OBSERVER_JS: OBSERVER_PATH,
        CALIGO_AGENT_MARKER_DIR: markerDir,
        CALIGO_QQ_WRAPPER_PATH: wrapperPath,
        CALIGO_QQ_ROOT: qq.root,
        CALIGO_QQ_MANIFEST: qq.manifestPath,
      },
      binding,
      requireWrapperCount,
    });
    await waitFor(() => fs.existsSync(path.join(markerDir, 'agent-loaded')), 'agent marker');
    const socket = await waitFor(() => sockets[0], 'socket connect');
    const hello = await waitFor(() => socket.lastMessage('hello'), 'hello');
    assert.equal(hello.admission.ok, false);
    assert.equal(hello.admission.baseline_id, 'qq-linux-3.2.36-55723');
    assert.equal(hello.admission.reason, 'module_hash_mismatch');
    assert.equal(hello.admission.files_checked, 4);
    assert.deepEqual(hello.admission.mismatch_roles, ['session-shell-wrapper']);

    const failed = await waitFor(() => {
      const message = socket.lastMessage('state');
      return message && message.phase === 'failed' && message.detail === 'admission_rejected' ? message : null;
    }, 'admission_rejected state');
    assert.equal(failed.qr_png_base64, null);

    for (const [id, op] of [[1, 'refresh'], [2, 'verify'], [3, 'rebind']]) {
      socket.emit('data', JSON.stringify({ type: 'command', id, op }) + '\n');
      const result = await waitFor(() => {
        return socket.messages().find((message) => message.type === 'command_result' && message.id === id);
      }, 'command ' + op);
      assert.equal(result.ok, false);
      assert.equal(result.reason, 'admission_rejected');
    }
    assert.equal(bindingCalls, 0);
    assert.equal(requireWrapperCount.count, 0);
    const logText = logs.join('');
    assert.match(logText, /admission-rejected roles=session-shell-wrapper/);
    assert.equal(logText.includes(TOKEN), false);
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
});

test('linux login agent rejects missing manifest before any native call', async () => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'caligo-agent-manifest-missing-'));
  try {
    const tokenPath = path.join(temp, 'agent.token');
    fs.writeFileSync(tokenPath, TOKEN);
    const markerDir = path.join(temp, 'run');
    const wrapperPath = path.join(temp, 'wrapper.node');
    const qq = makeQqFixture(temp);
    let bindingCalls = 0;
    const { sockets, logs } = runAgent({
      temp,
      tokenPath,
      markerDir,
      wrapperPath,
      env: {
        CALIGO_AGENT_SOCKET: path.join(temp, 'login.sock'),
        CALIGO_AGENT_TOKEN_FILE: tokenPath,
        CALIGO_LOGIN_OBSERVER_JS: OBSERVER_PATH,
        CALIGO_AGENT_MARKER_DIR: markerDir,
        CALIGO_QQ_WRAPPER_PATH: wrapperPath,
        CALIGO_QQ_ROOT: qq.root,
        CALIGO_QQ_MANIFEST: path.join(temp, 'missing-manifest.json'),
      },
      binding: () => { bindingCalls += 1; throw new Error('must not bind'); },
      requireWrapperCount: null,
    });
    await waitFor(() => fs.existsSync(path.join(markerDir, 'agent-loaded')), 'agent marker');
    const socket = await waitFor(() => sockets[0], 'socket connect');
    const hello = await waitFor(() => socket.lastMessage('hello'), 'hello');
    assert.equal(hello.admission.ok, false);
    assert.equal(hello.admission.baseline_id, 'unknown');
    assert.equal(hello.admission.reason, 'manifest_missing');
    assert.equal(hello.admission.files_checked, 0);
    await waitFor(() => {
      const message = socket.lastMessage('state');
      return message && message.phase === 'failed' && message.detail === 'admission_rejected' ? message : null;
    }, 'admission_rejected state');
    assert.equal(bindingCalls, 0);
    assert.equal(logs.join('').includes(TOKEN), false);
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
});

test('linux login agent hashes raw files despite Electron asar and loader shim redirects', async () => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'caligo-agent-rawfs-'));
  try {
    const tokenPath = path.join(temp, 'agent.token');
    fs.writeFileSync(tokenPath, TOKEN);
    const markerDir = path.join(temp, 'run');
    const wrapperPath = path.join(temp, 'wrapper.node');
    const qq = makeQqFixture(temp);
    const patch = (electronAsar) => new Proxy(fs, {
      get(target, prop) {
        if (prop === 'lstatSync' && electronAsar) {
          return (p, ...args) => {
            if (String(p).endsWith('/resources/app/application.asar')) {
              return { isFile: () => false, isSymbolicLink: () => false, isDirectory: () => true, size: 0 };
            }
            return fs.lstatSync(p, ...args);
          };
        }
        if (prop === 'openSync') {
          return (p, ...args) => {
            const text = String(p);
            if (text.endsWith('/resources/app/package.json')) {
              throw Object.assign(new Error('simulated loader redirect'), { code: 'ENOENT' });
            }
            return fs.openSync(p, ...args);
          };
        }
        const value = target[prop];
        return typeof value === 'function' ? value.bind(target) : value;
      },
    });
    let bindingCalls = 0;
    const { sockets } = runAgent({
      temp,
      tokenPath,
      markerDir,
      wrapperPath,
      env: {
        CALIGO_AGENT_SOCKET: path.join(temp, 'login.sock'),
        CALIGO_AGENT_TOKEN_FILE: tokenPath,
        CALIGO_LOGIN_OBSERVER_JS: OBSERVER_PATH,
        CALIGO_AGENT_MARKER_DIR: markerDir,
        CALIGO_QQ_WRAPPER_PATH: wrapperPath,
        CALIGO_QQ_ROOT: qq.root,
        CALIGO_QQ_MANIFEST: qq.manifestPath,
      },
      binding: () => { bindingCalls += 1; throw new Error('must fail closed'); },
      requireWrapperCount: null,
      fsModule: patch(true),
      originalFsModule: patch(false),
    });
    await waitFor(() => fs.existsSync(path.join(markerDir, 'agent-loaded')), 'agent marker');
    const socket = await waitFor(() => sockets[0], 'socket connect');
    const hello = await waitFor(() => socket.lastMessage('hello'), 'hello');
    assert.equal(hello.admission.ok, true);
    assert.equal(hello.admission.reason, 'ok');
    assert.equal(hello.admission.files_checked, 4);
    assert.deepEqual(hello.admission.mismatch_roles, []);
    assert.ok(bindingCalls >= 1, 'admitted build may reach the native binding');
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
});

test('linux login agent drives observer state, commands and non-leaking IPC', async () => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'caligo-agent-test-'));
  try {
    const tokenPath = path.join(temp, 'agent.token');
    fs.writeFileSync(tokenPath, TOKEN);
    const markerDir = path.join(temp, 'run');
    const wrapperPath = path.join(temp, 'wrapper.node');
    const qq = makeQqFixture(temp);

    let listener = null;
    let qrRequests = 0;
    let removedArg = 'not-called';
    let profileListener = null;
    let profileListenerRemoved = false;
    const logs = [];
    const sockets = [];

    const service = {
      addKernelLoginListener(value) {
        listener = value;
        return undefined;
      },
      removeKernelLoginListener(value) {
        removedArg = value === undefined ? 'undefined' : String(value);
        return 'ok';
      },
      getQRCodePicture() {
        qrRequests += 1;
        listener.onQRCodeGetPicture({ pngBase64QrcodeData: 'data:image/png;base64,' + PNG });
        return true;
      },
      getLoginList() {
        return Promise.resolve({ LocalLoginInfoList: [{ uin: ACCOUNT, displayAccount: ACCOUNT }] });
      },
      getMachineGuid() {
        return Promise.resolve('synthetic-machine-guid');
      },
    };
    const binding = { NodeIKernelLoginService: { get: () => service } };
    const profile = {
      getSelfStatus() {
        return Promise.resolve({ result: 0 });
      },
      addKernelProfileListener(value) {
        profileListener = value;
        setImmediate(() => {
          if (profileListener) profileListener.onSelfStatusChanged({ uid: 'u_self', uin: ACCOUNT, status: 10 });
        });
        return undefined;
      },
      removeKernelProfileListener(value) {
        profileListenerRemoved = value === undefined;
        profileListener = null;
        return 'ok';
      },
      getCoreAndBaseInfo(store, keys) {
        const map = new Map();
        for (const key of keys) {
          map.set(key, {
            uid: key,
            uin: ACCOUNT,
            coreInfo: { uid: key, uin: ACCOUNT, nick: '测试昵称' },
          });
        }
        return Promise.resolve(map);
      },
    };
    const session = {
      getSessionId: () => 'nt_1',
      getProfileService: () => profile,
    };
    const wrapper = {
      NodeIQQNTWrapperSession: {
        getNTWrapperSession(id) {
          return id === 'nt_1' ? session : null;
        },
      },
    };

    class FakeSocket extends EventEmitter {
      constructor() {
        super();
        this.destroyed = false;
        this.written = [];
      }
      setEncoding() {
        return this;
      }
      write(chunk) {
        const line = String(chunk);
        this.written.push(line);
        const message = JSON.parse(line.trim());
        if (message.type === 'hello') {
          setImmediate(() => this.emit('data', JSON.stringify({ type: 'configure', account: ACCOUNT }) + '\n'));
        }
        return true;
      }
      destroy() {
        if (this.destroyed) return;
        this.destroyed = true;
        setImmediate(() => this.emit('close'));
      }
      end() {
        this.destroy();
      }
      emitServer(message) {
        this.emit('data', JSON.stringify(message) + '\n');
      }
      messages() {
        return this.written.map((line) => JSON.parse(line.trim()));
      }
      lastMessage(type) {
        const rows = this.messages().filter((message) => message.type === type);
        return rows.length ? rows[rows.length - 1] : null;
      }
    }

    const net = {
      createConnection() {
        const socket = new FakeSocket();
        sockets.push(socket);
        setImmediate(() => socket.emit('connect'));
        return socket;
      },
    };
    const customRequire = (id) => {
      if (id === 'fs') return fs;
      if (id === 'original-fs') return fs;
      if (id === 'net') return net;
      if (id === 'path') return path;
      if (id === 'crypto') return crypto;
      if (id === wrapperPath || id.endsWith('wrapper.node')) return wrapper;
      throw new Error('unexpected require ' + id);
    };
    const fakeProcess = {
      pid: 4242,
      env: {
        CALIGO_AGENT_SOCKET: path.join(temp, 'login.sock'),
        CALIGO_AGENT_TOKEN_FILE: tokenPath,
        CALIGO_LOGIN_OBSERVER_JS: OBSERVER_PATH,
        CALIGO_AGENT_MARKER_DIR: markerDir,
        CALIGO_QQ_WRAPPER_PATH: wrapperPath,
        CALIGO_QQ_ROOT: qq.root,
        CALIGO_QQ_MANIFEST: qq.manifestPath,
      },
      versions: process.versions,
      _linkedBinding: () => binding,
      stderr: { write: (chunk) => { logs.push(String(chunk)); } },
      on() {},
    };
    const sandbox = {
      require: customRequire,
      process: fakeProcess,
      Buffer,
      console,
      setTimeout,
      clearTimeout,
      setInterval,
      clearInterval,
      setImmediate,
      clearImmediate,
      Promise,
      Map,
      Set,
      Date,
      JSON,
      Math,
      Proxy,
      Reflect,
      Error,
    };
    sandbox.globalThis = sandbox;
    vm.createContext(sandbox);
    vm.runInContext(AGENT_SOURCE, sandbox, { filename: 'login-agent.js' });

    await waitFor(() => fs.existsSync(path.join(markerDir, 'agent-loaded')), 'agent marker');
    const socket = await waitFor(() => sockets[0], 'socket connect');
    const hello = await waitFor(() => socket.lastMessage('hello'), 'hello');
    assert.equal(hello.version, 1);
    assert.equal(hello.token, TOKEN);
    assert.equal(hello.pid, 4242);
    assert.equal(hello.qq_version, null);
    assert.equal(hello.admission.ok, true);
    assert.equal(hello.admission.baseline_id, 'qq-linux-3.2.36-55723');
    assert.equal(hello.admission.reason, 'ok');
    assert.equal(hello.admission.files_checked, 4);
    assert.deepEqual(hello.admission.mismatch_roles, []);

    const connecting = await waitFor(() => {
      const message = socket.lastMessage('state');
      return message && message.phase === 'connecting' ? message : null;
    }, 'connecting state');
    assert.equal(connecting.detail, null);
    assert.equal(connecting.qr_png_base64, null);
    assert.ok(connecting.epoch >= 1);
    assert.ok(connecting.revision >= 1);

    // Inventory is bounded (no identity/device raw values).
    const inventory = await waitFor(() => socket.lastMessage('inventory'), 'inventory');
    assert.equal(inventory.saved_login_count, 1);
    assert.equal(inventory.saved_login_matches_expected, true);
    assert.match(inventory.machine_guid_sha256, /^[0-9a-f]{64}$/);

    // Explicit refresh command calls getQRCodePicture once and returns QR in memory.
    socket.emitServer({ type: 'command', id: 10, op: 'refresh' });
    const refreshResult = await waitFor(() => {
      const result = socket.messages().find((message) => message.type === 'command_result' && message.id === 10);
      return result && result.ok === true ? result : null;
    }, 'refresh result');
    assert.equal(refreshResult.op, 'refresh');
    assert.equal(qrRequests, 1);
    const waiting = await waitFor(() => {
      const message = socket.lastMessage('state');
      return message && message.phase === 'waiting_qr' ? message : null;
    }, 'waiting_qr state');
    assert.equal(waiting.qr_png_base64, PNG);

    socket.emitServer({ type: 'command', id: 11, op: 'verify' });
    const verifyResult = await waitFor(() => {
      const result = socket.messages().find((message) => message.type === 'command_result' && message.id === 11);
      return result && result.ok === true ? result : null;
    }, 'verify result');
    assert.equal(verifyResult.status, 'verified');
    assert.equal(verifyResult.nickname, '测试昵称');
    assert.equal(profileListenerRemoved, true);

    // Scanned keeps the QR; mismatched login never confirms and clears the QR.
    listener.onQRCodeSessionUserScaned();
    const scanned = await waitFor(() => {
      const message = socket.lastMessage('state');
      return message && message.phase === 'scanned' ? message : null;
    }, 'scanned state');
    assert.equal(scanned.qr_png_base64, PNG);
    listener.onQRCodeLoginSucceed({ uin: '10002', uid: 'u_other', nickName: 'PRIVATE_NICK' });
    const mismatch = await waitFor(() => {
      const message = socket.lastMessage('state');
      return message && message.phase === 'failed' && message.detail === 'account_mismatch' ? message : null;
    }, 'mismatch state');
    assert.equal(mismatch.qr_png_base64, null);
    assert.equal(socket.messages().some((message) => message.phase === 'confirmed'), false);

    // Matching login confirms; rebind requests one fresh QR and a new epoch.
    listener.onQRCodeGetPicture({ pngBase64QrcodeData: PNG });
    await waitFor(() => socket.lastMessage('state')?.phase === 'waiting_qr', 'new waiting_qr');
    listener.onQRCodeLoginSucceed({ uin: ACCOUNT, uid: 'u_self', nickName: '测试昵称' });
    const confirmed = await waitFor(() => {
      const message = socket.lastMessage('state');
      return message && message.phase === 'confirmed' ? message : null;
    }, 'confirmed state');
    assert.equal(confirmed.qr_png_base64, null);
    const epochBeforeRebind = confirmed.epoch;

    socket.emitServer({ type: 'command', id: 12, op: 'rebind' });
    const rebindResult = await waitFor(() => {
      const result = socket.messages().find((message) => message.type === 'command_result' && message.id === 12);
      return result && result.ok === true ? result : null;
    }, 'rebind result');
    assert.ok(rebindResult.epoch > epochBeforeRebind);
    await waitFor(() => {
      const message = socket.lastMessage('state');
      return message && message.epoch === rebindResult.epoch ? message : null;
    }, 'new epoch state');
    assert.equal(qrRequests, 2);

    // Stop removes the native listener with the exact returned registration value.
    socket.emitServer({ type: 'command', id: 13, op: 'stop' });
    const stopResult = await waitFor(() => {
      const result = socket.messages().find((message) => message.type === 'command_result' && message.id === 13);
      return result && result.ok === true ? result : null;
    }, 'stop result');
    assert.equal(stopResult.ok, true);
    assert.equal(removedArg, 'undefined');

    // Logs and IPC lines never carry the QR payload or runtime token.
    const logText = logs.join('');
    for (const secret of [PNG, TOKEN, '测试昵称', 'u_self']) {
      assert.equal(logText.includes(secret), false, 'log leaked ' + secret);
    }
    for (const message of socket.messages()) {
      if (message.type === 'hello') continue;
      assert.equal(JSON.stringify(message).includes(TOKEN), false);
    }
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
});
