(() => {
  'use strict';

  let csrfToken = sessionStorage.getItem('co_csrf') || '';
  let currentDetail = null;
  let activeDashboardTab = 'moderation';
  let usersPage = 1;
  let usersTotal = 0;
  let adminEventSource = null;
  const livePending = {
    reports: false,
    alerts: false,
    bans: false,
    users: false,
    announcements: false,
    modal: false
  };
  let liveFlushTimer = null;
  const USERS_PAGE_SIZE = 100;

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
  const statusEl = el('status');
  const loginBox = el('loginBox');
  const appBody = el('appBody');
  const modalBackdrop = el('userModalBackdrop');

  function setStatus(msg, isError) {
    statusEl.textContent = msg;
    statusEl.style.color = isError ? '#fa777c' : '#8c95a6';
  }

  function showAuthed(authed) {
    loginBox.classList.toggle('hidden', authed);
    appBody.classList.toggle('hidden', !authed);
    const topNav = el('topNav');
    if (topNav) topNav.classList.toggle('hidden', !authed);
    if (authed) {
      connectAdminEvents();
    } else {
      disconnectAdminEvents();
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
    const isAnn = tab === 'announcements';
    el('moderationPane').classList.toggle('hidden', !isMod);
    el('usersPane').classList.toggle('hidden', !isUsers);
    el('announcementsPane').classList.toggle('hidden', !isAnn);
    el('btnTabModeration').classList.toggle('primary', isMod);
    el('btnTabUsers').classList.toggle('primary', isUsers);
    el('btnTabAnnouncements').classList.toggle('primary', isAnn);
    if (isUsers) {
      loadUsersPage(usersPage);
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
      setStatus('Сессия активна');
      await loadAll();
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
    showAuthed(false);
    setStatus('Сессия завершена');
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
    if (livePending.announcements) {
      livePending.announcements = false;
      tasks.push(loadAnnouncements());
    }
    if (livePending.modal) {
      livePending.modal = false;
      if (currentDetail) {
        tasks.push(refreshModalIfOpen(true));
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
      setStatus('Подключено (Live)');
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
        if (currentDetail && (!evt.user_id || evt.user_id === currentDetail.id)) {
          livePending.modal = true;
        }
      } else if (evt.type === 'user_changed') {
        livePending.users = true;
        if (currentDetail && (!evt.user_id || evt.user_id === currentDetail.id)) {
          livePending.modal = true;
        }
      } else if (evt.type === 'reports_changed') {
        livePending.reports = true;
      } else if (evt.type === 'alerts_changed') {
        livePending.alerts = true;
        if (currentDetail) livePending.modal = true;
      } else if (evt.type === 'bans_changed') {
        livePending.bans = true;
        livePending.users = true;
        if (currentDetail) livePending.modal = true;
      } else if (evt.type === 'announcements_changed') {
        livePending.announcements = true;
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

  async function loadAll() {
    try {
      const [reports, alerts, bans, usersMeta, anns] = await Promise.all([
        api('/api/admin/reports'),
        api('/api/admin/alerts'),
        api('/api/admin/bans'),
        api('/api/admin/users?page=' + usersPage + '&limit=' + USERS_PAGE_SIZE + '&sort=' + encodeURIComponent(el('usersSortSelect').value || 'online') + '&q=' + encodeURIComponent((el('usersFilterInput').value || '').trim())),
        api('/api/admin/announcements')
      ]);
      showAuthed(true);
      setStatus(adminEventSource && adminEventSource.readyState === 1 ? 'Подключено (Live)' : 'Подключено');
      renderReports(reports);
      renderAlerts(alerts);
      renderBans(bans);
      renderAnnouncements(anns);
      usersTotal = usersMeta.total || 0;
      el('userTotalCount').textContent = String(usersTotal);
      renderUsersList(usersMeta);
    } catch (e) {
      setStatus('Ошибка: ' + e.message, true);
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
      const card = mk('div', { className: 'subcard ann-card ' + (isNotice ? 'is-notice' : 'is-ad') });
      const top = mk('div', { className: 'row between' });
      const badge = mk('span', { className: 'ann-kind-pill ' + (isNotice ? 'is-notice' : 'is-ad') }, isNotice ? 'Уведомление админа' : 'Партнёрская реклама');
      top.appendChild(badge);
      top.appendChild(mk('span', { className: 'muted tabular' }, a.every_n_messages > 0 ? ('каждые ' + a.every_n_messages + ' сообщ.') : 'только вручную'));
      card.appendChild(top);

      card.appendChild(mk('div', { className: 'ann-title' }, a.title));
      if (a.subtitle) {
        card.appendChild(mk('div', { className: 'muted' }, a.subtitle));
      }
      if (a.url) {
        card.appendChild(mk('div', { className: 'muted ann-url' }, a.url));
      }

      const actions = mk('div', { className: 'row top-gap' });
      const btnSend = mk('button', { className: 'primary sm', type: 'button' }, 'Отправить сейчас');
      btnSend.addEventListener('click', async () => {
        try {
          await api('/api/admin/announcements/' + encodeURIComponent(a.id) + '/send', { method: 'POST' });
          setStatus('Отправлено во все активные чаты');
        } catch (e) { setStatus('Ошибка: ' + e.message, true); }
      });
      actions.appendChild(btnSend);

      const btnToggle = mk('button', { className: (a.enabled ? 'ok ' : '') + 'sm', type: 'button' }, a.enabled ? 'Вкл' : 'Выкл');
      btnToggle.addEventListener('click', async () => {
        try {
          await api('/api/admin/announcements/' + encodeURIComponent(a.id) + '/toggle', { method: 'POST' });
          await loadAnnouncements();
        } catch (e) { setStatus('Ошибка: ' + e.message, true); }
      });
      actions.appendChild(btnToggle);

      const btnDel = mk('button', { className: 'danger sm', type: 'button' }, 'Удалить');
      btnDel.addEventListener('click', async () => {
        try {
          await api('/api/admin/announcements/' + encodeURIComponent(a.id) + '/delete', { method: 'POST' });
          await loadAnnouncements();
        } catch (e) { setStatus('Ошибка: ' + e.message, true); }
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
      renderUserModal(d, Boolean(preserveInputs));
      modalBackdrop.classList.remove('hidden');
      if (!preserveInputs) {
        setStatus('Открыт профиль ' + (d.custom_nick || d.display_name));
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
    if (d.verified) {
      verStatus.textContent = 'Синяя галочка: выдана' + (d.hide_verification ? ' (скрыта пользователем)' : '');
      verBtn.textContent = 'Снять галочку';
      verBtn.className = 'sm danger';
    } else {
      verStatus.textContent = 'Синяя галочка: не выдана';
      verBtn.textContent = 'Выдать галочку';
      verBtn.className = 'sm ok';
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
    try {
      await api(path, {
        method: 'POST',
        body: JSON.stringify({
          user_id: currentDetail.id,
          external_user_id: currentDetail.external_user_id,
          note: 'admin-panel'
        })
      });
      setStatus(currentDetail.verified ? 'Верификация снята' : 'Верификация выдана');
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

  el('btnLogout').addEventListener('click', logout);
  el('btnRefresh').addEventListener('click', loadAll);
  el('btnTabModeration').addEventListener('click', () => switchDashboardTab('moderation'));
  el('btnTabUsers').addEventListener('click', () => switchDashboardTab('users'));
  el('btnTabAnnouncements').addEventListener('click', () => switchDashboardTab('announcements'));
  el('announcementForm').addEventListener('submit', async (e) => {
    e.preventDefault();
    const kind = el('annKind').value;
    const title = el('annTitle').value.trim();
    const subtitle = el('annSub').value.trim();
    const url = el('annUrl').value.trim();
    const freq = parseInt(el('annFreq').value, 10);
    const sendNow = Boolean(el('annSendNow').checked);
    try {
      await api('/api/admin/announcements', {
        method: 'POST',
        body: JSON.stringify({
          kind,
          title,
          subtitle,
          url: url || null,
          every_n_messages: Number.isFinite(freq) ? freq : 45,
          send_now: sendNow
        })
      });
      el('announcementForm').reset();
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

  el('btnOpenUser').addEventListener('click', () => openUserModal(el('userSearchInput').value));
  el('userSearchInput').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') openUserModal(el('userSearchInput').value);
  });

  el('btnToggleBans').addEventListener('click', () => el('bansDrawer').classList.toggle('hidden'));
  el('btnCloseBans').addEventListener('click', () => el('bansDrawer').classList.add('hidden'));

  el('btnCloseModal').addEventListener('click', closeUserModal);
  modalBackdrop.addEventListener('click', (e) => {
    if (e.target === modalBackdrop) closeUserModal();
  });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !modalBackdrop.classList.contains('hidden')) closeUserModal();
  });

  el('btnModalToggleVerify').addEventListener('click', modalToggleVerify);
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
