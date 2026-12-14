(() => {
  'use strict';

  let csrfToken = '';
  let currentBioChallengeId = null;
  let currentTicket = null;
  let toastTimer = null;

  const el = (id) => document.getElementById(id);

  function showToast(msg, isError) {
    const t = el('toastNotice');
    if (!t) return;
    t.textContent = msg;
    t.classList.toggle('is-error', Boolean(isError));
    t.classList.remove('hidden');
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => t.classList.add('hidden'), 3600);
  }

  function setStatus(msg, isError) {
    const s = el('status');
    if (!s) return;
    s.textContent = msg;
    s.classList.toggle('error', Boolean(isError));
  }

  async function api(path, opts = {}) {
    const headers = Object.assign({ 'Content-Type': 'application/json' }, opts.headers || {});
    if (opts.method && opts.method !== 'GET' && csrfToken) {
      headers['X-CSRF-Token'] = csrfToken;
    }
    const res = await fetch(path, Object.assign({}, opts, { headers, credentials: 'same-origin' }));
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(data.message || ('HTTP ' + res.status));
    }
    return data;
  }

  function mk(tag, cls, text) {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text !== undefined && text !== null) n.textContent = String(text);
    return n;
  }

  function switchAuthTab(tabName) {
    document.querySelectorAll('[data-auth-tab]').forEach((btn) => {
      const active = btn.getAttribute('data-auth-tab') === tabName;
      btn.classList.toggle('is-active', active);
      btn.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    document.querySelectorAll('[data-auth-panel]').forEach((panel) => {
      panel.classList.toggle('hidden', panel.getAttribute('data-auth-panel') !== tabName);
    });
  }

  function renderAuthErrorBanner() {
    const params = new URLSearchParams(window.location.search);
    const err = params.get('auth_error');
    const banner = el('authBanner');
    if (!err || !banner) return;
    const msgs = {
      google_not_configured: 'Вход через Google пока не настроен на сервере (нужны GOOGLE_CLIENT_ID и GOOGLE_CLIENT_SECRET в .env). Войдите по почте и паролю ниже.',
      google_denied: 'Вы отменили вход через Google.',
      email_unverified: 'Google не подтвердил ваш email.',
    };
    banner.textContent = msgs[err] || ('Ошибка входа через Google: ' + err);
    banner.classList.remove('hidden');
  }

  function methodLabel(method) {
    if (method === 'bio') return 'Через Bio Roblox';
    if (method === 'overlay_ticket') return 'Кнопка в оверлее';
    if (method === 'overlay_code') return 'Код из оверлея';
    return method;
  }

  function renderProfiles(profiles) {
    const list = el('profilesList');
    const countTag = el('profilesCountTag');
    while (list.firstChild) list.removeChild(list.firstChild);
    const arr = Array.isArray(profiles) ? profiles : [];
    countTag.textContent = arr.length + ' ' + (arr.length === 1 ? 'профиль' : (arr.length >= 2 && arr.length <= 4 ? 'профиля' : 'профилей'));

    if (arr.length === 0) {
      list.appendChild(mk('div', 'card-hint', 'Пока нет ни одного привязанного профиля. Выберите любой из двух способов справа.'));
      return;
    }

    for (const p of arr) {
      const card = mk('div', 'profile-item');
      const main = mk('div', 'profile-item-main');
      const titleRow = mk('div', 'profile-item-name');
      const shownName = (p.summary && (p.summary.custom_nick || p.summary.display_name)) || p.roblox_display_name || p.roblox_username;
      const nameSpan = mk('span', '', shownName + ' (@' + p.roblox_username + ')');
      if (p.summary && p.summary.role_color && /^#[0-9a-fA-F]{6}$/.test(p.summary.role_color)) {
        nameSpan.style.color = p.summary.role_color;
      }
      titleRow.appendChild(nameSpan);
      if (p.summary && p.summary.verified && !p.summary.hide_verification) {
        titleRow.appendChild(mk('span', 'tag tag-blue', '✓'));
      }
      main.appendChild(titleRow);
      main.appendChild(mk('div', 'profile-item-meta tabular', 'Roblox ID: ' + p.roblox_user_id + ' · ' + methodLabel(p.link_method)));

      const actions = mk('div', 'profile-item-actions');
      const chatLink = mk('a', 'btn-glass btn-sm', 'В чат');
      chatLink.href = '/sessions?profile=' + encodeURIComponent(p.user_id);
      const unlinkBtn = mk('button', 'btn-danger-ghost', 'Отвязать');
      unlinkBtn.type = 'button';
      unlinkBtn.addEventListener('click', () => unlinkProfile(p.roblox_user_id));

      actions.appendChild(chatLink);
      actions.appendChild(unlinkBtn);
      card.appendChild(main);
      card.appendChild(actions);
      list.appendChild(card);
    }
  }

  async function checkPendingTicket() {
    const params = new URLSearchParams(window.location.search);
    const ticket = params.get('ticket');
    if (!ticket) {
      el('ticketCard').classList.add('hidden');
      currentTicket = null;
      return;
    }
    try {
      const res = await api('/api/web/link/ticket?ticket=' + encodeURIComponent(ticket));
      if (res && res.ticket) {
        currentTicket = ticket;
        el('ticketProfileName').textContent = (res.ticket.roblox_display_name || res.ticket.roblox_username) + ' (@' + res.ticket.roblox_username + ')';
        el('ticketProfileId').textContent = res.ticket.roblox_user_id;
        el('ticketConfirmCode').textContent = res.ticket.confirm_code;
        el('ticketCard').classList.remove('hidden');
      }
    } catch (e) {
      showToast(e.message, true);
      el('ticketCard').classList.add('hidden');
    }
  }

  function applySessionState(data) {
    const btnGoogle = el('btnGoogleLogin');
    if (btnGoogle) {
      const nextUrl = currentTicket ? ('/cabinet?ticket=' + encodeURIComponent(currentTicket)) : '/cabinet';
      btnGoogle.href = '/api/web/auth/google/start?next=' + encodeURIComponent(nextUrl);
      if (data.google_enabled === false) {
        btnGoogle.title = 'GOOGLE_CLIENT_ID / GOOGLE_CLIENT_SECRET пока не настроены в .env';
      }
    }

    const authed = Boolean(data && data.authenticated);
    el('authStage').classList.toggle('hidden', authed);
    el('cabinetWorkspace').classList.toggle('hidden', !authed);
    el('btnLogout').classList.toggle('hidden', !authed);
    el('accountPill').classList.toggle('hidden', !authed);

    if (authed) {
      csrfToken = data.csrf_token || '';
      const acc = data.account || {};
      el('accountPillText').textContent = acc.email || acc.display_name || 'Кабинет';
      setStatus('Кабинет активен');
      renderProfiles(data.profiles || []);
      checkPendingTicket();
    } else {
      csrfToken = '';
      setStatus('Требуется вход');
      const params = new URLSearchParams(window.location.search);
      currentTicket = params.get('ticket');
      if (btnGoogle && currentTicket) {
        btnGoogle.href = '/api/web/auth/google/start?next=' + encodeURIComponent('/cabinet?ticket=' + currentTicket);
      }
    }
  }

  async function refreshMe() {
    const data = await api('/api/web/me');
    applySessionState(data);
  }

  async function handleLoginSubmit(e) {
    e.preventDefault();
    const email = el('loginEmail').value.trim();
    const password = el('loginPassword').value;
    el('btnEmailLogin').disabled = true;
    try {
      await api('/api/web/auth/login', {
        method: 'POST',
        body: JSON.stringify({ email, password }),
      });
      await refreshMe();
      showToast('Вы вошли в кабинет');
    } catch (err) {
      showToast(err.message, true);
    } finally {
      el('btnEmailLogin').disabled = false;
    }
  }

  async function handleRegisterSubmit(e) {
    e.preventDefault();
    const email = el('regEmail').value.trim();
    const display_name = el('regName').value.trim();
    const password = el('regPassword').value;
    el('btnEmailRegister').disabled = true;
    try {
      await api('/api/web/auth/register', {
        method: 'POST',
        body: JSON.stringify({ email, password, display_name: display_name || null }),
      });
      await refreshMe();
      showToast('Кабинет создан');
    } catch (err) {
      showToast(err.message, true);
    } finally {
      el('btnEmailRegister').disabled = false;
    }
  }

  async function confirmOverlayTicket() {
    if (!currentTicket) return;
    el('btnConfirmTicket').disabled = true;
    try {
      const res = await api('/api/web/link/ticket', {
        method: 'POST',
        body: JSON.stringify({ ticket: currentTicket }),
      });
      renderProfiles(res.profiles || []);
      el('ticketCard').classList.add('hidden');
      currentTicket = null;
      window.history.replaceState({}, '', '/cabinet');
      showToast('Профиль Roblox успешно привязан!');
    } catch (e) {
      showToast(e.message, true);
    } finally {
      el('btnConfirmTicket').disabled = false;
    }
  }

  async function generateOverlayCode() {
    el('btnGenOverlayCode').disabled = true;
    try {
      const res = await api('/api/web/link/code', { method: 'POST', body: '{}' });
      el('generatedCodeValue').textContent = res.code;
      el('generatedCodeBox').classList.remove('hidden');
      showToast('Код привязки сгенерирован на 5 минут');
    } catch (e) {
      showToast(e.message, true);
    } finally {
      el('btnGenOverlayCode').disabled = false;
    }
  }

  async function startBioChallenge(e) {
    e.preventDefault();
    const roblox_input = el('bioRobloxInput').value.trim();
    if (!roblox_input) return;
    el('btnBioStart').disabled = true;
    try {
      const res = await api('/api/web/link/bio/start', {
        method: 'POST',
        body: JSON.stringify({ roblox_input }),
      });
      currentBioChallengeId = res.challenge_id;
      el('bioTargetProfile').textContent = (res.roblox_display_name || res.roblox_username) + ' (@' + res.roblox_username + ', ID ' + res.roblox_user_id + ')';
      el('bioPhraseText').textContent = res.phrase;
      el('bioChallengeBox').classList.remove('hidden');
    } catch (err) {
      showToast(err.message, true);
    } finally {
      el('btnBioStart').disabled = false;
    }
  }

  async function verifyBioChallenge() {
    if (!currentBioChallengeId) return;
    el('btnBioVerify').disabled = true;
    try {
      const res = await api('/api/web/link/bio/verify', {
        method: 'POST',
        body: JSON.stringify({ challenge_id: currentBioChallengeId }),
      });
      renderProfiles(res.profiles || []);
      el('bioChallengeBox').classList.add('hidden');
      el('bioRobloxInput').value = '';
      currentBioChallengeId = null;
      showToast('Профиль подтверждён по описанию и привязан!');
    } catch (err) {
      showToast(err.message, true);
    } finally {
      el('btnBioVerify').disabled = false;
    }
  }

  async function unlinkProfile(robloxUserId) {
    try {
      const res = await api('/api/web/profiles/unlink', {
        method: 'POST',
        body: JSON.stringify({ roblox_user_id: robloxUserId }),
      });
      renderProfiles(res.profiles || []);
      showToast('Профиль отвязан');
    } catch (e) {
      showToast(e.message, true);
    }
  }

  async function logout() {
    try { await api('/api/web/auth/logout', { method: 'POST', body: '{}' }); } catch (_) {}
    await refreshMe();
  }

  document.querySelectorAll('[data-auth-tab]').forEach((btn) => {
    btn.addEventListener('click', () => switchAuthTab(btn.getAttribute('data-auth-tab')));
  });
  el('loginForm').addEventListener('submit', handleLoginSubmit);
  el('registerForm').addEventListener('submit', handleRegisterSubmit);
  el('btnConfirmTicket').addEventListener('click', confirmOverlayTicket);
  el('btnDismissTicket').addEventListener('click', () => {
    el('ticketCard').classList.add('hidden');
    currentTicket = null;
    window.history.replaceState({}, '', '/cabinet');
  });
  el('btnGenOverlayCode').addEventListener('click', generateOverlayCode);
  el('btnCopyGenCode').addEventListener('click', () => {
    navigator.clipboard.writeText(el('generatedCodeValue').textContent || '').then(() => showToast('Код скопирован'));
  });
  el('bioStartForm').addEventListener('submit', startBioChallenge);
  el('btnBioVerify').addEventListener('click', verifyBioChallenge);
  el('btnBioCancel').addEventListener('click', () => {
    el('bioChallengeBox').classList.add('hidden');
    currentBioChallengeId = null;
  });
  el('btnCopyBioPhrase').addEventListener('click', () => {
    navigator.clipboard.writeText(el('bioPhraseText').textContent || '').then(() => showToast('Фраза скопирована'));
  });
  el('btnLogout').addEventListener('click', logout);

  renderAuthErrorBanner();
  refreshMe().catch((e) => setStatus('Ошибка загрузки: ' + e.message, true));
})();
