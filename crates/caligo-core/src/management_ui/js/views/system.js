import { h, setText, formatUptime } from '../ui.js';

const API_ROWS = [
  ['GET', '/', '静态控制台页面（免鉴权，不含账号数据）', ''],
  ['GET', '/assets/*', '嵌入二进制的白名单静态资源（免鉴权）', ''],
  ['GET', '/v1/overview', '服务器信息、账号聚合与最近消息', ''],
  ['GET', '/v1/accounts', '账号列表、运行/连接/核验状态', ''],
  ['POST', '/v1/accounts', '添加 QQ 账号配置（全部停止时）', 'write'],
  ['GET', '/v1/accounts/{id}', '单个账号视图与配置规格', ''],
  ['DELETE', '/v1/accounts/{id}', '移除账号配置，不删除私有目录文件', 'write'],
  ['POST', '/v1/accounts/{id}/start', '启动真实 core daemon', 'write'],
  ['POST', '/v1/accounts/{id}/stop', '停止并 join 账号 daemon', 'write'],
  ['GET', '/v1/accounts/{id}/login', '当前 bridge 的内存登录状态与临时二维码', ''],
  ['POST', '/v1/accounts/{id}/login-refresh', '显式请求一次 getQRCodePicture()', 'write'],
  ['POST', '/v1/accounts/{id}/verify-login', '核对当前桥接 LoginInfo 与账号', 'write'],
  ['GET', '/v1/accounts/{id}/messages', '最近 100 条持久消息摘要', ''],
  ['POST', '/v1/accounts/{id}/messages/query', '按会话、类型、关键词分页查询消息', ''],
  ['GET', '/v1/accounts/{id}/capabilities', 'ACTION_REGISTRY 声明与未知后端状态', ''],
  ['POST', '/v1/accounts/{id}/actions/{action}', '经共享动作层执行；写操作需 confirm=true', 'write'],
  ['GET', '/v1/config', '读取实际账号配置', ''],
  ['PUT', '/v1/config', '严格校验、原子保存并回读配置', 'write'],
  ['POST', '/v1/shutdown', '停止全部账号并关闭管理器', 'write'],
];

export function createSystemView(ctx) {
  const el = h('div', { class: 'page view-system' });
  el.appendChild(h('div', { class: 'page-intro' },
    h('div', {},
      h('p', { class: 'eyebrow', text: 'SYSTEM' }),
      h('h2', { text: '系统信息' }),
      h('p', { text: '管理器版本、安全边界与 HTTP 合同速查。所有 /v1/* 端点均要求 Bearer 管理凭据，且只接受回环 Host 与同源请求。' }),
    ),
  ));

  const rows = {};
  const infoList = h('dl', { class: 'info-list' });
  for (const [key, label] of [
    ['version', '管理器版本'], ['build', 'Core 构建'], ['api', '管理 API 版本'],
    ['uptime', '持续运行'], ['address', '监听地址'], ['loopback', '监听范围'],
    ['limit', '账号上限'],
  ]) {
    const dd = h('dd', { text: '—' });
    rows[key] = dd;
    infoList.appendChild(h('div', { class: 'info-row' }, h('dt', { text: label }), dd));
  }
  const serverPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' }, h('h2', { text: '运行实例' })),
    h('div', { class: 'panel-body' }, infoList),
  );

  const securityPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' }, h('h2', { text: '安全姿态' })),
    h('div', { class: 'panel-body' },
      h('ul', { class: 'security-list' },
        h('li', { text: '仅绑定 IP 回环地址；Host 精确匹配，Origin/Sec-Fetch-Site 跨源请求拒绝，不提供 CORS。' }),
        h('li', { text: '管理凭据只存在于页面内存与 Authorization 头；不写入 cookie、URL、浏览器持久化存储或日志。' }),
        h('li', { text: '页面不加载外部脚本、样式、字体或遥测；CSP 默认拒绝所有来源，仅允许同源模块、样式与 data: 二维码。' }),
        h('li', { text: '每个连接只处理一条 HTTP/1.1 请求；拒绝 Transfer-Encoding、Expect、重复头与流水线。' }),
        h('li', { text: '头部 16 KiB、正文 256 KiB、读期限 5 秒、并发 worker 上限 8；所有 /v1 响应禁止缓存。' }),
        h('li', { text: '二维码只在内存与已鉴权登录端点存在，确认、过期、失败、断开或停止后清除，不进入账本或配置。' }),
        h('li', { text: '配置保存固定路径、原子替换并回读；运行中账号会阻止配置修改。' }),
      ),
    ),
  );

  const boundaryPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' }, h('h2', { text: '能力与边界' })),
    h('div', { class: 'panel-body stack-sm' },
      h('p', { class: 'small muted', text: 'WebUI 只启动/停止 Caligo core 并展示其观察结果；它不登录官方 QQ、不加载 bridge、不修改模块准入，也不代替现场验收。' }),
      h('p', { class: 'small muted', text: '运行中、桥接已连接、登录已核验是独立状态。没有核验的连接不会显示为在线；持久登录缓存只标为“上次确认身份”。' }),
      h('p', { class: 'small muted', text: '移除账号配置不会删除私有目录中的账本、凭据与媒体配置，保留历史证据与未确认请求。' }),
      h('p', { class: 'small muted', text: '动作调试直接走共享 ACTION_REGISTRY 与真实发送链路；写操作需 UI 勾选、弹窗确认和后端 confirm=true 三重边界，失败按真实错误码展示。' }),
    ),
  );

  const dangerCard = h('section', { class: 'panel danger-card' },
    h('div', { class: 'panel-head' }, h('h2', { text: '关闭管理器' })),
    h('div', { class: 'panel-body row wrap between' },
      h('p', { class: 'small muted grow', text: '停止全部托管账号并结束本机管理器进程，等同于已鉴权的 POST /v1/shutdown。关闭后需在终端重新启动。' }),
      h('button', {
        class: 'btn danger', type: 'button', text: '关闭管理器',
        on: { click: () => void ctx.shutdown() },
      }),
    ),
  );

  const apiTable = h('table', { class: 'api-table' },
    h('thead', {}, h('tr', {},
      h('th', { text: '方法' }), h('th', { text: '路径' }), h('th', { text: '说明' }),
    )),
    h('tbody', {}, API_ROWS.map(([method, path, description, kind]) => h('tr', {},
      h('td', {}, h('span', { class: 'method ' + kind, text: method })),
      h('td', {}, h('code', { text: path })),
      h('td', { text: description }),
    ))),
  );
  const apiPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' },
      h('div', {},
        h('h2', { text: '管理 API 速查' }),
        h('p', { class: 'small muted', text: '写请求要求 Content-Type: application/json 与明确 Content-Length；生命周期请求体必须为 {}。' }),
      ),
    ),
    h('div', { class: 'panel-body' }, apiTable),
  );

  const topGrid = h('div', { class: 'grid-2' },
    h('div', { class: 'stack' }, serverPanel, apiPanel),
    h('div', { class: 'stack' }, securityPanel, boundaryPanel, dangerCard),
  );
  el.appendChild(topGrid);

  function update(state) {
    const overview = state.overview;
    if (!overview) return;
    const server = overview.server || {};
    setText(rows.version, server.version ? 'v' + server.version : '—');
    setText(rows.build, server.core_build || '—');
    setText(rows.api, server.api_version ? 'v' + server.api_version : '—');
    const extra = Math.max(0, Date.now() - state.lastUpdated);
    setText(rows.uptime, server.uptime_ms === undefined ? '—' : formatUptime(server.uptime_ms + extra));
    setText(rows.address, location.host);
    setText(rows.loopback, server.loopback_only ? '仅回环（loopback only）' : '未知');
    setText(rows.limit, server.account_limit === undefined ? '—' : server.account_limit + ' 个账号');
  }

  return { el, update };
}
