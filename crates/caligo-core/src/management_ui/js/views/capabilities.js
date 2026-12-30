import {
  h, setChildren, setText, badge, emptyState, selectField, debounce, describeAccount,
  schemaTemplate, pretty, formatDuration, accountLabel,
} from '../ui.js';

function handlerLabel(handler) {
  if (!handler) return 'unknown';
  if (handler.kind === 'send') {
    return 'send · ' + handler.target + (handler.allow_async ? ' · async' : '');
  }
  return String(handler.kind || 'unknown').replaceAll('_', ' ');
}

function schemaBrief(schema) {
  const properties = schema?.properties || {};
  const keys = Object.keys(properties);
  if (!keys.length) return '无参数';
  const required = new Set(Array.isArray(schema?.required) ? schema.required : []);
  return '参数：' + keys.map((key) => required.has(key) ? key + '*' : key).join('、');
}

export function createCapabilitiesView(ctx) {
  const el = h('div', { class: 'page view-capabilities' });
  el.appendChild(h('div', { class: 'page-intro' },
    h('div', {},
      h('p', { class: 'eyebrow', text: 'CAPABILITIES & ACTIONS' }),
      h('h2', { text: '能力与调试' }),
      h('p', { text: '查看当前 ACTION_REGISTRY 声明，并通过与管理 API、HTTP、WS、MCP 相同的共享动作层执行动作。写操作需显式确认，失败按真实错误码返回。' }),
    ),
  ));

  let overviewAccounts = [];
  let selected = ctx.session.capabilityAccount || '';
  let capData = null;
  let capAccount = '';
  let capLoading = false;
  let capError = '';
  let capGeneration = 0;
  let actionName = '';
  let resultData = null;
  let resultElapsed = null;
  let executing = false;
  let accountsSnapshot = '';
  let listKey = '';
  let lastRunning = null;
  const cache = new Map();

  const accountSelect = h('select', { attrs: { 'aria-label': '选择账号' } });
  const reloadCaps = h('button', { class: 'btn small', type: 'button', text: '重新读取声明' });
  const accountHint = h('p', { class: 'field-hint' });
  const topBar = h('section', { class: 'panel-flat' },
    h('div', { class: 'panel-body row wrap between' },
      h('label', { class: 'field' },
        h('span', { class: 'field-label', text: '账号上下文' }),
        accountSelect,
      ),
      h('div', { class: 'row wrap' }, accountHint, reloadCaps),
    ),
  );
  el.appendChild(topBar);

  const searchInput = h('input', {
    type: 'search', placeholder: '搜索动作名、别名或 handler…',
    autocomplete: 'off', spellcheck: 'false', attrs: { 'aria-label': '搜索动作' },
  });
  const permSelect = selectField([
    { value: '', label: '全部权限' },
    { value: 'read', label: '只读 read' },
    { value: 'write', label: '写入 write' },
  ], '', { attrs: { 'aria-label': '权限筛选' } });
  const countBadge = badge('0 项', 'accent');
  const backendNotice = h('p', { class: 'field-hint', text: '声明来自静态 ACTION_REGISTRY；后端状态为 unknown，实际可用性由执行结果与当前桥接能力决定，不显示假启用。' });
  const listHost = h('div', { class: 'cap-list' });
  const leftPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' },
      h('div', {}, h('h2', { text: '已声明动作' }), backendNotice),
      countBadge,
    ),
    h('div', { class: 'panel-body stack' },
      h('div', { class: 'filter-bar' },
        h('label', { class: 'field grow' }, h('span', { class: 'field-label', text: '搜索' }), searchInput),
        h('label', { class: 'field' }, h('span', { class: 'field-label', text: '权限' }), permSelect),
      ),
      listHost,
    ),
  );

  const actionSelect = h('select', { attrs: { 'aria-label': '选择动作' } });
  const actionPermission = badge('—', '');
  const schemaPre = h('pre');
  const schemaDetailsLabel = h('summary', { text: '查看输入 JSON Schema' });
  const paramsInput = h('textarea', {
    class: 'config-editor action-params', spellcheck: 'false', attrs: { 'aria-label': '动作参数 JSON' },
  });
  const templateButton = h('button', { class: 'btn small', type: 'button', text: '填入 schema 模板' });
  const confirmCheck = h('input', { type: 'checkbox' });
  const confirmLine = h('label', { class: 'check-line' },
    confirmCheck,
    h('span', { text: '我确认这是写操作，会作用于真实 QQ 会话；动作失败或结果未知时不会自动重发。' }),
  );
  const runButton = h('button', { class: 'btn primary', type: 'button', text: '执行动作' });
  const actionHint = h('p', { class: 'field-hint' });
  const resultHost = h('div', { class: 'result-box', hidden: true });
  const actionPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' },
      h('div', {}, h('h2', { text: '动作调试' }), h('p', { class: 'small muted', text: '与管理 API 共享同一 registry 与发送链路' })),
      actionPermission,
    ),
    h('div', { class: 'panel-body action-console' },
      h('label', { class: 'field' }, h('span', { class: 'field-label', text: 'OneBot 动作' }), actionSelect),
      h('details', {}, schemaDetailsLabel, schemaPre),
      h('label', { class: 'field' },
        h('span', { class: 'field-label', text: '参数 JSON' }),
        paramsInput,
        h('span', { class: 'field-hint', text: '必须是 JSON 对象。模板只提供结构，请手动核对 QQ 号、群号与消息内容。' }),
      ),
      h('div', { class: 'template-row' }, templateButton, actionHint),
      confirmLine,
      h('div', { class: 'row wrap' }, runButton),
      resultHost,
    ),
  );
  const boundaryPanel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' }, h('h2', { text: '调试边界' })),
    h('div', { class: 'panel-body stack-sm' },
      h('p', { class: 'small muted', text: '只读动作直接执行；写动作必须勾选确认并在弹窗中二次确认。后端还会再次要求 confirm=true，避免误触。' }),
      h('p', { class: 'small muted', text: '动作执行结果原样展示 status / retcode / data / wording。桥接未连接、能力不支持或回执不匹配时返回真实失败，不文本回退、不伪装成功。' }),
      h('p', { class: 'small muted', text: '发送动作可能已经在 QQ 侧生效但回执未知（例如 1501）；不要重复点击，先核对账号页与消息账本。' }),
    ),
  );

  const right = h('div', { class: 'stack' }, actionPanel, boundaryPanel);
  el.appendChild(h('div', { class: 'cap-layout' }, leftPanel, right));

  function currentAccount() {
    return overviewAccounts.find((item) => item.account === selected) || null;
  }

  function currentDef() {
    return capData?.declared?.find((item) => item.name === actionName) || null;
  }

  function updateAccountBar() {
    const account = currentAccount();
    if (!account) {
      setText(accountHint, overviewAccounts.length ? '请选择一个账号。' : '尚未配置账号，声明仍可阅读但无法执行动作。');
    } else {
      const status = describeAccount(account);
      accountHint.textContent = account.running
        ? '动作发送到 ' + accountLabel(account.account) + ' · ' + status.label
        : '账号 ' + accountLabel(account.account) + ' 未运行；声明可查看，动作需先启动核心。';
    }
    reloadCaps.disabled = !account || capLoading;
  }

  function renderCapList() {
    if (!capData) {
      if (capLoading) setChildren(listHost, h('div', { class: 'loading-state', text: '正在读取动作声明…' }));
      else if (capError) {
        setChildren(listHost, emptyState('无法读取动作声明', capError,
          h('button', { class: 'btn primary', type: 'button', text: '重试', on: { click: () => void loadCapabilities(true) } }), '!'));
      } else {
        setChildren(listHost, emptyState('选择账号', '选择账号后读取 ACTION_REGISTRY 声明。', null, '⌘'));
      }
      return;
    }
    const declared = capData.declared || [];
    const readCount = declared.filter((item) => item.permission === 'read').length;
    const writeCount = declared.filter((item) => item.permission === 'write').length;
    const needle = searchInput.value.trim().toLowerCase();
    const permission = permSelect.value;
    const filtered = declared.filter((item) => {
      if (permission && item.permission !== permission) return false;
      if (!needle) return true;
      const haystack = JSON.stringify([item.name, item.canonical, item.handler, item.input_schema]).toLowerCase();
      return haystack.includes(needle);
    });
    const key = JSON.stringify([capAccount, readCount, writeCount, needle, permission, filtered.map((item) => item.name), actionName]);
    if (key === listKey) return;
    listKey = key;
    setText(countBadge, '共 ' + declared.length + ' 项 · 读 ' + readCount + ' / 写 ' + writeCount);
    if (!filtered.length) {
      setChildren(listHost, emptyState('没有匹配的动作', '调整搜索或权限筛选后重试。', null, '⌕'));
      return;
    }
    setChildren(listHost, filtered.map((item) => {
      const isSelected = item.name === actionName;
      const canonical = item.canonical && item.canonical !== item.name
        ? badge('别名 → ' + item.canonical, 'info')
        : null;
      return h('article', { class: 'cap-item' + (isSelected ? ' selected' : '') },
        h('div', { class: 'cap-head' },
          h('div', { class: 'row wrap' },
            h('span', { class: 'cap-name', text: item.name }),
            badge(item.permission === 'write' ? 'write' : 'read', item.permission === 'write' ? 'warning' : 'info'),
            canonical,
          ),
          h('button', {
            class: 'btn small' + (isSelected ? ' primary' : ''), type: 'button', text: isSelected ? '调试中' : '用于调试',
            on: { click: () => selectAction(item.name, true, true) },
          }),
        ),
        h('p', { class: 'cap-desc', text: 'handler：' + handlerLabel(item.handler) + ' · ' + schemaBrief(item.input_schema) }),
      );
    }));
  }

  function populateActionSelect() {
    const declared = capData?.declared || [];
    if (!declared.length) {
      setChildren(actionSelect, h('option', { value: '', text: '无可用声明' }));
      actionSelect.disabled = true;
      return;
    }
    actionSelect.disabled = false;
    const previous = actionName;
    setChildren(actionSelect, declared.map((item) => h('option', {
      value: item.name,
      text: item.name + (item.permission === 'write' ? '  [write]' : '  [read]'),
    })));
    if (declared.some((item) => item.name === previous)) actionName = previous;
    else actionName = declared.find((item) => item.name === 'get_version_info')?.name || declared[0].name;
    actionSelect.value = actionName;
  }

  function updateActionControls() {
    const account = currentAccount();
    const definition = currentDef();
    const hasDefinition = Boolean(definition);
    const isWrite = definition?.permission === 'write';
    actionSelect.disabled = !capData?.declared?.length || executing;
    paramsInput.disabled = !hasDefinition || executing;
    templateButton.disabled = !hasDefinition || executing;
    confirmCheck.disabled = !isWrite || executing;
    confirmLine.hidden = !isWrite;
    runButton.disabled = !hasDefinition || executing || !account?.running || (isWrite && !confirmCheck.checked);
    if (executing) {
      runButton.textContent = '执行中…';
      setText(actionHint, '正在等待真实动作结果…');
      return;
    }
    runButton.textContent = '执行动作';
    if (!hasDefinition) setText(actionHint, '没有可执行的动作。');
    else if (!account) setText(actionHint, '先选择一个已配置账号。');
    else if (!account.running) setText(actionHint, '需先启动账号核心；本页不会自动启动。');
    else if (!account.session_active) setText(actionHint, '桥接尚未连接：动作会返回真实 NotReady 等错误，不会伪造成功。');
    else setText(actionHint, isWrite ? '写操作：勾选左侧确认后执行，并会再次弹窗确认。' : '只读动作：直接通过当前桥接执行。');
  }

  function renderActionDetails({ applyTemplate = false } = {}) {
    const definition = currentDef();
    if (!definition) {
      setText(actionPermission, '—');
      actionPermission.className = 'badge';
      schemaDetailsLabel.textContent = '无动作';
      setText(schemaPre, '');
      setChildren(actionPermission);
      updateActionControls();
      return;
    }
    setChildren(actionPermission, definition.name + ' · ' + definition.permission);
    actionPermission.className = 'badge ' + (definition.permission === 'write' ? 'tone-warning' : 'tone-info');
    schemaDetailsLabel.textContent = '查看输入 JSON Schema · ' + schemaSummaryText(definition.input_schema);
    setText(schemaPre, pretty(definition.input_schema));
    if (applyTemplate) {
      paramsInput.value = schemaTemplate(definition.input_schema);
      confirmCheck.checked = false;
    }
    actionSelect.value = actionName;
    updateActionControls();
  }

  function schemaSummaryText(schema) {
    const properties = schema?.properties || {};
    const keys = Object.keys(properties);
    return keys.length ? keys.join(', ') : '无参数';
  }

  function selectAction(name, applyTemplate, scrollToConsole = false) {
    if (!capData?.declared?.some((item) => item.name === name)) return;
    actionName = name;
    actionSelect.value = name;
    resultData = null;
    resultElapsed = null;
    renderResult();
    renderActionDetails({ applyTemplate });
    renderCapList();
    if (scrollToConsole && window.innerWidth < 1180) {
      actionPanel.scrollIntoView({ behavior: 'smooth', block: 'start' });
    }
  }

  function renderResult() {
    if (!resultData) {
      resultHost.hidden = true;
      setChildren(resultHost);
      return;
    }
    resultHost.hidden = false;
    if (resultData.error) {
      setChildren(resultHost,
        h('div', { class: 'result-meta' },
          badge('请求失败', 'danger'),
          h('span', { class: 'small muted', text: resultElapsed === null ? '' : '耗时 ' + formatDuration(resultElapsed) }),
        ),
        h('p', { class: 'form-message', text: resultData.error }),
      );
      return;
    }
    const response = resultData.response || {};
    const ok = response.status === 'ok' || response.status === 'async';
    const tone = response.status === 'ok' ? 'success' : response.status === 'async' ? 'info' : 'warning';
    const wording = response.wording ? h('p', { class: 'form-message' + (ok ? ' good' : ' warn'), text: response.wording }) : null;
    setChildren(resultHost,
      h('div', { class: 'result-meta' },
        badge('status · ' + (response.status || 'unknown'), tone),
        badge('retcode · ' + (response.retcode ?? '—'), ok ? 'success' : 'warning'),
        h('span', { class: 'small muted', text: resultData.action + ' · ' + resultData.permission }),
        h('span', { class: 'small faint', text: resultElapsed === null ? '' : '耗时 ' + formatDuration(resultElapsed) }),
      ),
      wording,
      h('pre', { text: pretty(response) }),
    );
  }

  async function loadCapabilities(force = false) {
    const account = currentAccount();
    if (!account) {
      capData = null;
      capAccount = '';
      capError = '';
      populateActionSelect();
      renderCapList();
      renderActionDetails();
      updateAccountBar();
      return;
    }
    if (!force && cache.has(account.account)) {
      capData = cache.get(account.account);
      capAccount = account.account;
      capError = '';
      const wasEmpty = !actionName;
      populateActionSelect();
      if (wasEmpty || !actionName) actionName = capData.declared?.find((item) => item.name === 'get_version_info')?.name || capData.declared?.[0]?.name || '';
      renderCapList();
      renderActionDetails({ applyTemplate: true });
      updateAccountBar();
      return;
    }
    const generation = ++capGeneration;
    capLoading = true;
    capError = '';
    capData = null;
    capAccount = account.account;
    listKey = '';
    renderCapList();
    updateAccountBar();
    try {
      const data = await ctx.api.capabilities(account.account);
      if (generation !== capGeneration) return;
      capData = data;
      cache.set(account.account, data);
      populateActionSelect();
      renderCapList();
      renderActionDetails({ applyTemplate: true });
    } catch (error) {
      if (generation !== capGeneration || error.status === 401) return;
      capError = error.message || '读取动作声明失败';
      capData = null;
      renderCapList();
      renderActionDetails();
    } finally {
      if (generation === capGeneration) {
        capLoading = false;
        renderCapList();
        updateAccountBar();
      }
    }
  }

  function syncAccounts(state) {
    overviewAccounts = state.overview?.accounts || [];
    const signature = JSON.stringify(overviewAccounts.map((item) => [item.account, item.running]));
    const previousSelected = selected;
    if (!selected || !overviewAccounts.some((item) => item.account === selected)) {
      selected = overviewAccounts.find((item) => item.running)?.account || overviewAccounts[0]?.account || '';
      ctx.session.capabilityAccount = selected;
    }
    if (signature !== accountsSnapshot) {
      accountsSnapshot = signature;
      setChildren(accountSelect, overviewAccounts.map((item) => h('option', {
        value: item.account,
        text: accountLabel(item.account) + (item.running ? '' : ' · 已停止'),
      })));
      if (!overviewAccounts.length) accountSelect.appendChild(h('option', { value: '', text: '暂无账号' }));
      accountSelect.value = selected;
      if (previousSelected !== selected) {
        actionName = '';
        resultData = null;
        resultElapsed = null;
        renderResult();
        void loadCapabilities(false);
      } else if (capAccount !== selected && !capLoading) {
        updateAccountBar();
        renderCapList();
        renderActionDetails();
        void loadCapabilities(false);
      } else {
        updateAccountBar();
        renderCapList();
        renderActionDetails();
      }
    } else {
      accountSelect.value = selected;
      if (capAccount !== selected && !capLoading) {
        actionName = '';
        resultData = null;
        resultElapsed = null;
        renderResult();
        void loadCapabilities(false);
      } else {
        updateAccountBar();
        renderCapList();
        if (!capData && !capLoading) renderActionDetails();
      }
    }
    const running = Boolean(currentAccount()?.running);
    if (running !== lastRunning) {
      lastRunning = running;
      updateActionControls();
    }
  }

  async function executeAction() {
    if (executing) return;
    const account = currentAccount();
    const definition = currentDef();
    if (!account || !definition) return;
    if (!account.running) { ctx.toast('请先启动账号核心。', 'error'); return; }
    let params;
    try {
      params = JSON.parse(paramsInput.value || '{}');
    } catch (error) {
      setText(actionHint, '参数不是合法 JSON：' + error.message);
      ctx.toast('参数不是合法 JSON。', 'error');
      paramsInput.focus();
      return;
    }
    if (!params || typeof params !== 'object' || Array.isArray(params)) {
      setText(actionHint, '参数必须是 JSON 对象（不能是数组或标量）。');
      ctx.toast('参数必须是 JSON 对象。', 'error');
      paramsInput.focus();
      return;
    }
    const isWrite = definition.permission === 'write';
    if (isWrite && !confirmCheck.checked) {
      ctx.toast('请先勾选写操作确认。', 'error');
      return;
    }
    if (isWrite) {
      const preview = JSON.stringify(params, null, 2);
      const accepted = await ctx.confirm({
        title: '确认执行写操作',
        message: '即将通过共享 OneBot 动作层对 ' + accountLabel(account.account) + ' 执行：\n' + definition.name +
          '\n\n参数：\n' + (preview.length > 1400 ? preview.slice(0, 1400) + '\n…' : preview) +
          '\n\n动作不会自动重发。',
        confirmLabel: '执行写操作',
        danger: true,
      });
      if (!accepted) return;
    }
    const accountId = account.account;
    const action = definition.name;
    executing = true;
    resultData = null;
    resultElapsed = null;
    renderResult();
    renderActionDetails();
    const started = performance.now();
    try {
      const result = await ctx.api.executeAction(accountId, action, params, isWrite);
      resultElapsed = performance.now() - started;
      resultData = result;
      confirmCheck.checked = false;
      if (result.response?.status === 'ok') {
        ctx.toast('动作执行成功：' + action, 'success');
      } else if (result.response?.status === 'async') {
        ctx.toast('动作已异步受理：' + action, 'info');
      } else {
        ctx.toast('动作返回失败：' + (result.response?.wording || ('retcode ' + result.response?.retcode)), 'error');
      }
      await ctx.refresh({ quiet: true });
    } catch (error) {
      resultElapsed = performance.now() - started;
      resultData = { error: error.message || '动作执行失败' };
      ctx.toast(resultData.error, 'error');
    } finally {
      executing = false;
      renderResult();
      renderActionDetails();
      resultHost.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    }
  }

  accountSelect.addEventListener('change', () => {
    selected = accountSelect.value;
    ctx.session.capabilityAccount = selected;
    actionName = '';
    resultData = null;
    resultElapsed = null;
    cache.delete(selected);
    renderResult();
    void loadCapabilities(true);
  });
  reloadCaps.addEventListener('click', () => {
    if (selected) cache.delete(selected);
    void loadCapabilities(true);
  });
  actionSelect.addEventListener('change', () => selectAction(actionSelect.value, true, false));
  templateButton.addEventListener('click', () => {
    const definition = currentDef();
    if (definition) paramsInput.value = schemaTemplate(definition.input_schema);
  });
  confirmCheck.addEventListener('change', updateActionControls);
  runButton.addEventListener('click', () => void executeAction());
  const filtered = () => { listKey = ''; renderCapList(); };
  searchInput.addEventListener('input', debounce(filtered, 180));
  permSelect.addEventListener('change', filtered);

  function update(state) {
    if (!state.overview) return;
    syncAccounts(state);
  }

  function destroy() {
    capGeneration++;
  }

  return { el, update, destroy };
}
