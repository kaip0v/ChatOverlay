(() => {
  'use strict';

  const CO = window.CO;
  const el = CO.el;
  const mk = CO.mk;

  let currentTicket = null;
  let manualPhraseToken = '';
  let toastTimer = null;
  let lastProfiles = [];
  let lastManualRequests = [];

  function showToast(msg, isError) {
    const t = el('toastNotice');
    if (!t) return;
    t.textContent = msg;
    t.classList.toggle('is-error', Boolean(isError));
    t.classList.remove('hidden');
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => t.classList.add('hidden'), 3600);
  }

  function renderAuthErrorBanner() {
    const params = new URLSearchParams(window.location.search);
    const err = params.get('auth_error');
    const banner = el('authBanner');
    if (!err || !banner) return;
    const msgs = {
      google_not_configured: CO.t('Вход через Google временно недоступен.', 'Google sign-in is temporarily unavailable.'),
      google_denied: CO.t('Вы отменили вход через Google.', 'You cancelled Google sign-in.'),
      email_unverified: CO.t('Google не подтвердил ваш email.', 'Google has not verified your email.')
    };
    banner.textContent = msgs[err] || (CO.t('Ошибка входа через Google: ', 'Google sign-in error: ') + err);
    banner.classList.remove('hidden');
  }

  function methodLabel(method) {
    if (method === 'overlay_ticket') return CO.t('Кнопка в оверлее', 'Overlay button');
    if (method === 'overlay_code') return CO.t('Код из оверлея', 'Overlay code');
    if (method === 'manual') return CO.t('Ручная заявка', 'Manual request');
    return method;
  }

  function renderProfiles(profiles) {
    const list = el('profilesList');
    const countTag = el('profilesCountTag');
    while (list.firstChild) list.removeChild(list.firstChild);
    const arr = Array.isArray(profiles) ? profiles : [];
    lastProfiles = arr;
    if (CO.getLang() === 'en') {
      countTag.textContent = arr.length + ' ' + (arr.length === 1 ? 'profile' : 'profiles');
    } else {
      countTag.textContent = arr.length + ' ' + (arr.length === 1 ? 'профиль' : (arr.length >= 2 && arr.length <= 4 ? 'профиля' : 'профилей'));
    }

    if (arr.length === 0) {
      list.appendChild(mk('div', 'card-hint', CO.t('Пока нет ни одного привязанного профиля. Привяжите профиль через приложение ChatOverlay справа.', 'No linked profiles yet. Link a profile using the methods on the right.')));
      return;
    }

    for (const p of arr) {
      const card = mk('div', 'profile-item');
      const main = mk('div', 'profile-item-main');
      const titleRow = mk('div', 'profile-item-name');
      const summary = p.summary || {
        username: p.roblox_username,
        display_name: p.roblox_display_name,
        external_username: p.roblox_username
      };
      CO.renderIdentityInline(titleRow, summary, { iconSize: 14 });
      main.appendChild(titleRow);
      main.appendChild(mk('div', 'profile-item-meta tabular', '@' + p.roblox_username + ' · Roblox ID: ' + p.roblox_user_id + ' · ' + methodLabel(p.link_method)));

      const actions = mk('div', 'profile-item-actions');
      const unlinkBtn = mk('button', 'btn-danger-ghost', CO.t('Отвязать', 'Unlink'));
      unlinkBtn.type = 'button';
      unlinkBtn.addEventListener('click', () => unlinkProfile(p.roblox_user_id));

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
      const res = await CO.api('/api/web/link/ticket?ticket=' + encodeURIComponent(ticket));
      if (res && res.ticket) {
        currentTicket = ticket;
        window.history.replaceState({}, '', '/cabinet');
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
      if (data && data.google_enabled === false) {
        btnGoogle.classList.add('is-disabled');
      } else {
        btnGoogle.classList.remove('is-disabled');
      }
    }

    const authed = Boolean(data && data.authenticated);
    el('authStage').classList.toggle('hidden', authed);
    el('cabinetWorkspace').classList.toggle('hidden', !authed);

    if (authed) {
      const acc = data.account || {};
      if (el('accountNameLabel')) {
        el('accountNameLabel').textContent = acc.display_name || 'Личный кабинет';
      }
      if (el('accountMethodTag')) {
        const tag = el('accountMethodTag');
        tag.textContent = 'Google';
        tag.classList.remove('hidden');
      }
      if (el('accountEmailBlur')) {
        el('accountEmailBlur').textContent = acc.email || 'не указана';
      }
      renderProfiles(data.profiles || []);
      checkPendingTicket();
      loadManualLinkState();
    } else {
      const params = new URLSearchParams(window.location.search);
      currentTicket = params.get('ticket');
      if (btnGoogle && currentTicket) {
        btnGoogle.href = '/api/web/auth/google/start?next=' + encodeURIComponent('/cabinet?ticket=' + currentTicket);
      }
    }
  }

  async function confirmOverlayTicket() {
    if (!currentTicket) return;
    el('btnConfirmTicket').disabled = true;
    try {
      const res = await CO.api('/api/web/link/ticket', {
        method: 'POST',
        body: JSON.stringify({ ticket: currentTicket })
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
      const res = await CO.api('/api/web/link/code', { method: 'POST', body: '{}' });
      el('generatedCodeValue').textContent = res.code;
      el('generatedCodeBox').classList.remove('hidden');
      showToast('Код привязки сгенерирован на 5 минут');
    } catch (e) {
      showToast(e.message, true);
    } finally {
      el('btnGenOverlayCode').disabled = false;
    }
  }

  async function unlinkProfile(robloxUserId) {
    try {
      const res = await CO.api('/api/web/profiles/unlink', {
        method: 'POST',
        body: JSON.stringify({ roblox_user_id: robloxUserId })
      });
      renderProfiles(res.profiles || []);
      showToast('Профиль отвязан');
    } catch (e) {
      showToast(e.message, true);
    }
  }

  function formatRequestDate(ms) {
    if (!ms) return '';
    try {
      return new Date(ms).toLocaleString('ru-RU', {
        day: '2-digit',
        month: '2-digit',
        hour: '2-digit',
        minute: '2-digit'
      });
    } catch (_) {
      return '';
    }
  }

  function renderManualRequests(requests) {
    const root = el('manualRequestsList');
    if (!root) return;
    while (root.firstChild) root.removeChild(root.firstChild);
    const arr = Array.isArray(requests) ? requests : [];
    lastManualRequests = arr;
    const hasPending = arr.some((r) => r.status === 'pending');
    if (el('btnOpenManualModal')) {
      el('btnOpenManualModal').disabled = hasPending;
      el('btnOpenManualModal').textContent = hasPending
        ? CO.t('Заявка на проверке', 'Request pending review')
        : CO.t('Привязать через описание Roblox', 'Link via Roblox About');
    }
    if (el('btnSubmitManualLink')) {
      el('btnSubmitManualLink').disabled = hasPending;
      el('btnSubmitManualLink').textContent = hasPending
        ? CO.t('Заявка уже на проверке', 'Request already pending')
        : CO.t('Отправить заявку', 'Submit request');
    }
    if (!arr.length) return;

    for (const r of arr) {
      const card = mk('div', 'manual-req-item');
      const top = mk('div', 'manual-req-top');
      top.appendChild(mk('span', 'manual-req-user', '@' + r.roblox_username));

      const right = mk('div', 'account-strip-right');
      const stTag = mk(
        'span',
        'tag ' + (r.status === 'approved' ? 'tag-mint' : r.status === 'rejected' ? 'tag-danger' : 'tag-amber'),
        r.status === 'approved' ? CO.t('Привязан', 'Linked') : r.status === 'rejected' ? CO.t('Отклонена', 'Rejected') : CO.t('На проверке', 'Pending')
      );
      right.appendChild(stTag);

      if (r.status === 'pending') {
        const cancelBtn = mk('button', 'btn-danger-ghost', CO.t('Отменить', 'Cancel'));
        cancelBtn.type = 'button';
        cancelBtn.addEventListener('click', () => cancelManualLinkRequest(r.id));
        right.appendChild(cancelBtn);
      }
      top.appendChild(right);
      card.appendChild(top);

      card.appendChild(mk('div', 'manual-req-phrase', CO.t('Слова: ', 'Words: ') + r.phrase));
      const metaParts = [CO.t('Отправлено ', 'Sent ') + formatRequestDate(r.created_at)];
      if (r.contact) metaParts.push(CO.t('Контакт: ', 'Contact: ') + r.contact);
      if (r.resolved_roblox_user_id) metaParts.push('ID: ' + r.resolved_roblox_user_id);
      card.appendChild(mk('div', 'manual-req-meta', metaParts.join(' · ')));

      if (r.status === 'pending') {
        card.appendChild(
          mk(
            'div',
            'manual-req-wait',
            CO.t(
              'Заявку проверяет живой модератор — подтверждение может занять некоторое время.',
              'Requests are reviewed manually by a moderator — approval may take some time.'
            )
          )
        );
      }
      if (r.admin_note) {
        card.appendChild(mk('div', 'manual-req-note', CO.t('Причина: ', 'Note: ') + r.admin_note));
      }
      root.appendChild(card);
    }
  }

  function openManualModal() {
    const backdrop = el('manualLinkModalBackdrop');
    if (!backdrop) return;
    backdrop.classList.remove('hidden');
    loadManualLinkState();
    setTimeout(() => {
      if (el('manualUsernameInput')) el('manualUsernameInput').focus();
    }, 30);
  }

  function closeManualModal() {
    const backdrop = el('manualLinkModalBackdrop');
    if (backdrop) backdrop.classList.add('hidden');
  }

  async function loadManualLinkState() {
    if (!el('manualWordsBox')) return;
    try {
      const res = await CO.api('/api/web/link/manual');
      manualPhraseToken = res.phrase_token || '';
      el('manualWordsBox').textContent = res.phrase || '—';
      renderManualRequests(res.requests || []);
    } catch (e) {
      el('manualWordsBox').textContent = 'ошибка загрузки';
    }
  }

  async function submitManualLinkRequest(ev) {
    ev.preventDefault();
    const usernameInput = el('manualUsernameInput');
    const contactInput = el('manualContactInput');
    const rawUser = usernameInput ? usernameInput.value.trim() : '';
    const contact = contactInput ? contactInput.value.trim() : '';
    if (!rawUser) {
      showToast('Введите ваш никнейм в Roblox', true);
      return;
    }
    if (!manualPhraseToken) {
      await loadManualLinkState();
    }
    el('btnSubmitManualLink').disabled = true;
    try {
      const res = await CO.api('/api/web/link/manual', {
        method: 'POST',
        body: JSON.stringify({
          roblox_username: rawUser,
          phrase_token: manualPhraseToken,
          contact: contact || null
        })
      });
      if (usernameInput) usernameInput.value = '';
      if (contactInput) contactInput.value = '';
      manualPhraseToken = res.phrase_token || '';
      if (res.phrase && el('manualWordsBox')) el('manualWordsBox').textContent = res.phrase;
      renderManualRequests(res.requests || []);
      closeManualModal();
      showToast('Заявка отправлена! Живой модератор проверит профиль, это может занять некоторое время.');
    } catch (e) {
      showToast(e.message, true);
      renderManualRequests(null);
      await loadManualLinkState();
    }
  }

  async function cancelManualLinkRequest(id) {
    try {
      const res = await CO.api('/api/web/link/manual/cancel', {
        method: 'POST',
        body: JSON.stringify({ id })
      });
      renderManualRequests(res.requests || []);
      showToast('Заявка отменена');
    } catch (e) {
      showToast(e.message, true);
    }
  }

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
  if (el('btnOpenManualModal')) {
    el('btnOpenManualModal').addEventListener('click', openManualModal);
  }
  if (el('btnCloseManualModal')) {
    el('btnCloseManualModal').addEventListener('click', closeManualModal);
  }
  if (el('btnCancelManualModal')) {
    el('btnCancelManualModal').addEventListener('click', closeManualModal);
  }
  if (el('manualLinkModalBackdrop')) {
    el('manualLinkModalBackdrop').addEventListener('click', (ev) => {
      if (ev.target === el('manualLinkModalBackdrop')) closeManualModal();
    });
  }
  document.addEventListener('keydown', (ev) => {
    const backdrop = el('manualLinkModalBackdrop');
    if (ev.key === 'Escape' && backdrop && !backdrop.classList.contains('hidden')) {
      closeManualModal();
    }
  });
  if (el('btnCopyManualWords')) {
    el('btnCopyManualWords').addEventListener('click', () => {
      navigator.clipboard.writeText(el('manualWordsBox').textContent || '').then(() => showToast('Кодовые слова скопированы'));
    });
  }
  if (el('btnRefreshManualWords')) {
    el('btnRefreshManualWords').addEventListener('click', loadManualLinkState);
  }
  if (el('manualLinkForm')) {
    el('manualLinkForm').addEventListener('submit', submitManualLinkRequest);
  }
  if (el('emailPrivacyBtn')) {
    el('emailPrivacyBtn').addEventListener('click', () => {
      const btn = el('emailPrivacyBtn');
      const revealed = btn.classList.toggle('is-revealed');
      btn.setAttribute('aria-pressed', revealed ? 'true' : 'false');
    });
  }
  if (el('btnCabinetLogout')) {
    el('btnCabinetLogout').addEventListener('click', () => CO.logout());
  }

  renderAuthErrorBanner();
  CO.boot({
    onMe: applySessionState,
    onLogout: () => CO.loadMe(),
    onLangChange: () => {
      renderAuthErrorBanner();
      renderProfiles(lastProfiles);
      renderManualRequests(lastManualRequests);
    }
  });
})();
