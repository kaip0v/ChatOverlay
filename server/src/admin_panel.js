(() => {
  'use strict';

  const CO = window.CO;
  const createBadgeSvg = CO.createBadgeSvg;
  const proceduralNickHex = CO.proceduralNickHex;
  const parseNickSpec = CO.parseNickColorSpec;
  const applyColorSpecToSpan = CO.applyNickColor;

  let csrfToken = sessionStorage.getItem('co_csrf') || '';
  let currentDetail = null;
  let currentAccountDetail = null;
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
    bans: false,
    users: false,
    accounts: false,
    announcements: false,
    manualLinks: false,
    alerts: false,
    modal: false,
    accountModal: false
  };
  let liveFlushTimer = null;
  let annLoadSeq = 0;
  let annSubmitting = false;
  const USERS_PAGE_SIZE = 100;
  const ACCOUNTS_PAGE_SIZE = 50;

  const BADGE_META = {
    verified: { label: 'Верифицирован', color: '#0066FF' },
    tolyan: { label: 'помощник толян', color: '#64B5F6' }
  };
  const BADGE_PRESETS = ['tolyan'];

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

  function switchDashboardTab(tab) {
    activeDashboardTab = tab;
    const isMod = tab === 'moderation';
    const isUsers = tab === 'users';
    const isAcc = tab === 'accounts';
    const isAnn = tab === 'announcements';
    const isRecap = tab === 'recap';
    el('moderationPane').classList.toggle('hidden', !isMod);
    el('usersPane').classList.toggle('hidden', !isUsers);
    el('accountsPane').classList.toggle('hidden', !isAcc);
    el('announcementsPane').classList.toggle('hidden', !isAnn);
    if (el('recapPane')) el('recapPane').classList.toggle('hidden', !isRecap);
    el('btnTabModeration').classList.toggle('primary', isMod);
    el('btnTabUsers').classList.toggle('primary', isUsers);
    el('btnTabAccounts').classList.toggle('primary', isAcc);
    el('btnTabAnnouncements').classList.toggle('primary', isAnn);
    if (el('btnTabRecap')) el('btnTabRecap').classList.toggle('primary', isRecap);
    if (isUsers) {
      loadUsersPage(usersPage);
    } else if (isAcc) {
      loadAccountsPage(accountsPage);
    } else if (isAnn) {
      loadAnnouncements();
    } else if (isRecap) {
      api('/api/admin/overview').then((ov) => {
        if (ov && ov.analytics) renderRecapAnalytics(ov.analytics);
      }).catch(() => {});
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
    if (livePending.alerts) {
      livePending.alerts = false;
      tasks.push(loadSecurityAudit());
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
      } else if (evt.type === 'alerts_changed') {
        livePending.alerts = true;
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
      } else if (u.web_online) {
        title.appendChild(mk('span', { className: 'online-emoji', title: 'Писал в веб-чате на сайте' }, '🌐'));
      }

      CO.renderIdentityInline(title, Object.assign({}, u, {
        external_username: u.external_username || u.username
      }), {
        iconSize: 14,
        showHiddenVerified: true
      });

      main.appendChild(title);
      const extLabel = u.external_username ? ('@' + u.external_username) : ('@' + u.username);
      const seenLabel = u.last_seen_at ? fmtTime(u.last_seen_at) : 'Не заходил';
      main.appendChild(mk(
        'div',
        { className: 'user-row-sub' },
        extLabel + ' • ID: ' + (u.external_user_id || '—') + ' • ' + seenLabel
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
      if (acc.is_web_online) {
        title.appendChild(mk('span', { className: 'online-emoji', title: 'Сейчас на сайте (активен кабинет)' }, '🌐'));
      }
      title.appendChild(mk('span', null, acc.display_name || 'Без имени'));
      if (acc.has_google) {
        title.appendChild(mk('span', { className: 'tag tag-mint' }, 'Google'));
      }
      if (acc.can_hide_server) {
        title.appendChild(mk('span', { className: 'tag tag-mint' }, 'Скрытие серверов'));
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
        linkedBox.appendChild(mk('div', { className: 'account-linked-empty' }, 'Привязанных профилей Roblox нет'));
      } else {
        for (const lp of profs) {
          const chip = mk('div', { className: 'account-linked-chip' });
          const infoBox = mk('div', { className: 'account-linked-info' });
          const main = mk('div', { className: 'account-linked-main' });
          if (lp.in_game) {
            main.appendChild(mk('span', { className: 'online-emoji', title: 'На сервере Roblox' }, '🟢'));
          } else if (lp.is_online) {
            main.appendChild(mk('span', { className: 'online-emoji', title: 'Запущен оверлей' }, '🟠'));
          } else if (lp.web_online) {
            main.appendChild(mk('span', { className: 'online-emoji', title: 'Онлайн в веб-чате на сайте' }, '🌐'));
          }
          CO.renderIdentityInline(main, {
            username: lp.roblox_username,
            display_name: lp.roblox_display_name,
            external_username: lp.roblox_username,
            custom_prefix: lp.custom_prefix,
            custom_prefix_color: lp.custom_prefix_color,
            custom_nick: lp.custom_nick,
            custom_suffix: lp.custom_suffix,
            custom_suffix_color: lp.custom_suffix_color,
            role_color: lp.role_color,
            active_badge: lp.active_badge,
            verified: lp.verified,
            verified_note: lp.verified_note,
            hide_verification: lp.hide_verification
          }, {
            iconSize: 14,
            showHiddenVerified: true
          });
          infoBox.appendChild(main);
          infoBox.appendChild(mk(
            'div',
            { className: 'account-linked-sub tabular' },
            '@' + lp.roblox_username + ' • ID: ' + lp.roblox_user_id
          ));
          chip.appendChild(infoBox);

          const right = mk('div', { className: 'account-linked-actions' });
          if (lp.is_banned) {
            right.appendChild(mk('span', { className: 'user-status-pill banned' }, 'БАН'));
          }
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

    const hideBanner = el('accHideServerBanner');
    const hideStatus = el('accHideServerStatus');
    const hideBtn = el('btnToggleAccHideServer');
    if (hideBanner && hideStatus && hideBtn) {
      const granted = Boolean(acc.can_hide_server);
      hideBanner.classList.toggle('is-verified', granted);
      hideStatus.textContent = granted ? 'Статус: доступ выдан' : 'Статус: не выдан';
      hideBtn.textContent = granted ? 'Забрать доступ' : 'Выдать доступ';
      hideBtn.className = granted ? 'sm danger' : 'sm ok';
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
        if (lp.in_game) title.appendChild(mk('span', { className: 'online-emoji', title: 'На сервере Roblox' }, '🟢'));
        else if (lp.is_online) title.appendChild(mk('span', { className: 'online-emoji', title: 'Запущен оверлей' }, '🟠'));
        else if (lp.web_online) title.appendChild(mk('span', { className: 'online-emoji', title: 'Онлайн в веб-чате на сайте' }, '🌐'));
        CO.renderIdentityInline(title, {
          username: lp.roblox_username,
          display_name: lp.roblox_display_name,
          external_username: lp.roblox_username,
          custom_prefix: lp.custom_prefix,
          custom_prefix_color: lp.custom_prefix_color,
          custom_nick: lp.custom_nick,
          custom_suffix: lp.custom_suffix,
          custom_suffix_color: lp.custom_suffix_color,
          role_color: lp.role_color,
          active_badge: lp.active_badge,
          verified: lp.verified,
          verified_note: lp.verified_note,
          hide_verification: lp.hide_verification
        }, {
          iconSize: 14,
          showHiddenVerified: true
        });
        if (lp.is_banned) {
          const banPill = mk('span', { className: 'user-status-pill banned' }, 'БАН');
          banPill.style.marginLeft = '6px';
          title.appendChild(banPill);
        }
        left.appendChild(title);
        const linkAudit = [];
        if (lp.linked_hwid_hash) linkAudit.push('HWID ' + lp.linked_hwid_hash.slice(0, 12));
        if (lp.linked_ip_prefix) linkAudit.push('IP ' + lp.linked_ip_prefix);
        const metaDiv = mk(
          'div',
          { className: 'muted tabular' },
          '@' + lp.roblox_username + ' • Roblox ID: ' + lp.roblox_user_id + ' • ' + linkMethodLabel(lp.link_method) + ' • ' + fmtTime(lp.linked_at) + (linkAudit.length ? ' • ' + linkAudit.join(' • ') : '')
        );
        if (lp.linked_hwid_hash) metaDiv.title = 'HWID: ' + lp.linked_hwid_hash;
        left.appendChild(metaDiv);
        row.appendChild(left);

        const acts = mk('div', { className: 'row' });
        if (lp.linked_hwid_hash) {
          const copyHwBtn = mk('button', { className: 'sm', type: 'button', title: lp.linked_hwid_hash }, 'Копировать HWID');
          copyHwBtn.addEventListener('click', () => {
            if (navigator.clipboard) {
              navigator.clipboard.writeText(lp.linked_hwid_hash).then(() => setStatus('HWID скопирован', false, true)).catch(() => {});
            }
          });
          acts.appendChild(copyHwBtn);
        }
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

  async function toggleAccountHideServer(accountId, enabled) {
    if (!accountId) return;
    try {
      await api('/api/admin/accounts/' + encodeURIComponent(accountId) + '/hide-server', {
        method: 'POST',
        body: JSON.stringify({ enabled: Boolean(enabled) })
      });
      setStatus(enabled ? 'Доступ к скрытию серверов выдан' : 'Доступ к скрытию серверов забран');
      await Promise.all([
        loadAccountsPage(accountsPage),
        refreshAccountModalIfOpen(true),
        refreshModalIfOpen(true)
      ]);
    } catch (e) {
      setStatus('Ошибка: ' + e.message, true);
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

  function populateExistingUserSelect() {
    const sel = el('accLinkExistingSelect');
    if (!sel) return;
    const prev = sel.value || '';
    clearNode(sel);
    sel.appendChild(mk('option', { value: '' }, 'Выбрать из существующих профилей...'));
    for (const u of cachedUsersSample) {
      if (!u.external_user_id) continue;
      const nick = u.custom_nick || u.display_name || u.username;
      const rbx = u.external_username ? ('@' + u.external_username) : ('@' + u.username);
      sel.appendChild(mk('option', { value: u.id }, nick + ' (' + rbx + ' • ID: ' + u.external_user_id + ')'));
    }
    if (prev) sel.value = prev;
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

  let recapStatusData = null;
  let recapClockOffsetMs = 0;
  let recapTickTimer = null;
  let recapTriggeredRollover = false;

  function formatCountdownParts(diffMs) {
    const totalSec = Math.max(0, Math.floor(diffMs / 1000));
    const days = Math.floor(totalSec / 86400);
    const hours = Math.floor((totalSec % 86400) / 3600);
    const mins = Math.floor((totalSec % 3600) / 60);
    const secs = totalSec % 60;
    const pad = (n) => String(n).padStart(2, '0');
    return `${days}д ${pad(hours)}ч ${pad(mins)}м ${pad(secs)}с`;
  }

  function formatYmdRu(ymd) {
    const n = Number(ymd || 0);
    if (!n || n < 20000101) return null;
    const y = Math.floor(n / 10000);
    const m = Math.floor((n % 10000) / 100);
    const d = n % 100;
    return `${String(d).padStart(2, '0')}.${String(m).padStart(2, '0')}.${y}`;
  }

  function updateRecapCountdownTick() {
    if (!recapStatusData) return;
    const srvNow = Date.now() + recapClockOffsetMs;
    const startMs = recapStatusData.target_start_ms;
    const endMs = recapStatusData.target_end_ms;
    const valEl = el('recapCountdownValue');
    const lblEl = el('recapCountdownLbl');
    const subEl = el('recapMonitorSub');
    if (!valEl) return;

    const startedStr = formatYmdRu(recapStatusData.collection_started_ymd) || 'декабря 2026';
    const combinedUsers = (recapStatusData.combined_stats && recapStatusData.combined_stats.unique_users)
      ?? ((recapStatusData.stats_2027 && recapStatusData.stats_2027.unique_users) || 0);

    if (srvNow < startMs) {
      if (lblEl) lblEl.textContent = 'Таймер старта 2027 (МСК)';
      valEl.textContent = formatCountdownParts(startMs - srvNow);
      if (subEl) {
        subEl.textContent = `Единый сбор уже идёт с ${startedStr} — предсбор декабря 2026 автоматически войдёт в итоги 2027`;
      }
    } else {
      if (!recapStatusData.is_active_2027 && !recapTriggeredRollover) {
        recapTriggeredRollover = true;
        loadAll();
      }
      if (lblEl) lblEl.textContent = 'Прогресс 2027 года (МСК)';
      if (srvNow < endMs) {
        const elapsedDays = Math.floor((srvNow - startMs) / 86400000);
        const pct = Math.min(100, Math.max(0, ((srvNow - startMs) / (endMs - startMs)) * 100));
        valEl.textContent = `День ${elapsedDays + 1} · ${pct.toFixed(1)}%`;
        if (subEl) {
          subEl.textContent = `Единый сбор с ${startedStr} по 31.12.2027 МСК · учтено профилей: ${combinedUsers}`;
        }
      } else {
        valEl.textContent = 'Год 2027 завершён';
      }
    }
  }

  function fillRecapSlice(prefix, s) {
    const mins = Number((s && s.total_minutes) || 0);
    const hrs = (mins / 60).toFixed(1);
    if (el(prefix + 'UsersVal')) el(prefix + 'UsersVal').textContent = String((s && s.unique_users) || 0);
    if (el(prefix + 'DailyRowsVal')) el(prefix + 'DailyRowsVal').textContent = `дней-строк: ${(s && s.daily_rows) || 0}`;
    if (el(prefix + 'MinutesVal')) el(prefix + 'MinutesVal').textContent = `${mins} мин (${hrs} ч)`;
    if (el(prefix + 'PeakVal')) el(prefix + 'PeakVal').textContent = `пик в игре: ${(s && s.peak_in_game) || 0}`;
    if (el(prefix + 'MessagesVal')) el(prefix + 'MessagesVal').textContent = `${(s && s.total_messages) || 0} сообщ.`;
    if (el(prefix + 'SessionsVal')) el(prefix + 'SessionsVal').textContent = `сессий входа: ${(s && s.total_sessions) || 0}`;
    if (el(prefix + 'PairsVal')) el(prefix + 'PairsVal').textContent = `${(s && s.pair_rows) || 0} пар`;
    if (el(prefix + 'PlacesVal')) el(prefix + 'PlacesVal').textContent = `игровых записей: ${(s && s.place_rows) || 0}`;
  }

  function renderRecapAnalytics(data) {
    if (!data) return;
    recapStatusData = data;
    recapClockOffsetMs = Number(data.server_now_ms || Date.now()) - Date.now();
    const s26 = data.stats_2026 || {};
    const s27 = data.stats_2027 || {};
    const combined = data.combined_stats || s27;

    fillRecapSlice('recapCombined', combined);

    const startedStr = formatYmdRu(data.collection_started_ymd);
    const tag27 = el('recap2027StatusTag');
    if (tag27) {
      tag27.textContent = startedStr ? `Активен · с ${startedStr}` : 'Активен';
      tag27.className = 'tag tag-mint tabular';
    }

    const noteEl = el('recapCombinedNote');
    if (noteEl) {
      const m26 = Number(s26.total_minutes || 0);
      const msg26 = Number(s26.total_messages || 0);
      const m27 = Number(s27.total_minutes || 0);
      const msg27 = Number(s27.total_messages || 0);
      const prefix = startedStr ? `Старт сбора: ${startedStr}` : 'Единый сбор 2026–2027';
      noteEl.textContent = `${prefix} · предсбор декабря 2026 (${m26} мин, ${msg26} сообщ.) + 2027 год (${m27} мин, ${msg27} сообщ.) объединены в общие итоги.`;
    }

    const dbMb = (Number(data.db_size_bytes || 0) / (1024 * 1024)).toFixed(2);
    if (el('recapDbSizeVal')) el('recapDbSizeVal').textContent = `${dbMb} МБ`;
    if (el('recapPendingRamVal')) el('recapPendingRamVal').textContent = String(data.pending_ram_entries || 0);
    if (el('recapStreaksVal')) el('recapStreaksVal').textContent = String(data.active_pair_streaks || 0);
    if (el('recapFlushCountVal')) {
      el('recapFlushCountVal').textContent = `${data.flush_count || 0} (${data.flush_errors || 0})`;
    }
    if (el('recapLastFlushBadge')) {
      el('recapLastFlushBadge').textContent = data.last_flush_at
        ? ('Последний сброс: ' + new Date(data.last_flush_at).toLocaleTimeString('ru-RU'))
        : 'Последний сброс: ожидает тика';
    }

    const healthEl = el('recapHealthBadge');
    if (healthEl) {
      const errs = Number(data.flush_errors || 0);
      if (errs > 0) {
        healthEl.textContent = `Ошибок БД: ${errs}`;
        healthEl.className = 'tag tag-red tabular';
        healthEl.title = data.last_error || 'Ошибка записи аналитики';
      } else {
        healthEl.textContent = 'Сбоев: 0';
        healthEl.className = 'tag tag-mint tabular';
        healthEl.title = 'Запись на диск и RAM-буфер работают штатно';
      }
    }

    updateRecapCountdownTick();
    if (!recapTickTimer) {
      recapTickTimer = setInterval(updateRecapCountdownTick, 1000);
    }
  }

  async function loadAll() {
    const annSeq = ++annLoadSeq;
    try {
      const [reports, bans, usersMeta, accountsMeta, anns, manualLinks, alertsList, linkTickets, overview] = await Promise.all([
        api('/api/admin/reports'),
        api('/api/admin/bans'),
        api('/api/admin/users?page=' + usersPage + '&limit=' + USERS_PAGE_SIZE + '&sort=' + encodeURIComponent(el('usersSortSelect').value || 'online') + '&q=' + encodeURIComponent((el('usersFilterInput').value || '').trim())),
        api('/api/admin/accounts?page=' + accountsPage + '&limit=' + ACCOUNTS_PAGE_SIZE + '&sort=' + encodeURIComponent(el('accountsSortSelect').value || 'last_login') + '&q=' + encodeURIComponent((el('accountsFilterInput').value || '').trim())),
        api('/api/admin/announcements'),
        api('/api/admin/manual-links'),
        api('/api/admin/alerts'),
        api('/api/admin/link-attempts'),
        api('/api/admin/overview')
      ]);
      showAuthed(true);
      if (overview && overview.analytics) renderRecapAnalytics(overview.analytics);
      renderReports(reports);
      renderBans(bans);
      if (annSeq === annLoadSeq) renderAnnouncements(anns);
      renderManualLinks(manualLinks);
      renderSecurityAlerts(alertsList);
      renderLinkTicketsAudit(linkTickets);
      usersTotal = usersMeta.total || 0;
      el('userTotalCount').textContent = String(usersTotal);
      renderUsersList(usersMeta);
      accountsTotal = accountsMeta.total || 0;
      el('accountTotalCount').textContent = String(accountsTotal);
      renderAccountsList(accountsMeta);
      loadOverviewCounts();
    } catch (e) {
      setStatus('Ошибка: ' + e.message, true);
    }
  }

  async function loadSecurityAudit() {
    try {
      const [alertsList, tickets] = await Promise.all([
        api('/api/admin/alerts'),
        api('/api/admin/link-attempts')
      ]);
      renderSecurityAlerts(alertsList);
      renderLinkTicketsAudit(tickets);
    } catch (e) {
      setStatus('Ошибка аудита: ' + e.message, true);
    }
  }

  function renderSecurityAlerts(list) {
    const arr = Array.isArray(list) ? list : [];
    if (el('securityAlertsCount')) el('securityAlertsCount').textContent = String(arr.length);
    const root = el('securityAlertsList');
    if (!root) return;
    clearNode(root);
    if (!arr.length) {
      root.appendChild(mk('div', { className: 'subcard muted' }, 'Открытых алертов безопасности нет.'));
      return;
    }
    for (const a of arr) {
      const card = mk('div', { className: 'subcard' });
      const top = mk('div', { className: 'row between' });
      const left = mk('div');
      left.appendChild(mk('strong', null, '@' + a.username + ' '));
      left.appendChild(mk('span', { className: 'badge' }, a.alert_type));
      if (a.external_user_id) {
        left.appendChild(mk('span', { className: 'muted tabular' }, ' • Roblox ID: ' + a.external_user_id));
      }
      top.appendChild(left);
      top.appendChild(mk('span', { className: 'muted tabular' }, fmtTime(a.created_at)));
      card.appendChild(top);
      card.appendChild(mk('div', { className: 'msg' }, a.details));
      const meta = [];
      if (a.new_hwid_hash) meta.push('HWID: ' + a.new_hwid_hash.slice(0, 12));
      if (a.new_hint) meta.push('IP: ' + a.new_hint);
      if (meta.length) {
        const metaEl = mk('div', { className: 'muted tabular' }, meta.join(' • '));
        if (a.new_hwid_hash) metaEl.title = 'HWID: ' + a.new_hwid_hash;
        card.appendChild(metaEl);
      }
      const actions = mk('div', { className: 'row top-gap' });
      const blockBtn = mk('button', { className: 'danger sm', type: 'button' }, 'Забанить (HWID/IP/ID)');
      blockBtn.addEventListener('click', async () => {
        try {
          await api('/api/admin/alerts/' + encodeURIComponent(a.id) + '/block-device', { method: 'POST', body: '{}' });
          setStatus('Устройство и нарушитель заблокированы');
          await Promise.all([loadSecurityAudit(), api('/api/admin/bans').then(renderBans).catch(() => {})]);
        } catch (e) { setStatus('Ошибка: ' + e.message, true); }
      });
      actions.appendChild(blockBtn);

      const appBtn = mk('button', { className: 'sm', type: 'button' }, 'Разрешить');
      appBtn.addEventListener('click', async () => {
        try {
          await api('/api/admin/alerts/' + encodeURIComponent(a.id) + '/approve', { method: 'POST', body: '{}' });
          await loadSecurityAudit();
        } catch (e) { setStatus('Ошибка: ' + e.message, true); }
      });
      actions.appendChild(appBtn);

      const ignBtn = mk('button', { className: 'sm', type: 'button' }, 'Игнорировать');
      ignBtn.addEventListener('click', async () => {
        try {
          await api('/api/admin/alerts/' + encodeURIComponent(a.id) + '/ignore', { method: 'POST', body: '{}' });
          await loadSecurityAudit();
        } catch (e) { setStatus('Ошибка: ' + e.message, true); }
      });
      actions.appendChild(ignBtn);

      const profBtn = mk('button', { className: 'sm', type: 'button' }, 'Профиль');
      profBtn.addEventListener('click', () => openUserModal(a.user_id || a.external_user_id));
      actions.appendChild(profBtn);
      card.appendChild(actions);
      root.appendChild(card);
    }
  }

  function renderLinkTicketsAudit(list) {
    const arr = Array.isArray(list) ? list.slice(0, 20) : [];
    const root = el('linkTicketsAuditList');
    if (!root) return;
    clearNode(root);
    if (!arr.length) {
      root.appendChild(mk('div', { className: 'subcard muted' }, 'Пока нет попыток привязки через оверлей.'));
      return;
    }
    const now = Date.now();
    for (const t of arr) {
      const card = mk('div', { className: 'subcard' });
      const top = mk('div', { className: 'row between' });
      const left = mk('div');
      left.appendChild(mk('strong', null, '@' + (t.roblox_username || '—') + ' '));
      left.appendChild(mk('span', { className: 'muted tabular' }, 'ID: ' + (t.roblox_user_id || '—')));
      const statusText = t.confirmed_at ? 'Привязан' : (t.consumed ? 'Отменён/Использован' : (t.expires_at < now ? 'Истёк' : 'Ожидает кода'));
      left.appendChild(mk('span', { className: 'badge' }, statusText));
      top.appendChild(left);
      top.appendChild(mk('span', { className: 'muted tabular' }, fmtTime(t.created_at)));
      card.appendChild(top);
      const parts = [];
      if (t.room_id) parts.push('Комната: ' + t.room_id);
      if (t.hwid_hash) parts.push('HWID: ' + t.hwid_hash.slice(0, 12));
      if (t.ip_prefix) parts.push('IP: ' + t.ip_prefix);
      if (t.attempts > 0) parts.push('Неверных кодов: ' + t.attempts);
      const metaEl = mk('div', { className: 'muted tabular' }, parts.join(' • ') || '—');
      if (t.hwid_hash) metaEl.title = 'HWID: ' + t.hwid_hash;
      card.appendChild(metaEl);

      const acts = mk('div', { className: 'row top-gap' });
      if (t.user_id || t.roblox_user_id) {
        const pb = mk('button', { className: 'sm', type: 'button' }, 'Профиль');
        pb.addEventListener('click', () => openUserModal(t.user_id || t.roblox_user_id));
        acts.appendChild(pb);
      }
      if (t.hwid_hash) {
        const cb = mk('button', { className: 'sm', type: 'button', title: t.hwid_hash }, 'Копировать HWID');
        cb.addEventListener('click', () => {
          if (navigator.clipboard) {
            navigator.clipboard.writeText(t.hwid_hash).then(() => setStatus('HWID скопирован', false, true)).catch(() => {});
          }
        });
        acts.appendChild(cb);
      }
      card.appendChild(acts);
      root.appendChild(card);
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
    const seq = ++annLoadSeq;
    try {
      const list = await api('/api/admin/announcements');
      if (seq !== annLoadSeq) return;
      renderAnnouncements(list);
    } catch (e) {
      if (seq === annLoadSeq) setStatus('Ошибка объявлений: ' + e.message, true);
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
        btnSend.disabled = true;
        try {
          await api('/api/admin/announcements/' + encodeURIComponent(a.id) + '/send', { method: 'POST' });
          setStatus('Отправлено во все активные чаты');
        } catch (e) {
          setStatus('Ошибка: ' + e.message, true);
        } finally {
          btnSend.disabled = false;
        }
      });
      actions.appendChild(btnSend);

      if (!isManualOnly) {
        const btnToggle = mk('button', { className: (a.enabled ? 'ok ' : '') + 'sm', type: 'button' }, a.enabled ? 'Авто: Вкл' : 'Авто: Выкл');
        btnToggle.addEventListener('click', async () => {
          btnToggle.disabled = true;
          try {
            await api('/api/admin/announcements/' + encodeURIComponent(a.id) + '/toggle', { method: 'POST' });
            await loadAnnouncements();
          } catch (e) {
            btnToggle.disabled = false;
            setStatus('Ошибка: ' + e.message, true);
          }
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
          await loadAnnouncements();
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
      const nickParts = [];
      if (b.display_name) nickParts.push(b.display_name);
      const handle = b.external_username || b.username;
      if (handle && handle !== b.display_name) nickParts.push('(@' + handle + ')');
      else if (handle && !b.display_name) nickParts.push('@' + handle);
      const titleText = nickParts.length
        ? (nickParts.join(' ') + ' • Roblox ID: ' + (b.external_user_id || 'устройство'))
        : ('Roblox ID: ' + (b.external_user_id || 'устройство'));
      info.appendChild(mk('strong', null, titleText + ' '));
      const flags = [
        b.user_id ? ('Acc:' + b.user_id.slice(0, 8)) : 'device/pre-ban',
        b.has_ip ? 'IP' : '',
        b.has_hwid ? 'HWID' : '',
        b.reason
      ].filter(Boolean).join(' | ');
      info.appendChild(mk('span', { className: 'muted' }, flags));
      card.appendChild(info);

      const actions = mk('div', { className: 'row' });
      if (b.external_user_id || b.user_id) {
        const profBtn = mk('button', { className: 'sm', type: 'button' }, 'Профиль');
        profBtn.addEventListener('click', () => openUserModal(b.external_user_id || b.user_id));
        actions.appendChild(profBtn);
      }
      const btn = mk('button', { className: 'sm', type: 'button' }, 'Разбанить');
      btn.addEventListener('click', () => revokeBan(b.id));
      actions.appendChild(btn);
      card.appendChild(actions);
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
      renderUserModal(currentDetail, Boolean(preserveInputs));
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

  function currentEditorColorSpec(fallbackNick) {
    const rawHex = (el('modalColorHex').value || '').trim();
    if (/^(#[0-9a-fA-F]{6}|(grad|grad-full|shimmer|shimmer-full):#[0-9a-fA-F]{6}(,#[0-9a-fA-F]{6}){1,3})$/.test(rawHex)) {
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
    const activeNickSpec = currentEditorColorSpec(colorSeed);
    const prefixSpec = followNick
      ? activeNickSpec
      : (el('modalPrefixColor').value || '#FFFFFF').toUpperCase();
    const suffixSpec = followNick
      ? activeNickSpec
      : (el('modalSuffixColor').value || '#FFFFFF').toUpperCase();

    const previewBox = el('modalChatPreview');
    clearNode(previewBox);
    CO.renderIdentityInline(previewBox, {
      username: currentDetail.username,
      display_name: currentDetail.display_name,
      external_username: currentDetail.external_username,
      verified: currentDetail.verified,
      verified_note: currentDetail.verified_note,
      hide_verification: currentDetail.hide_verification,
      active_badge: currentDetail.active_badge,
      role_color: activeNickSpec,
      custom_prefix: prefixVal || null,
      custom_prefix_color: prefixVal ? prefixSpec : null,
      custom_nick: customNickVal || null,
      custom_suffix: suffixVal || null,
      custom_suffix_color: suffixVal ? suffixSpec : null
    }, { iconSize: 15 });
    const colon = mk('span', { className: 'preview-colon' }, ':');
    colon.style.color = CO.nickEndColor(suffixVal ? suffixSpec : activeNickSpec, colorSeed);
    previewBox.appendChild(colon);
  }

  function updateColorEditorUi(syncHexFromPickers) {
    const mode = el('modalColorMode').value;
    const isMulti = mode === 'grad' || mode === 'shimmer';
    const fullSpan = isMulti && Boolean(el('modalFullSpanGrad') && el('modalFullSpanGrad').checked);
    const effectiveMode = isMulti && fullSpan ? (mode + '-full') : mode;
    const activeCount = isMulti ? Math.max(2, Math.min(4, stopCount)) : 1;
    for (let i = 1; i <= 4; i++) {
      el('modalStop' + i).classList.toggle('hidden', i > activeCount);
    }
    el('btnAddStop').classList.toggle('hidden', !isMulti || activeCount >= 4);
    el('btnRemStop').classList.toggle('hidden', !isMulti || activeCount <= 2);
    if (el('modalFullSpanWrap')) {
      el('modalFullSpanWrap').classList.toggle('hidden', !isMulti);
    }

    const stops = [];
    for (let i = 1; i <= activeCount; i++) {
      stops.push(el('modalStop' + i).value.toUpperCase());
    }
    if (syncHexFromPickers) {
      el('modalColorHex').value = isMulti ? (effectiveMode + ':' + stops.join(',')) : stops[0];
      el('modalColorModeHint').textContent = 'Кастомный цвет';
    }

    renderLiveChatPreview();
  }

  function loadColorIntoEditor(rawColor, displayName, colorSeed) {
    const parsed = parseNickSpec(rawColor, colorSeed || displayName);
    const baseMode = parsed.mode.startsWith('grad')
      ? 'grad'
      : (parsed.mode.startsWith('shimmer') ? 'shimmer' : 'solid');
    el('modalColorMode').value = baseMode;
    if (el('modalFullSpanGrad')) {
      el('modalFullSpanGrad').checked = Boolean(parsed.fullSpan);
    }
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
      (d.in_game ? '🟢 На сервере • ' : (d.is_online ? '🟠 В оверлее • ' : (d.web_online ? '🌐 На сайте • ' : ''))) +
      'UserID: ' + d.id +
      ' • Roblox ID: ' + (d.external_user_id || '—') +
      (d.external_username ? (' • Roblox: @' + d.external_username) : '') +
      ' • Последний вход: ' + (d.last_seen_at ? fmtTime(d.last_seen_at) : 'Не заходил') +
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
      const isMultiTag = (v) => /^(grad|grad-full|shimmer|shimmer-full):/.test(v);
      const hasGradTag = isMultiTag(prefCol) || isMultiTag(sufCol);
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
        const headRow = mk('div', { className: 'dev-row row between' });
        const headLeft = mk('div');
        headLeft.appendChild(mk('strong', null, wc.email || 'Без email'));
        headLeft.appendChild(mk('span', { className: 'muted' }, ' • Кабинет: ' + wc.display_name + (wc.has_google ? ' (Google)' : '')));
        headRow.appendChild(headLeft);

        const hideWrap = mk('div', { className: 'row' });
        const granted = Boolean(wc.can_hide_server);
        hideWrap.appendChild(mk('span', { className: granted ? 'tag tag-mint' : 'tag' }, granted ? 'Скрытие серверов: выдан' : 'Скрытие серверов: нет'));
        const toggleBtn = mk('button', { className: granted ? 'sm danger' : 'sm ok', type: 'button' }, granted ? 'Забрать доступ' : 'Выдать доступ');
        toggleBtn.addEventListener('click', () => toggleAccountHideServer(wc.account_id, !granted));
        hideWrap.appendChild(toggleBtn);
        headRow.appendChild(hideWrap);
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
  if (el('btnTabRecap')) el('btnTabRecap').addEventListener('click', () => switchDashboardTab('recap'));
  if (el('annManualOnly') && el('annFreq')) {
    el('annManualOnly').addEventListener('change', () => {
      if (el('annManualOnly').checked) {
        el('annFreq').value = '0';
        el('annFreq').disabled = true;
      } else {
        el('annFreq').disabled = false;
        if (el('annFreq').value === '0' || !el('annFreq').value.trim()) el('annFreq').value = '45';
      }
    });
    el('annFreq').addEventListener('input', () => {
      el('annManualOnly').checked = (el('annFreq').value.trim() === '0');
    });
  }
  el('announcementForm').addEventListener('submit', async (e) => {
    e.preventDefault();
    if (annSubmitting) return;
    const kind = el('annKind').value;
    const title = el('annTitle').value.trim();
    const subtitle = el('annSub').value.trim();
    const url = el('annUrl').value.trim();
    const manualOnly = Boolean(el('annManualOnly') && el('annManualOnly').checked);
    const parsedFreq = parseInt(el('annFreq').value, 10);
    const freq = manualOnly ? 0 : (Number.isFinite(parsedFreq) && parsedFreq >= 0 ? parsedFreq : 45);
    const sendNow = Boolean(el('annSendNow').checked);
    const submitBtn = el('announcementForm').querySelector('button[type="submit"]');
    annSubmitting = true;
    if (submitBtn) submitBtn.disabled = true;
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
      if (el('annManualOnly')) el('annManualOnly').checked = false;
      await loadAnnouncements();
      setStatus(sendNow ? 'Вставка создана и отправлена в чаты' : 'Вставка создана');
    } catch (err) {
      setStatus('Ошибка: ' + err.message, true);
    } finally {
      annSubmitting = false;
      if (submitBtn) submitBtn.disabled = false;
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
  if (el('btnToggleAccHideServer')) {
    el('btnToggleAccHideServer').addEventListener('click', () => {
      if (!currentAccountDetail) return;
      const acc = currentAccountDetail.account;
      toggleAccountHideServer(acc.id, !acc.can_hide_server);
    });
  }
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
  if (el('modalFullSpanGrad')) {
    el('modalFullSpanGrad').addEventListener('change', () => updateColorEditorUi(true));
  }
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
    if (/^(#[0-9a-fA-F]{6}|(grad|grad-full|shimmer|shimmer-full):#[0-9a-fA-F]{6}(,#[0-9a-fA-F]{6}){1,3})$/.test(val)) {
      const parsed = parseNickSpec(val, currentDetail ? (currentDetail.external_username || currentDetail.username) : 'Player');
      el('modalColorMode').value = parsed.mode.startsWith('grad')
        ? 'grad'
        : (parsed.mode.startsWith('shimmer') ? 'shimmer' : 'solid');
      if (el('modalFullSpanGrad')) {
        el('modalFullSpanGrad').checked = Boolean(parsed.fullSpan);
      }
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

  CO.initFloatingTooltips();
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
