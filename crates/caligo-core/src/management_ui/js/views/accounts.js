import {
  h, setChildren, setText, badge, dot, emptyState, describeAccount, loginStateLabel,
  loginDetailLabel, formatTime, formatClock, chatTypeLabels, accountLabel, phaseLabel,
} from '../ui.js';

function infoRow(label, value, className = '') {
  const dd = h('dd', { class: className });
  if (value instanceof Node) dd.appendChild(value);
  else dd.textContent = value;
  return h('div', { class: 'info-row' }, h('dt', { text: label }), dd);
}

function loginDisplay(loginView, accountFallback) {
  return loginView?.login || accountFallback?.login || null;
}

export function createAccountsView(ctx) {
  const el = h('div', { class: 'page view-accounts' });
  el.appendChild(h('div', { class: 'page-intro' },
    h('div', {},
      h('p', { class: 'eyebrow', text: 'ACCOUNTS' }),
      h('h2', { text: '账号与登录' }),
      h('p', { text: '启动或停止单个账号核心，观察官方 QQ 登录二维码，核验当前连接身份，并查看该账号最近落库消息。' }),
    ),
  ));

  let overviewAccounts = [];
  let selected = ctx.session.selectedAccount || '';
  let account = null;
  let specs = {};
  let specTriedFor = null;
  let specsLoading = false;
  let loginView = null;
  let loginError = '';
  let qrSource = '';
  let recentRows = [];
  let renderedAccountId = '';
  let renderedListKey = '';
  let renderedHeaderKey = '';
  let renderedBadgesKey = '';
  let renderedLoginKey = '';
  let renderedInfoKey = '';
  let renderedRecentKey = '';
  let pollTimer = null;
  let pollGeneration = 0;
  let polling = false;
  let busyAction = '';
  let addError = '';
  const autoVerify = { key: '', attempts: 0, nextAt: 0, running: false, error: '' };

  const listEl = h('div', { class: 'account-list', attrs: { 'aria-label': 'QQ 账号列表' } });
  const qqInput = h('input', {
    id: 'qq-number', type: 'text', inputmode: 'numeric', maxlength: 20,
    autocomplete: 'off', placeholder: '输入 QQ 号', attrs: { pattern: '[1-9][0-9]{0,19}' },
  });
  const registerButton = h('button', { id: 'register', class: 'btn', type: 'submit', text: '添加' });
  const addHint = h('p', { class: 'field-hint' });
  const addForm = h('form', { id: 'add-account', class: 'add-account', attrs: { novalidate: true } },
    h('label', { text: '添加 QQ 账号', attrs: { for: 'qq-number' } }),
    h('div', { class: 'entry' }, qqInput, registerButton),
    addHint,
  );
  const accountCount = badge('0', 'accent');
  const listPanel = h('section', { class: 'panel', attrs: { 'aria-labelledby': 'account-list-title' } },
    h('div', { class: 'panel-head' },
      h('div', {}, h('h2', { attrs: { id: 'account-list-title' }, text: 'QQ 账号' }),
        h('p', { class: 'small muted', text: '配置保存在管理器私有目录' })),
      accountCount,
    ),
    h('div', { class: 'panel-body' }, listEl, addForm),
  );
  const detailPanel = h('section', { class: 'panel', attrs: { 'aria-label': '账号详情' } },
    emptyState('选择或添加账号', '从左侧选择一个账号查看登录、运行状态与最近消息。', null, '◎'),
  );

  el.appendChild(h('div', { class: 'accounts-layout' }, listPanel, detailPanel));

  let refs = null;

  function currentAccount() {
    return overviewAccounts.find((item) => item.account === selected) || null;
  }

  function stopPolling() {
    pollGeneration++;
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
    polling = false;
  }

  function ensurePolling(current) {
    if (!current?.running) {
      stopPolling();
      return;
    }
    if (pollTimer === null) {
      pollTimer = setInterval(() => {
        if (!document.hidden && selected) void pollSelected();
      }, 1500);
    }
    void pollSelected();
  }

  function setBusy(action) {
    busyAction = action;
    renderList(overviewAccounts);
    if (account) {
      renderDetailHeader(account);
      renderLogin(account);
      renderDanger(account);
    }
  }

  function selectAccount(identifier) {
    if (busyAction || selected === identifier) return;
    selected = identifier;
    ctx.session.selectedAccount = identifier;
    stopPolling();
    loginView = null;
    loginError = '';
    qrSource = '';
    recentRows = [];
    renderedAccountId = '';
    autoVerify.key = '';
    autoVerify.attempts = 0;
    autoVerify.error = '';
    autoVerify.running = false;
    ctx.setAccountRoute(identifier);
    const state = ctx.store.get();
    update(state);
  }

  function clearQr() {
    qrSource = '';
    if (refs?.qrImage) {
      refs.qrImage.hidden = true;
      refs.qrImage.removeAttribute('src');
    }
  }

  function buildDetail(current) {
    detailPanel.replaceChildren();
    renderedHeaderKey = '';
    renderedBadgesKey = '';
    renderedLoginKey = '';
    renderedInfoKey = '';
    renderedRecentKey = '';
    loginView = null;
    loginError = '';
    qrSource = '';
    recentRows = [];
    autoVerify.key = '';
    autoVerify.attempts = 0;
    autoVerify.error = '';
    autoVerify.running = false;

    const title = h('h2', { text: accountLabel(current.account) });
    const eyebrow = h('p', { class: 'eyebrow', text: 'ACCOUNT' });
    const badges = h('div', { class: 'detail-badges' });
    const actions = h('div', { class: 'detail-actions' });
    const head = h('div', { class: 'panel-head detail-head' },
      h('div', {}, eyebrow, title, badges),
      actions,
    );

    const qrImage = h('img', { id: 'login-qr', class: 'qr-frame-img', alt: 'QQ 登录二维码', hidden: true });
    const qrFrame = h('div', { class: 'qr-frame', hidden: true }, qrImage);
    const loginState = h('p', { class: 'state' });
    const loginDetail = h('p', { class: 'small' });
    const loginNote = h('p', { class: 'small muted' });
    const loginObserved = h('p', { class: 'field-hint' });
    const loginRefresh = h('button', { id: 'login-refresh', class: 'btn small', type: 'button', text: '刷新二维码', hidden: true });
    const loginBox = h('div', { id: 'login-panel', class: 'login-box' },
      h('div', { class: 'login-box-head' },
        h('div', {}, h('h3', { text: 'QQ 登录' }), h('p', { class: 'field-hint', text: '状态只来自当前绑定 bridge 的原生观察' })),
        h('div', { class: 'row wrap' }, loginRefresh),
      ),
      h('div', { class: 'login-box-main' }, qrFrame,
        h('div', { class: 'login-copy' }, loginState, loginDetail, loginNote, loginObserved)),
    );

    const infoList = h('dl', { class: 'info-list' });
    const infoCard = h('section', { class: 'panel-soft' },
      h('div', { class: 'panel-head' }, h('h3', { text: '运行与配置' })),
      h('div', { class: 'panel-body' }, infoList),
    );

    const recentList = h('div');
    const recentCard = h('section', { class: 'panel-soft' },
      h('div', { class: 'panel-head' },
        h('div', {}, h('h3', { text: '最近消息' }), h('p', { class: 'field-hint', text: '该账号持久账本最近 100 条' })),
        h('button', {
          class: 'btn link small', type: 'button', text: '打开消息页 →',
          on: { click: () => ctx.openMessages(selected) },
        }),
      ),
      h('div', { class: 'panel-body' }, recentList),
    );

    const dangerCopy = h('div', {});
    const dangerAction = h('button', { class: 'btn small danger', type: 'button', text: '移除账号配置' });
    const dangerZone = h('div', { class: 'danger-zone' }, dangerCopy, dangerAction);

    const body = h('div', { class: 'panel-body stack' },
      loginBox,
      h('div', { class: 'detail-grid' }, infoCard, recentCard),
      dangerZone,
    );
    detailPanel.replaceChildren(head, body);

    refs = {
      title, badges, actions, loginBox, qrFrame, qrImage, loginState, loginDetail,
      loginNote, loginObserved, loginRefresh, infoList, recentList, dangerCopy, dangerAction,
    };

    loginRefresh.addEventListener('click', () => void refreshQr());
    dangerAction.addEventListener('click', () => void removeAccount());

    renderDetailHeader(current);
    renderLogin(current);
    renderInfo(current);
    renderRecent(current);
    renderDanger(current);
  }

  function renderDetailHeader(current) {
    if (!refs) return;
    const status = describeAccount(current);
    const badgeKey = JSON.stringify([status.label, status.tone, current.running, current.session_active, current.verified, current.verified_nickname]);
    if (renderedBadgesKey !== badgeKey) {
      renderedBadgesKey = badgeKey;
      setChildren(refs.badges,
        h('span', { class: 'status-pill' + (status.tone ? ' tone-' + status.tone : '') }, dot(status.dot), status.label),
        current.verified && current.verified_nickname ? badge('已核验昵称 · ' + current.verified_nickname, 'success') : null,
        current.login?.phase && !current.verified ? badge((loginStateLabel(current.login)?.label || current.login.phase), current.login.phase === 'failed' ? 'danger' : 'info') : null,
      );
    }
    const actionKey = JSON.stringify([current.running, current.session_active, current.verified, busyAction, current.connection_id]);
    if (renderedHeaderKey === actionKey) return;
    renderedHeaderKey = actionKey;
    const disabled = busyAction !== '';
    const buttons = [];
    if (!current.running) {
      buttons.push(h('button', {
        class: 'btn primary small', type: 'button', text: busyAction === 'start' ? '启动中…' : '启动托管',
        disabled,
        on: { click: () => void startAccount(current.account) },
      }));
    } else {
      buttons.push(h('button', {
        class: 'btn small', type: 'button', text: busyAction === 'stop' ? '停止中…' : '停止托管',
        disabled,
        on: { click: () => void stopAccount(current.account) },
      }));
    }
    if (current.running) {
      buttons.push(h('button', {
        class: 'btn small', type: 'button', text: busyAction === 'verify' ? '核验中…' : '核验 QQ 登录',
        disabled: disabled || !current.session_active,
        title: current.session_active ? '通过当前桥接查询 LoginInfo 并核对账号' : '桥接尚未连接',
        on: { click: () => void verifyManually() },
      }));
      buttons.push(h('button', {
        class: 'btn small', type: 'button', text: '打开消息页',
        on: { click: () => ctx.openMessages(current.account) },
      }));
    }
    setChildren(refs.actions, buttons);
  }

  function renderLogin(current) {
    if (!refs) return;
    if (!current.running) {
      refs.loginBox.hidden = true;
      clearQr();
      return;
    }
    refs.loginBox.hidden = false;
    const login = loginDisplay(loginView, current);
    const meta = login ? loginStateLabel(login) : null;
    let detailText = '';
    let note = meta ? meta.note : '尚无登录观察状态。附加已准入的 QQ 桥接后，二维码与状态会自动显示在这里。';
    let stateText = login ? '当前阶段：' + meta.label + (login.revision ? ' · 修订 #' + login.revision : '') : '等待原生登录观察者上报状态';
    const confirmedKey = (loginView?.connection_id || current.connection_id || '') + ':' + (login?.revision ?? '');
    if (login?.phase === 'confirmed') {
      if (current.verified) {
        detailText = '登录已核验 · ' + (current.verified_nickname || '当前账号');
        note = 'LoginInfo 与所选 QQ 账号一致，连接标记与当前会话绑定。';
      } else if (autoVerify.key === confirmedKey && autoVerify.attempts >= 3 && autoVerify.error) {
        detailText = '登录已确认 · 核验失败：' + autoVerify.error;
        note = '可点击「核验 QQ 登录」手动重试；不会自动重发消息。';
      } else if (autoVerify.running) {
        detailText = '登录已确认 · 正在核验 QQ 登录…';
        note = '通过当前桥接执行只读 LoginInfo 查询。';
      } else if (autoVerify.key === confirmedKey && autoVerify.error) {
        detailText = '登录已确认 · 准备重试核验：' + autoVerify.error;
      } else {
        detailText = '登录已确认 · 准备核验 QQ 登录…';
      }
    } else if (login?.detail) {
      detailText = loginDetailLabel(login.detail);
    } else if (meta) {
      detailText = meta.note;
    }
    if (loginError) detailText = loginError;
    const observed = login?.observed_unix_ms ? '观察到 ' + formatClock(login.observed_unix_ms) : '';
    const hasQr = Boolean(loginView?.login?.qr_png_base64);
    const canRefresh = Boolean(login) && !hasQr && login.phase !== 'confirmed';
    const key = JSON.stringify([
      stateText, detailText, note, observed, hasQr, canRefresh, busyAction,
      login?.phase, login?.revision, current.verified, current.verified_nickname,
      autoVerify.key, autoVerify.attempts, autoVerify.running, autoVerify.error,
    ]);
    if (renderedLoginKey !== key) {
      renderedLoginKey = key;
      setText(refs.loginState, stateText);
      setText(refs.loginDetail, detailText);
      refs.loginDetail.className = 'small' + (login?.phase === 'failed' || loginError ? ' danger-text' : ' muted');
      setText(refs.loginNote, note);
      setText(refs.loginObserved, observed);
      refs.loginRefresh.hidden = !canRefresh;
      refs.loginRefresh.disabled = busyAction !== '';
    }
    if (hasQr) {
      if (qrSource !== loginView.login.qr_png_base64) {
        qrSource = loginView.login.qr_png_base64;
        refs.qrImage.src = 'data:image/png;base64,' + qrSource;
      }
      refs.qrImage.hidden = false;
      refs.qrFrame.hidden = false;
    } else {
      clearQr();
      if (refs.qrFrame) refs.qrFrame.hidden = true;
    }
  }

  function renderInfo(current) {
    if (!refs) return;
    const spec = specs[current.account] || null;
    const key = JSON.stringify([current.account, current.running, current.phase, current.connection_id,
      current.cached_login, current.degraded_reason, current.pending_queries, current.pending_events,
      current.request_ledger, spec]);
    if (renderedInfoKey === key) return;
    renderedInfoKey = key;
    const rows = [];
    rows.push(infoRow('运行阶段', current.running ? phaseLabel(current.phase) : '已停止'));
    rows.push(infoRow('连接标记', current.connection_id || '未连接', 'mono'));
    rows.push(infoRow('上次确认身份', current.cached_login
      ? (current.cached_login.nickname || '未知昵称') + ' (' + current.cached_login.user_id + ') · 持久缓存'
      : '暂无持久登录缓存'));
    rows.push(infoRow('待处理', current.running
      ? current.pending_queries + ' 查询 · ' + current.pending_events + ' 事件 · 账本 ' + current.request_ledger
      : '—'));
    if (current.degraded_reason) rows.push(infoRow('降级原因', current.degraded_reason, 'danger-text'));
    if (spec) {
      rows.push(infoRow('数据目录', spec.data_dir, 'mono'));
      rows.push(infoRow('管道前缀', spec.pipe_prefix, 'mono'));
      rows.push(infoRow('模块基线', spec.module_baseline));
      rows.push(infoRow('期望客户端 PID', spec.expect_client_pid ? String(spec.expect_client_pid) : '0（不启用 PID 校验）'));
      const ports = spec.ports || {};
      const chips = [];
      for (const [name, label] of [['http', 'HTTP'], ['websocket', 'WS'], ['sse', 'SSE'], ['mcp', 'MCP']]) {
        if (ports[name]) chips.push(badge(label + ' · ' + ports[name], 'accent'));
      }
      rows.push(infoRow('协议端口', chips.length ? h('div', { class: 'port-chips' }, chips) : '未配置协议端口'));
    } else {
      rows.push(infoRow('配置详情', specsLoading || specTriedFor === null ? '读取中…' : '配置读取失败，可在配置页查看'));
    }
    rows.push(h('p', { class: 'field-hint', text: '“上次确认身份”来自磁盘缓存，不代表当前在线；只有当前连接的 LoginInfo 核验通过才显示为已核验。' }));
    setChildren(refs.infoList, rows);
  }

  function renderRecent(current) {
    if (!refs) return;
    const rows = current.running ? recentRows.slice(0, 8) : [];
    const key = JSON.stringify([current.account, current.running, rows]);
    if (renderedRecentKey === key) return;
    renderedRecentKey = key;
    if (!current.running) {
      setChildren(refs.recentList, h('p', { class: 'field-hint', text: '启动核心后可读取该账号的持久消息账本。' }));
      return;
    }
    if (!rows.length) {
      setChildren(refs.recentList, h('p', { class: 'field-hint', text: '暂无本地消息记录。新消息会自动显示。' }));
      return;
    }
    setChildren(refs.recentList, h('ul', { class: 'msg-mini-list' }, rows.map((row) => h('li', { class: 'msg-mini' },
      h('div', { class: 'msg-mini-meta' },
        badge(chatTypeLabels[row.chat_type] || row.chat_type, row.chat_type === 'group' ? 'accent' : 'info'),
        h('span', { text: row.peer }),
        h('span', { text: row.nickname || row.sender || '发送者未知' }),
        h('time', { text: formatTime(row.time) }),
        h('span', { class: 'faint', text: '#' + row.message_id }),
      ),
      h('p', { class: 'msg-mini-text', text: row.preview }),
    ))));
  }

  function renderDanger(current) {
    if (!refs) return;
    const count = overviewAccounts.length;
    const reason = current.running
      ? '请先停止此账号，再移除配置。'
      : count <= 1
        ? '至少保留一个账号配置。'
        : '移除仅修改账号配置，不会删除私有目录中的账本、凭据与媒体配置。';
    setChildren(refs.dangerCopy,
      h('h3', { text: '移除账号配置' }),
      h('p', { text: reason }),
    );
    refs.dangerAction.disabled = busyAction !== '' || current.running || count <= 1;
  }

  function renderList(accounts) {
    const key = JSON.stringify([accounts.map((item) => [item.account, describeAccount(item), item.session_active, item.verified, item.login?.phase]), selected, busyAction, addError]);
    if (renderedListKey === key) return;
    renderedListKey = key;
    setText(accountCount, String(accounts.length));
    const anyRunning = accounts.some((item) => item.running);
    if (!accounts.length) {
      setChildren(listEl, h('p', { class: 'field-hint', text: '尚未配置账号。首次使用时在下方添加一个 QQ 号。' }));
    } else setChildren(listEl, accounts.map((item) => {
      const status = describeAccount(item);
      return h('button', {
        type: 'button',
        class: 'account-item',
        attrs: { 'aria-pressed': String(item.account === selected) },
        on: { click: () => {
          selectAccount(item.account);
          const active = listEl.querySelector('[aria-pressed="true"]');
          if (active) active.focus();
        } },
        disabled: busyAction !== '',
      },
      dot(status.dot),
      h('span', { class: 'grow' },
        h('strong', { text: accountLabel(item.account) }),
        h('small', { text: status.label }),
      ),
      item.running ? badge('运行', 'success') : null);
    }));
    registerButton.disabled = busyAction !== '' || anyRunning;
    qqInput.disabled = busyAction !== '' || anyRunning;
    addHint.textContent = addError || (anyRunning
      ? '有账号正在运行；请先停止全部账号再添加。'
      : '添加后默认不绑定协议端口，可在配置页调整。');
    addHint.className = addError ? 'form-message' : 'field-hint';
  }

  async function ensureSpecs(accounts) {
    const signature = accounts.map((item) => item.account).join(',');
    if (!accounts.length || signature === specTriedFor || specsLoading) return;
    specTriedFor = signature;
    specsLoading = true;
    try {
      const raw = await ctx.api.configRaw();
      const parsed = JSON.parse(raw);
      const ids = accounts.map((item) => item.account);
      const next = {};
      (parsed.accounts || []).forEach((spec, index) => {
        const id = ids[index] || String(spec.account);
        next[id] = { ...spec, account: id };
      });
      specs = next;
    } catch {
      specs = {};
    } finally {
      specsLoading = false;
    }
    const latest = currentAccount();
    if (latest) {
      renderedInfoKey = '';
      renderInfo(latest);
    }
  }

  async function pollSelected() {
    if (polling || !selected || busyAction === 'start' || busyAction === 'stop' || busyAction === 'remove') return;
    const current = currentAccount();
    if (!current?.running) return;
    const generation = pollGeneration;
    const accountId = selected;
    const snapshot = current;
    polling = true;
    try {
      try {
        const result = await ctx.api.loginState(accountId);
        if (generation !== pollGeneration || selected !== accountId) return;
        loginView = result;
        loginError = '';
        renderLogin(snapshot);
        void maybeAutoVerify(snapshot);
      } catch (error) {
        if (error.status === 401) return;
        if (generation !== pollGeneration || selected !== accountId) return;
        loginView = null;
        loginError = error.status === 409 ? '' : (error.message || '读取登录状态失败');
        renderLogin(snapshot);
      }
      try {
        const result = await ctx.api.recentMessages(accountId);
        if (generation !== pollGeneration || selected !== accountId) return;
        recentRows = result.messages || [];
        renderRecent(snapshot);
      } catch (error) {
        if (error.status !== 401 && generation === pollGeneration && selected === accountId) {
          recentRows = [];
          renderRecent(snapshot);
        }
      }
    } finally {
      polling = false;
    }
  }

  async function maybeAutoVerify(snapshot) {
    const loginResult = loginView;
    const login = loginResult?.login;
    if (!login || login.phase !== 'confirmed') return;
    const connectionId = loginResult.connection_id || snapshot.connection_id;
    if (!connectionId) return;
    const latest = currentAccount();
    if (latest?.verified) return;
    const key = connectionId + ':' + login.revision;
    if (autoVerify.key !== key) {
      autoVerify.key = key;
      autoVerify.attempts = 0;
      autoVerify.nextAt = 0;
      autoVerify.error = '';
      autoVerify.running = false;
    }
    if (autoVerify.running || autoVerify.attempts >= 3 || Date.now() < autoVerify.nextAt) return;
    autoVerify.running = true;
    if (latest) renderLogin(latest);
    try {
      const result = await ctx.api.verifyLogin(snapshot.account);
      if (autoVerify.key === key && selected === snapshot.account) {
        autoVerify.attempts = 0;
        autoVerify.error = '';
        ctx.toast('QQ 登录已核验：' + (result.nickname || snapshot.account), 'success');
        await ctx.refresh({ quiet: true });
      }
    } catch (error) {
      if (autoVerify.key === key) {
        autoVerify.attempts++;
        autoVerify.error = error.message || '登录核验失败';
        autoVerify.nextAt = Date.now() + 1500;
      }
    } finally {
      autoVerify.running = false;
      const latestNow = currentAccount();
      if (selected === snapshot.account && latestNow) renderLogin(latestNow);
    }
  }

  async function startAccount(accountId) {
    if (busyAction) return;
    setBusy('start');
    try {
      await ctx.api.startAccount(accountId);
      await ctx.refresh({ quiet: true });
      loginView = null;
      loginError = '';
      ctx.toast('核心已启动。请等待已准入的 QQ 桥接连接。', 'success');
    } catch (error) {
      ctx.toast(error.message || '启动账号失败', 'error');
    } finally {
      busyAction = '';
      const latest = currentAccount();
      if (latest) {
        renderDetailHeader(latest);
        renderLogin(latest);
        renderDanger(latest);
        ensurePolling(latest);
      }
      renderList(overviewAccounts);
    }
  }

  async function stopAccount(accountId) {
    if (busyAction) return;
    const accepted = await ctx.confirm({
      title: '停止账号托管',
      message: '将停止 ' + accountLabel(accountId) + ' 的核心服务与协议监听。\n\n已入队请求不会自动重发，登录观察状态会被清除。',
      confirmLabel: '停止托管',
      danger: true,
    });
    if (!accepted) return;
    setBusy('stop');
    stopPolling();
    try {
      await ctx.api.stopAccount(accountId);
      clearQr();
      loginView = null;
      loginError = '';
      recentRows = [];
      await ctx.refresh({ quiet: true });
      ctx.toast('账号服务已停止。', 'success');
    } catch (error) {
      ctx.toast(error.message || '停止账号失败', 'error');
    } finally {
      busyAction = '';
      const latest = currentAccount();
      if (latest) {
        renderDetailHeader(latest);
        renderLogin(latest);
        renderRecent(latest);
        renderDanger(latest);
        ensurePolling(latest);
      }
      renderList(overviewAccounts);
    }
  }

  async function verifyManually() {
    if (busyAction || !selected) return;
    setBusy('verify');
    autoVerify.attempts = 0;
    autoVerify.error = '';
    try {
      const result = await ctx.api.verifyLogin(selected);
      autoVerify.key = (result.connection_id || '') + ':' + (loginView?.login?.revision ?? '');
      autoVerify.attempts = 0;
      autoVerify.error = '';
      ctx.toast('QQ 登录已核验：' + (result.nickname || selected), 'success');
      await ctx.refresh({ quiet: true });
    } catch (error) {
      ctx.toast(error.message || '登录核验失败', 'error');
    } finally {
      busyAction = '';
      const latest = currentAccount();
      if (latest) {
        renderDetailHeader(latest);
        renderLogin(latest);
        renderDanger(latest);
      }
    }
  }

  async function refreshQr() {
    if (busyAction || !selected) return;
    setBusy('refresh');
    try {
      await ctx.api.loginRefresh(selected);
      ctx.toast('已请求刷新二维码，请稍候。', 'success');
      setTimeout(() => { if (!document.hidden && selected) void pollSelected(); }, 600);
    } catch (error) {
      ctx.toast(error.message || '刷新二维码失败', 'error');
    } finally {
      busyAction = '';
      const latest = currentAccount();
      if (latest) {
        renderDetailHeader(latest);
        renderLogin(latest);
        renderDanger(latest);
      }
    }
  }

  async function removeAccount() {
    if (busyAction || !selected) return;
    const accountId = selected;
    const accepted = await ctx.confirm({
      title: '移除账号配置',
      message: '从配置中移除 ' + accountLabel(accountId) + '？\n\n不会删除私有目录中的账本、凭据与媒体配置。',
      confirmLabel: '移除配置',
      danger: true,
    });
    if (!accepted) return;
    setBusy('remove');
    stopPolling();
    try {
      await ctx.api.removeAccount(accountId);
      await ctx.refresh({ quiet: true });
      selected = '';
      ctx.session.selectedAccount = '';
      ctx.toast('已移除 ' + accountLabel(accountId) + ' 配置。', 'success');
      ctx.navigate('#/accounts');
    } catch (error) {
      ctx.toast(error.message || '移除账号失败', 'error');
    } finally {
      busyAction = '';
      if (selected) {
        const latest = currentAccount();
        if (latest) {
          renderDetailHeader(latest);
          renderDanger(latest);
        }
      }
    }
  }

  addForm.addEventListener('submit', async (event) => {
    event.preventDefault();
    if (busyAction) return;
    const value = qqInput.value.trim();
    if (!/^[1-9][0-9]{0,19}$/.test(value)) {
      addError = '请输入有效 QQ 号（不以 0 开头的数字）。';
      renderList(overviewAccounts);
      qqInput.focus();
      return;
    }
    addError = '';
    busyAction = 'add';
    renderList(overviewAccounts);
    try {
      await ctx.api.addAccount(value);
      qqInput.value = '';
      const overview = await ctx.refresh({ quiet: true });
      busyAction = '';
      ctx.toast('已添加 ' + accountLabel(value) + '。', 'success');
      if (overview?.accounts?.some((item) => item.account === value)) selectAccount(value);
      else update(ctx.store.get());
    } catch (error) {
      addError = error.message || '添加账号失败';
      ctx.toast(addError, 'error');
    } finally {
      busyAction = '';
      update(ctx.store.get());
    }
  });

  function update(state) {
    const overview = state.overview;
    if (!overview) return;
    overviewAccounts = overview.accounts || [];
    if (!selected || !overviewAccounts.some((item) => item.account === selected)) {
      const nextSelected = ctx.session.selectedAccount && overviewAccounts.some((item) => item.account === ctx.session.selectedAccount)
        ? ctx.session.selectedAccount
        : (overviewAccounts[0]?.account || '');
      if (nextSelected !== selected) {
        selected = nextSelected;
        ctx.session.selectedAccount = selected;
        if (selected) ctx.setAccountRoute(selected);
      }
    }
    account = currentAccount();
    renderList(overviewAccounts);
    void ensureSpecs(overviewAccounts);

    if (!account) {
      stopPolling();
      if (refs) {
        refs = null;
        renderedAccountId = '';
        detailPanel.replaceChildren(emptyState('选择或添加账号', '配置为空。在左侧添加 QQ 账号后即可启动托管。', null, '◎'));
      }
      return;
    }
    if (renderedAccountId !== account.account) {
      renderedAccountId = account.account;
      buildDetail(account);
    } else {
      renderDetailHeader(account);
      renderLogin(account);
      renderInfo(account);
      renderRecent(account);
      renderDanger(account);
    }
    ensurePolling(account);
  }

  function destroy() {
    stopPolling();
  }

  return { el, update, destroy };
}
