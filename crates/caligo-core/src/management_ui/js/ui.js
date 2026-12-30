export function append(node, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false || child === true) continue;
    if (Array.isArray(child)) {
      append(node, child);
    } else if (child instanceof Node) {
      node.appendChild(child);
    } else {
      node.appendChild(document.createTextNode(String(child)));
    }
  }
  return node;
}

export function h(tag, props = null, ...children) {
  const node = document.createElement(tag);
  if (props) {
    for (const [key, value] of Object.entries(props)) {
      if (value === undefined || value === null || value === false) continue;
      if (key === 'class') node.className = value;
      else if (key === 'text') node.textContent = String(value);
      else if (key === 'on') {
        for (const [eventName, handler] of Object.entries(value)) {
          if (typeof handler === 'function') node.addEventListener(eventName, handler);
        }
      } else if (key === 'dataset') {
        Object.assign(node.dataset, value);
      } else if (key === 'attrs') {
        for (const [name, attrValue] of Object.entries(value)) {
          if (attrValue === undefined || attrValue === null || attrValue === false) continue;
          if (attrValue === true) node.setAttribute(name, '');
          else node.setAttribute(name, String(attrValue));
        }
      } else if (value === true) {
        if (key in node) node[key] = true;
        else node.setAttribute(key, '');
      } else if (key in node) {
        try { node[key] = value; } catch { node.setAttribute(key, String(value)); }
      } else {
        node.setAttribute(key, String(value));
      }
    }
  }
  append(node, children);
  return node;
}

export function setChildren(node, ...children) {
  node.replaceChildren();
  append(node, children);
  return node;
}

export function setText(node, value) {
  const text = value === null || value === undefined ? '' : String(value);
  if (node.textContent !== text) node.textContent = text;
}

export function badge(label, tone = '', title = '') {
  return h('span', { class: 'badge' + (tone ? ' tone-' + tone : ''), text: label, title: title || undefined });
}

export function dot(tone = '') {
  return h('span', { class: 'status-dot' + (tone ? ' tone-' + tone : ''), attrs: { 'aria-hidden': 'true' } });
}

export function emptyState(title, description, action = null, icon = '◇') {
  return h('div', { class: 'empty-state' },
    h('span', { class: 'empty-icon', attrs: { 'aria-hidden': 'true' }, text: icon }),
    h('h3', { text: title }),
    description ? h('p', { text: description }) : null,
    action,
  );
}

export function selectField(options, value, props = {}) {
  const select = h('select', props);
  for (const option of options) {
    const item = typeof option === 'object' ? option : { value: option, label: option };
    select.appendChild(h('option', {
      value: String(item.value),
      text: item.label,
      disabled: item.disabled,
    }));
  }
  select.value = value === undefined || value === null ? '' : String(value);
  return select;
}

export function debounce(fn, delay = 250) {
  let timer = 0;
  return (...args) => {
    clearTimeout(timer);
    timer = setTimeout(() => fn(...args), delay);
  };
}

const timeFormatter = new Intl.DateTimeFormat('zh-CN', {
  month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit',
});
const clockFormatter = new Intl.DateTimeFormat('zh-CN', {
  hour: '2-digit', minute: '2-digit', second: '2-digit',
});

export function formatTime(seconds) {
  if (!Number.isFinite(seconds) || seconds <= 0) return '时间未知';
  const date = new Date(seconds * 1000);
  return Number.isNaN(date.getTime()) ? '时间未知' : timeFormatter.format(date);
}

export function formatClock(unixMs) {
  if (!Number.isFinite(unixMs) || unixMs <= 0) return '—';
  const date = new Date(unixMs);
  return Number.isNaN(date.getTime()) ? '—' : clockFormatter.format(date);
}

export function formatUptime(ms) {
  if (!Number.isFinite(ms) || ms < 0) return '—';
  const total = Math.floor(ms / 1000);
  const days = Math.floor(total / 86400);
  const hours = Math.floor((total % 86400) / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (days > 0) return days + ' 天 ' + hours + ' 小时';
  if (hours > 0) return hours + ' 小时 ' + minutes + ' 分';
  if (minutes > 0) return minutes + ' 分 ' + seconds + ' 秒';
  return seconds + ' 秒';
}

export function formatDuration(ms) {
  if (!Number.isFinite(ms) || ms < 0) return '—';
  if (ms < 1000) return Math.round(ms) + ' ms';
  return (ms / 1000).toFixed(2) + ' s';
}

export const loginPhaseMeta = {
  connecting: { label: '连接中', tone: 'info', note: '正在连接 QQ 登录服务' },
  waiting_qr: { label: '等待扫码', tone: 'accent', note: '使用手机 QQ 扫描二维码' },
  scanned: { label: '已扫描', tone: 'info', note: '请在手机上确认登录' },
  confirmed: { label: '已确认', tone: 'success', note: '账号身份正在核验' },
  expired: { label: '二维码已过期', tone: 'warning', note: '点击刷新二维码重新生成' },
  failed: { label: '登录失败', tone: 'danger', note: '请查看详情或刷新二维码' },
  offline: { label: '已离线', tone: '', note: '登录服务当前离线' },
};

export const loginDetailLabels = {
  connected: '登录服务已连接',
  disconnected: '登录服务已断开',
  qr_expired: '二维码已过期',
  qr_session_failed: '二维码会话失败',
  login_failed: '登录失败',
  account_mismatch: '登录账号与所选账号不一致，未绑定',
  invalid_qr_picture: '二维码数据无效',
  invalid_identity: '登录身份无效',
  logout: '已退出登录',
  listener_unavailable: '原生登录监听不可用',
};

export function loginStateLabel(login) {
  if (!login) return null;
  return loginPhaseMeta[login.phase] || { label: login.phase || '未知状态', tone: '', note: '' };
}

export function loginDetailLabel(detail) {
  if (!detail) return '';
  return loginDetailLabels[detail] || detail;
}

export function describeAccount(account) {
  if (!account) return { label: '未选择', tone: '', dot: '' };
  if (!account.running) return { label: '已停止', tone: '', dot: '' };
  if (account.degraded_reason) return { label: '运行降级', tone: 'danger', dot: 'danger' };
  const login = loginPhaseMeta[account.login?.phase];
  if (account.verified && account.verified_nickname) {
    return {
      label: '登录已核验 · ' + account.verified_nickname,
      tone: 'success',
      dot: 'success',
      short: '登录已核验',
    };
  }
  if (account.verified) return { label: '登录已核验', tone: 'success', dot: 'success', short: '登录已核验' };
  if (account.login?.phase === 'confirmed') {
    return { label: '登录已确认 · 等待核验', tone: 'info', dot: 'info', short: '等待核验' };
  }
  if (account.session_active) {
    if (login) return { label: '桥接已连接 · ' + login.label, tone: login.tone || 'info', dot: login.tone || 'info', short: login.label };
    return { label: '桥接已连接 · 待核验', tone: 'info', dot: 'info', short: '桥接已连接' };
  }
  if (account.login) {
    return { label: '等待 QQ 桥接 · ' + login.label, tone: login.tone || 'warning', dot: login.tone || 'warning', short: login.label };
  }
  return { label: '等待 QQ 桥接', tone: 'warning', dot: 'warning', short: '等待桥接' };
}

export const phaseLabels = {
  detached: '未连接', bootstrapping: '启动中', bound: '已绑定', active: '活跃',
  degraded: '已降级', stopping: '停止中', closed: '已关闭', quarantined: '已隔离',
};
export function phaseLabel(phase) {
  return phaseLabels[phase] || phase || '—';
}

export const chatTypeLabels = { group: '群聊', private: '私聊' };
export const messageKindLabels = {
  text: '文本', image: '图片', record: '语音', video: '视频', file: '文件',
  forward: '合并转发', face: '表情', at: '提及', reply: '回复', json: '卡片',
  markdown: 'Markdown', mixed: '混合', unknown: '未知',
};

export function accountLabel(account) {
  return 'QQ ' + account;
}

export function pretty(value) {
  try { return JSON.stringify(value, null, 2); } catch { return String(value); }
}

function sampleValue(schema) {
  if (!schema || typeof schema !== 'object') return null;
  if (schema.const !== undefined) return schema.const;
  if (Array.isArray(schema.enum) && schema.enum.length > 0) return schema.enum[0];
  const branches = Array.isArray(schema.anyOf) ? schema.anyOf : Array.isArray(schema.oneOf) ? schema.oneOf : null;
  if (branches && branches.length > 0) return sampleValue(branches[0]);
  if (schema.type === 'integer' || schema.type === 'number') {
    const minimum = typeof schema.minimum === 'number' ? schema.minimum : 1;
    return minimum > 0 ? minimum : 1;
  }
  if (schema.type === 'boolean') return false;
  if (schema.type === 'string') {
    if (typeof schema.pattern === 'string' && schema.pattern.includes('base64://')) return 'base64://';
    return '示例';
  }
  if (schema.type === 'array') return [];
  if (schema.type === 'object' || schema.properties) return objectFromSchema(schema);
  return null;
}

function applyBranch(target, branch, properties) {
  for (const key of Array.isArray(branch?.required) ? branch.required : []) {
    if (!(key in target) && key in properties) target[key] = sampleValue(properties[key]);
  }
  for (const [key, prop] of Object.entries(branch?.properties || {})) {
    if (prop?.const !== undefined) target[key] = prop.const;
    else if (key in target && Array.isArray(prop?.enum) && !prop.enum.includes(target[key])) target[key] = prop.enum[0];
  }
}

function objectFromSchema(schema) {
  const properties = schema?.properties || {};
  const required = new Set(Array.isArray(schema?.required) ? schema.required : []);
  const result = {};
  for (const [key, prop] of Object.entries(properties)) {
    if (required.has(key)) result[key] = sampleValue(prop);
  }
  const branches = Array.isArray(schema?.anyOf) ? schema.anyOf : Array.isArray(schema?.oneOf) ? schema.oneOf : null;
  if (branches) {
    const branch = branches.find((item) => {
      const need = Array.isArray(item?.required) ? item.required : [];
      return need.every((key) => key in properties);
    });
    if (branch) applyBranch(result, branch, properties);
  }
  return result;
}

export function schemaTemplate(schema) {
  if (!schema) return '{}';
  try {
    const template = schema.properties ? objectFromSchema(schema) : sampleValue(schema);
    return JSON.stringify(template ?? {}, null, 2);
  } catch {
    return '{}';
  }
}

export function createToaster(host) {
  return function toast(message, tone = 'info') {
    const node = h('div', { class: 'toast ' + tone, attrs: { role: 'status' } },
      h('span', { class: 'toast-dot', attrs: { 'aria-hidden': 'true' } }),
      h('span', { class: 'break', text: message }),
    );
    host.appendChild(node);
    while (host.children.length > 5) host.firstElementChild.remove();
    setTimeout(() => node.remove(), 4500);
  };
}

export function createDialog(host) {
  let activeClose = null;
  return function confirm(options) {
    if (activeClose) activeClose(false);
    return new Promise((resolve) => {
      const previousFocus = document.activeElement;
      const onKey = (event) => {
        if (event.key === 'Escape') close(false);
      };
      const close = (result) => {
        if (activeClose !== close) return;
        activeClose = null;
        document.removeEventListener('keydown', onKey);
        host.hidden = true;
        host.replaceChildren();
        if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus();
        resolve(result);
      };
      activeClose = close;
      const confirmButton = h('button', {
        type: 'button',
        class: 'btn ' + (options.danger ? 'danger' : 'primary'),
        text: options.confirmLabel || '确认',
        on: { click: () => close(true) },
      });
      const cancelButton = h('button', {
        type: 'button',
        class: 'btn ghost',
        text: options.cancelLabel || '取消',
        on: { click: () => close(false) },
      });
      const backdrop = h('div', {
        class: 'dialog-backdrop',
        on: { click: (event) => { if (event.target === backdrop) close(false); } },
      }, h('div', {
        class: 'dialog panel',
        attrs: { role: 'dialog', 'aria-modal': 'true', 'aria-label': options.title || '确认操作' },
      },
      h('h3', { text: options.title || '确认操作' }),
      h('p', { text: options.message || '' }),
      h('div', { class: 'dialog-actions' }, cancelButton, confirmButton)));
      host.replaceChildren(backdrop);
      host.hidden = false;
      document.addEventListener('keydown', onKey);
      confirmButton.focus();
    });
  };
}
