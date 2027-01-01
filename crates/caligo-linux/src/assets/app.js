// Caligo Linux P2 login console. Credentials, account state and QR stay in
// page memory only; no browser storage, external resources or HTML strings.

const state = {
  token: '',
  account: '',
  connectionId: '',
  login: null,
  agent: null,
  server: null,
  pollTimer: null,
  polling: false,
  busy: '',
  message: '',
  verifyKey: '',
  verifyAttempts: 0,
  nextVerifyAt: 0,
  verifyBusy: false,
  qrSource: '',
};

const $ = (id) => document.getElementById(id);

const phaseMeta = {
  connecting: { label: '连接中', tone: 'info', note: '正在连接 QQ 登录服务' },
  waiting_qr: { label: '等待二维码', tone: 'info', note: '请使用手机 QQ 扫描二维码' },
  scanned: { label: '已扫描', tone: 'info', note: '请在手机上确认登录' },
  confirmed: { label: '已确认', tone: 'success', note: '账号核对已通过并绑定' },
  expired: { label: '已过期', tone: 'warning', note: '二维码已过期，请显式刷新' },
  failed: { label: '失败', tone: 'danger', note: '登录失败或被拒绝，未绑定' },
  offline: { label: '离线', tone: 'warning', note: '登录服务离线，需要重新登录' },
};

const detailLabels = {
  connected: '登录服务已连接',
  disconnected: '登录服务已断开',
  qr_expired: '二维码已过期',
  qr_session_failed: '二维码会话失败',
  login_failed: '登录失败',
  account_mismatch: '登录账号与配置账号不一致，未绑定',
  invalid_qr_picture: '二维码数据无效',
  invalid_identity: '登录身份无效',
  logout: '已退出登录',
  listener_unavailable: '原生登录监听不可用',
};

function setText(el, text) {
  if (el) el.textContent = text;
}

function formatClock(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  const date = new Date(ms);
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleTimeString('zh-CN', { hour12: false });
}

function formatUptime(ms) {
  if (!Number.isFinite(ms) || ms < 0) return '—';
  const total = Math.floor(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  return h > 0 ? `${h} 小时 ${m} 分` : (m > 0 ? `${m} 分 ${s} 秒` : `${s} 秒`);
}

async function api(method, path, body) {
  const headers = { Authorization: 'Bearer ' + state.token };
  const init = { method, headers, cache: 'no-store' };
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(body);
  }
  const response = await fetch(path, init);
  let payload = null;
  try {
    payload = await response.json();
  } catch (_) {
    payload = null;
  }
  if (!response.ok) {
    const message = payload && typeof payload.error === 'string' ? payload.error : '请求失败（' + response.status + '）';
    const error = new Error(message);
    error.status = response.status;
    throw error;
  }
  return payload;
}

function setMessage(text) {
  state.message = text;
  setText($('action-message'), text);
}

function clearQr() {
  state.qrSource = '';
  const img = $('qr-image');
  if (img) img.removeAttribute('src');
  const frame = $('qr-frame');
  if (frame) frame.hidden = true;
}

function lock(reason) {
  state.token = '';
  state.account = '';
  state.connectionId = '';
  state.login = null;
  state.agent = null;
  state.server = null;
  state.qrSource = '';
  state.verifyKey = '';
  state.verifyAttempts = 0;
  state.nextVerifyAt = 0;
  state.verifyBusy = false;
  if (state.pollTimer) {
    clearInterval(state.pollTimer);
    state.pollTimer = null;
  }
  clearQr();
  const shell = $('shell');
  if (shell) shell.hidden = true;
  const auth = $('auth-view');
  if (auth) auth.hidden = false;
  const input = $('token-input');
  if (input) input.value = '';
  setText($('auth-error'), reason || '');
}

function renderLogin() {
  const login = state.login;
  const agent = state.agent || {};
  const meta = login ? (phaseMeta[login.phase] || { label: login.phase || '未知', tone: '', note: '' }) : { label: '等待登录 agent', tone: '', note: '' };
  const badge = $('phase-badge');
  if (badge) {
    badge.textContent = login && login.need_relogin ? '需要重新登录 · ' + meta.label : meta.label;
    badge.className = 'badge' + (meta.tone ? ' tone-' + meta.tone : '');
  }
  setText($('phase-label'), login ? meta.label : '尚未收到登录状态');
  let detailText = '';
  if (login) {
    if (login.detail) detailText = detailLabels[login.detail] || login.detail;
    else if (login.phase === 'confirmed' && login.bound) detailText = '登录成功，账号核对通过并已绑定';
    else detailText = meta.note;
  } else if (!agent.connected) {
    detailText = '等待容器内 QQ 登录 agent 连接';
  }
  setText($('detail-label'), detailText || '—');
  if (login) {
    setText($('revision-label'), '#' + login.revision + ' · ' + formatClock(login.observed_unix_ms));
    setText($('bound-label'), login.bound ? '已绑定配置账号 ' + state.account : '未绑定');
    let verifyText = '未核验';
    if (login.verified) verifyText = login.verified_nickname ? '已核验 · ' + login.verified_nickname : '已核验';
    else if (login.verification_detail) verifyText = detailLabels[login.verification_detail] || ({
      verified: '已核验',
      revoked: '已撤销（需要重新登录）',
      rebind_required: '需要重新登录',
      login_info_unavailable: 'LoginInfo 核验当前不可用',
      agent_timeout: '核验超时',
      nickname_invalid: '昵称无效',
      account_mismatch: '账号不匹配',
      invalid_identity: '身份无效',
    }[login.verification_detail] || login.verification_detail);
    if (login.verify_in_flight) verifyText = '核验中…';
    setText($('verified-label'), verifyText);
  } else {
    setText($('revision-label'), '—');
    setText($('bound-label'), '—');
    setText($('verified-label'), '—');
  }
  if (agent.connected) {
    const parts = [];
    if (agent.pid) parts.push('PID ' + agent.pid);
    if (agent.qq_version) parts.push('QQ ' + agent.qq_version);
    parts.push(agent.machine_guid_sha256 ? '设备摘要 ' + agent.machine_guid_sha256.slice(0, 12) + '…' : '设备摘要未上报');
    setText($('agent-label'), '已连接 · ' + parts.join(' · '));
  } else {
    setText($('agent-label'), '未连接');
  }
  if (agent.saved_login) {
    const saved = agent.saved_login;
    const matchText = saved.matches_expected ? '包含配置账号' : '不含配置账号';
    let text = '发现 ' + saved.count + ' 项历史记录（' + matchText + '）';
    if (saved.count > 0 && login && login.phase !== 'confirmed') text += ' · 仍需重新扫码登录';
    setText($('inventory-label'), text);
  } else {
    setText($('inventory-label'), '尚未读取');
  }

  const hasQr = Boolean(login && login.qr_png_base64);
  const frame = $('qr-frame');
  const img = $('qr-image');
  if (hasQr) {
    if (state.qrSource !== login.qr_png_base64) {
      state.qrSource = login.qr_png_base64;
      img.src = 'data:image/png;base64,' + state.qrSource;
    }
    frame.hidden = false;
    setText($('qr-hint'), meta.note + ' · 二维码在内存中短期有效，过期/确认/断开会立即清除。');
  } else {
    clearQr();
    setText($('qr-hint'), login ? meta.note : '等待容器内 QQ 登录 agent 连接；二维码仅在内存中短期保留。');
  }

  const canRefresh = Boolean(agent.connected && login && login.phase !== 'confirmed' && !hasQr && !login.refresh_in_flight);
  $('refresh-button').hidden = !canRefresh;
  $('refresh-button').disabled = state.busy !== '';
  const canVerify = Boolean(agent.connected && login && login.phase === 'confirmed' && login.bound);
  $('verify-button').hidden = !canVerify;
  $('verify-button').disabled = state.busy !== '' || state.verifyBusy;
  const canRebind = Boolean(agent.connected && login && (login.phase !== 'waiting_qr' && login.phase !== 'scanned' || login.verified || login.bound || login.phase === 'confirmed'));
  $('rebind-button').hidden = !canRebind;
  $('rebind-button').disabled = state.busy !== '';
  if (state.server) {
    setText($('server-version'), (state.server.name || 'Caligo') + ' ' + (state.server.version || ''));
    setText($('server-uptime'), formatUptime(state.server.uptime_ms));
    setText($('server-loopback'), state.server.loopback_only ? '是（管理 HTTP 仅回环）' : '否');
  }
}

async function verifyNow(automatic) {
  if (state.verifyBusy) return;
  state.verifyBusy = true;
  if (!automatic) setMessage('正在核验 LoginInfo…');
  try {
    await api('POST', '/v1/accounts/' + state.account + '/verify-login', {});
    setMessage('QQ 登录已核验');
  } catch (error) {
    if (!automatic) setMessage(error.message);
    else if (state.verifyAttempts >= 3) setMessage('LoginInfo 核验未通过：' + error.message);
  } finally {
    state.verifyBusy = false;
    await poll();
  }
}

function maybeAutoVerify() {
  const login = state.login;
  if (!login || login.phase !== 'confirmed' || !login.bound || login.verified) return;
  const key = state.connectionId + ':' + login.revision;
  if (key !== state.verifyKey) {
    state.verifyKey = key;
    state.verifyAttempts = 0;
    state.nextVerifyAt = 0;
  }
  if (login.verification_detail === 'login_info_unavailable') return;
  if (state.verifyAttempts >= 3 || Date.now() < state.nextVerifyAt || state.verifyBusy) return;
  state.verifyAttempts += 1;
  state.nextVerifyAt = Date.now() + 1200;
  void verifyNow(true);
}

 async function poll() {
  if (!state.token || !state.account || state.polling) return;
  state.polling = true;
  try {
    const full = await api('GET', '/v1/accounts/' + state.account + '/login');
    state.connectionId = full.connection_id || '';
    state.login = full.login;
    state.agent = full.agent;
    const overview = await api('GET', '/v1/overview');
    state.server = overview.server;
    renderLogin();
    maybeAutoVerify();
  } catch (error) {
    if (error && error.status === 401) {
      lock('管理凭据无效或已过期，请重新输入。');
      return;
    }
    setMessage(error && error.message ? error.message : '状态刷新失败');
  } finally {
    state.polling = false;
  }
}

async function refreshQr() {
  if (state.busy) return;
  state.busy = 'refresh';
  $('refresh-button').disabled = true;
  try {
    await api('POST', '/v1/accounts/' + state.account + '/login-refresh', {});
    setMessage('已请求刷新二维码');
  } catch (error) {
    setMessage(error.message);
  } finally {
    state.busy = '';
    await poll();
  }
}

async function rebind() {
  if (state.busy) return;
  if (!window.confirm('解除当前绑定并请求官方登录服务生成新二维码？')) return;
  state.busy = 'rebind';
  $('rebind-button').disabled = true;
  try {
    await api('POST', '/v1/accounts/' + state.account + '/rebind', {});
    setMessage('已解除绑定并请求重新登录');
    state.verifyKey = '';
    state.verifyAttempts = 0;
    state.nextVerifyAt = 0;
  } catch (error) {
    setMessage(error.message);
  } finally {
    state.busy = '';
    await poll();
  }
}

async function shutdownManager() {
  if (!window.confirm('关闭管理器？容器随后会停止 QQ 进程。')) return;
  $('shutdown-button').disabled = true;
  try {
    await api('POST', '/v1/shutdown', {});
    lock();
    setText($('shutdown-message'), '');
    setText($('auth-error'), '管理器正在关闭。');
    setMessage('');
  } catch (error) {
    $('shutdown-button').disabled = false;
    setText($('shutdown-message'), error.message);
  }
}

async function unlock() {
  const input = $('token-input');
  const token = input ? input.value.trim() : '';
  if (input) input.value = '';
  if (!/^[0-9a-fA-F]{64}$/.test(token)) {
    setText($('auth-error'), '请输入 64 位十六进制管理凭据。');
    return;
  }
  state.token = token;
  try {
    const overview = await api('GET', '/v1/overview');
    const account = overview && overview.accounts && overview.accounts[0] && overview.accounts[0].account;
    if (!account) throw new Error('账号配置缺失');
    state.account = account;
    state.server = overview.server;
    setText($('account-label'), 'QQ ' + account);
    $('auth-view').hidden = true;
    $('shell').hidden = false;
    setText($('auth-error'), '');
    await poll();
    if (state.pollTimer) clearInterval(state.pollTimer);
    state.pollTimer = setInterval(() => {
      if (!document.hidden) void poll();
    }, 2000);
  } catch (error) {
    state.token = '';
    state.account = '';
    setText($('auth-error'), error && error.message ? error.message : '解锁失败');
  }
}

$('auth-form').addEventListener('submit', (event) => {
  event.preventDefault();
  void unlock();
});
$('lock-button').addEventListener('click', () => lock(''));
$('refresh-button').addEventListener('click', () => void refreshQr());
$('verify-button').addEventListener('click', () => void verifyNow(false));
$('rebind-button').addEventListener('click', () => void rebind());
$('shutdown-button').addEventListener('click', () => void shutdownManager());
