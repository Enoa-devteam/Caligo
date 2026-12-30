import {
  h, setChildren, setText, badge, dot, emptyState, describeAccount, loginStateLabel,
  formatTime, formatUptime, chatTypeLabels, accountLabel, phaseLabel,
} from '../ui.js';

function metaTile(label, value) {
  return h('div', { class: 'meta-tile' }, h('span', { text: label }), h('strong', { text: value }));
}

export function createOverviewView(ctx) {
  const el = h('div', { class: 'page view-overview' });

  const intro = h('div', { class: 'page-intro' },
    h('div', {},
      h('p', { class: 'eyebrow', text: 'OVERVIEW' }),
      h('h2', { text: '运行总览' }),
      h('p', { text: '所有状态来自本机 core 与已绑定桥接的真实观察；未核验的登录不会显示为在线。' }),
    ),
    h('div', { class: 'row wrap' },
      h('button', {
        class: 'btn primary',
        type: 'button',
        text: '管理账号',
        on: { click: () => ctx.navigate('#/accounts') },
      }),
      h('button', {
        class: 'btn',
        type: 'button',
        text: '打开动作调试',
        on: { click: () => ctx.navigate('#/capabilities') },
      }),
    ),
  );
  el.appendChild(intro);

  const statValues = [];
  const statNotes = [];
  const statDefs = [
    ['已配置账号', '在管理器私有配置中登记的 QQ'],
    ['运行中核心', '已启动的 Caligo core daemon'],
    ['桥接已连接', '当前绑定到活跃会话'],
    ['登录已核验', '当前连接通过 LoginInfo 核对'],
  ];
  const statGrid = h('div', { class: 'stat-grid' });
  for (const [label, note] of statDefs) {
    const value = h('div', { class: 'stat-value', text: '—' });
    const noteNode = h('div', { class: 'stat-note', text: note });
    statValues.push(value);
    statNotes.push(noteNode);
    statGrid.appendChild(h('div', { class: 'stat-card panel-flat' },
      h('div', { class: 'stat-label', text: label }), value, noteNode));
  }
  el.appendChild(statGrid);

  const accountBody = h('div', { class: 'panel-body' });
  const accountPanel = h('section', { class: 'panel', attrs: { 'aria-labelledby': 'overview-accounts-title' } },
    h('div', { class: 'panel-head' },
      h('div', {},
        h('h2', { attrs: { id: 'overview-accounts-title' }, text: '账号实例' }),
        h('p', { class: 'small muted', text: '启停、桥接、登录状态与待处理计数' }),
      ),
      h('a', { href: '#/accounts', text: '全部账号 →' }),
    ),
    accountBody,
  );

  const recentBody = h('div', { class: 'panel-body' });
  const recentPanel = h('section', { class: 'panel', attrs: { 'aria-labelledby': 'overview-recent-title' } },
    h('div', { class: 'panel-head' },
      h('div', {},
        h('h2', { attrs: { id: 'overview-recent-title' }, text: '最近消息' }),
        h('p', { class: 'small muted', text: '跨运行中账号的持久账本摘要，按时间倒序' }),
      ),
      h('a', { href: '#/messages', text: '查看全部 →' }),
    ),
    recentBody,
  );

  const systemRows = {};
  const systemList = h('dl', { class: 'info-list' });
  for (const [key, label] of [
    ['version', '管理器版本'], ['build', 'Core 构建'], ['uptime', '持续运行'],
    ['address', '管理地址'], ['api', 'API 版本'],
  ]) {
    const value = h('dd', { text: '—' });
    systemRows[key] = value;
    systemList.appendChild(h('div', { class: 'info-row' }, h('dt', { text: label }), value));
  }
  const systemPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' },
      h('h2', { text: '管理器状态' }),
      h('a', { href: '#/system', text: '系统详情 →' }),
    ),
    h('div', { class: 'panel-body' }, systemList,
      h('p', { class: 'field-hint', text: '桥接状态与登录核验随连接变化立即失效；管理器不代替官方 QQ 登录。' }),
    ),
  );

  const flowPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' }, h('h2', { text: '运行链路' })),
    h('div', { class: 'panel-body stack-sm' },
      h('div', { class: 'flow-list' },
        h('div', { class: 'flow-step' }, h('b', { text: '1' }), h('div', {}, '官方 QQ 登录', h('small', { text: '官方客户端负责账号、签名与会话' }))),
        h('div', { class: 'flow-step' }, h('b', { text: '2' }), h('div', {}, 'Caligo Bridge', h('small', { text: '准入后绑定进程与模块指纹' }))),
        h('div', { class: 'flow-step' }, h('b', { text: '3' }), h('div', {}, 'Caligo Core', h('small', { text: 'actor、账本、消息存储与策略' }))),
        h('div', { class: 'flow-step' }, h('b', { text: '4' }), h('div', {}, 'OneBot / WebUI', h('small', { text: '共享动作注册表，不旁路 QQ' }))),
      ),
      h('p', { class: 'field-hint', text: '本页只读聚合管理器已观察到的状态；动作执行在「能力与调试」中显式确认。' }),
    ),
  );

  const left = h('div', { class: 'stack' }, accountPanel, recentPanel);
  const right = h('div', { class: 'stack' }, systemPanel, flowPanel);
  el.appendChild(h('div', { class: 'overview-layout' }, left, right));

  let accountsSnapshot = '';
  let recentSnapshot = '';
  let actionsSnapshot = '';

  async function startAccount(account, button) {
    button.disabled = true;
    button.textContent = '启动中…';
    try {
      await ctx.api.startAccount(account);
      await ctx.refresh({ quiet: true });
      ctx.toast('QQ ' + account + ' 核心已启动，等待 QQ 桥接。', 'success');
    } catch (error) {
      ctx.toast(error.message || '启动账号失败', 'error');
      button.disabled = false;
      button.textContent = '启动托管';
    }
  }

  async function stopAccount(account) {
    const accepted = await ctx.confirm({
      title: '停止账号托管',
      message: '将停止 ' + accountLabel(account) + ' 的核心服务与协议监听。\n\n已入队请求不会自动重发。',
      confirmLabel: '停止托管',
      danger: true,
    });
    if (!accepted) return;
    try {
      await ctx.api.stopAccount(account);
      await ctx.refresh({ quiet: true });
      ctx.toast('QQ ' + account + ' 已停止。', 'success');
    } catch (error) {
      ctx.toast(error.message || '停止账号失败', 'error');
    }
  }

  function renderAccounts(accounts) {
    const snapshot = JSON.stringify(accounts);
    if (snapshot === accountsSnapshot) return;
    accountsSnapshot = snapshot;
    if (!accounts.length) {
      setChildren(accountBody, emptyState(
        '还没有配置账号',
        '先在「账号与登录」添加 QQ 号，再启动托管并接入已准入的 QQ 桥接。',
        h('button', { class: 'btn primary', type: 'button', text: '添加 QQ 账号', on: { click: () => ctx.navigate('#/accounts') } }),
        '＋',
      ));
      return;
    }
    const cards = accounts.map((account) => {
      const status = describeAccount(account);
      const loginMeta = loginStateLabel(account.login);
      const cardsMeta = h('div', { class: 'account-meta' },
        metaTile('核心', account.running ? '运行中 · ' + phaseLabel(account.phase) : '已停止'),
        metaTile('桥接', account.session_active ? '已连接' : (account.running ? '等待 QQ 桥接' : '未连接')),
        metaTile('登录', account.verified ? ('已核验' + (account.verified_nickname ? ' · ' + account.verified_nickname : '')) : (loginMeta ? loginMeta.label : '未核验')),
        metaTile('待处理', account.running ? (account.pending_queries + ' 查询 · ' + account.pending_events + ' 事件') : '—'),
      );
      const startButton = account.running ? null : h('button', {
        class: 'btn primary small',
        type: 'button',
        text: '启动托管',
        on: { click: (event) => {
          const button = event.currentTarget;
          void startAccount(account.account, button);
        } },
      });
      return h('article', { class: 'account-card panel-flat' },
        h('div', { class: 'account-card-head' },
          h('div', { class: 'account-id' },
            h('span', { class: 'account-avatar', attrs: { 'aria-hidden': 'true' }, text: 'Q' }),
            h('div', {},
              h('strong', { text: accountLabel(account.account) }),
              h('small', { text: account.verified ? '当前身份已核验' : (account.session_active ? '会话活跃' : (account.running ? '核心已启动' : '账号配置已保存')) }),
            ),
          ),
          h('span', { class: 'status-pill' + (status.tone ? ' tone-' + status.tone : '') }, dot(status.dot), status.label),
        ),
        cardsMeta,
        account.degraded_reason
          ? h('p', { class: 'form-message', text: '运行降级：' + account.degraded_reason })
          : null,
        h('div', { class: 'account-card-actions' },
          startButton,
          account.running ? h('button', {
            class: 'btn small',
            type: 'button',
            text: '停止托管',
            on: { click: () => void stopAccount(account.account) },
          }) : null,
          h('button', {
            class: 'btn small',
            type: 'button',
            text: '账号详情',
            on: { click: () => {
              ctx.session.selectedAccount = account.account;
              ctx.navigate('#/accounts/' + encodeURIComponent(account.account));
            } },
          }),
          account.running ? h('button', {
            class: 'btn small',
            type: 'button',
            text: '消息',
            on: { click: () => ctx.openMessages(account.account) },
          }) : null,
        ),
      );
    });
    setChildren(accountBody, h('div', { class: 'account-grid' }, cards));
  }

  function renderRecent(rows) {
    const snapshot = JSON.stringify(rows);
    if (snapshot === recentSnapshot) return;
    recentSnapshot = snapshot;
    if (!rows.length) {
      setChildren(recentBody, emptyState(
        '暂无最近消息',
        '启动账号核心并接入 QQ 桥接后，新落库的私聊与群聊消息会显示在这里。',
        null,
        '✉',
      ));
      return;
    }
    setChildren(recentBody, h('ul', { class: 'recent-list' }, rows.map((row) => h('li', { class: 'recent-item' },
      h('div', { class: 'recent-meta' },
        badge(chatTypeLabels[row.chat_type] || row.chat_type, row.chat_type === 'group' ? 'accent' : 'info'),
        h('span', { text: '会话 ' + row.peer }),
        h('span', { class: 'recent-account', text: accountLabel(row.account) }),
        h('span', { text: row.nickname || row.sender || '发送者未知' }),
        h('time', { text: formatTime(row.time) }),
        h('button', {
          class: 'btn link small',
          type: 'button',
          text: '查看',
          on: { click: () => ctx.openMessages(row.account) },
        }),
      ),
      h('p', { class: 'recent-preview', text: row.preview }),
    ))));
  }

  function renderQuick(overview) {
    const accounts = overview?.accounts || [];
    const summary = overview?.summary || {};
    let key = JSON.stringify([summary, accounts.map((item) => [item.account, item.running, item.session_active, item.verified])]);
    if (key === actionsSnapshot) return;
    actionsSnapshot = key;
    if (accounts.length === 0) {
      setText(statNotes[0], '配置为空，请先添加账号');
    } else if (summary.running === 0) {
      setText(statNotes[1], '全部已停止，前往账号页启动托管');
    } else if (summary.connected < summary.running) {
      setText(statNotes[2], '等待已准入的 QQ bridge 绑定');
    } else if (summary.verified < summary.connected) {
      setText(statNotes[3], '桥接已就绪，请在账号页核验登录');
    } else {
      setText(statNotes[3], '当前连接均已通过 LoginInfo 核对');
    }
  }

  function update(state) {
    const overview = state.overview;
    if (!overview) return;
    const summary = overview.summary || {};
    const values = [summary.accounts, summary.running, summary.connected, summary.verified];
    values.forEach((value, index) => setText(statValues[index], value === undefined ? '—' : String(value)));
    renderQuick(overview);
    renderAccounts(overview.accounts || []);
    renderRecent(overview.recent_messages || []);
    const server = overview.server || {};
    setText(systemRows.version, server.version ? 'v' + server.version : '—');
    setText(systemRows.build, server.core_build || '—');
    const extra = Math.max(0, Date.now() - state.lastUpdated);
    setText(systemRows.uptime, server.uptime_ms === undefined ? '—' : formatUptime(server.uptime_ms + extra));
    setText(systemRows.address, location.host);
    setText(systemRows.api, server.api_version ? 'v' + server.api_version : '—');
  }

  return { el, update };
}
