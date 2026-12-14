(() => {
  'use strict';

  let csrfToken = sessionStorage.getItem('co_csrf') || '';
  let currentDetail = null;
  let currentAccountDetail = null;
  let cachedPrefixPresets = [];
  let cachedUsersSample = [];
  let activeDashboardTab = 'moderation';
  let usersPage = 1;
  let usersTotal = 0;
  let accountsPage = 1;
  let accountsTotal = 0;
  let adminEventSource = null;
  let webEventSource = null;
  let overviewTimer = null;
  let toastTimer = null;
  const livePending = {
    reports: false,
    alerts: false,
    bans: false,
    users: false,
    accounts: false,
    announcements: false,
    manualLinks: false,
    modal: false,
    accountModal: false
  };
  let liveFlushTimer = null;
  const USERS_PAGE_SIZE = 100;
  const ACCOUNTS_PAGE_SIZE = 50;

  const BADGE_META = {
    verified: { label: 'Верифицирован', color: '#0066FF' },
    alpha_tester: { label: 'Alpha Tester', color: '#2ECC71' },
    developer: { label: 'Developer', color: '#8E44AD' },
    bug_hunter: { label: 'Bug Hunter', color: '#F39C12' },
    mod: { label: 'Moderator', color: '#E74C3C' },
    vip: { label: 'VIP', color: '#F1C40F' }
  };
  const BADGE_PRESETS = ['alpha_tester', 'developer', 'bug_hunter', 'mod', 'vip'];

  const el = (id) => document.getElementById(id);
  const loginBox = el('loginBox');
  const appBody = el('appBody');
  const modalBackdrop = el('userModalBackdrop');
  const accountModalBackdrop = el('accountModalBackdrop');

  function setStatus(msg, isError, quiet) {
    const loginBanner = el('loginStatusBanner');
    const toast = el('adminToast');
    const isAuthed = appBody && !appBody.classList.contains('hidden');
    if (!isAuthed) {
      if (loginBanner && msg) {
        loginBanner.textContent = msg;
        loginBanner.classList.toggle('is-error', Boolean(isError));
        loginBanner.classList.remove('hidden');
      }
      if (toast) toast.classList.add('hidden');
      return;
    }
    if (loginBanner) loginBanner.classList.add('hidden');
    if (quiet || !toast || !msg) return;
    toast.textContent = msg;
    toast.classList.toggle('is-error', Boolean(isError));
    toast.classList.remove('hidden');
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toast.classList.add('hidden'), isError ? 4200 : 2800);
  }

  function updateTopbarCounts(data) {
    const pill = el('topOnlineCount');
    if (!pill || !data) return;
    const inGame = data.in_game_online ?? 0;
    const total = data.total_online ?? 0;
    pill.textContent = inGame + ' в игре · ' + total + ' онлайн';
  }

  async function loadOverviewCounts() {
    try {
      const res = await fetch('/api/web/overview', { credentials: 'same-origin' });
      if (!res.ok) return;
      const data = await res.json().catch(() => null);
      if (data) updateTopbarCounts(data);
    } catch (_) {}
  }

  function scheduleOverview() {
    if (overviewTimer) return;
    overviewTimer = setTimeout(() => {
      overviewTimer = null;
      loadOverviewCounts();
    }, 180);
  }

  function connectWebOverviewEvents() {
    if (webEventSource || typeof EventSource === 'undefined') return;
    const es = new EventSource('/api/web/events');
    webEventSource = es;
    es.addEventListener('web_update', (ev) => {
      try {
        const evt = JSON.parse(ev.data || '{}');
        if (evt.type === 'presence_changed' || evt.type === 'rooms_changed') {
          scheduleOverview();
        }
      } catch (_) {}
    });
  }

  function disconnectWebOverviewEvents() {
    if (webEventSource) {
      webEventSource.close();
      webEventSource = null;
    }
  }

  function showAuthed(authed) {
    loginBox.classList.toggle('hidden', authed);
    appBody.classList.toggle('hidden', !authed);
    if (el('btnLogout')) el('btnLogout').classList.toggle('hidden', !authed);
    if (el('btnMobileLogout')) el('btnMobileLogout').classList.toggle('hidden', !authed);
    if (el('navAdminPill')) el('navAdminPill').classList.toggle('hidden', !authed);
    if (el('mobileAdminLink')) el('mobileAdminLink').classList.toggle('hidden', !authed);
    if (authed) {
      if (el('loginStatusBanner')) el('loginStatusBanner').classList.add('hidden');
      disconnectWebOverviewEvents();
      connectAdminEvents();
    } else {
      disconnectAdminEvents();
      connectWebOverviewEvents();
    }
  }

  async function api(path, opts = {}) {
    const headers = Object.assign({ 'Content-Type': 'application/json' }, opts.headers || {});
    if (opts.method && opts.method !== 'GET' && csrfToken) {
      headers['X-CSRF-Token'] = csrfToken;
    }
    const res = await fetch(path, Object.assign({}, opts, { headers, credentials: 'same-origin' }));
    const data = await res.json().catch(() => ({}));
    if (res.status === 401 || res.status === 403) {
      if (path !== '/api/admin/session') showAuthed(false);
    }
    if (!res.ok) {
      throw new Error(data.message || ('HTTP ' + res.status));
    }
    return data;
  }

  function mk(tag, attrs, text) {
    const node = document.createElement(tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (k === 'className') node.className = v;
        else node.setAttribute(k, v);
      }
    }
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function mkSvg(tag, attrs) {
    const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        node.setAttribute(k, String(v));
      }
    }
    return node;
  }

  function createBadgeSvg(badgeId, sizePx) {
    const sz = sizePx || 14;
    const svg = mkSvg('svg', {
      viewBox: '0 0 28 28',
      width: sz,
      height: sz,
      class: 'badge-svg',
      'aria-hidden': 'true'
    });
    if (badgeId === 'verified') {
      svg.appendChild(mkSvg('polygon', {
        points: '5.888,0 28,5.924 22.074,28 0,22.11',
        fill: '#0066FF'
      }));
      svg.appendChild(mkSvg('polyline', {
        points: '8.54,14.21 11.82,17.48 19.46,9.84',
        fill: 'none',
        stroke: '#FFFFFF',
        'stroke-width': '3.1',
        'stroke-linecap': 'round',
        'stroke-linejoin': 'round'
      }));
    } else if (badgeId === 'alpha_tester') {
      svg.appendChild(mkSvg('polygon', {
        points: '14,1 27,14 14,27 1,14',
        fill: '#2ECC71'
      }));
      svg.appendChild(mkSvg('circle', { cx: 14, cy: 14, r: 4.5, fill: '#FFFFFF' }));
    } else if (badgeId === 'developer') {
      svg.appendChild(mkSvg('rect', { x: 1, y: 1, width: 26, height: 26, rx: 6, fill: '#8E44AD' }));
      svg.appendChild(mkSvg('line', {
        x1: 7.5, y1: 20.5, x2: 19, y2: 9,
        stroke: '#FFFFFF', 'stroke-width': '3.2', 'stroke-linecap': 'round'
      }));
      svg.appendChild(mkSvg('line', {
        x1: 15, y1: 6, x2: 22, y2: 13,
        stroke: '#FFFFFF', 'stroke-width': '4', 'stroke-linecap': 'round'
      }));
    } else if (badgeId === 'bug_hunter') {
      svg.appendChild(mkSvg('circle', { cx: 14, cy: 14, r: 13, fill: '#F39C12' }));
      svg.appendChild(mkSvg('circle', {
        cx: 14, cy: 14, r: 6.5,
        fill: 'none', stroke: '#FFFFFF', 'stroke-width': '2.8'
      }));
    } else if (badgeId === 'mod') {
      svg.appendChild(mkSvg('polygon', {
        points: '14,1 26,8 23.5,20.5 14,27 4.5,20.5 2,8',
        fill: '#E74C3C'
      }));
    } else if (badgeId === 'vip') {
      svg.appendChild(mkSvg('circle', { cx: 14, cy: 14, r: 13, fill: '#F1C40F' }));
      svg.appendChild(mkSvg('circle', { cx: 14, cy: 14, r: 5.5, fill: '#2B2205' }));
    } else {
      svg.appendChild(mkSvg('rect', { x: 1, y: 1, width: 26, height: 26, rx: 6, fill: '#5865F2' }));
      svg.appendChild(mkSvg('circle', { cx: 14, cy: 14, r: 4.5, fill: '#FFFFFF' }));
    }
    return svg;
  }

  function clearNode(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function fmtTime(ms) {
    if (!ms) return '—';
    try {
      return new Date(ms).toLocaleString('ru-RU', {
        day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit'
      });
    } catch (_) {
      return String(ms);
    }
  }

  // Exact port of shared/src/sanitize.rs::procedural_nick_rgb using BigInt 64-bit math.
  function proceduralNickHex(nickname) {
    const trimmed = String(nickname || '').trim();
    const mask64 = 0xFFFFFFFFFFFFFFFFn;
    let hash = 0xcbf29ce484222325n;
    const chars = Array.from(trimmed);
    for (let idx = 0; idx < chars.length; idx++) {
      const c = BigInt(chars[idx].codePointAt(0) || 0);
      hash ^= (c + BigInt(idx) * 131n) & mask64;
      hash = (hash * 0x100000001b3n) & mask64;
    }
    hash ^= BigInt(chars.length);
    hash ^= hash >> 33n;
    hash = (hash * 0xff51afd7ed558ccdn) & mask64;
    hash ^= hash >> 33n;
    hash = (hash * 0xc4ceb9fe1a85ec53n) & mask64;
    hash ^= hash >> 33n;

    const hue = (Number(hash & 0xFFFFn) / 65536.0) * 360.0;
    const sat = 0.50 + (Number((hash >> 16n) & 0xFFn) / 255.0) * 0.18;
    let light = 0.62 + (Number((hash >> 24n) & 0xFFn) / 255.0) * 0.10;
    if (hue >= 45.0 && hue <= 170.0) light -= 0.04;
    else if (hue >= 215.0 && hue <= 285.0) light += 0.04;
    light = Math.max(0.56, Math.min(0.76, light));

    const c = (1.0 - Math.abs(2.0 * light - 1.0)) * sat;
    const h = hue / 60.0;
    const x = c * (1.0 - Math.abs((h % 2.0) - 1.0));
    let r1 = 0, g1 = 0, b1 = 0;
    switch (Math.floor(h)) {
      case 0: r1 = c; g1 = x; b1 = 0; break;
      case 1: r1 = x; g1 = c; b1 = 0; break;
      case 2: r1 = 0; g1 = c; b1 = x; break;
      case 3: r1 = 0; g1 = x; b1 = c; break;
      case 4: r1 = x; g1 = 0; b1 = c; break;
      default: r1 = c; g1 = 0; b1 = x; break;
    }
    const m = light - c * 0.5;
    const toHex = (v) => {
      const n = Math.max(0, Math.min(255, Math.round((v + m) * 255.0)));
      return n.toString(16).padStart(2, '0').toUpperCase();
    };
    return '#' + toHex(r1) + toHex(g1) + toHex(b1);
  }

  function switchDashboardTab(tab) {
    activeDashboardTab = tab;
    const isMod = tab === 'moderation';
    const isUsers = tab === 'users';
    const isAcc = tab === 'accounts';
    const isAnn = tab === 'announcements';
    el('moderationPane').classList.toggle('hidden', !isMod);
    el('usersPane').classList.toggle('hidden', !isUsers);
    el('accountsPane').classList.toggle('hidden', !isAcc);
    el('announcementsPane').classList.toggle('hidden', !isAnn);
    el('btnTabModeration').classList.toggle('primary', isMod);
    el('btnTabUsers').classList.toggle('primary', isUsers);
    el('btnTabAccounts').classList.toggle('primary', isAcc);
    el('btnTabAnnouncements').classList.toggle('primary', isAnn);
    if (isUsers) {
      loadUsersPage(usersPage);
    } else if (isAcc) {
      loadAccountsPage(accountsPage);
    } else if (isAnn) {
      loadAnnouncements();
    }
  }

  async function loginWithKey(rawKey) {
    const key = String(rawKey || '').trim();
    if (key.length < 32) {
      setStatus('Файл не содержит корректного ключа доступа (минимум 32 символа)', true);
      return;
    }
    try {
      const data = await api('/api/admin/session', {
        method: 'POST',
        body: JSON.stringify({ admin_key: key })
      });
      csrfToken = data.csrf_token || '';
      sessionStorage.setItem('co_csrf', csrfToken);
      showAuthed(true);
      await loadAll();
      setStatus('Вход выполнен');
    } catch (e) {
      setStatus('Ошибка входа: ' + e.message, true);
    }
  }

  function handleKeyFile(file) {
    if (!file) return;
    if (file.size > 8192) {
      setStatus('Файл ключа слишком большой', true);
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const text = String(reader.result || '').trim();
      const firstLine = (text.split(/\r?\n/)[0] || '').trim();
      if (el('keyFileInput')) el('keyFileInput').value = '';
      loginWithKey(firstLine);
    };
    reader.readAsText(file);
  }

  async function logout() {
    disconnectAdminEvents();
    try { await api('/api/admin/logout', { method: 'POST' }); } catch (_) {}
    csrfToken = '';
    sessionStorage.removeItem('co_csrf');
    closeUserModal();
    closeAccountModal();
    showAuthed(false);
    setStatus('Сессия админ-панели завершена');
  }

  function disconnectAdminEvents() {
    if (liveFlushTimer) {
      clearTimeout(liveFlushTimer);
      liveFlushTimer = null;
    }
    if (adminEventSource) {
      adminEventSource.close();
      adminEventSource = null;
    }
  }

  async function flushLiveUpdates() {
    liveFlushTimer = null;
    const tasks = [];
    if (livePending.reports) {
      livePending.reports = false;
      tasks.push(api('/api/admin/reports').then(renderReports).catch(() => {}));
    }
    if (livePending.alerts) {
      livePending.alerts = false;
      tasks.push(api('/api/admin/alerts').then(renderAlerts).catch(() => {}));
    }
    if (livePending.bans) {
      livePending.bans = false;
      tasks.push(api('/api/admin/bans').then(renderBans).catch(() => {}));
    }
    if (livePending.users) {
      livePending.users = false;
      tasks.push(loadUsersPage(usersPage));
    }
    if (livePending.accounts) {
      livePending.accounts = false;
      tasks.push(loadAccountsPage(accountsPage));
    }
    if (livePending.announcements) {
      livePending.announcements = false;
      tasks.push(loadAnnouncements());
    }
    if (livePending.manualLinks) {
      livePending.manualLinks = false;
      tasks.push(loadManualLinks());
    }
    if (livePending.modal) {
      livePending.modal = false;
      if (currentDetail) {
        tasks.push(refreshModalIfOpen(true));
      }
    }
    if (livePending.accountModal) {
      livePending.accountModal = false;
      if (currentAccountDetail) {
        tasks.push(refreshAccountModalIfOpen(true));
      }
    }
    await Promise.all(tasks);
  }

  function scheduleLiveFlush() {
    if (!liveFlushTimer) {
      liveFlushTimer = setTimeout(flushLiveUpdates, 150);
    }
  }

  function connectAdminEvents() {
    if (adminEventSource || typeof EventSource === 'undefined') return;
    const es = new EventSource('/api/admin/events');
    adminEventSource = es;
    let openedOnce = false;
    es.onopen = () => {
      if (openedOnce) {
        loadAll();
      }
      openedOnce = true;
    };
    es.addEventListener('admin_update', (ev) => {
      let evt = null;
      try {
        evt = JSON.parse(ev.data || '{}');
      } catch (_) {
        return;
      }
      if (!evt || !evt.type) return;
      if (evt.type === 'presence_changed') {
        livePending.users = true;
        livePending.accounts = true;
        scheduleOverview();
        if (currentDetail && (!evt.user_id || evt.user_id === currentDetail.id)) {
          livePending.modal = true;
        }
        if (currentAccountDetail) {
          livePending.accountModal = true;
        }
      } else if (evt.type === 'rooms_changed') {
        scheduleOverview();
      } else if (evt.type === 'user_changed') {
        livePending.users = true;
        livePending.accounts = true;
        if (currentDetail && (!evt.user_id || evt.user_id === currentDetail.id)) {
          livePending.modal = true;
        }
        if (currentAccountDetail) {
          livePending.accountModal = true;
        }
      } else if (evt.type === 'web_accounts_changed') {
        livePending.accounts = true;
        if (currentAccountDetail && (!evt.account_id || evt.account_id === currentAccountDetail.account.id)) {
          livePending.accountModal = true;
        }
      } else if (evt.type === 'reports_changed') {
        livePending.reports = true;
      } else if (evt.type === 'alerts_changed') {
        livePending.alerts = true;
        if (currentDetail) livePending.modal = true;
      } else if (evt.type === 'bans_changed') {
        livePending.bans = true;
        livePending.users = true;
        livePending.accounts = true;
        if (currentDetail) livePending.modal = true;
        if (currentAccountDetail) livePending.accountModal = true;
      } else if (evt.type === 'announcements_changed') {
        livePending.announcements = true;
      } else if (evt.type === 'manual_links_changed') {
        livePending.manualLinks = true;
      }
      scheduleLiveFlush();
    });
    es.onerror = () => {
      if (appBody.classList.contains('hidden')) {
        disconnectAdminEvents();
      }
    };
  }

  async function loadUsersPage(page) {
    usersPage = Math.max(1, page || 1);
    const q = (el('usersFilterInput').value || '').trim();
    const sort = el('usersSortSelect').value || 'online';
    try {
      const data = await api(
        '/api/admin/users?page=' + usersPage +
        '&limit=' + USERS_PAGE_SIZE +
        '&sort=' + encodeURIComponent(sort) +
        '&q=' + encodeURIComponent(q)
      );
      usersTotal = data.total || 0;
      el('userTotalCount').textContent = String(usersTotal);
      renderUsersList(data);
    } catch (e) {
      setStatus('Ошибка загрузки пользователей: ' + e.message, true);
    }
  }

  function renderUsersList(pageData) {
    const items = pageData.items || [];
    cachedUsersSample = items.slice();
    populateExistingUserSelect();
    const total = pageData.total || 0;
    const totalPages = Math.max(1, Math.ceil(total / (pageData.page_size || USERS_PAGE_SIZE)));
    el('usersPageStats').textContent = items.length + ' / ' + total;
    el('usersPageInfo').textContent = 'Страница ' + pageData.page + ' из ' + totalPages + ' (всего: ' + total + ')';
    el('btnUsersPrev').disabled = pageData.page <= 1;
    el('btnUsersNext').disabled = pageData.page >= totalPages;

    const root = el('usersList');
    clearNode(root);
    if (!items.length) {
      root.appendChild(mk('div', { className: 'subcard muted' }, 'Пользователи не найдены.'));
      return;
    }

    for (const u of items) {
      const card = mk('div', { className: 'user-row-card' });
      const main = mk('div', { className: 'user-row-main' });
      const title = mk('div', { className: 'user-row-title' });

      if (u.in_game) {
        title.appendChild(mk('span', { className: 'online-emoji', title: 'На сервере Roblox' }, '🟢'));
      } else if (u.is_online) {
        title.appendChild(mk('span', { className: 'online-emoji', title: 'Запущен оверлей (без сервера Roblox)' }, '🟠'));
      }

      const shownNick = u.custom_nick || u.display_name || u.username;
      const colorSeed = u.external_username || u.username || shownNick;

      if (u.custom_prefix) {
        const prefSpan = mk('span', { className: 'nick-preview' }, u.custom_prefix);
        applyColorSpecToSpan(prefSpan, u.custom_prefix_color || '#FFFFFF', colorSeed, '#FFFFFF');
        title.appendChild(prefSpan);
      } else if (u.active_badge) {
        title.appendChild(createBadgeSvg(u.active_badge, 14));
      }

      const nickSpan = mk('span', { className: 'nick-preview' }, shownNick);
      applyColorSpecToSpan(nickSpan, u.role_color || '', colorSeed);
      title.appendChild(nickSpan);

      if (u.custom_suffix) {
        const sufSpan = mk('span', { className: 'nick-preview' }, u.custom_suffix);
        applyColorSpecToSpan(sufSpan, u.custom_suffix_color || '#FFFFFF', colorSeed, '#FFFFFF');
        title.appendChild(sufSpan);
      } else if (u.verified) {
        title.appendChild(createBadgeSvg('verified', 14));
      }

      main.appendChild(title);
      const extLabel = u.external_username ? ('@' + u.external_username) : ('@' + u.username);
      main.appendChild(mk(
        'div',
        { className: 'user-row-sub' },
        extLabel + ' • ID: ' + (u.external_user_id || '—') + ' • ' + fmtTime(u.last_seen_at || u.created_at)
      ));
      card.appendChild(main);

      const right = mk('div', { className: 'user-row-actions' });
      if (u.is_banned) {
        right.appendChild(mk('span', { className: 'user-status-pill banned' }, 'БАН'));
      } else if (u.badges && u.badges.length) {
        right.appendChild(mk('span', { className: 'user-status-pill' }, u.badges.length + ' бейдж.'));
      }
      const btn = mk('button', { className: 'sm', type: 'button' }, 'Открыть');
      btn.addEventListener('click', (ev) => {
        ev.stopPropagation();
        openUserModal(u.external_user_id || u.id);
      });
      right.appendChild(btn);
      card.appendChild(right);

      card.addEventListener('click', () => openUserModal(u.external_user_id || u.id));
      root.appendChild(card);
    }
  }

  function linkMethodLabel(method) {
    if (method === 'overlay_ticket') return 'Оверлей';
    if (method === 'overlay_code') return 'Код';
    if (method === 'manual') return 'Заявка';
    return method || '—';
  }

  function manualStatusLabel(status) {
    if (status === 'pending') return ['Ожидает', 'tag tag-amber'];
    if (status === 'approved') return ['Одобрена', 'tag tag-mint'];
    if (status === 'rejected') return ['Отклонена', 'tag tag-red'];
    return [status || '—', 'tag'];
  }

  async function loadAccountsPage(page) {
    accountsPage = Math.max(1, page || 1);
    const q = (el('accountsFilterInput').value || '').trim();
    const sort = el('accountsSortSelect').value || 'last_login';
    try {
      const data = await api(
        '/api/admin/accounts?page=' + accountsPage +
        '&limit=' + ACCOUNTS_PAGE_SIZE +
        '&sort=' + encodeURIComponent(sort) +
        '&q=' + encodeURIComponent(q)
      );
      accountsTotal = data.total || 0;
      el('accountTotalCount').textContent = String(accountsTotal);
      renderAccountsList(data);
    } catch (e) {
      setStatus('Ошибка загрузки аккаунтов: ' + e.message, true);
    }
  }

  function renderAccountsList(pageData) {
    const items = pageData.items || [];
    const total = pageData.total || 0;
    const totalPages = Math.max(1, Math.ceil(total / (pageData.page_size || ACCOUNTS_PAGE_SIZE)));
    el('accountsPageStats').textContent = items.length + ' / ' + total;
    el('accountsPageInfo').textContent = 'Страница ' + pageData.page + ' из ' + totalPages + ' (всего: ' + total + ')';
    el('btnAccountsPrev').disabled = pageData.page <= 1;
    el('btnAccountsNext').disabled = pageData.page >= totalPages;

    const root = el('accountsList');
    clearNode(root);
    if (!items.length) {
      root.appendChild(mk('div', { className: 'subcard muted' }, 'Зарегистрированных аккаунтов не найдено.'));
      return;
    }

    for (const acc of items) {
      const card = mk('div', { className: 'account-card' });

      const head = mk('div', { className: 'account-card-head' });
      const info = mk('div');
      const title = mk('div', { className: 'account-card-title' });
      title.appendChild(mk('span', null, acc.display_name || 'Без имени'));
      if (acc.has_google) {
        title.appendChild(mk('span', { className: 'tag tag-mint' }, 'Google'));
      }
      if (acc.pending_requests_count > 0) {
        title.appendChild(mk('span', { className: 'tag tag-amber' }, 'Заявки: ' + acc.pending_requests_count));
      }
      info.appendChild(title);
      info.appendChild(mk('div', { className: 'account-card-email' }, acc.email || 'Email не указан'));
      info.appendChild(mk(
        'div',
        { className: 'account-card-meta tabular' },
        'Рег: ' + fmtTime(acc.created_at) + ' • Вход: ' + fmtTime(acc.last_login_at) + ' • ID: ' + acc.id.slice(0, 8)
      ));
      head.appendChild(info);

      const editBtn = mk('button', { className: 'sm', type: 'button' }, 'Редактировать');
      editBtn.addEventListener('click', () => openAccountModal(acc.id));
      head.appendChild(editBtn);
      card.appendChild(head);

      const linkedBox = mk('div', { className: 'account-linked-list' });
      const profs = acc.linked_profiles || [];
      if (!profs.length) {
        linkedBox.appendChild(mk('div', { className: 'muted' }, 'Привязанных профилей Roblox нет'));
      } else {
        for (const lp of profs) {
          const chip = mk('div', { className: 'account-linked-chip' });
          const main = mk('div', { className: 'account-linked-main' });
          if (lp.in_game) {
            main.appendChild(mk('span', { className: 'online-emoji', title: 'На сервере Roblox' }, '🟢'));
          } else if (lp.is_online) {
            main.appendChild(mk('span', { className: 'online-emoji', title: 'Запущен оверлей' }, '🟠'));
          }
          if (lp.custom_prefix) {
            const pSpan = mk('span', { className: 'nick-preview' }, lp.custom_prefix);
            applyColorSpecToSpan(pSpan, lp.custom_prefix_color || '#FFFFFF', lp.roblox_username, '#FFFFFF');
            main.appendChild(pSpan);
          }
          const nameSpan = mk('span', { className: 'account-linked-name' }, lp.roblox_display_name || lp.roblox_username);
          if (lp.role_color) {
            applyColorSpecToSpan(nameSpan, lp.role_color, lp.roblox_username);
          }
          main.appendChild(nameSpan);
          if (lp.verified) {
            main.appendChild(createBadgeSvg('verified', 13));
          }
          main.appendChild(mk('span', { className: 'muted tabular' }, '@' + lp.roblox_username + ' • ID: ' + lp.roblox_user_id));
          if (lp.is_banned) {
            main.appendChild(mk('span', { className: 'user-status-pill banned' }, 'БАН'));
          }
          chip.appendChild(main);

          const right = mk('div', { className: 'row' });
          right.appendChild(mk('span', { className: 'user-status-pill' }, linkMethodLabel(lp.link_method)));
          const openProfBtn = mk('button', { className: 'sm', type: 'button' }, 'Профиль');
          openProfBtn.addEventListener('click', () => openUserModal(lp.user_id || lp.roblox_user_id));
          right.appendChild(openProfBtn);
          chip.appendChild(right);
          linkedBox.appendChild(chip);
        }
      }
      card.appendChild(linkedBox);
      root.appendChild(card);
    }
  }

  async function openAccountModal(accountId, preserveInputs) {
    const id = String(accountId || '').trim();
    if (!id) return;
    try {
      const detail = await api('/api/admin/accounts/' + encodeURIComponent(id));
      currentAccountDetail = detail;
      renderAccountModal(detail, Boolean(preserveInputs));
      accountModalBackdrop.classList.remove('hidden');
    } catch (e) {
      if (!preserveInputs) {
        setStatus('Не удалось открыть аккаунт: ' + e.message, true);
      }
    }
  }

  function closeAccountModal() {
    if (accountModalBackdrop) accountModalBackdrop.classList.add('hidden');
    currentAccountDetail = null;
  }

  async function refreshAccountModalIfOpen(preserveInputs) {
    if (currentAccountDetail) {
      await openAccountModal(currentAccountDetail.account.id, preserveInputs);
    }
  }

  function renderAccountModal(detail, preserveInputs) {
    const acc = detail.account;
    el('accModalTitle').textContent = (acc.display_name || 'Аккаунт') + (acc.email ? (' — ' + acc.email) : '');
    el('accModalMeta').textContent = 'Привязано профилей: ' + (acc.linked_profiles || []).length + ' • Заявок в ожидании: ' + acc.pending_requests_count;
    el('accModalAuthMethod').textContent = acc.has_google ? 'Google OAuth' : (acc.has_password ? 'Email' : 'Веб-кабинет');
    el('accModalEmail').textContent = acc.email || 'Не указан';
    el('accModalId').textContent = acc.id;
    el('accModalCreated').textContent = fmtTime(acc.created_at);
    el('accModalLastLogin').textContent = fmtTime(acc.last_login_at);
    if (!preserveInputs) {
      el('accEditDisplayName').value = acc.display_name || '';
    }

    const profs = acc.linked_profiles || [];
    el('accModalLinkedCount').textContent = String(profs.length);
    const profList = el('accModalProfilesList');
    clearNode(profList);
    if (!profs.length) {
      profList.appendChild(mk('div', { className: 'muted' }, 'Нет привязанных профилей Roblox'));
    } else {
      for (const lp of profs) {
        const row = mk('div', { className: 'dev-row row between' });
        const left = mk('div');
        const title = mk('div', { className: 'account-linked-main' });
        if (lp.in_game) title.appendChild(mk('span', { className: 'online-emoji' }, '🟢'));
        else if (lp.is_online) title.appendChild(mk('span', { className: 'online-emoji' }, '🟠'));
        if (lp.custom_prefix) {
          const pSpan = mk('span', { className: 'nick-preview' }, lp.custom_prefix);
          applyColorSpecToSpan(pSpan, lp.custom_prefix_color || '#FFFFFF', lp.roblox_username, '#FFFFFF');
          title.appendChild(pSpan);
        }
        const lpName = mk('strong', null, lp.roblox_display_name || lp.roblox_username);
        if (lp.role_color) applyColorSpecToSpan(lpName, lp.role_color, lp.roblox_username);
        title.appendChild(lpName);
        if (lp.verified) title.appendChild(createBadgeSvg('verified', 13));
        if (lp.is_banned) title.appendChild(mk('span', { className: 'user-status-pill banned' }, 'БАН'));
        left.appendChild(title);
        left.appendChild(mk(
          'div',
          { className: 'muted tabular' },
          '@' + lp.roblox_username + ' • Roblox ID: ' + lp.roblox_user_id + ' • ' + linkMethodLabel(lp.link_method) + ' • ' + fmtTime(lp.linked_at)
        ));
        row.appendChild(left);

        const acts = mk('div', { className: 'row' });
        const profBtn = mk('button', { className: 'sm', type: 'button' }, 'Профиль');
        profBtn.addEventListener('click', () => {
          closeAccountModal();
          openUserModal(lp.user_id || lp.roblox_user_id);
        });
        acts.appendChild(profBtn);

        const unlinkBtn = mk('button', { className: 'danger sm', type: 'button' }, 'Отвязать');
        unlinkBtn.addEventListener('click', () => adminUnlinkAccountProfile(acc.id, lp.roblox_user_id, lp.roblox_username));
        acts.appendChild(unlinkBtn);

        row.appendChild(acts);
        profList.appendChild(row);
      }
    }

    const reqs = detail.manual_requests || [];
    el('accModalRequestsCount').textContent = reqs.length ? ('Всего: ' + reqs.length) : 'Нет заявок';
    const reqList = el('accModalRequestsList');
    clearNode(reqList);
    if (!reqs.length) {
      reqList.appendChild(mk('div', { className: 'muted' }, 'Ручных заявок с этого аккаунта не было'));
    } else {
      for (const r of reqs) {
        const row = mk('div', { className: 'dev-row row between' });
        const left = mk('div');
        left.appendChild(mk('strong', null, '@' + r.roblox_username));
        left.appendChild(mk(
          'span',
          { className: 'muted tabular' },
          (r.resolved_roblox_user_id ? (' • ID: ' + r.resolved_roblox_user_id) : '') +
          ' • ' + fmtTime(r.created_at) +
          (r.admin_note ? (' • ' + r.admin_note) : '')
        ));
        row.appendChild(left);
        const [stLabel, stCls] = manualStatusLabel(r.status);
        row.appendChild(mk('span', { className: stCls }, stLabel));
        reqList.appendChild(row);
      }
    }
  }

  async function saveAccountDisplayName() {
    if (!currentAccountDetail) return;
    const accId = currentAccountDetail.account.id;
    const name = (el('accEditDisplayName').value || '').trim();
    if (!name) {
      setStatus('Введите отображаемое имя', true);
      return;
    }
    try {
      await api('/api/admin/accounts/' + encodeURIComponent(accId) + '/update', {
        method: 'POST',
        body: JSON.stringify({ display_name: name })
      });
      setStatus('Данные аккаунта сохранены');
      await Promise.all([loadAccountsPage(accountsPage), openAccountModal(accId, false)]);
    } catch (e) {
      setStatus('Ошибка: ' + e.message, true);
    }
  }

  async function adminUnlinkAccountProfile(accountId, robloxUserId, robloxUsername) {
    try {
      await api('/api/admin/accounts/' + encodeURIComponent(accountId) + '/unlink', {
        method: 'POST',
        body: JSON.stringify({ roblox_user_id: robloxUserId })
      });
      setStatus('Профиль @' + robloxUsername + ' отвязан от аккаунта');
      await Promise.all([loadAccountsPage(accountsPage), openAccountModal(accountId, true)]);
    } catch (e) {
      setStatus('Ошибка отвязки: ' + e.message, true);
    }
  }

  function renderPrefixPresetsInto(containerEl, onPick) {
    if (!containerEl) return;
    clearNode(containerEl);
    if (!cachedPrefixPresets.length) {
      containerEl.appendChild(mk('span', { className: 'muted' }, 'Префиксов в профилях пока нет'));
      return;
    }
    for (const p of cachedPrefixPresets) {
      const btn = mk('button', {
        className: 'prefix-preset-chip',
        type: 'button',
        title: (p.sample_username ? ('Пример: @' + p.sample_username + ' • ') : '') + 'Использован: ' + p.count
      });
      const label = mk('span', null, p.custom_prefix);
      applyColorSpecToSpan(label, p.custom_prefix_color || '#FFFFFF', p.sample_username || p.custom_prefix, '#FFFFFF');
      btn.appendChild(label);
      btn.addEventListener('click', () => onPick(p));
      containerEl.appendChild(btn);
    }
  }

  function populateExistingUserSelect() {
    const sel = el('accLinkExistingSelect');
    if (!sel) return;
    const prev = sel.value || '';
    clearNode(sel);
    sel.appendChild(mk('option', { value: '' }, 'Выбрать из существующих профилей (с префиксами)...'));
    for (const u of cachedUsersSample) {
      if (!u.external_user_id) continue;
      const pref = u.custom_prefix ? ('[' + u.custom_prefix + '] ') : '';
      const nick = u.custom_nick || u.display_name || u.username;
      const rbx = u.external_username ? ('@' + u.external_username) : ('@' + u.username);
      sel.appendChild(mk('option', { value: u.id }, pref + nick + ' (' + rbx + ' • ID: ' + u.external_user_id + ')'));
    }
    if (prev) sel.value = prev;
  }

  async function loadPrefixPresets() {
    try {
      const list = await api('/api/admin/profile-prefixes');
      cachedPrefixPresets = Array.isArray(list) ? list : [];
      renderPrefixPresetsInto(el('modalPrefixPresets'), (p) => {
        el('modalPrefixInput').value = p.custom_prefix || '';
        const col = parseNickSpec(p.custom_prefix_color || '#FFFFFF', 'Tag').stops[0];
        el('modalPrefixColor').value = col;
        if (p.role_color && !el('modalColorHex').value.trim()) {
          loadColorIntoEditor(
            p.role_color,
            currentDetail ? (currentDetail.custom_nick || currentDetail.display_name || currentDetail.username) : 'Player',
            currentDetail ? (currentDetail.external_username || currentDetail.username) : 'Player'
          );
        }
        renderLiveChatPreview();
      });
    } catch (_) {}
  }

  async function adminLinkAccountProfile() {
    if (!currentAccountDetail) return;
    const accId = currentAccountDetail.account.id;
    const existingUid = (el('accLinkExistingSelect').value || '').trim();
    const rbxId = (el('accLinkRobloxId').value || '').trim();
    const rbxName = (el('accLinkRobloxName').value || '').trim();
    if (!existingUid && !rbxId && !rbxName) {
      setStatus('Выберите профиль из списка либо введите Roblox ID / ник', true);
      return;
    }
    try {
      const res = await api('/api/admin/accounts/' + encodeURIComponent(accId) + '/link', {
        method: 'POST',
        body: JSON.stringify({
          existing_user_id: existingUid || null,
          roblox_user_id: rbxId || null,
          roblox_username: rbxName || null
        })
      });
      el('accLinkExistingSelect').value = '';
      el('accLinkRobloxId').value = '';
      el('accLinkRobloxName').value = '';
      setStatus('Профиль @' + (res.roblox_username || rbxId || 'Roblox') + ' привязан к кабинету без верификации');
      await Promise.all([loadAccountsPage(accountsPage), openAccountModal(accId, true)]);
    } catch (e) {
      setStatus('Ошибка привязки: ' + e.message, true);
    }
  }

  async function loadAll() {
    try {
      const [reports, alerts, bans, usersMeta, accountsMeta, anns, manualLinks] = await Promise.all([
        api('/api/admin/reports'),
        api('/api/admin/alerts'),
        api('/api/admin/bans'),
        api('/api/admin/users?page=' + usersPage + '&limit=' + USERS_PAGE_SIZE + '&sort=' + encodeURIComponent(el('usersSortSelect').value || 'online') + '&q=' + encodeURIComponent((el('usersFilterInput').value || '').trim())),
        api('/api/admin/accounts?page=' + accountsPage + '&limit=' + ACCOUNTS_PAGE_SIZE + '&sort=' + encodeURIComponent(el('accountsSortSelect').value || 'last_login') + '&q=' + encodeURIComponent((el('accountsFilterInput').value || '').trim())),
        api('/api/admin/announcements'),
        api('/api/admin/manual-links')
      ]);
      showAuthed(true);
      renderReports(reports);
      renderAlerts(alerts);
      renderBans(bans);
      renderAnnouncements(anns);
      renderManualLinks(manualLinks);
      usersTotal = usersMeta.total || 0;
      el('userTotalCount').textContent = String(usersTotal);
      renderUsersList(usersMeta);
      accountsTotal = accountsMeta.total || 0;
      el('accountTotalCount').textContent = String(accountsTotal);
      renderAccountsList(accountsMeta);
      loadPrefixPresets();
      loadOverviewCounts();
    } catch (e) {
      setStatus('Ошибка: ' + e.message, true);
    }
  }

  async function loadManualLinks() {
    try {
      const list = await api('/api/admin/manual-links');
      renderManualLinks(list);
    } catch (e) {
      setStatus('Ошибка заявок: ' + e.message, true);
    }
  }

  function renderManualLinks(list) {
    const arr = Array.isArray(list) ? list : [];
    if (el('manualLinkCount')) el('manualLinkCount').textContent = String(arr.length);
    if (el('manualLinksPaneCount')) el('manualLinksPaneCount').textContent = String(arr.length);
    const root = el('manualLinksList');
    if (!root) return;
    clearNode(root);
    if (!arr.length) {
      root.appendChild(mk('div', { className: 'subcard muted' }, 'Новых заявок на привязку нет.'));
      return;
    }
    for (const r of arr) {
      const card = mk('div', { className: 'subcard manual-admin-card' });

      const top = mk('div', { className: 'row between' });
      const titleGroup = mk('div', { className: 'row' });
      titleGroup.appendChild(mk('strong', {}, 'Roblox: @' + r.roblox_username));
      const searchLink = mk('a', {
        className: 'manual-admin-link',
        href: 'https://www.roblox.com/search/users?keyword=' + encodeURIComponent(r.roblox_username),
        target: '_blank',
        rel: 'noopener noreferrer'
      }, 'Поиск в Roblox ↗');
      titleGroup.appendChild(searchLink);
      top.appendChild(titleGroup);
      top.appendChild(mk('span', { className: 'muted tabular' }, fmtTime(r.created_at)));
      card.appendChild(top);

      const emailRow = mk('div', { className: 'muted' });
      const emailText = r.cabinet_email || 'почта не указана';
      emailRow.textContent = 'Почта кабинета: ' + emailText + ' (' + (r.cabinet_display_name || 'Кабинет') + ', привязано профилей: ' + (r.linked_profiles_count || 0) + ')';
      card.appendChild(emailRow);

      if (r.contact) {
        card.appendChild(mk('div', { className: 'muted' }, 'Контакт: ' + r.contact));
      }

      const phraseRow = mk('div', { className: 'row between' });
      phraseRow.appendChild(mk('div', { className: 'manual-admin-phrase' }, r.phrase));
      const copyPhraseBtn = mk('button', { className: 'sm', type: 'button' }, 'Копировать');
      copyPhraseBtn.addEventListener('click', () => {
        navigator.clipboard.writeText(r.phrase || '').then(() => setStatus('Кодовые слова скопированы'));
      });
      phraseRow.appendChild(copyPhraseBtn);
      card.appendChild(phraseRow);

      const approveRow = mk('div', { className: 'manual-admin-actions' });
      const idInput = mk('input', { placeholder: 'Введите найденный Roblox User ID (цифры)' });
      idInput.inputMode = 'numeric';
      const approveBtn = mk('button', { className: 'primary sm', type: 'button' }, 'Подтвердить и привязать');
      approveBtn.addEventListener('click', async () => {
        const val = idInput.value.trim();
        if (!/^\d+$/.test(val)) {
          setStatus('Введите корректный числовой Roblox User ID', true);
          return;
        }
        approveBtn.disabled = true;
        try {
          await api('/api/admin/manual-links/' + encodeURIComponent(r.id) + '/approve', {
            method: 'POST',
            body: JSON.stringify({
              roblox_user_id: val,
              roblox_username: r.roblox_username
            })
          });
          setStatus('Профиль @' + r.roblox_username + ' (ID ' + val + ') привязан без галочки');
          await loadManualLinks();
        } catch (e) {
          setStatus('Ошибка подтверждения: ' + e.message, true);
        } finally {
          approveBtn.disabled = false;
        }
      });
      approveRow.appendChild(idInput);
      approveRow.appendChild(approveBtn);
      card.appendChild(approveRow);

      const rejectRow = mk('div', { className: 'manual-admin-reject-row' });
      const reasonInput = mk('input', { placeholder: 'Причина отклонения (необязательно)' });
      const rejectBtn = mk('button', { className: 'danger sm', type: 'button' }, 'Отклонить');
      rejectBtn.addEventListener('click', async () => {
        rejectBtn.disabled = true;
        try {
          await api('/api/admin/manual-links/' + encodeURIComponent(r.id) + '/reject', {
            method: 'POST',
            body: JSON.stringify({ reason: reasonInput.value.trim() || null })
          });
          setStatus('Заявка @' + r.roblox_username + ' отклонена');
          await loadManualLinks();
        } catch (e) {
          setStatus('Ошибка отклонения: ' + e.message, true);
        } finally {
          rejectBtn.disabled = false;
        }
      });
      rejectRow.appendChild(reasonInput);
      rejectRow.appendChild(rejectBtn);
      card.appendChild(rejectRow);

      root.appendChild(card);
    }
  }

  async function loadAnnouncements() {
    try {
      const list = await api('/api/admin/announcements');
      renderAnnouncements(list);
    } catch (e) {
      setStatus('Ошибка объявлений: ' + e.message, true);
    }
  }

  function renderAnnouncements(list) {
    const arr = Array.isArray(list) ? list : [];
    el('annCount').textContent = String(arr.length);
    el('annPaneCount').textContent = String(arr.length);
    const root = el('announcementsList');
    clearNode(root);
    if (!arr.length) {
      root.appendChild(mk('div', { className: 'subcard muted' }, 'Вставок пока нет. Создайте рекламу или уведомление справа.'));
      return;
    }
    for (const a of arr) {
      const isNotice = a.kind === 'admin_notice';
      const isManualOnly = !a.every_n_messages || a.every_n_messages <= 0;
      const card = mk('div', { className: 'subcard broadcast-card ' + (isNotice ? 'kind-staff' : 'kind-partner') });
      const top = mk('div', { className: 'row between' });
      const badge = mk('span', { className: 'broadcast-pill ' + (isNotice ? 'kind-staff' : 'kind-partner') }, isNotice ? 'Уведомление админа' : 'Партнёрская реклама');
      top.appendChild(badge);
      top.appendChild(mk('span', { className: 'muted tabular' }, isManualOnly ? 'только вручную (0)' : ('каждые ' + a.every_n_messages + ' сообщ.')));
      card.appendChild(top);

      card.appendChild(mk('div', { className: 'broadcast-title' }, a.title));
      if (a.subtitle) {
        card.appendChild(mk('div', { className: 'muted' }, a.subtitle));
      }
      if (a.url) {
        card.appendChild(mk('div', { className: 'muted broadcast-url' }, a.url));
      }

      const actions = mk('div', { className: 'row top-gap' });
      const btnSend = mk('button', { className: 'primary sm', type: 'button' }, 'Отправить сейчас в чаты');
      btnSend.addEventListener('click', async () => {
        try {
          await api('/api/admin/announcements/' + encodeURIComponent(a.id) + '/send', { method: 'POST' });
          setStatus('Отправлено во все активные чаты');
        } catch (e) { setStatus('Ошибка: ' + e.message, true); }
      });
      actions.appendChild(btnSend);

      if (!isManualOnly) {
        const btnToggle = mk('button', { className: (a.enabled ? 'ok ' : '') + 'sm', type: 'button' }, a.enabled ? 'Авто: Вкл' : 'Авто: Выкл');
        btnToggle.addEventListener('click', async () => {
          try {
            await api('/api/admin/announcements/' + encodeURIComponent(a.id) + '/toggle', { method: 'POST' });
            await loadAnnouncements();
          } catch (e) { setStatus('Ошибка: ' + e.message, true); }
        });
        actions.appendChild(btnToggle);
      }

      const btnDel = mk('button', { className: 'danger sm', type: 'button' }, 'Удалить');
      btnDel.addEventListener('click', async () => {
        btnDel.disabled = true;
        try {
          await api('/api/admin/announcements/' + encodeURIComponent(a.id) + '/delete', { method: 'POST' });
          await loadAnnouncements();
          setStatus('Вставка удалена');
        } catch (e) {
          btnDel.disabled = false;
          setStatus('Ошибка: ' + e.message, true);
        }
      });
      actions.appendChild(btnDel);

      card.appendChild(actions);
      root.appendChild(card);
    }
  }

  function renderReports(list) {
    el('repCount').textContent = String(list.length);
    const root = el('reports');
    clearNode(root);
    if (!list.length) {
      root.appendChild(mk('div', { className: 'subcard muted' }, 'Открытых жалоб нет.'));
      return;
    }

    for (const r of list) {
      const card = mk('div', { className: 'subcard' });
      const top = mk('div', { className: 'row between' });
      const left = mk('div');
      left.appendChild(mk('strong', null, r.target_username + ' '));
      left.appendChild(mk('span', { className: 'muted' }, 'Roblox ID: ' + (r.target_external_user_id || '—')));
      top.appendChild(left);
      top.appendChild(mk('span', { className: 'muted' }, 'От ' + r.reporter_username + ' • ' + r.reason));
      card.appendChild(top);

      card.appendChild(mk('div', { className: 'msg' }, r.message_text));

      const ctxBox = mk('div', { className: 'ctx' });
      for (const c of (r.context || [])) {
        const line = mk('div');
        line.appendChild(mk('b', null, c.author_display_name));
        line.appendChild(document.createTextNode(' (' + (c.external_user_id || '—') + '): ' + c.text));
        ctxBox.appendChild(line);
      }
      card.appendChild(ctxBox);

      const actions = mk('div', { className: 'row top-gap' });
      const delWrap = mk('label', { className: 'muted' });
      const delChk = mk('input', { type: 'checkbox' });
      delWrap.appendChild(delChk);
      delWrap.appendChild(document.createTextNode(' Удалить сообщения'));

      for (const [label, hours] of [['Бан 24ч', 24], ['Бан 7д', 168], ['Навсегда', null]]) {
        const b = mk('button', { className: 'danger sm', type: 'button' }, label);
        b.addEventListener('click', () => banFromReport(r.id, r.target_user_id, r.target_external_user_id, r.reason, hours, delChk.checked));
        actions.appendChild(b);
      }
      const prof = mk('button', { className: 'sm', type: 'button' }, 'Профиль');
      prof.addEventListener('click', () => openUserModal(r.target_external_user_id || r.target_user_id));
      actions.appendChild(prof);

      const chatLink = mk('a', {
        className: 'btn-link',
        href: '/admin/reports/' + encodeURIComponent(r.id) + '/chat#reported',
        target: '_blank',
        rel: 'noopener noreferrer',
      }, 'Весь чат (HTML)');
      actions.appendChild(chatLink);

      const d = mk('button', { className: 'sm', type: 'button' }, 'Отклонить');
      d.addEventListener('click', () => dismissReport(r.id));
      actions.appendChild(d);
      actions.appendChild(delWrap);
      card.appendChild(actions);

      root.appendChild(card);
    }
  }

  function alertMeta(alertType) {
    switch (alertType) {
      case 'hwid_change': return ['Смена диска (HWID)', 'alert-badge alert-hwid'];
      case 'ip_change': return ['Смена IP', 'alert-badge alert-ip'];
      case 'multi_account': return ['Мультиаккаунт', 'alert-badge alert-multi'];
      case 'verified_claim_attempt': return ['Подмена ID', 'alert-badge alert-spoof'];
      default: return [alertType, 'alert-badge alert-multi'];
    }
  }

  function buildAlertCard(a, compact) {
    const card = mk('div', { className: 'subcard' });
    const top = mk('div', { className: 'row between' });
    const left = mk('div', { className: 'row' });
    const [badgeText, badgeClass] = alertMeta(a.alert_type);
    left.appendChild(mk('span', { className: badgeClass }, badgeText));
    left.appendChild(mk('strong', null, a.display_name + ' (@' + a.username + ')'));
    top.appendChild(left);
    top.appendChild(mk('span', { className: 'muted' }, 'ID: ' + (a.external_user_id || '—') + ' • ' + fmtTime(a.created_at)));
    card.appendChild(top);

    const diff = mk('div', { className: 'diff-box' });
    diff.appendChild(mk('div', null, a.details));
    if (a.alert_type !== 'multi_account' && (a.old_value || a.new_value)) {
      diff.appendChild(mk('div', { className: 'muted' }, 'Было: ' + (a.old_value || '—') + '  →  Стало: ' + (a.new_value || '—')));
    }
    if (a.related_accounts && a.related_accounts.length) {
      diff.appendChild(mk('div', { className: 'muted' }, 'Связанные аккаунты: ' + a.related_accounts.join(', ')));
    }
    card.appendChild(diff);

    if (a.status === 'open') {
      const actions = mk('div', { className: 'row' });
      const btnApprove = mk('button', { className: 'ok sm', type: 'button' }, 'Одобрить');
      btnApprove.addEventListener('click', () => actAlert(a.id, 'approve'));
      actions.appendChild(btnApprove);

      const btnIgnore = mk('button', { className: 'sm', type: 'button' }, 'Игнорировать');
      btnIgnore.addEventListener('click', () => actAlert(a.id, 'ignore'));
      actions.appendChild(btnIgnore);

      if (a.new_hwid_hash || a.new_ip_hash) {
        const btnBlock = mk('button', { className: 'danger sm', type: 'button' }, 'Заблокировать устройство');
        btnBlock.addEventListener('click', () => actAlert(a.id, 'block-device'));
        actions.appendChild(btnBlock);
      }

      if (!compact) {
        const btnProf = mk('button', { className: 'sm', type: 'button' }, 'Профиль');
        btnProf.addEventListener('click', () => openUserModal(a.external_user_id || a.user_id));
        actions.appendChild(btnProf);
      }
      card.appendChild(actions);
    } else {
      card.appendChild(mk('div', { className: 'muted' }, 'Статус: ' + a.status));
    }
    return card;
  }

  function renderAlerts(list) {
    el('alertCount').textContent = String(list.length);
    const root = el('alerts');
    clearNode(root);
    if (!list.length) {
      root.appendChild(mk('div', { className: 'subcard muted' }, 'Подозрительных смен HWID нет.'));
      return;
    }
    for (const a of list) {
      root.appendChild(buildAlertCard(a, false));
    }
  }

  function renderBans(list) {
    el('banCount').textContent = String(list.length);
    const root = el('bans');
    clearNode(root);
    if (!list.length) {
      root.appendChild(mk('div', { className: 'muted' }, 'Активных блокировок нет.'));
      return;
    }
    for (const b of list) {
      const card = mk('div', { className: 'subcard row between' });
      const info = mk('div');
      info.appendChild(mk('strong', null, 'Roblox ID: ' + (b.external_user_id || 'устройство') + ' '));
      const flags = [
        b.user_id ? ('Acc:' + b.user_id.slice(0, 8)) : 'device/pre-ban',
        b.has_ip ? 'IP' : '',
        b.has_hwid ? 'HWID' : '',
        b.reason
      ].filter(Boolean).join(' | ');
      info.appendChild(mk('span', { className: 'muted' }, flags));
      card.appendChild(info);

      const btn = mk('button', { className: 'sm', type: 'button' }, 'Разбанить');
      btn.addEventListener('click', () => revokeBan(b.id));
      card.appendChild(btn);
      root.appendChild(card);
    }
  }

  async function openUserModal(query, preserveInputs) {
    const q = String(query || '').trim();
    if (!q) {
      setStatus('Введите Roblox User ID или никнейм', true);
      return;
    }
    try {
      const d = await api('/api/admin/user-detail?q=' + encodeURIComponent(q));
      currentDetail = d;
      const modal = renderUserModal(currentDetail);
    void modal;
    renderPrefixPresetsInto(el('modalPrefixPresets'), (p) => {
      el('modalPrefixInput').value = p.custom_prefix || '';
      const col = parseNickSpec(p.custom_prefix_color || '#FFFFFF', 'Tag').stops[0];
      el('modalPrefixColor').value = col;
      if (p.role_color && !el('modalColorHex').value.trim()) {
        loadColorIntoEditor(
          p.role_color,
          currentDetail ? (currentDetail.custom_nick || currentDetail.display_name || currentDetail.username) : 'Player',
          currentDetail ? (currentDetail.external_username || currentDetail.username) : 'Player'
        );
      }
      renderLiveChatPreview();
    });
      modalBackdrop.classList.remove('hidden');
      if (!preserveInputs) {
        setStatus('Открыт профиль ' + (d.custom_nick || d.display_name), false, true);
      }
    } catch (e) {
      if (!preserveInputs) {
        setStatus('Не найден: ' + e.message, true);
      }
    }
  }

  function closeUserModal() {
    modalBackdrop.classList.add('hidden');
    currentDetail = null;
  }

  let stopCount = 2;

  function parseNickSpec(raw, fallbackNick) {
    const val = String(raw || '').trim();
    const defHex = proceduralNickHex(fallbackNick || 'Player');
    if (!val) return { mode: 'solid', stops: [defHex, '#C084FC'], isDefault: true };
    if (val.startsWith('grad:') || val.startsWith('shimmer:')) {
      const colon = val.indexOf(':');
      const mode = val.slice(0, colon);
      const parts = val.slice(colon + 1).split(',').map((s) => s.trim()).filter((s) => /^#[0-9a-fA-F]{6}$/.test(s));
      if (parts.length >= 2) {
        return { mode, stops: parts.slice(0, 4).map((s) => s.toUpperCase()), isDefault: false };
      }
    }
    if (/^#[0-9a-fA-F]{6}$/.test(val)) {
      return { mode: 'solid', stops: [val.toUpperCase(), '#C084FC'], isDefault: false };
    }
    return { mode: 'solid', stops: [defHex, '#C084FC'], isDefault: true };
  }

  function applyColorSpecToSpan(span, rawSpec, fallbackNick, defaultSolid) {
    span.classList.remove('is-gradient', 'is-shimmer');
    span.style.backgroundImage = '';
    span.style.color = '';
    const trimmed = String(rawSpec || '').trim();
    if (!trimmed && defaultSolid) {
      span.style.color = defaultSolid;
      return;
    }
    const parsed = parseNickSpec(trimmed, fallbackNick || 'Player');
    if (parsed.mode === 'grad') {
      span.classList.add('is-gradient');
      span.style.backgroundImage = 'linear-gradient(90deg, ' + parsed.stops.join(', ') + ')';
    } else if (parsed.mode === 'shimmer') {
      span.classList.add('is-shimmer');
      const loopStops = parsed.stops.concat([parsed.stops[0]]);
      span.style.backgroundImage = 'linear-gradient(90deg, ' + loopStops.join(', ') + ')';
    } else {
      span.style.color = parsed.stops[0];
    }
  }

  function currentEditorColorSpec(fallbackNick) {
    const rawHex = (el('modalColorHex').value || '').trim();
    if (/^(#[0-9a-fA-F]{6}|(grad|shimmer):#[0-9a-fA-F]{6}(,#[0-9a-fA-F]{6}){1,3})$/.test(rawHex)) {
      return rawHex;
    }
    return proceduralNickHex(fallbackNick || 'Player');
  }

  function renderLiveChatPreview() {
    if (!currentDetail) return;
    const prefixVal = (el('modalPrefixInput').value || '').trim();
    const customNickVal = (el('modalCustomNickInput').value || '').trim();
    const suffixVal = (el('modalSuffixInput').value || '').trim();
    const followNick = el('modalTagsFollowColor').checked;

    el('modalPrefixColor').disabled = followNick;
    el('modalSuffixColor').disabled = followNick;

    const shownNick = customNickVal || currentDetail.display_name || currentDetail.username;
    const colorSeed = currentDetail.external_username || currentDetail.username || shownNick;
    el('modalNickPreview').textContent = shownNick;

    const activeNickSpec = currentEditorColorSpec(colorSeed);
    const prefixSpec = followNick
      ? activeNickSpec
      : (el('modalPrefixColor').value || '#FFFFFF').toUpperCase();
    const suffixSpec = followNick
      ? activeNickSpec
      : (el('modalSuffixColor').value || '#FFFFFF').toUpperCase();

    const prefWrap = el('modalPreviewPrefix');
    clearNode(prefWrap);
    if (prefixVal) {
      const s = mk('span', { className: 'preview-tag nick-preview' }, prefixVal);
      applyColorSpecToSpan(s, prefixSpec, colorSeed, '#FFFFFF');
      prefWrap.appendChild(s);
    } else if (currentDetail.active_badge && currentDetail.active_badge !== 'verified') {
      const wrap = mk('span', { className: 'preview-tag' });
      wrap.appendChild(createBadgeSvg(currentDetail.active_badge, 15));
      prefWrap.appendChild(wrap);
    }

    const sufWrap = el('modalPreviewSuffix');
    clearNode(sufWrap);
    if (suffixVal) {
      const s = mk('span', { className: 'preview-suffix nick-preview' }, suffixVal);
      applyColorSpecToSpan(s, suffixSpec, colorSeed, '#FFFFFF');
      sufWrap.appendChild(s);
    } else if (currentDetail.verified && !currentDetail.hide_verification) {
      const wrap = mk('span', { className: 'preview-verif' });
      wrap.appendChild(createBadgeSvg('verified', 15));
      sufWrap.appendChild(wrap);
    }
  }

  function updateColorEditorUi(syncHexFromPickers) {
    const mode = el('modalColorMode').value;
    const isMulti = mode === 'grad' || mode === 'shimmer';
    const activeCount = isMulti ? Math.max(2, Math.min(4, stopCount)) : 1;
    for (let i = 1; i <= 4; i++) {
      el('modalStop' + i).classList.toggle('hidden', i > activeCount);
    }
    el('btnAddStop').classList.toggle('hidden', !isMulti || activeCount >= 4);
    el('btnRemStop').classList.toggle('hidden', !isMulti || activeCount <= 2);

    const stops = [];
    for (let i = 1; i <= activeCount; i++) {
      stops.push(el('modalStop' + i).value.toUpperCase());
    }
    if (syncHexFromPickers) {
      el('modalColorHex').value = isMulti ? (mode + ':' + stops.join(',')) : stops[0];
      el('modalColorModeHint').textContent = 'Кастомный цвет';
    }

    const preview = el('modalNickPreview');
    preview.classList.remove('is-gradient', 'is-shimmer');
    preview.style.backgroundImage = '';
    preview.style.color = '';
    if (mode === 'grad') {
      preview.classList.add('is-gradient');
      preview.style.backgroundImage = 'linear-gradient(90deg, ' + stops.join(', ') + ')';
    } else if (mode === 'shimmer') {
      preview.classList.add('is-shimmer');
      const loopStops = stops.concat([stops[0]]);
      preview.style.backgroundImage = 'linear-gradient(90deg, ' + loopStops.join(', ') + ')';
    } else {
      preview.style.color = stops[0];
    }
    renderLiveChatPreview();
  }

  function loadColorIntoEditor(rawColor, displayName, colorSeed) {
    el('modalNickPreview').textContent = displayName || 'Player';
    const parsed = parseNickSpec(rawColor, colorSeed || displayName);
    el('modalColorMode').value = parsed.mode;
    stopCount = Math.max(2, parsed.stops.length);
    const defaults = [parsed.stops[0], '#C084FC', '#F472B6', '#FBBF24'];
    for (let i = 1; i <= 4; i++) {
      el('modalStop' + i).value = parsed.stops[i - 1] || defaults[i - 1];
    }
    el('modalColorHex').value = rawColor || '';
    el('modalColorModeHint').textContent = parsed.isDefault
      ? ('Процедурный (' + parsed.stops[0] + ')')
      : 'Кастомный цвет';
    updateColorEditorUi(false);
  }

  function renderUserModal(d, preserveInputs) {
    el('modalUserTitle').textContent = (d.custom_nick || d.display_name) + ' (@' + d.username + ')';
    el('modalUserMeta').textContent =
      (d.in_game ? '🟢 На сервере • ' : (d.is_online ? '🟠 В оверлее • ' : '')) +
      'UserID: ' + d.id +
      ' • Roblox ID: ' + (d.external_user_id || '—') +
      (d.external_username ? (' • Roblox: @' + d.external_username) : '') +
      ' • Последний вход: ' + fmtTime(d.last_seen_at || d.created_at) +
      ' • Первый вход: ' + fmtTime(d.created_at) +
      (d.verified ? ' • Верифицирован' : '') +
      (d.active_badge ? (' • Активный бейдж: ' + d.active_badge) : '');
    if (!preserveInputs) {
      el('modalFlagDeleteMsgs').checked = false;
    }

    const banBanner = el('modalBanBanner');
    banBanner.classList.toggle('hidden', !d.is_banned);
    if (d.is_banned) {
      el('modalBanReason').textContent = d.active_ban_reason || 'Без причины';
    }

    const verBanner = el('modalVerifyBanner');
    verBanner.classList.toggle('is-verified', Boolean(d.verified));
    const verIcon = el('modalVerifyIcon');
    clearNode(verIcon);
    verIcon.appendChild(createBadgeSvg('verified', 16));
    if (!d.verified) {
      verIcon.style.opacity = '0.42';
    } else {
      verIcon.style.opacity = '1';
    }

    const verStatus = el('modalVerifiedStatus');
    const verBtn = el('btnModalToggleVerify');
    const noteSaveBtn = el('btnModalSaveVerifyNote');
    if (d.verified) {
      verStatus.textContent = 'Синяя галочка: выдана' + (d.hide_verification ? ' (скрыта пользователем)' : '');
      verBtn.textContent = 'Снять галочку';
      verBtn.className = 'sm danger';
      if (noteSaveBtn) noteSaveBtn.classList.remove('hidden');
    } else {
      verStatus.textContent = 'Синяя галочка: не выдана';
      verBtn.textContent = 'Выдать галочку';
      verBtn.className = 'sm ok';
      if (noteSaveBtn) noteSaveBtn.classList.add('hidden');
    }
    if (!preserveInputs && el('modalVerifyNoteInput')) {
      el('modalVerifyNoteInput').value = d.verified_note || '';
    }

    const ownedWrap = el('modalBadgesOwned');
    clearNode(ownedWrap);
    const ownedSet = new Set(d.badges || []);
    if (!d.badges || !d.badges.length) {
      ownedWrap.appendChild(mk('span', { className: 'muted' }, 'Бейджей пока нет'));
    } else {
      for (const b of d.badges) {
        const meta = BADGE_META[b];
        const chip = mk('span', { className: 'chip' });
        chip.appendChild(createBadgeSvg(b, 14));
        chip.appendChild(mk('span', null, meta ? meta.label : b));
        const rm = mk('button', { type: 'button', title: 'Снять бейдж' }, '×');
        rm.addEventListener('click', () => modalRevokeBadge(b));
        chip.appendChild(rm);
        ownedWrap.appendChild(chip);
      }
    }

    const presetsWrap = el('modalBadgePresets');
    clearNode(presetsWrap);
    for (const p of BADGE_PRESETS) {
      const meta = BADGE_META[p];
      const already = ownedSet.has(p);
      const btn = mk('button', {
        className: 'preset-btn' + (already ? ' owned' : ''),
        type: 'button'
      });
      btn.appendChild(createBadgeSvg(p, 14));
      btn.appendChild(mk('span', null, (already ? '✓ ' : '+ ') + (meta ? meta.label : p)));
      btn.addEventListener('click', () => modalGrantBadge(p));
      presetsWrap.appendChild(btn);
    }

    if (!preserveInputs) {
      el('modalPrefixInput').value = d.custom_prefix || '';
      el('modalPrefixColor').value = parseNickSpec(d.custom_prefix_color || '#FFFFFF', 'Tag').stops[0];
      el('modalCustomNickInput').value = d.custom_nick || '';
      el('modalSuffixInput').value = d.custom_suffix || '';
      el('modalSuffixColor').value = parseNickSpec(d.custom_suffix_color || '#FFFFFF', 'Tag').stops[0];

      const roleCol = (d.role_color || '').trim();
      const prefCol = (d.custom_prefix_color || '').trim();
      const sufCol = (d.custom_suffix_color || '').trim();
      const matchesRole = Boolean(roleCol) && (
        (d.custom_prefix && prefCol === roleCol) ||
        (d.custom_suffix && sufCol === roleCol)
      );
      const hasGradTag = prefCol.startsWith('grad:') || prefCol.startsWith('shimmer:') ||
        sufCol.startsWith('grad:') || sufCol.startsWith('shimmer:');
      el('modalTagsFollowColor').checked = Boolean(matchesRole || hasGradTag);

      loadColorIntoEditor(d.role_color || '', d.custom_nick || d.display_name || d.username, d.external_username || d.username);
    } else {
      renderLiveChatPreview();
    }

    const devList = el('modalDevicesList');
    clearNode(devList);
    if (!d.devices || !d.devices.length) {
      devList.appendChild(mk('div', { className: 'muted' }, 'Записей устройств пока нет'));
    } else {
      for (const dev of d.devices) {
        const row = mk('div', { className: 'dev-row' });
        row.appendChild(mk('strong', null, dev.kind.toUpperCase() + ': '));
        row.appendChild(document.createTextNode(dev.value_hash.slice(0, 16) + '… '));
        if (dev.hint) row.appendChild(mk('span', { className: 'muted' }, '(' + dev.hint + ') '));
        row.appendChild(mk('div', { className: 'muted' }, dev.status + ' • ' + fmtTime(dev.last_seen_at)));
        devList.appendChild(row);
      }
    }

    const relList = el('modalRelatedList');
    clearNode(relList);
    if (!d.related_accounts || !d.related_accounts.length) {
      relList.appendChild(mk('div', { className: 'muted' }, 'Совпадений с другими аккаунтами нет'));
    } else {
      for (const ru of d.related_accounts) {
        const row = mk('div', { className: 'dev-row row between' });
        row.appendChild(mk('span', null, ru.display_name + ' (@' + ru.username + ', ID:' + (ru.external_user_id || '—') + ')'));
        const btn = mk('button', { className: 'sm', type: 'button' }, 'Открыть');
        btn.addEventListener('click', () => openUserModal(ru.external_user_id || ru.id));
        row.appendChild(btn);
        relList.appendChild(row);
      }
    }

    const cabBox = el('modalWebCabinetBox');
    if (cabBox) {
      clearNode(cabBox);
      if (!d.web_cabinet) {
        cabBox.appendChild(mk('div', { className: 'muted' }, 'Не привязан к веб-кабинету (почте)'));
      } else {
        const wc = d.web_cabinet;
        const headRow = mk('div', { className: 'dev-row' });
        headRow.appendChild(mk('strong', null, wc.email || 'Без email'));
        headRow.appendChild(mk('span', { className: 'muted' }, ' • Кабинет: ' + wc.display_name + (wc.has_google ? ' (Google)' : '')));
        cabBox.appendChild(headRow);

        const profs = wc.linked_profiles || [];
        for (const lp of profs) {
          const pRow = mk('div', { className: 'dev-row row between' });
          const isCurrent = lp.user_id === d.id;
          pRow.appendChild(mk(
            'span',
            null,
            lp.roblox_display_name + ' (@' + lp.roblox_username + ', Roblox ID: ' + lp.roblox_user_id + ')' + (isCurrent ? ' • текущий' : '')
          ));
          if (!isCurrent) {
            const openBtn = mk('button', { className: 'sm', type: 'button' }, 'Открыть');
            openBtn.addEventListener('click', () => openUserModal(lp.user_id));
            pRow.appendChild(openBtn);
          }
          cabBox.appendChild(pRow);
        }
      }
    }

    const alList = el('modalAlertsList');
    clearNode(alList);
    if (!d.open_alerts || !d.open_alerts.length) {
      alList.appendChild(mk('div', { className: 'muted' }, 'Событий смены HWID нет'));
    } else {
      for (const a of d.open_alerts) {
        alList.appendChild(buildAlertCard(a, true));
      }
    }
  }

  async function refreshModalIfOpen(preserveInputs) {
    if (currentDetail) {
      await openUserModal(currentDetail.id, preserveInputs);
    }
  }

  async function modalToggleVerify() {
    if (!currentDetail) return;
    const path = currentDetail.verified ? '/api/admin/unverify' : '/api/admin/verify';
    const noteVal = el('modalVerifyNoteInput') ? el('modalVerifyNoteInput').value.trim() : '';
    try {
      await api(path, {
        method: 'POST',
        body: JSON.stringify({
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          note: currentDetail.verified ? null : (noteVal || null)
        })
      });
      setStatus(currentDetail.verified ? 'Верификация снята' : 'Верификация выдана');
      await refreshModalIfOpen();
      if (activeDashboardTab === 'users') await loadUsersPage(usersPage);
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function modalSaveVerifyNote() {
    if (!currentDetail || !currentDetail.verified) return;
    const noteVal = el('modalVerifyNoteInput') ? el('modalVerifyNoteInput').value.trim() : '';
    try {
      await api('/api/admin/verify', {
        method: 'POST',
        body: JSON.stringify({
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          note: noteVal || null
        })
      });
      setStatus(noteVal ? 'Пояснение к галочке сохранено' : 'Пояснение к галочке очищено');
      await refreshModalIfOpen();
      if (activeDashboardTab === 'users') await loadUsersPage(usersPage);
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function modalGrantBadge(badgeId) {
    if (!currentDetail) return;
    const key = String(badgeId || '').trim();
    if (!key) return;
    try {
      await api('/api/admin/badge/grant', {
        method: 'POST',
        body: JSON.stringify({
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          badge_id: key,
          note: 'admin-panel'
        })
      });
      el('modalBadgeCustom').value = '';
      setStatus('Бейдж выдан: ' + key);
      await refreshModalIfOpen();
      if (activeDashboardTab === 'users') await loadUsersPage(usersPage);
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function modalRevokeBadge(badgeId) {
    if (!currentDetail) return;
    try {
      await api('/api/admin/badge/revoke', {
        method: 'POST',
        body: JSON.stringify({
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          badge_id: badgeId
        })
      });
      setStatus('Бейдж снят: ' + badgeId);
      await refreshModalIfOpen();
      if (activeDashboardTab === 'users') await loadUsersPage(usersPage);
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function modalSaveColor(colorVal) {
    if (!currentDetail) return;
    try {
      await api('/api/admin/color', {
        method: 'POST',
        body: JSON.stringify({
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          color: colorVal
        })
      });
      setStatus(colorVal ? ('Цвет обновлён: ' + colorVal) : 'Цвет сброшен до стандартного процедурного');
      await refreshModalIfOpen();
      if (activeDashboardTab === 'users') await loadUsersPage(usersPage);
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function modalSaveTags(clearAll) {
    if (!currentDetail) return;
    const colorSeed = currentDetail.external_username || currentDetail.username || currentDetail.display_name;
    const followNick = el('modalTagsFollowColor').checked;
    const sharedColor = currentEditorColorSpec(colorSeed);
    const payload = clearAll
      ? {
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          custom_prefix: null,
          custom_prefix_color: null,
          custom_nick: null,
          custom_suffix: null,
          custom_suffix_color: null
        }
      : {
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          custom_prefix: el('modalPrefixInput').value.trim() || null,
          custom_prefix_color: followNick ? sharedColor : (el('modalPrefixColor').value.trim() || '#FFFFFF'),
          custom_nick: el('modalCustomNickInput').value.trim() || null,
          custom_suffix: el('modalSuffixInput').value.trim() || null,
          custom_suffix_color: followNick ? sharedColor : (el('modalSuffixColor').value.trim() || '#FFFFFF')
        };
    try {
      await api('/api/admin/user-tags', {
        method: 'POST',
        body: JSON.stringify(payload)
      });
      setStatus(clearAll ? 'Префикс, ник и суффикс сброшены' : 'Теги пользователя сохранены');
      await refreshModalIfOpen();
      if (activeDashboardTab === 'users') await loadUsersPage(usersPage);
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function modalSaveAppearance() {
    if (!currentDetail) return;
    const rawHex = el('modalColorHex').value.trim();
    const colorToSave = rawHex || null;
    const colorSeed = currentDetail.external_username || currentDetail.username || currentDetail.display_name;
    const followNick = el('modalTagsFollowColor').checked;
    const sharedColor = colorToSave || proceduralNickHex(colorSeed);
    const tagsPayload = {
      user_id: currentDetail.id,
      external_user_id: currentDetail.external_user_id,
      custom_prefix: el('modalPrefixInput').value.trim() || null,
      custom_prefix_color: followNick ? sharedColor : (el('modalPrefixColor').value.trim() || '#FFFFFF'),
      custom_nick: el('modalCustomNickInput').value.trim() || null,
      custom_suffix: el('modalSuffixInput').value.trim() || null,
      custom_suffix_color: followNick ? sharedColor : (el('modalSuffixColor').value.trim() || '#FFFFFF')
    };
    try {
      await api('/api/admin/color', {
        method: 'POST',
        body: JSON.stringify({
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          color: colorToSave
        })
      });
      await api('/api/admin/user-tags', {
        method: 'POST',
        body: JSON.stringify(tagsPayload)
      });
      setStatus('Оформление пользователя сохранено');
      await refreshModalIfOpen();
      loadPrefixPresets();
      if (activeDashboardTab === 'users') await loadUsersPage(usersPage);
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function modalBanUser() {
    if (!currentDetail) return;
    const reason = el('modalBanReasonInput').value.trim() || 'Нарушение правил';
    const durRaw = el('modalBanDur').value;
    try {
      await api('/api/admin/ban', {
        method: 'POST',
        body: JSON.stringify({
          report_id: null,
          target_user_id: el('modalFlagAcc').checked ? currentDetail.id : null,
          external_user_id: currentDetail.external_user_id,
          reason,
          duration_hours: durRaw ? Number(durRaw) : null,
          ban_ip: el('modalFlagIp').checked,
          ban_hwid: el('modalFlagHwid').checked,
          ban_external_id: el('modalFlagExt').checked,
          delete_messages: el('modalFlagDeleteMsgs').checked
        })
      });
      setStatus('Пользователь заблокирован');
      await loadAll();
      await refreshModalIfOpen();
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function banFromReport(reportId, userId, extId, reason, hours, deleteMessages) {
    try {
      await api('/api/admin/ban', {
        method: 'POST',
        body: JSON.stringify({
          report_id: reportId,
          target_user_id: userId,
          external_user_id: extId || null,
          reason,
          duration_hours: hours,
          ban_ip: true,
          ban_hwid: true,
          ban_external_id: true,
          delete_messages: Boolean(deleteMessages)
        })
      });
      await loadAll();
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function dismissReport(id) {
    try {
      await api('/api/admin/reports/' + encodeURIComponent(id) + '/dismiss', { method: 'POST' });
      await loadAll();
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function revokeBan(id) {
    try {
      await api('/api/admin/bans/' + encodeURIComponent(id) + '/revoke', { method: 'POST' });
      await loadAll();
      await refreshModalIfOpen();
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  async function actAlert(id, action) {
    try {
      await api('/api/admin/alerts/' + encodeURIComponent(id) + '/' + action, { method: 'POST' });
      setStatus('Действие выполнено (' + action + ')');
      await loadAll();
      await refreshModalIfOpen();
    } catch (e) { setStatus('Ошибка: ' + e.message, true); }
  }

  // Event bindings
  const dropZone = el('keyDropZone');
  const fileInput = el('keyFileInput');
  dropZone.addEventListener('click', () => fileInput.click());
  dropZone.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      fileInput.click();
    }
  });
  fileInput.addEventListener('change', (e) => {
    if (e.target.files && e.target.files[0]) handleKeyFile(e.target.files[0]);
  });
  dropZone.addEventListener('dragover', (e) => {
    e.preventDefault();
    dropZone.classList.add('dragover');
  });
  dropZone.addEventListener('dragleave', () => dropZone.classList.remove('dragover'));
  dropZone.addEventListener('drop', (e) => {
    e.preventDefault();
    dropZone.classList.remove('dragover');
    if (e.dataTransfer && e.dataTransfer.files && e.dataTransfer.files[0]) {
      handleKeyFile(e.dataTransfer.files[0]);
    }
  });

  const menuToggleBtn = el('menuToggleBtn');
  const mobileMenuPanel = el('mobileMenuPanel');
  if (menuToggleBtn && mobileMenuPanel) {
    menuToggleBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      const hidden = mobileMenuPanel.classList.toggle('hidden');
      menuToggleBtn.setAttribute('aria-expanded', hidden ? 'false' : 'true');
    });
    mobileMenuPanel.querySelectorAll('a, button').forEach((node) => {
      node.addEventListener('click', () => {
        mobileMenuPanel.classList.add('hidden');
        menuToggleBtn.setAttribute('aria-expanded', 'false');
      });
    });
    document.addEventListener('click', (e) => {
      if (!mobileMenuPanel.contains(e.target) && !menuToggleBtn.contains(e.target)) {
        mobileMenuPanel.classList.add('hidden');
        menuToggleBtn.setAttribute('aria-expanded', 'false');
      }
    });
  }

  el('btnLogout').addEventListener('click', logout);
  if (el('btnMobileLogout')) el('btnMobileLogout').addEventListener('click', logout);
  el('btnRefresh').addEventListener('click', async () => {
    await loadAll();
    setStatus('Данные обновлены');
  });
  el('btnTabModeration').addEventListener('click', () => switchDashboardTab('moderation'));
  el('btnTabUsers').addEventListener('click', () => switchDashboardTab('users'));
  el('btnTabAccounts').addEventListener('click', () => switchDashboardTab('accounts'));
  el('btnTabAnnouncements').addEventListener('click', () => switchDashboardTab('announcements'));
  if (el('annManualOnly') && el('annFreq')) {
    el('annManualOnly').addEventListener('change', () => {
      if (el('annManualOnly').checked) {
        el('annFreq').value = '0';
        el('annFreq').disabled = true;
      } else {
        el('annFreq').disabled = false;
        if (el('annFreq').value === '0') el('annFreq').value = '45';
      }
    });
    el('annFreq').addEventListener('input', () => {
      if (el('annFreq').value.trim() === '0') {
        el('annManualOnly').checked = true;
      }
    });
  }
  el('announcementForm').addEventListener('submit', async (e) => {
    e.preventDefault();
    const kind = el('annKind').value;
    const title = el('annTitle').value.trim();
    const subtitle = el('annSub').value.trim();
    const url = el('annUrl').value.trim();
    const manualOnly = Boolean(el('annManualOnly') && el('annManualOnly').checked);
    const parsedFreq = parseInt(el('annFreq').value, 10);
    const freq = manualOnly ? 0 : (Number.isFinite(parsedFreq) && parsedFreq >= 0 ? parsedFreq : 45);
    const sendNow = Boolean(el('annSendNow').checked);
    try {
      await api('/api/admin/announcements', {
        method: 'POST',
        body: JSON.stringify({
          kind,
          title,
          subtitle,
          url: url || null,
          every_n_messages: freq,
          send_now: sendNow
        })
      });
      el('announcementForm').reset();
      el('annFreq').disabled = false;
      el('annFreq').value = '45';
      await loadAnnouncements();
      setStatus(sendNow ? 'Вставка создана и отправлена в чаты' : 'Вставка создана');
    } catch (err) {
      setStatus('Ошибка: ' + err.message, true);
    }
  });
  el('btnUsersFilter').addEventListener('click', () => loadUsersPage(1));
  el('usersFilterInput').addEventListener('keydown', (e) => { if (e.key === 'Enter') loadUsersPage(1); });
  el('usersSortSelect').addEventListener('change', () => loadUsersPage(1));
  el('btnUsersPrev').addEventListener('click', () => loadUsersPage(usersPage - 1));
  el('btnUsersNext').addEventListener('click', () => loadUsersPage(usersPage + 1));

  el('btnAccountsFilter').addEventListener('click', () => loadAccountsPage(1));
  el('accountsFilterInput').addEventListener('keydown', (e) => { if (e.key === 'Enter') loadAccountsPage(1); });
  el('accountsSortSelect').addEventListener('change', () => loadAccountsPage(1));
  el('btnAccountsPrev').addEventListener('click', () => loadAccountsPage(accountsPage - 1));
  el('btnAccountsNext').addEventListener('click', () => loadAccountsPage(accountsPage + 1));

  el('btnCloseAccountModal').addEventListener('click', closeAccountModal);
  el('btnSaveAccount').addEventListener('click', saveAccountDisplayName);
  if (el('btnAccLinkProfile')) el('btnAccLinkProfile').addEventListener('click', adminLinkAccountProfile);
  if (el('accLinkExistingSelect')) {
    el('accLinkExistingSelect').addEventListener('change', () => {
      const uid = el('accLinkExistingSelect').value;
      const found = cachedUsersSample.find((u) => u.id === uid);
      if (found) {
        if (el('accLinkRobloxId')) el('accLinkRobloxId').value = found.external_user_id || '';
        if (el('accLinkRobloxName')) el('accLinkRobloxName').value = found.external_username || found.username || '';
      }
    });
  }
  accountModalBackdrop.addEventListener('click', (e) => {
    if (e.target === accountModalBackdrop) closeAccountModal();
  });

  el('btnCloseModal').addEventListener('click', closeUserModal);
  modalBackdrop.addEventListener('click', (e) => {
    if (e.target === modalBackdrop) closeUserModal();
  });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (!modalBackdrop.classList.contains('hidden')) closeUserModal();
      if (!accountModalBackdrop.classList.contains('hidden')) closeAccountModal();
    }
  });

  el('btnModalToggleVerify').addEventListener('click', modalToggleVerify);
  if (el('btnModalSaveVerifyNote')) el('btnModalSaveVerifyNote').addEventListener('click', modalSaveVerifyNote);
  el('btnModalGrantBadge').addEventListener('click', () => modalGrantBadge(el('modalBadgeCustom').value));
  el('modalColorMode').addEventListener('change', () => updateColorEditorUi(true));
  for (let i = 1; i <= 4; i++) {
    el('modalStop' + i).addEventListener('input', () => updateColorEditorUi(true));
  }
  el('btnAddStop').addEventListener('click', () => {
    if (stopCount < 4) { stopCount += 1; updateColorEditorUi(true); }
  });
  el('btnRemStop').addEventListener('click', () => {
    if (stopCount > 2) { stopCount -= 1; updateColorEditorUi(true); }
  });
  el('modalColorHex').addEventListener('input', () => {
    const val = el('modalColorHex').value.trim();
    if (/^(#[0-9a-fA-F]{6}|(grad|shimmer):#[0-9a-fA-F]{6}(,#[0-9a-fA-F]{6}){1,3})$/.test(val)) {
      const parsed = parseNickSpec(val, currentDetail ? (currentDetail.external_username || currentDetail.username) : 'Player');
      el('modalColorMode').value = parsed.mode;
      stopCount = Math.max(2, parsed.stops.length);
      for (let i = 1; i <= 4; i++) {
        if (parsed.stops[i - 1]) el('modalStop' + i).value = parsed.stops[i - 1];
      }
      el('modalColorModeHint').textContent = 'Кастомный цвет';
      updateColorEditorUi(false);
    }
  });
  el('btnModalSaveAppearance').addEventListener('click', modalSaveAppearance);
  el('btnModalResetColor').addEventListener('click', () => modalSaveColor(null));
  el('modalTagsFollowColor').addEventListener('change', renderLiveChatPreview);

  for (const id of ['modalPrefixInput', 'modalPrefixColor', 'modalCustomNickInput', 'modalSuffixInput', 'modalSuffixColor']) {
    el(id).addEventListener('input', () => {
      if (id === 'modalCustomNickInput' && currentDetail && !el('modalColorHex').value.trim()) {
        loadColorIntoEditor('', el('modalCustomNickInput').value.trim() || currentDetail.display_name || currentDetail.username, currentDetail.external_username || currentDetail.username);
      } else {
        renderLiveChatPreview();
      }
    });
  }
  el('btnModalClearTags').addEventListener('click', () => modalSaveTags(true));

  el('btnModalBan').addEventListener('click', modalBanUser);
  el('btnModalUnban').addEventListener('click', () => {
    if (currentDetail && currentDetail.active_ban_id) revokeBan(currentDetail.active_ban_id);
  });

  loadOverviewCounts();
  connectWebOverviewEvents();

  if (csrfToken) {
    loadAll();
  } else {
    api('/api/admin/session').then((sess) => {
      if (sess && sess.authenticated) {
        csrfToken = sess.csrf_token || '';
        if (csrfToken) sessionStorage.setItem('co_csrf', csrfToken);
        loadAll();
      }
    }).catch(() => {});
  }
})();
