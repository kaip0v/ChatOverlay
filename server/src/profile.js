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
  let activeNickProfile = null;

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
      const changeNickBtn = mk('button', 'btn-neutral-ghost', CO.t('Сменить ник-нейм', 'Change nickname'));
      changeNickBtn.type = 'button';
      changeNickBtn.addEventListener('click', () => openCustomNickModal(p));

      const unlinkBtn = mk('button', 'btn-danger-ghost', CO.t('Отвязать', 'Unlink'));
      unlinkBtn.type = 'button';
      unlinkBtn.addEventListener('click', () => unlinkProfile(p.roblox_user_id));

      actions.appendChild(changeNickBtn);
      actions.appendChild(unlinkBtn);
      card.appendChild(main);
      card.appendChild(actions);
      list.appendChild(card);
    }
  }

  function readTicketFromUrlOrStorage() {
    const hashRaw = window.location.hash ? window.location.hash.replace(/^#/, '') : '';
    if (hashRaw) {
      const hp = new URLSearchParams(hashRaw);
      const ht = hp.get('ticket');
      if (ht) return ht;
    }
    const qp = new URLSearchParams(window.location.search);
    const qt = qp.get('ticket');
    if (qt) return qt;
    try {
      return sessionStorage.getItem('co_pending_ticket');
    } catch (_) {
      return null;
    }
  }

  function clearStoredTicket() {
    try {
      sessionStorage.removeItem('co_pending_ticket');
    } catch (_) {}
  }

  async function checkPendingTicket() {
    const ticket = readTicketFromUrlOrStorage();
    if (!ticket) {
      el('ticketCard').classList.add('hidden');
      currentTicket = null;
      return;
    }
    try {
      const res = await CO.api('/api/web/link/ticket?ticket=' + encodeURIComponent(ticket));
      if (res && res.ticket) {
        currentTicket = ticket;
        clearStoredTicket();
        window.history.replaceState({}, '', '/cabinet');
        el('ticketProfileName').textContent = (res.ticket.roblox_display_name || res.ticket.roblox_username) + ' (@' + res.ticket.roblox_username + ')';
        el('ticketProfileId').textContent = res.ticket.roblox_user_id;
        if (el('ticketConfirmCodeInput')) el('ticketConfirmCodeInput').value = '';
        el('ticketCard').classList.remove('hidden');
      }
    } catch (e) {
      clearStoredTicket();
      showToast(e.message, true);
      el('ticketCard').classList.add('hidden');
    }
  }

  function applySessionState(data) {
    const btnGoogle = el('btnGoogleLogin');
    const pendingTicket = readTicketFromUrlOrStorage();
    if (btnGoogle) {
      if (pendingTicket) {
        try { sessionStorage.setItem('co_pending_ticket', pendingTicket); } catch (_) {}
      }
      btnGoogle.href = '/api/web/auth/google/start?next=' + encodeURIComponent('/cabinet');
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
        el('accountNameLabel').textContent = acc.display_name || CO.t('Личный кабинет', 'Cabinet');
      }
      if (el('accountMethodTag')) {
        const tag = el('accountMethodTag');
        tag.textContent = 'Google';
        tag.classList.remove('hidden');
      }
      if (el('accountEmailBlur')) {
        el('accountEmailBlur').textContent = acc.email || CO.t('не указана', 'not provided');
      }
      renderProfiles(data.profiles || []);
      checkPendingTicket();
      loadManualLinkState();
    } else {
      currentTicket = pendingTicket;
    }
  }

  async function confirmOverlayTicket() {
    if (!currentTicket) return;
    const codeInput = el('ticketConfirmCodeInput');
    const rawCode = codeInput ? codeInput.value.trim() : '';
    const digits = rawCode.replace(/\D/g, '');
    if (digits.length !== 6) {
      showToast(CO.t('Введите 6-значный код сверки из настроек оверлея', 'Enter the 6-digit code from overlay settings'), true);
      if (codeInput) codeInput.focus();
      return;
    }
    el('btnConfirmTicket').disabled = true;
    try {
      const res = await CO.api('/api/web/link/ticket', {
        method: 'POST',
        body: JSON.stringify({ ticket: currentTicket, confirm_code: rawCode })
      });
      renderProfiles(res.profiles || []);
      el('ticketCard').classList.add('hidden');
      currentTicket = null;
      clearStoredTicket();
      window.history.replaceState({}, '', '/cabinet');
      showToast(CO.t('Профиль Roblox успешно привязан!', 'Roblox profile linked successfully!'));
    } catch (e) {
      showToast(e.message, true);
    } finally {
      el('btnConfirmTicket').disabled = false;
    }
  }

  function openCustomNickModal(profile) {
    activeNickProfile = profile;
    const backdrop = el('customNickModalBackdrop');
    if (!backdrop) return;
    const sub = el('customNickModalSub');
    if (sub) {
      const curCustom = profile.summary && profile.summary.custom_nick ? profile.summary.custom_nick.trim() : '';
      sub.textContent = curCustom
        ? (CO.t('Профиль @', 'Profile @') + profile.roblox_username + CO.t(' · текущий визуальный ник: ', ' · current visual nick: ') + curCustom)
        : (CO.t('Профиль @', 'Profile @') + profile.roblox_username + CO.t(' · визуальный ник не задан', ' · no visual nick set'));
    }
    const input = el('customNickInput');
    if (input) {
      input.value = (profile.summary && profile.summary.custom_nick) ? profile.summary.custom_nick : '';
    }
    const resetBtn = el('btnResetCustomNick');
    if (resetBtn) {
      const hasCustom = Boolean(profile.summary && profile.summary.custom_nick && profile.summary.custom_nick.trim());
      resetBtn.classList.toggle('hidden', !hasCustom);
      resetBtn.disabled = false;
    }
    const submitBtn = el('btnSubmitCustomNick');
    if (submitBtn) {
      submitBtn.disabled = false;
      submitBtn.textContent = CO.t('Сохранить', 'Save');
    }
    backdrop.classList.remove('hidden');
    setTimeout(() => {
      if (input) {
        input.focus();
        input.select();
      }
    }, 30);
  }

  function closeCustomNickModal() {
    const backdrop = el('customNickModalBackdrop');
    if (backdrop) backdrop.classList.add('hidden');
    activeNickProfile = null;
  }

  async function submitCustomNickForm(ev) {
    ev.preventDefault();
    if (!activeNickProfile) return;
    const input = el('customNickInput');
    const submitBtn = el('btnSubmitCustomNick');
    const resetBtn = el('btnResetCustomNick');
    const raw = input ? input.value.trim() : '';
    if (raw.length < 3 || raw.length > 20) {
      showToast(CO.t('Никнейм должен содержать от 3 до 20 символов', 'Nickname must be 3 to 20 characters'), true);
      return;
    }
    if (/\s{2,}/.test(raw)) {
      showToast(CO.t('Нельзя использовать несколько пробелов подряд', 'Consecutive spaces are not allowed'), true);
      return;
    }
    if (!/^[A-Za-z0-9_ ]+$/.test(raw) || !/[A-Za-z0-9]/.test(raw)) {
      showToast(CO.t('Разрешены только английские буквы, цифры, _ и одиночные пробелы', 'Only English letters, digits, _ and single spaces are allowed'), true);
      return;
    }

    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = CO.t('Проверка...', 'Checking...');
    }
    if (resetBtn) resetBtn.disabled = true;
    try {
      const res = await CO.api('/api/web/profiles/custom-nick', {
        method: 'POST',
        body: JSON.stringify({
          roblox_user_id: activeNickProfile.roblox_user_id,
          custom_nick: raw
        })
      });
      renderProfiles(res.profiles || []);
      closeCustomNickModal();
      showToast(CO.t('Визуальный никнейм обновлён!', 'Visual nickname updated!'));
    } catch (e) {
      showToast(e.message, true);
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = CO.t('Сохранить', 'Save');
      }
      if (resetBtn) resetBtn.disabled = false;
    }
  }

  async function resetCustomNick() {
    if (!activeNickProfile) return;
    const submitBtn = el('btnSubmitCustomNick');
    const resetBtn = el('btnResetCustomNick');
    if (submitBtn) submitBtn.disabled = true;
    if (resetBtn) resetBtn.disabled = true;
    try {
      const res = await CO.api('/api/web/profiles/custom-nick/reset', {
        method: 'POST',
        body: JSON.stringify({
          roblox_user_id: activeNickProfile.roblox_user_id
        })
      });
      renderProfiles(res.profiles || []);
      closeCustomNickModal();
      showToast(CO.t('Визуальный никнейм сброшен', 'Visual nickname reset'));
    } catch (e) {
      showToast(e.message, true);
    } finally {
      if (submitBtn) submitBtn.disabled = false;
      if (resetBtn) resetBtn.disabled = false;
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
      showToast(CO.t('Заявка отправлена! Живой модератор проверит профиль, это может занять некоторое время.', 'Request submitted! A moderator will review your profile soon.'));
    } catch (e) {
      showToast(e.message, true);
      await loadManualLinkState();
    } finally {
      if (el('btnSubmitManualLink')) {
        el('btnSubmitManualLink').disabled = lastManualRequests.some((r) => r.status === 'pending');
      }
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
    clearStoredTicket();
    window.history.replaceState({}, '', '/cabinet');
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
    const nickBackdrop = el('customNickModalBackdrop');
    if (ev.key === 'Escape' && nickBackdrop && !nickBackdrop.classList.contains('hidden')) {
      closeCustomNickModal();
    }
  });
  if (el('btnCloseCustomNickModal')) {
    el('btnCloseCustomNickModal').addEventListener('click', closeCustomNickModal);
  }
  if (el('btnCancelCustomNickModal')) {
    el('btnCancelCustomNickModal').addEventListener('click', closeCustomNickModal);
  }
  if (el('customNickModalBackdrop')) {
    el('customNickModalBackdrop').addEventListener('click', (ev) => {
      if (ev.target === el('customNickModalBackdrop')) closeCustomNickModal();
    });
  }
  if (el('customNickForm')) {
    el('customNickForm').addEventListener('submit', submitCustomNickForm);
  }
  if (el('btnResetCustomNick')) {
    el('btnResetCustomNick').addEventListener('click', resetCustomNick);
  }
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
  CO.bindAuthConsentGate('btnGoogleLogin', 'authConsentCheck', 'authConsentLabel', 'authConsentError');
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
