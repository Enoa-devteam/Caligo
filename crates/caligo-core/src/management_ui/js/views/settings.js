import { h, setChildren, setText, emptyState, accountLabel } from '../ui.js';

const PORT_FIELDS = [
  ['http', 'HTTP'], ['websocket', 'WebSocket'], ['sse', 'SSE'], ['mcp', 'MCP'],
];

export function createSettingsView(ctx) {
  const el = h('div', { class: 'page view-settings' });
  el.appendChild(h('div', { class: 'page-intro' },
    h('div', {},
      h('p', { class: 'eyebrow', text: 'SETTINGS' }),
      h('h2', { text: '配置管理' }),
      h('p', { text: '编辑管理器私有账号配置。保存由服务端严格校验、原子替换并磁盘回读；存在运行中账号时只读。' }),
    ),
    h('div', { class: 'row wrap' },
      h('a', { class: 'btn ghost small', href: '#/accounts', text: '前往账号页' }),
    ),
  ));

  let rawConfig = '';
  let jsonDraft = '';
  let configVersion = 1;
  let formAccounts = [];
  let formInputs = [];
  let formDirty = false;
  let jsonDirty = false;
  let loading = false;
  let saving = false;
  let loadError = '';
  let notice = { text: '', tone: 'info' };
  let tab = ctx.session.settingsTab === 'json' ? 'json' : 'form';
  let runningAccounts = [];
  let renderedRunningKey = '';
  let removeButtons = [];

  const noticeHost = h('div');
  const tabForm = h('button', { class: 'tab', type: 'button', text: '表单编辑', on: { click: () => switchTab('form') } });
  const tabJson = h('button', { class: 'tab', type: 'button', text: 'JSON 源码', on: { click: () => switchTab('json') } });
  const dirtyLabel = h('span', { class: 'small muted' });
  const reloadButton = h('button', { class: 'btn ghost small', type: 'button', text: '重新读取' });
  const saveButton = h('button', { id: 'save', class: 'btn primary small', type: 'button', text: '保存并回读' });
  const saveHint = h('p', { class: 'field-hint' });

  const formHost = h('div', { class: 'stack' });
  const jsonArea = h('textarea', {
    id: 'config', class: 'config-editor', spellcheck: 'false',
    attrs: { 'aria-label': '账号配置 JSON 源码' },
  });
  const jsonPane = h('div', { class: 'stack-sm' },
    h('label', { class: 'field' },
      h('span', { class: 'field-label', text: '账号配置 JSON（原始精度）' }),
      jsonArea,
      h('span', { class: 'field-hint', text: 'JSON 模式不会自动格式化，避免改变 64 位 QQ 号的原始写法；保存前会先检查 JSON 语法，再由服务端严格校验并原子写入。' }),
    ),
  );

  const panel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' },
      h('div', { class: 'row wrap' },
        h('div', { class: 'tabs', attrs: { role: 'tablist', 'aria-label': '配置编辑方式' } }, tabForm, tabJson),
        dirtyLabel,
      ),
      h('div', { class: 'row wrap' }, reloadButton, saveButton),
    ),
    h('div', { class: 'panel-body stack' }, formHost, jsonPane, saveHint),
  );

  el.appendChild(noticeHost);
  el.appendChild(panel);

  function hasAnyRunning() {
    return runningAccounts.length > 0;
  }

  function locked() {
    return loading || saving || hasAnyRunning();
  }

  function currentDirty() {
    return tab === 'form' ? formDirty : jsonDirty;
  }

  function rebuildFormFromRaw(raw, overview) {
    try {
      const parsed = JSON.parse(raw);
      configVersion = Number.isInteger(parsed.version) ? parsed.version : 1;
      const ids = (overview?.accounts || []).map((item) => item.account);
      const parsedAccounts = Array.isArray(parsed.accounts) ? parsed.accounts : [];
      formAccounts = parsedAccounts.map((spec, index) => ({
        account: ids[index] !== undefined ? ids[index] : String(spec.account ?? ''),
        data_dir: typeof spec.data_dir === 'string' ? spec.data_dir : '',
        pipe_prefix: typeof spec.pipe_prefix === 'string' ? spec.pipe_prefix : '',
        module_baseline: typeof spec.module_baseline === 'string' ? spec.module_baseline : '',
        expect_client_pid: spec.expect_client_pid === undefined ? '0' : String(spec.expect_client_pid),
        ports: Object.fromEntries(PORT_FIELDS.map(([key]) => [key, spec.ports?.[key] === null || spec.ports?.[key] === undefined ? '' : String(spec.ports[key])])),
      }));
      renderForm();
    } catch {
      formAccounts = [];
      renderForm();
    }
  }

  function markFormDirty() {
    formDirty = true;
    refreshControlState();
  }

  function renderForm() {
    formInputs = [];
    removeButtons = [];
    if (!formAccounts.length) {
      setChildren(formHost, emptyState(
        '当前配置没有账号',
        '管理配置至少需要一个 QQ 账号。请在账号页添加账号后再编辑配置。',
        h('button', { class: 'btn primary', type: 'button', text: '前往账号页', on: { click: () => ctx.navigate('#/accounts') } }),
        '＋',
      ));
      refreshControlState();
      return;
    }
    const cards = formAccounts.map((item, index) => {
      const textInput = (key, label, hint, extra = {}) => {
        const { full, ...inputProps } = extra;
        const input = h('input', { type: 'text', value: item[key], autocomplete: 'off', spellcheck: 'false', ...inputProps });
        input.addEventListener('input', () => { item[key] = input.value; markFormDirty(); });
        formInputs.push(input);
        return h('label', { class: 'field' + (full ? ' full' : '') },
          h('span', { class: 'field-label', text: label }), input,
          hint ? h('span', { class: 'field-hint', text: hint }) : null,
        );
      };
      const pidInput = h('input', {
        type: 'number', min: '0', max: '4294967295', step: '1', value: item.expect_client_pid,
      });
      pidInput.addEventListener('input', () => { item.expect_client_pid = pidInput.value; markFormDirty(); });
      formInputs.push(pidInput);

      const portInputs = PORT_FIELDS.map(([key, label]) => {
        const input = h('input', {
          type: 'number', min: '1', max: '65535', step: '1', value: item.ports[key], placeholder: '未配置',
          attrs: { 'aria-label': label + ' 端口' },
        });
        input.addEventListener('input', () => { item.ports[key] = input.value; markFormDirty(); });
        formInputs.push(input);
        return h('label', { class: 'field' },
          h('span', { class: 'field-label', text: label }), input);
      });

      const removeButton = h('button', {
        class: 'btn small danger-text', type: 'button', text: '从此配置移除',
        on: { click: () => {
          formAccounts.splice(index, 1);
          formDirty = true;
          renderForm();
        } },
      });
      removeButtons.push(removeButton);

      return h('article', { class: 'config-card' },
        h('div', { class: 'config-card-head' },
          h('div', { class: 'account-id' },
            h('span', { class: 'account-avatar', attrs: { 'aria-hidden': 'true' }, text: 'Q' }),
            h('div', {},
              h('strong', { text: accountLabel(item.account) }),
              h('small', { class: 'muted', text: '移除只影响配置草稿；保存后磁盘账本与凭据仍保留' }),
            ),
          ),
          removeButton,
        ),
        h('div', { class: 'config-form-grid' },
          textInput('data_dir', '数据目录 data_dir', 'root 下单层安全目录名，最长 64 字节'),
          textInput('pipe_prefix', '管道前缀 pipe_prefix', '短 ASCII 名称，最长 160 字节'),
          textInput('module_baseline', '模块基线 module_baseline', 'bridge Hello 核对用标签；不代替精确模块准入', { full: true }),
          h('label', { class: 'field' },
            h('span', { class: 'field-label', text: '期望客户端 PID expect_client_pid' }), pidInput,
            h('span', { class: 'field-hint', text: '0 表示不启用 PID 校验；control 仍使用鉴权' }),
          ),
          h('div', { class: 'port-grid' }, portInputs),
        ),
      );
    });
    setChildren(formHost, h('p', { class: 'field-hint', text: '账号 ID 在表单中只读以保留 64 位原始精度；新增或移除账号可分别通过「账号与登录」或下方按钮完成。' }), cards);
    refreshControlState();
  }

  function applyLockToForm() {
    const disabled = locked();
    for (const input of formInputs) input.disabled = disabled;
    for (const button of removeButtons) button.disabled = disabled || formAccounts.length <= 1;
  }

  function renderNotice() {
    let text = '';
    let tone = 'info';
    if (loadError) { text = loadError; tone = 'warn'; }
    else if (saving) { text = '正在校验、保存并回读配置…'; tone = 'info'; }
    else if (notice.text) { text = notice.text; tone = notice.tone; }
    else if (hasAnyRunning()) {
      text = '有账号正在运行（' + runningAccounts.map(accountLabel).join('、') + '）：配置只读，请先停止全部账号再保存。';
      tone = 'warn';
    }
    if (!text) {
      noticeHost.replaceChildren();
      return;
    }
    setChildren(noticeHost, h('p', { class: 'form-message ' + tone, text }));
  }

  function refreshControlState() {
    tabForm.setAttribute('aria-selected', String(tab === 'form'));
    tabJson.setAttribute('aria-selected', String(tab === 'json'));
    formHost.hidden = tab !== 'form';
    jsonPane.hidden = tab !== 'json';
    applyLockToForm();
    jsonArea.disabled = locked();
    reloadButton.disabled = loading || saving;
    const dirty = currentDirty();
    const noFormAccounts = tab === 'form' && formAccounts.length === 0;
    saveButton.disabled = locked() || !dirty || noFormAccounts;
    saveButton.textContent = saving ? '保存中…' : '保存并回读';
    if (loading) {
      setChildren(dirtyLabel, h('span', { class: 'small muted', text: '正在读取配置…' }));
    } else if (dirty) {
      setChildren(dirtyLabel, h('span', { class: 'small muted' }, h('span', { class: 'dirty-dot' }), '有未保存修改'));
    } else {
      setText(dirtyLabel, '与磁盘配置同步');
    }
    let hint = '';
    if (hasAnyRunning()) hint = '运行中账号会阻止配置写入，避免替换活动 daemon 的配置基线。';
    else if (tab === 'form' && formDirty) hint = '表单模式按原始 64 位账号 ID 构造 JSON；保存后以服务端回读结果为准。';
    else if (tab === 'json' && jsonDirty) hint = 'JSON 模式直接提交当前文本；切换标签不会丢弃各自草稿，保存后互相同步。';
    else if (tab === 'form' && jsonDirty) hint = 'JSON 源码有未保存修改；保存表单后会用服务端回读结果覆盖 JSON 草稿。';
    else if (tab === 'json' && formDirty) hint = '表单有未保存修改；保存表单后才会同步到 JSON 源码。';
    else hint = '写入使用 accounts.json 临时文件 + 原子替换 + 磁盘回读校验；任何一步失败都不会显示保存成功。';
    setText(saveHint, hint);
    renderNotice();
  }

  function switchTab(next) {
    if (tab === next) return;
    tab = next;
    ctx.session.settingsTab = next;
    if (next === 'json' && !jsonDirty) {
      jsonArea.value = rawConfig;
      jsonDraft = rawConfig;
    }
    refreshControlState();
  }

  function parsePort(value, label) {
    const trimmed = String(value ?? '').trim();
    if (trimmed === '') return null;
    if (!/^\d+$/.test(trimmed)) throw new Error(label + ' 必须是 1-65535 的整数或留空');
    const number = Number(trimmed);
    if (!Number.isInteger(number) || number < 1 || number > 65535) throw new Error(label + ' 必须是 1-65535 的整数或留空');
    return number;
  }

  function buildFormJson() {
    const parts = formAccounts.map((item) => {
      if (!/^[1-9][0-9]{0,19}$/.test(item.account)) throw new Error('QQ 账号 ID 无效');
      if (!item.data_dir.trim()) throw new Error('QQ ' + item.account + ' 的 data_dir 必填');
      if (!item.pipe_prefix.trim()) throw new Error('QQ ' + item.account + ' 的 pipe_prefix 必填');
      if (!item.module_baseline.trim()) throw new Error('QQ ' + item.account + ' 的 module_baseline 必填');
      const pidText = String(item.expect_client_pid ?? '').trim() || '0';
      if (!/^\d+$/.test(pidText) || Number(pidText) > 4294967295) {
        throw new Error('QQ ' + item.account + ' 的 expect_client_pid 必须在 0-4294967295 之间');
      }
      const ports = {};
      for (const [key, label] of PORT_FIELDS) ports[key] = parsePort(item.ports[key], 'QQ ' + item.account + ' 的 ' + label + ' 端口');
      return '    {' +
        '"account":' + item.account +
        ',"data_dir":' + JSON.stringify(item.data_dir) +
        ',"pipe_prefix":' + JSON.stringify(item.pipe_prefix) +
        ',"module_baseline":' + JSON.stringify(item.module_baseline) +
        ',"expect_client_pid":' + Number(pidText) +
        ',"ports":{' +
          '"http":' + (ports.http === null ? 'null' : ports.http) +
          ',"websocket":' + (ports.websocket === null ? 'null' : ports.websocket) +
          ',"sse":' + (ports.sse === null ? 'null' : ports.sse) +
          ',"mcp":' + (ports.mcp === null ? 'null' : ports.mcp) +
        '}}';
    });
    return '{\n  "version": ' + configVersion + ',\n  "accounts": [\n' + parts.join(',\n') + '\n  ]\n}\n';
  }

  async function saveRaw(body, sourceLabel) {
    if (locked()) return;
    saving = true;
    notice = { text: '', tone: 'info' };
    refreshControlState();
    try {
      const saved = await ctx.api.saveConfigRaw(body);
      rawConfig = saved;
      jsonDraft = saved;
      jsonArea.value = saved;
      jsonDirty = false;
      await ctx.refresh({ quiet: true });
      rebuildFormFromRaw(saved, ctx.store.get().overview);
      formDirty = false;
      notice = { text: sourceLabel + '已保存、替换并磁盘回读成功。', tone: 'good' };
      ctx.toast('账号配置已保存并回读。', 'success');
    } catch (error) {
      notice = { text: (error.message || '配置保存失败'), tone: 'warn' };
      ctx.toast(notice.text, 'error');
    } finally {
      saving = false;
      renderNotice();
      refreshControlState();
    }
  }

  async function saveCurrent() {
    if (locked() || !currentDirty()) return;
    if (tab === 'form') {
      if (!formAccounts.length) {
        ctx.toast('配置至少需要一个账号。', 'error');
        return;
      }
      let body;
      try { body = buildFormJson(); }
      catch (error) {
        notice = { text: error.message, tone: 'warn' };
        ctx.toast(error.message, 'error');
        renderNotice();
        return;
      }
      await saveRaw(body, '表单配置');
      return;
    }
    const body = jsonArea.value;
    try { JSON.parse(body); }
    catch (error) {
      notice = { text: 'JSON 语法错误：' + error.message, tone: 'warn' };
      ctx.toast('JSON 语法错误，请修正后再保存。', 'error');
      renderNotice();
      return;
    }
    await saveRaw(body, 'JSON 源码');
  }

  async function loadConfig() {
    loading = true;
    loadError = '';
    refreshControlState();
    try {
      const raw = await ctx.api.configRaw();
      rawConfig = raw;
      jsonDraft = raw;
      jsonArea.value = raw;
      jsonDirty = false;
      rebuildFormFromRaw(raw, ctx.store.get().overview);
      formDirty = false;
      notice = { text: '', tone: 'info' };
    } catch (error) {
      if (error.status !== 401) {
        loadError = error.message || '读取配置失败';
        notice = { text: '', tone: 'info' };
      }
    } finally {
      loading = false;
      refreshControlState();
    }
  }

  reloadButton.addEventListener('click', async () => {
    if (loading || saving) return;
    if (formDirty || jsonDirty) {
      const accepted = await ctx.confirm({
        title: '放弃未保存修改',
        message: '重新读取会丢弃当前表单与 JSON 草稿中的未保存修改。',
        confirmLabel: '重新读取',
        danger: false,
      });
      if (!accepted) return;
    }
    formDirty = false;
    jsonDirty = false;
    await loadConfig();
  });
  saveButton.addEventListener('click', () => void saveCurrent());
  jsonArea.addEventListener('input', () => {
    jsonDraft = jsonArea.value;
    jsonDirty = jsonDraft !== rawConfig;
    refreshControlState();
  });

  function update(state) {
    const overview = state.overview;
    if (!overview) return;
    const nextRunning = (overview.accounts || []).filter((item) => item.running).map((item) => item.account);
    const key = nextRunning.join(',');
    if (key !== renderedRunningKey) {
      renderedRunningKey = key;
      runningAccounts = nextRunning;
      if (hasAnyRunning()) {
        notice = { text: '', tone: 'info' };
        // In-memory drafts are preserved, but inputs lock until all accounts stop.
      }
      refreshControlState();
    }
  }

  void loadConfig();

  return { el, update };
}
