import { api, setToken, hasToken, setUnauthorizedHandler } from './api.js';
import { createStore } from './store.js';
import { h, setText, formatClock, formatUptime, createToaster, createDialog } from './ui.js';
import { createOverviewView } from './views/overview.js';
import { createAccountsView } from './views/accounts.js';
import { createMessagesView } from './views/messages.js';
import { createCapabilitiesView } from './views/capabilities.js';
import { createSettingsView } from './views/settings.js';
import { createSystemView } from './views/system.js';

const byId = (id) => document.getElementById(id);
const root = byId('view-root');
const authView = byId('auth-view');
const shell = byId('shell');
const sidebar = byId('sidebar');
const sidebarBackdrop = byId('sidebar-backdrop');
const menuButton = byId('menu-button');
const credentialInput = byId('credential');
const connectButton = byId('connect');
const authMessage = byId('auth-message');
const dialogHost = byId('dialog-host');

const prefersLight = window.matchMedia?.('(prefers-color-scheme: light)').matches;
const session = {
  selectedAccount: '',
  messageAccount: '',
  settingsTab: 'form',
  theme: prefersLight ? 'light' : 'dark',
  route: { name: 'overview', account: '' },
  routeSubtitle: '账号状态、登录核验与最近消息',
  view: null,
};
document.documentElement.dataset.theme = session.theme;

const store = createStore({
  overview: null,
  connected: false,
  lastUpdated: 0,
  pollError: '',
});
const toast = createToaster(byId('toast-host'));
const confirm = createDialog(dialogHost);

let refreshPromise = null;
let pollTimer = null;
let routeListenerAttached = false;

const routeMeta = {
  overview: ['运行总览', '账号状态、登录核验与最近消息'],
  accounts: ['账号与登录', '启动托管、查看二维码并核验 QQ 登录'],
  messages: ['消息记录', '按会话、类型与关键词检索持久账本'],
  capabilities: ['能力与调试', '声明动作、参数模板与受控动作执行'],
  settings: ['配置管理', '结构化编辑账号配置并原子保存回读'],
  system: ['系统信息', '版本、安全边界与管理 API 说明'],
};

const views = {
  overview: createOverviewView,
  accounts: createAccountsView,
  messages: createMessagesView,
  capabilities: createCapabilitiesView,
  settings: createSettingsView,
  system: createSystemView,
};

const ctx = {
  api,
  store,
  session,
  toast,
  confirm,
  refresh,
  navigate,
  setTitle,
  setAccountRoute,
  openMessages,
  lock: lockPage,
  shutdown: shutdownManager,
  theme: () => session.theme,
};

function setTitle(title, subtitle) {
  setText(byId('top-title'), title);
  session.routeSubtitle = subtitle || '';
  updateShell(store.get());
}

function setAccountRoute(account) {
  session.selectedAccount = account;
  const hash = '#/accounts/' + encodeURIComponent(account);
  if (location.hash !== hash) history.replaceState(null, '', hash);
  setTitle('QQ ' + account, '账号详情、登录状态与最近消息');
}

function openMessages(account) {
  if (account) session.messageAccount = account;
  navigate('#/messages');
}

function navigate(hash) {
  if (location.hash === hash) activateRoute();
  else location.hash = hash;
}

function parseRoute() {
  const path = (location.hash || '#/overview').replace(/^#\/?/, '');
  const parts = path.split('/').filter(Boolean).map((part) => {
    try { return decodeURIComponent(part); } catch { return part; }
  });
  switch (parts[0]) {
    case 'accounts': return { name: 'accounts', account: parts[1] || '' };
    case 'messages': return { name: 'messages', account: '' };
    case 'capabilities': return { name: 'capabilities', account: '' };
    case 'settings': return { name: 'settings', account: '' };
    case 'system': return { name: 'system', account: '' };
    default: return { name: 'overview', account: '' };
  }
}

async function doRefresh({ quiet = false } = {}) {
  if (!hasToken()) return null;
  try {
    const overview = await api.overview();
    store.set({ overview, connected: true, lastUpdated: Date.now(), pollError: '' });
    return overview;
  } catch (error) {
    if (!hasToken()) return null;
    if (error.status === 401) return null;
    store.set({ connected: false, pollError: error.message || '刷新失败' });
    if (!quiet) throw error;
    return null;
  }
}

async function refresh(options = {}) {
  if (!hasToken()) return null;
  if (refreshPromise) return refreshPromise;
  refreshPromise = doRefresh(options);
  try {
    return await refreshPromise;
  } finally {
    refreshPromise = null;
  }
}

function startPolling() {
  stopPolling();
  pollTimer = setInterval(() => {
    if (!document.hidden && hasToken()) void refresh({ quiet: true });
  }, 2000);
}

function stopPolling() {
  if (pollTimer !== null) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
}

function showAuthMessage(message, tone = 'error') {
  if (!message) {
    authMessage.hidden = true;
    authMessage.textContent = '';
    authMessage.className = 'form-message';
    return;
  }
  authMessage.hidden = false;
  authMessage.textContent = message;
  authMessage.className = 'form-message' + (tone === 'error' ? '' : ' ' + tone);
}

function setSidebar(open) {
  sidebar.classList.toggle('open', open);
  sidebarBackdrop.hidden = !open;
  menuButton.setAttribute('aria-expanded', String(open));
}

function updateShell(state) {
  const overview = state.overview;
  const server = overview?.server;
  const summary = overview?.summary;
  setText(byId('auth-origin'), location.host);
  if (state.connected && overview) {
    setText(byId('side-state'), '管理器在线');
    byId('side-dot').className = 'status-dot tone-success';
    const extra = Math.max(0, Date.now() - state.lastUpdated);
    const uptime = server ? formatUptime(server.uptime_ms + extra) : '—';
    const running = summary ? ' · ' + summary.running + ' 个账号运行中' : '';
    setText(byId('side-uptime'), '持续运行 ' + uptime + running);
    byId('top-status').className = 'status-pill tone-success';
    const dot = byId('top-status').querySelector('.status-dot');
    if (dot) dot.className = 'status-dot tone-success';
    setText(byId('top-status-text'), '实时刷新中');
    byId('top-status').title = '页面每 2 秒读取一次本机管理器状态';
    setText(byId('top-subtitle'), session.routeSubtitle + ' · 更新于 ' + formatClock(state.lastUpdated));
  } else if (overview) {
    setText(byId('side-state'), '刷新失败');
    byId('side-dot').className = 'status-dot tone-danger';
    setText(byId('side-uptime'), state.pollError || '将自动重试');
    byId('top-status').className = 'status-pill tone-danger';
    const dot = byId('top-status').querySelector('.status-dot');
    if (dot) dot.className = 'status-dot tone-danger';
    setText(byId('top-status-text'), '刷新失败');
    byId('top-status').title = state.pollError || '刷新失败';
    setText(byId('top-subtitle'), session.routeSubtitle + ' · 更新于 ' + formatClock(state.lastUpdated));
  } else {
    setText(byId('side-state'), '正在连接');
    byId('side-dot').className = 'status-dot';
    setText(byId('side-uptime'), '等待管理器状态');
    byId('top-status').className = 'status-pill';
    setText(byId('top-status-text'), '连接中');
    setText(byId('top-subtitle'), '正在读取管理器状态');
  }
  byId('theme-button').textContent = session.theme === 'dark' ? '浅色主题' : '深色主题';
}

function activateRoute() {
  if (!hasToken() || shell.hidden) return;
  const route = parseRoute();
  if (session.view?.destroy) session.view.destroy();
  session.route = route;
  if (route.name === 'accounts' && route.account) session.selectedAccount = route.account;
  const activeNav = route.name;
  document.querySelectorAll('.nav-link').forEach((link) => {
    if (link.dataset.route === activeNav) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  });
  const meta = routeMeta[route.name] || routeMeta.overview;
  if (route.name === 'accounts' && session.selectedAccount) {
    setTitle('QQ ' + session.selectedAccount, '账号详情、登录状态与最近消息');
  } else {
    setTitle(meta[0], meta[1]);
  }
  root.replaceChildren();
  const view = views[route.name](ctx, route);
  session.view = view;
  root.appendChild(view.el);
  view.update(store.get());
  setSidebar(false);
  window.scrollTo({ top: 0, behavior: 'auto' });
}

function enterApp() {
  authView.hidden = true;
  shell.hidden = false;
  showAuthMessage('');
  if (!routeListenerAttached) {
    window.addEventListener('hashchange', activateRoute);
    routeListenerAttached = true;
  }
  if (!location.hash || location.hash === '#/overview') {
    const target = '#/overview';
    if (location.hash !== target) history.replaceState(null, '', target);
  }
  activateRoute();
  startPolling();
}

function lockPage(message = '', tone = 'error') {
  stopPolling();
  setToken('');
  credentialInput.value = '';
  if (session.view?.destroy) session.view.destroy();
  session.view = null;
  session.selectedAccount = '';
  session.messageAccount = '';
  root.replaceChildren();
  byId('toast-host').replaceChildren();
  shell.hidden = true;
  authView.hidden = false;
  history.replaceState(null, '', '#/overview');
  store.set({ overview: null, connected: false, lastUpdated: 0, pollError: '' });
  setSidebar(false);
  showAuthMessage(message, tone);
  updateShell(store.get());
  credentialInput.focus();
}

async function shutdownManager() {
  const accepted = await confirm({
    title: '关闭管理器',
    message: '将停止全部托管账号并结束本机管理器进程。\n\n关闭后需要在终端重新启动。',
    confirmLabel: '关闭管理器',
    danger: true,
  });
  if (!accepted) return;
  try {
    await api.shutdown();
  } catch (error) {
    if (error.status !== 401) {
      toast(error.message || '关闭管理器失败', 'error');
      return;
    }
  }
  stopPolling();
  lockPage('管理器已关闭，可在终端重新启动 Caligo。', 'good');
}

store.subscribe((state) => {
  updateShell(state);
  if (session.view) session.view.update(state);
});

setUnauthorizedHandler(() => {
  if (hasToken()) lockPage('管理凭据无效或已变化，请重新连接。');
});

byId('auth-form').addEventListener('submit', async (event) => {
  event.preventDefault();
  const value = credentialInput.value.trim();
  if (!/^[0-9a-fA-F]{64}$/.test(value)) {
    showAuthMessage('管理凭据应为 64 位十六进制字符串。');
    credentialInput.focus();
    return;
  }
  connectButton.disabled = true;
  showAuthMessage('');
  setToken(value);
  credentialInput.value = '';
  try {
    await refresh();
    if (hasToken()) enterApp();
  } catch (error) {
    setToken('');
    showAuthMessage(error.message || '连接失败，请检查管理凭据。');
    credentialInput.focus();
  } finally {
    connectButton.disabled = false;
  }
});

byId('lock-button').addEventListener('click', () => lockPage('页面已锁定，请重新输入管理凭据。', 'info'));
byId('side-shutdown').addEventListener('click', () => void shutdownManager());
byId('menu-button').addEventListener('click', () => setSidebar(!sidebar.classList.contains('open')));
sidebarBackdrop.addEventListener('click', () => setSidebar(false));
sidebar.querySelectorAll('.nav-link').forEach((link) => link.addEventListener('click', () => setSidebar(false)));
byId('refresh-button').addEventListener('click', async () => {
  const button = byId('refresh-button');
  button.disabled = true;
  try {
    await refresh();
    toast('已刷新管理器状态。', 'success');
  } catch (error) {
    toast(error.message || '刷新失败', 'error');
  } finally {
    button.disabled = false;
  }
});
byId('theme-button').addEventListener('click', () => {
  session.theme = session.theme === 'dark' ? 'light' : 'dark';
  document.documentElement.dataset.theme = session.theme;
  updateShell(store.get());
});
document.addEventListener('visibilitychange', () => {
  if (!document.hidden && hasToken()) void refresh({ quiet: true });
});
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && sidebar.classList.contains('open')) setSidebar(false);
});

lockPage();
