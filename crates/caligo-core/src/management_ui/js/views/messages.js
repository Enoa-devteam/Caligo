import {
  h, setChildren, setText, badge, emptyState, selectField, debounce,
  formatTime, chatTypeLabels, messageKindLabels, accountLabel,
} from '../ui.js';

const PAGE_LIMIT = 50;
const KIND_OPTIONS = [
  ['', '全部类型'], ['text', '文本'], ['image', '图片'], ['record', '语音'], ['video', '视频'],
  ['file', '文件'], ['forward', '合并转发'], ['face', '表情'], ['at', '提及'], ['reply', '回复'],
  ['json', '卡片'], ['markdown', 'Markdown'], ['mixed', '混合'], ['unknown', '未知'],
];

function kindTone(kind) {
  switch (kind) {
    case 'image': case 'video': case 'file': case 'forward': return 'accent';
    case 'record': case 'face': return 'info';
    case 'reply': case 'at': return 'warning';
    case 'mixed': return 'danger';
    default: return '';
  }
}

export function createMessagesView(ctx) {
  const el = h('div', { class: 'page view-messages' });
  el.appendChild(h('div', { class: 'page-intro' },
    h('div', {},
      h('p', { class: 'eyebrow', text: 'MESSAGES' }),
      h('h2', { text: '消息记录' }),
      h('p', { text: '只读检索运行中账号的持久消息账本。支持会话类型、消息类型、关键词与游标分页；不会触发任何发送。' }),
    ),
  ));

  let overviewAccounts = [];
  let selected = ctx.session.messageAccount || '';
  let chatType = '';
  let kind = '';
  let search = '';
  let rows = [];
  let total = 0;
  let matched = 0;
  let hasMore = false;
  let nextBeforeId = null;
  let loading = false;
  let stopped = false;
  let error = '';
  let generation = 0;
  let loadedPages = 1;
  let autoTimer = null;
  let accountsSnapshot = '';
  let renderedRowsKey = '';
  let renderedSummary = '';
  let renderedEmptyKey = '';

  const accountSelect = h('select', { attrs: { 'aria-label': '选择账号' } });
  const chatSelect = selectField([
    { value: '', label: '全部会话' },
    { value: 'group', label: '群聊' },
    { value: 'private', label: '私聊' },
  ], '', { attrs: { 'aria-label': '会话类型' } });
  const kindSelect = selectField(KIND_OPTIONS.map(([value, label]) => ({ value, label })), '', {
    attrs: { 'aria-label': '消息类型' },
  });
  const searchInput = h('input', {
    type: 'search', placeholder: '搜索正文、昵称、QQ 号或会话…',
    autocomplete: 'off', spellcheck: 'false', attrs: { 'aria-label': '搜索消息' },
  });
  const refreshButton = h('button', { class: 'btn small', type: 'button', text: '刷新' });
  const summaryText = h('p', { class: 'small muted' });
  const listHost = h('div');
  const loadMoreHost = h('div', { class: 'load-more', hidden: true });
  const loadMoreButton = h('button', { class: 'btn small', type: 'button', text: '加载更早消息' });
  loadMoreHost.appendChild(loadMoreButton);

  const filters = h('div', { class: 'filters' },
    h('label', { class: 'field' }, h('span', { class: 'field-label', text: '账号' }), accountSelect),
    h('label', { class: 'field' }, h('span', { class: 'field-label', text: '会话' }), chatSelect),
    h('label', { class: 'field' }, h('span', { class: 'field-label', text: '类型' }), kindSelect),
    h('label', { class: 'field search' }, h('span', { class: 'field-label', text: '搜索' }), searchInput),
  );
  const panel = h('section', { class: 'panel' },
    h('div', { class: 'panel-head' },
      h('div', {},
        h('h2', { text: '持久消息账本' }),
        summaryText,
      ),
      refreshButton,
    ),
    h('div', { class: 'panel-body stack' }, filters, listHost, loadMoreHost),
  );
  el.appendChild(panel);

  function currentAccount() {
    return overviewAccounts.find((item) => item.account === selected) || null;
  }

  function resetPaging() {
    generation++;
    rows = [];
    total = 0;
    matched = 0;
    hasMore = false;
    nextBeforeId = null;
    loadedPages = 1;
    stopped = false;
    error = '';
    renderedRowsKey = '';
    renderedEmptyKey = '';
    loading = false;
  }

  function updateControls() {
    const account = currentAccount();
    const running = Boolean(account?.running);
    refreshButton.disabled = !account || !running || loading;
    searchInput.disabled = !account;
    chatSelect.disabled = !account;
    kindSelect.disabled = !account;
    loadMoreHost.hidden = !(running && rows.length > 0 && (hasMore || loading));
    loadMoreButton.disabled = loading;
    loadMoreButton.textContent = loading ? '加载中…' : '加载更早消息';
  }

  function renderSummary() {
    let text = '';
    if (!overviewAccounts.length) text = '还没有配置账号。';
    else if (!selected || !currentAccount()) text = '选择一个账号查看其持久消息账本。';
    else if (!currentAccount().running) text = '该账号核心未运行，无法读取消息账本。';
    else if (error) text = error;
    else if (loading && !rows.length) text = '正在读取消息账本…';
    else if (!rows.length) text = (chatType || kind || search.trim()) ? '当前筛选没有匹配的消息。' : '暂无本地消息记录。';
    else {
      text = '已匹配 ' + matched + ' 条 · 账本共 ' + total + ' 条' +
        (hasMore ? ' · 已显示最近 ' + rows.length + ' 条' : '');
    }
    if (text !== renderedSummary) {
      renderedSummary = text;
      setText(summaryText, text);
    }
  }

  function renderEmpty() {
    const account = currentAccount();
    let key = '';
    let node = null;
    if (!overviewAccounts.length) {
      key = 'no-accounts';
      node = emptyState('还没有配置账号', '先添加 QQ 账号并启动核心，消息账本才会可用。',
        h('button', { class: 'btn primary', type: 'button', text: '前往账号页', on: { click: () => ctx.navigate('#/accounts') } }), '✉');
    } else if (!account) {
      key = 'no-selection';
      node = emptyState('选择一个账号', '在筛选栏选择账号后读取该账号的持久消息记录。', null, '✉');
    } else if (!account.running) {
      key = 'stopped-' + account.account;
      node = emptyState('账号核心未运行', '启动 QQ ' + account.account + ' 后即可读取其持久账本；页面不会自动启动账号。',
        h('button', {
          class: 'btn primary', type: 'button', text: '前往账号页',
          on: { click: () => {
            ctx.session.selectedAccount = account.account;
            ctx.navigate('#/accounts/' + encodeURIComponent(account.account));
          } },
        }), '⏸');
    } else if (error) {
      key = 'error-' + error;
      node = emptyState('读取消息失败', error,
        h('button', { class: 'btn primary', type: 'button', text: '重试', on: { click: () => void load({ silent: false }) } }), '!');
    } else if (loading && !rows.length) {
      key = 'loading';
      node = h('div', { class: 'loading-state', text: '正在读取消息账本…' });
    } else if (!rows.length) {
      const filtered = chatType || kind || search.trim();
      key = filtered ? 'filtered-empty' : 'empty-' + account.account;
      node = emptyState(
        filtered ? '没有匹配的消息' : '暂无本地消息',
        filtered ? '尝试清空会话、类型或关键词筛选后再查看。' : '接入 QQ 桥接并收到或发送消息后，记录会出现在这里。',
        filtered ? h('button', { class: 'btn', type: 'button', text: '清空筛选', on: { click: clearFilters } }) : null,
        '◇',
      );
    }
    if (node && key !== renderedEmptyKey) {
      renderedEmptyKey = key;
      setChildren(listHost, node);
    } else if (!node) {
      renderedEmptyKey = '';
    }
  }

  function renderRows() {
    if (!rows.length) {
      renderEmpty();
      return;
    }
    const key = JSON.stringify([selected, rows]);
    if (key === renderedRowsKey) return;
    renderedRowsKey = key;
    renderedEmptyKey = '';
    setChildren(listHost, h('ul', { class: 'message-list', attrs: { 'aria-label': '消息列表' } }, rows.map((row) => {
      const senderName = row.nickname || row.sender || (row.outgoing ? '账号自身' : '发送者未知');
      const avatarText = row.outgoing ? '我' : (row.nickname ? row.nickname.trim().slice(0, 1) : '收');
      return h('li', { class: 'message-row' },
        h('span', { class: 'message-avatar' + (row.outgoing ? ' outgoing' : ''), attrs: { 'aria-hidden': 'true' }, text: avatarText || '收' }),
        h('div', { class: 'message-main' },
          h('div', { class: 'message-head' },
            h('strong', { text: senderName }),
            row.sender && row.sender !== senderName ? h('span', { class: 'faint small mono', text: row.sender }) : null,
            badge(chatTypeLabels[row.chat_type] || row.chat_type, row.chat_type === 'group' ? 'accent' : 'info'),
            h('span', { class: 'small muted', text: '会话 ' + row.peer }),
            badge(messageKindLabels[row.kind] || row.kind, kindTone(row.kind)),
            row.kinds?.length > 1 ? h('span', { class: 'small faint', text: row.kinds.map((item) => messageKindLabels[item] || item).join(' + ') }) : null,
            h('time', { text: formatTime(row.time) }),
            h('span', { class: 'msg-id mono', text: '#' + row.message_id }),
          ),
          h('p', { class: 'message-body', text: row.preview || '[空消息]' }),
        ),
      );
    })));
  }

  function renderAll() {
    renderSummary();
    renderRows();
    renderEmpty();
    updateControls();
  }

  function clearFilters() {
    chatType = '';
    kind = '';
    search = '';
    chatSelect.value = '';
    kindSelect.value = '';
    searchInput.value = '';
    resetPaging();
    void load({ silent: false });
  }

  async function load({ append = false, silent = false } = {}) {
    const account = currentAccount();
    if (!selected || !account) { renderAll(); return; }
    if (!account.running) {
      stopped = true;
      rows = [];
      hasMore = false;
      renderAll();
      return;
    }
    if (loading) return;
    const requestGeneration = append ? generation : ++generation;
    loading = true;
    stopped = false;
    if (!silent) error = '';
    if (!append && !silent) {
      rows = [];
      renderedRowsKey = '';
      renderedEmptyKey = '';
    }
    renderAll();
    const query = { limit: PAGE_LIMIT };
    if (chatType) query.chat_type = chatType;
    if (kind) query.kind = kind;
    if (search.trim()) query.query = search.trim();
    if (append && nextBeforeId) query.before_id = nextBeforeId;
    try {
      const result = await ctx.api.queryMessages(account.account, query);
      if (requestGeneration !== generation || selected !== account.account) return;
      const incoming = Array.isArray(result.messages) ? result.messages : [];
      if (append) {
        const seen = new Set(rows.map((row) => row.message_id));
        rows = rows.concat(incoming.filter((row) => !seen.has(row.message_id)));
        loadedPages++;
      } else {
        rows = incoming;
        loadedPages = 1;
      }
      total = Number(result.total) || 0;
      matched = Number(result.matched) || 0;
      hasMore = Boolean(result.has_more);
      nextBeforeId = result.next_before_id ?? (rows.length ? rows[rows.length - 1].message_id : null);
      error = '';
    } catch (failure) {
      if (requestGeneration !== generation) return;
      if (failure.status === 409) {
        stopped = true;
        error = '';
        void ctx.refresh({ quiet: true });
      } else if (failure.status !== 401) {
        error = failure.message || '读取消息失败';
        if (!silent) ctx.toast(error, 'error');
      }
    } finally {
      if (requestGeneration === generation) {
        loading = false;
        renderAll();
      }
    }
  }

  function reloadForSelection() {
    resetPaging();
    renderedSummary = '';
    const account = currentAccount();
    if (!account) { renderAll(); return; }
    if (!account.running) { stopped = true; renderAll(); return; }
    void load({ silent: false });
  }

  function syncAccounts(state) {
    overviewAccounts = state.overview?.accounts || [];
    const signature = JSON.stringify(overviewAccounts.map((item) => [item.account, item.running]));
    const previousSelected = selected;
    if (!selected || !overviewAccounts.some((item) => item.account === selected)) {
      selected = overviewAccounts.find((item) => item.running)?.account || overviewAccounts[0]?.account || '';
      ctx.session.messageAccount = selected;
    }
    if (signature !== accountsSnapshot) {
      accountsSnapshot = signature;
      setChildren(accountSelect, overviewAccounts.map((item) => h('option', {
        value: item.account,
        text: accountLabel(item.account) + (item.running ? '' : ' · 已停止'),
      })));
      if (!overviewAccounts.length) {
        accountSelect.appendChild(h('option', { value: '', text: '暂无账号' }));
      }
      accountSelect.value = selected;
      const previousAccount = overviewAccounts.find((item) => item.account === previousSelected);
      const current = currentAccount();
      if (!selected) {
        resetPaging();
        renderAll();
      } else if (previousSelected !== selected || previousAccount?.running !== current?.running) {
        reloadForSelection();
      }
    } else {
      accountSelect.value = selected;
      const current = currentAccount();
      if (current && !current.running) {
        if (!stopped) { resetPaging(); stopped = true; renderAll(); }
      } else if (current && current.running && stopped) {
        reloadForSelection();
      }
    }
    updateControls();
  }

  function update(state) {
    const overview = state.overview;
    if (!overview) return;
    syncAccounts(state);
    if (autoTimer === null) {
      autoTimer = setInterval(() => {
        if (document.hidden || loading || loadedPages > 1) return;
        const account = currentAccount();
        if (account?.running) void load({ silent: true });
      }, 4000);
    }
  }

  accountSelect.addEventListener('change', () => {
    selected = accountSelect.value;
    ctx.session.messageAccount = selected;
    reloadForSelection();
  });
  chatSelect.addEventListener('change', () => {
    chatType = chatSelect.value;
    resetPaging();
    void load({ silent: false });
  });
  kindSelect.addEventListener('change', () => {
    kind = kindSelect.value;
    resetPaging();
    void load({ silent: false });
  });
  const debouncedSearch = debounce(() => {
    search = searchInput.value;
    resetPaging();
    void load({ silent: false });
  }, 300);
  searchInput.addEventListener('input', debouncedSearch);
  refreshButton.addEventListener('click', async () => {
    resetPaging();
    await load({ silent: false });
    ctx.toast('已刷新消息记录。', 'success');
  });
  loadMoreButton.addEventListener('click', () => void load({ append: true, silent: false }));

  function destroy() {
    generation++;
    if (autoTimer !== null) {
      clearInterval(autoTimer);
      autoTimer = null;
    }
  }

  return { el, update, destroy };
}
