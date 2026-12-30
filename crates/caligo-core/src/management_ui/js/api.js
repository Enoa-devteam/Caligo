let token = '';
let unauthorizedHandler = null;

export function setToken(value) {
  token = value || '';
}
export function hasToken() {
  return token.length > 0;
}
export function setUnauthorizedHandler(handler) {
  unauthorizedHandler = handler;
}

export const accountPath = (operation, account, extra = '') =>
  '/v1/accounts/' + encodeURIComponent(account) + '/' + operation +
  (extra ? '/' + encodeURIComponent(extra) : '');

async function request(path, options = {}) {
  const method = options.method || 'GET';
  const timeout = options.timeout || 8000;
  const requestOptions = {
    method,
    headers: { Authorization: 'Bearer '+token },
    cache: 'no-store',
    credentials: 'omit',
    redirect: 'error',
    signal: AbortSignal.timeout(timeout),
  };
  if (options.body !== undefined) {
    requestOptions.headers['Content-Type'] = 'application/json';
    requestOptions.body = typeof options.body === 'string' ? options.body : JSON.stringify(options.body);
  }
  let response;
  try {
    response = await fetch(path, requestOptions);
  } catch (error) {
    if (error?.name === 'TimeoutError') throw new Error('请求超时，请稍后重试');
    if (error?.name === 'AbortError') throw new Error('请求已取消');
    throw new Error('无法连接本机管理器');
  }
  const text = await response.text();
  let payload = null;
  if (text) {
    try { payload = JSON.parse(text); } catch { payload = null; }
  }
  if (!response.ok) {
    const message = payload?.error || ('请求失败（' + response.status + '）');
    const error = new Error(message);
    error.status = response.status;
    if (response.status === 401) unauthorizedHandler?.(message);
    throw error;
  }
  if (options.raw) return text;
  if (payload === null) throw new Error('管理器返回了无法解析的响应');
  return payload;
}

export const api = {
  overview: () => request('/v1/overview'),
  accounts: () => request('/v1/accounts'),
  addAccount: (account) => request('/v1/accounts', { method: 'POST', body: { account } }),
  removeAccount: (account) => request('/v1/accounts/' + encodeURIComponent(account), { method: 'DELETE' }),
  startAccount: (account) => request(accountPath('start', account), { method: 'POST', body: {} }),
  stopAccount: (account) => request(accountPath('stop', account), { method: 'POST', body: {} }),
  verifyLogin: (account) => request(accountPath('verify-login', account), { method: 'POST', body: {} }),
  loginState: (account) => request(accountPath('login', account)),
  loginRefresh: (account) => request(accountPath('login-refresh', account), { method: 'POST', body: {} }),
  recentMessages: (account) => request(accountPath('messages', account)),
  queryMessages: (account, query) => request(accountPath('messages', account) + '/query', { method: 'POST', body: query }),
  capabilities: (account) => request(accountPath('capabilities', account)),
  configRaw: () => request('/v1/config', { raw: true }),
  saveConfigRaw: (raw) => request('/v1/config', { method: 'PUT', body: raw, raw: true }),
  executeAction: (account, action, params, confirm) => request(accountPath('actions', account, action), {
    method: 'POST',
    body: { params, confirm },
    timeout: 45000,
  }),
  shutdown: () => request('/v1/shutdown', { method: 'POST', body: {} }),
};
