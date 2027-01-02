(() => {
  'use strict';

  const CO = window.CO;
  const el = CO.el;
  const mk = CO.mk;

  let isWebUser = false;
  let linkedProfiles = [];
  let selectedProfileUserId = '';
  let fallbackPollTimer = null;
  let roomsRefreshTimer = null;
  let presenceTimer = null;
  let typingCleanupTimer = null;
  let lastTypingSentAt = 0;
  let lastTypingActive = false;
  let typingPeers = new Map();
  let toastTimer = null;
  let activeRooms = [];
  let hiddenServersCount = 0;
  let hiddenInGameCount = 0;
  let selectedScopedKey = null;
  let currentMessages = [];
  let currentAnnouncements = [];
  let currentOnlineMemberIds = new Set();
  let currentOnlineSynced = false;

  const authGateBox = el('authGateBox');
  const sessionsBody = el('sessionsBody');
  const sessionsLayout = el('sessionsLayout');
  const btnMobileBackRooms = el('btnMobileBackRooms');
  const chatFeed = el('chatFeed');
  const msgInput = el('msgInput');
  const charCounter = el('charCounter');
  const typingIndicator = el('typingIndicator');

  function isMobileLayout() {
    return window.matchMedia && window.matchMedia('(max-width: 900px)').matches;
  }

  function setMobileChatOpen(open) {
    if (!sessionsLayout) return;
    sessionsLayout.classList.toggle('is-chat-open', Boolean(open));
  }

  function readRoomHash() {
    const h = window.location.hash || '';
    if (!h.startsWith('#room=')) return null;
    try {
      return decodeURIComponent(h.slice(6)) || null;
    } catch (_) {
      return null;
    }
  }

  function showToast(msg, isError) {
    const t = el('toastNotice');
    if (!t) return;
    t.textContent = msg;
    t.classList.toggle('is-error', Boolean(isError));
    t.classList.remove('hidden');
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => t.classList.add('hidden'), 3200);
  }

  function showAuthed(authed) {
    isWebUser = Boolean(authed);
    authGateBox.classList.toggle('hidden', isWebUser);
    sessionsBody.classList.toggle('hidden', !isWebUser);
    if (isWebUser) {
      startFallbackPoll();
    } else {
      stopFallbackPoll();
      stopPresenceHeartbeat();
      clearTypingPeers();
      setMobileChatOpen(false);
      linkedProfiles = [];
      activeRooms = [];
      hiddenServersCount = 0;
      hiddenInGameCount = 0;
      selectedScopedKey = null;
      currentMessages = [];
      currentAnnouncements = [];
      currentOnlineMemberIds = new Set();
      currentOnlineSynced = false;
    }
  }

  function syncOnlineMembers(list) {
    const next = new Set((list || []).map((m) => m && m.id).filter(Boolean));
    let changed = !currentOnlineSynced || next.size !== currentOnlineMemberIds.size;
    if (!changed) {
      for (const id of next) {
        if (!currentOnlineMemberIds.has(id)) {
          changed = true;
          break;
        }
      }
    }
    currentOnlineMemberIds = next;
    currentOnlineSynced = true;
    return changed;
  }

  function isMsgAuthorOffline(msg) {
    if (!currentOnlineSynced || !msg || !msg.author || !msg.author.id) return false;
    if (msg.from_web || msg.kind === 'system') return false;
    return !currentOnlineMemberIds.has(msg.author.id);
  }

  function fmtTimeShort(ms) {
    if (!ms) return '—';
    try {
      return new Date(ms).toLocaleTimeString('ru-RU', {
        hour: '2-digit', minute: '2-digit', second: '2-digit'
      });
    } catch (_) {
      return '';
    }
  }

  function fmtRelative(ms) {
    if (!ms) return '—';
    const diff = Math.max(0, Date.now() - ms);
    const sec = Math.floor(diff / 1000);
    if (sec < 60) return CO.t('только что', 'just now');
    const min = Math.floor(sec / 60);
    if (min < 60) return min + CO.t(' мин назад', 'm ago');
    const hrs = Math.floor(min / 60);
    if (hrs < 24) return hrs + CO.t(' ч назад', 'h ago');
    return Math.floor(hrs / 24) + CO.t(' д назад', 'd ago');
  }

  function shortJobCode(job) {
    const clean = String(job || '').replace(/[^a-zA-Z0-9]/g, '').toUpperCase();
    if (!clean) return '#LIVE';
    return '#' + clean.slice(0, 5);
  }

  function formatRoomLabel(roomId, gameName) {
    if (roomId.startsWith('inst:')) {
      const parts = roomId.split(':');
      const place = parts[1] || '?';
      const job = parts[2] || '';
      const cleanTitle = (gameName && gameName.trim()) ? gameName.trim() : (CO.t('Игра #', 'Game #') + place);
      return { kind: shortJobCode(job), fullId: job || place, title: cleanTitle };
    }
    if (roomId.startsWith('world:')) {
      const place = roomId.slice(6);
      const cleanTitle = (gameName && gameName.trim()) ? gameName.trim() : (CO.t('Мир #', 'World #') + place);
      return { kind: CO.t('Мир #', 'World #') + place, fullId: place, title: cleanTitle };
    }
    if (roomId.startsWith('dm:')) {
      return { kind: CO.t('ЛС', 'DM'), fullId: roomId, title: CO.t('Личные сообщения', 'Direct Messages') };
    }
    if (roomId.startsWith('chan:')) {
      return { kind: CO.t('Канал', 'Channel'), fullId: roomId.slice(5), title: roomId.slice(5) };
    }
    return { kind: CO.t('Комната', 'Room'), fullId: roomId, title: roomId };
  }

  // Exact JS port of client/src/ui.rs::split_inline_rp_spans
  function splitInlineRpSpans(text) {
    const s = String(text || '');
    const spans = [];
    let cursor = 0;
    let i = 0;
    while (i < s.length) {
      if (s[i] === '*') {
        const isDouble = i + 1 < s.length && s[i + 1] === '*';
        const delimLen = isDouble ? 2 : 1;
        const innerStart = i + delimLen;
        const closePos = isDouble
          ? s.indexOf('**', innerStart)
          : s.indexOf('*', innerStart);
        if (closePos >= 0) {
          const inner = s.slice(innerStart, closePos);
          if (inner.length > 0 && !inner.includes('\n') && /[^\s*]/.test(inner)) {
            if (i > cursor) spans.push({ text: s.slice(cursor, i), rp: false });
            const end = closePos + delimLen;
            spans.push({ text: s.slice(i, end), rp: true });
            cursor = end;
            i = end;
            continue;
          }
        }
      }
      i += 1;
    }
    if (cursor < s.length) spans.push({ text: s.slice(cursor), rp: false });
    if (spans.length === 0) spans.push({ text: s, rp: false });
    return spans;
  }

  function renderProfileMenu() {
    const pop = el('profileMenuPopover');
    if (!pop) return;
    while (pop.firstChild) pop.removeChild(pop.firstChild);
    if (linkedProfiles.length <= 1) return;

    pop.appendChild(mk('div', 'profile-menu-title', CO.t('Отправлять от имени', 'Send as')));
    for (const p of linkedProfiles) {
      const isSelected = p.user_id === selectedProfileUserId;
      const item = mk('button', 'profile-menu-item' + (isSelected ? ' is-active' : ''));
      item.type = 'button';
      item.setAttribute('role', 'option');
      item.setAttribute('aria-selected', isSelected ? 'true' : 'false');

      const left = mk('div', 'profile-menu-left');
      const nickLine = mk('div', 'profile-menu-nick');
      const u = p.summary || {
        username: p.roblox_username,
        display_name: p.roblox_display_name,
        external_username: p.roblox_username
      };
      CO.renderIdentityInline(nickLine, u, { iconSize: 12 });
      left.appendChild(nickLine);
      left.appendChild(mk('div', 'profile-menu-handle', '@' + p.roblox_username));

      item.appendChild(left);
      if (isSelected) {
        item.appendChild(mk('span', 'profile-menu-check', '✓'));
      }
      item.addEventListener('click', () => {
        selectedProfileUserId = p.user_id;
        closeProfileMenu();
        renderComposerIdentity();
        if (selectedScopedKey) sendPresence(selectedScopedKey, true);
      });
      pop.appendChild(item);
    }
  }

  function closeProfileMenu() {
    const pop = el('profileMenuPopover');
    const btn = el('composerIdentityBtn');
    if (pop) pop.classList.add('hidden');
    if (btn) btn.setAttribute('aria-expanded', 'false');
  }

  function renderComposerIdentity() {
    const slot = el('composerIdentitySlot');
    const btn = el('composerIdentityBtn');
    const caret = el('composerProfileCaret');
    const noProfNotice = el('noProfileNotice');
    const noProfText = el('noProfileNoticeText');
    while (slot.firstChild) slot.removeChild(slot.firstChild);

    if (!isWebUser || linkedProfiles.length === 0) {
      slot.appendChild(CO.createWebGlobeSvg(13));
      slot.appendChild(mk('span', 'msg-nick', CO.t('Нет профиля', 'No profile')));
      if (btn) btn.classList.remove('is-switchable');
      if (caret) caret.classList.add('hidden');
      closeProfileMenu();
      if (noProfText) {
        noProfText.textContent = CO.t('Привяжите хотя бы один Roblox-профиль в личном кабинете, чтобы отправлять сообщения.', 'Link at least one Roblox profile in your cabinet to send messages.');
      }
      if (noProfNotice) noProfNotice.classList.remove('hidden');
      msgInput.disabled = true;
      el('btnSendMsg').disabled = true;
      return;
    }

    msgInput.disabled = false;
    el('btnSendMsg').disabled = false;
    if (noProfNotice) noProfNotice.classList.add('hidden');

    if (!linkedProfiles.some((p) => p.user_id === selectedProfileUserId)) {
      selectedProfileUserId = linkedProfiles[0].user_id;
    }
    localStorage.setItem('co_active_profile', selectedProfileUserId);

    const active = linkedProfiles.find((p) => p.user_id === selectedProfileUserId) || linkedProfiles[0];
    const u = active.summary || {
      username: active.roblox_username,
      display_name: active.roblox_display_name,
      external_username: active.roblox_username
    };
    CO.renderIdentityInline(slot, u, { iconSize: 12, showGlobe: true });

    const multi = linkedProfiles.length > 1;
    if (btn) btn.classList.toggle('is-switchable', multi);
    if (caret) caret.classList.toggle('hidden', !multi);
    renderProfileMenu();
  }

  function renderRoomsList() {
    const container = el('roomsList');
    while (container.firstChild) container.removeChild(container.firstChild);

    const filter = el('roomFilterInput').value.trim().toLowerCase();
    const matchesFilter = (r) => {
      if (!filter) return true;
      if (r.game_name && r.game_name.toLowerCase().includes(filter)) return true;
      if (r.room_id.toLowerCase().includes(filter)) return true;
      if (r.last_preview && r.last_preview.toLowerCase().includes(filter)) return true;
      if (r.members && r.members.some((m) => (m.display_name || '').toLowerCase().includes(filter) || (m.username || '').toLowerCase().includes(filter))) {
        return true;
      }
      return false;
    };

    const filteredActive = activeRooms.filter((r) => (r.online_count || 0) > 0 && matchesFilter(r));
    const totalOnline = activeRooms.reduce((acc, r) => acc + (r.online_count || 0), 0);
    el('sessionsSummary').textContent = filteredActive.length + CO.t(' акт. · ', ' active · ') + totalOnline + CO.t(' в игре', ' in game');
    const hiddenPill = el('sessionsHiddenSummary');
    if (hiddenPill) {
      if (hiddenServersCount > 0) {
        hiddenPill.textContent = hiddenServersCount + CO.t(' скр. · ', ' hidden · ') + hiddenInGameCount + CO.t(' в игре', ' in game');
        hiddenPill.title = CO.t('Скрытые серверы: ', 'Hidden servers: ') + hiddenServersCount + CO.t(' · игроков на скрытых серверах: ', ' · players on hidden servers: ') + hiddenInGameCount;
        hiddenPill.classList.remove('hidden');
      } else {
        hiddenPill.classList.add('hidden');
      }
    }

    if (filteredActive.length === 0) {
      container.appendChild(mk('div', 'rooms-section-label', CO.t('Нет активных серверов', 'No active servers')));
      return;
    }

    container.appendChild(mk('div', 'rooms-section-label', CO.t('Активные серверы', 'Active servers')));
    for (const room of filteredActive) {
      const info = formatRoomLabel(room.room_id, room.game_name);
      const isHiddenRoom = Boolean(room.hidden_on_site);
      const btn = mk(
        'button',
        'room-item'
          + (isHiddenRoom ? ' is-hidden-room' : '')
          + (room.scoped_key === selectedScopedKey ? ' active' : '')
      );
      btn.type = 'button';
      if (isHiddenRoom) {
        btn.title = CO.t(
          'Скрытый сервер — виден только вам, пока ваш аккаунт в игре',
          'Hidden server — visible only to you while your account is in-game'
        );
      }

      const top = mk('div', 'room-item-top');
      top.appendChild(mk('span', 'room-item-title', info.title));
      top.appendChild(mk('span', 'room-online-chip', room.online_count + CO.t(' онлайн', ' online')));
      btn.appendChild(top);

      if (room.last_preview) {
        btn.appendChild(mk('div', 'room-item-preview', room.last_preview));
      }

      const meta = mk('div', 'room-item-meta');
      meta.appendChild(mk('span', 'server-id-chip', info.kind));
      meta.appendChild(mk('span', '', fmtRelative(room.last_message_at)));
      btn.appendChild(meta);

      btn.addEventListener('click', () => selectRoom(room.scoped_key));
      container.appendChild(btn);
    }
  }

  function buildMessageRow(msg) {
    const isOffline = isMsgAuthorOffline(msg);
    const row = mk('div', 'msg-row' + (isOffline ? ' is-offline' : ''));
    const content = mk('div', 'msg-content');

    const author = msg.author || {};
    CO.renderIdentityInline(content, author, {
      iconSize: 13,
      showGlobe: Boolean(msg.from_web),
      showOffline: isOffline
    });

    const colon = mk('span', 'msg-colon', ':');
    if (!isOffline) {
      const shown = (author.custom_nick && author.custom_nick.trim())
        ? author.custom_nick.trim()
        : (author.display_name || author.username || 'Player');
      colon.style.color = CO.nickEndColor(
        author.role_color,
        author.external_username || author.username || shown
      );
    }
    content.appendChild(colon);

    let bodyCls = 'msg-body';
    if (msg.kind === 'rp_action') bodyCls += ' rp';
    else if (msg.kind === 'ooc') bodyCls += ' ooc';
    else if (msg.kind === 'system') bodyCls += ' sys';

    const bodySpan = mk('span', bodyCls);
    if (msg.kind === 'normal' || !msg.kind) {
      const spans = splitInlineRpSpans(msg.text);
      for (const sp of spans) {
        if (sp.rp) {
          bodySpan.appendChild(mk('span', 'msg-inline-rp', sp.text));
        } else {
          bodySpan.appendChild(document.createTextNode(sp.text));
        }
      }
    } else {
      bodySpan.textContent = msg.text;
    }
    content.appendChild(bodySpan);

    row.appendChild(content);
    row.appendChild(mk('span', 'msg-time', fmtTimeShort(msg.created_at)));
    return row;
  }

  function buildAnnouncementRow(ann) {
    const isNotice = ann.kind === 'admin_notice';
    const card = mk('aside', 'partner-slot' + (isNotice ? ' is-admin-notice' : ''));
    const left = mk('div', 'partner-slot-left');
    left.appendChild(mk('span', 'partner-label', isNotice ? 'Уведомление от администрации' : 'Партнёрское объявление'));
    left.appendChild(mk('div', 'partner-text', ann.title));
    if (ann.subtitle) {
      left.appendChild(mk('div', 'partner-sub', ann.subtitle));
    }
    card.appendChild(left);
    if (ann.url && (ann.url.startsWith('https://') || ann.url.startsWith('http://'))) {
      const link = document.createElement('a');
      link.href = ann.url;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      link.className = 'btn-glass btn-sm';
      link.textContent = 'Подробнее';
      card.appendChild(link);
    }
    return card;
  }

  function handleIncomingAnnouncement(scopedKey, ann) {
    if (scopedKey !== null && scopedKey !== undefined && scopedKey !== selectedScopedKey) return;
    if (!selectedScopedKey || !ann) return;
    if (currentAnnouncements.some((a) => a.id === ann.id)) return;
    const nearBottom = (chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight) < 80;
    currentAnnouncements.push(ann);
    renderMessages(nearBottom);
  }

  function handleRemovedAnnouncement(announcementId) {
    if (!announcementId) return;
    const prefix = announcementId + ':';
    const next = currentAnnouncements.filter((a) => a.id !== announcementId && !String(a.id || '').startsWith(prefix));
    if (next.length === currentAnnouncements.length) return;
    const nearBottom = (chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight) < 80;
    currentAnnouncements = next;
    renderMessages(nearBottom);
  }

  function renderMessages(scrollBottom) {
    while (chatFeed.firstChild) chatFeed.removeChild(chatFeed.firstChild);
    const timeline = [];
    for (const m of currentMessages) {
      timeline.push({ kind: 'msg', ts: m.created_at || 0, item: m });
    }
    for (const a of currentAnnouncements) {
      timeline.push({ kind: 'ann', ts: a.created_at || 0, item: a });
    }
    if (timeline.length === 0) {
      chatFeed.appendChild(mk('div', 'rooms-section-label', CO.t('В этой комнате пока нет сообщений.', 'No messages in this room yet.')));
    } else {
      timeline.sort((x, y) => x.ts - y.ts);
      for (const entry of timeline) {
        if (entry.kind === 'ann') {
          chatFeed.appendChild(buildAnnouncementRow(entry.item));
        } else {
          chatFeed.appendChild(buildMessageRow(entry.item));
        }
      }
    }
    if (scrollBottom) {
      chatFeed.scrollTop = chatFeed.scrollHeight;
    }
  }

  function renderRoomHeader(scopedKey, onlineMembers, gameName) {
    const parsed = scopedKey.startsWith('ver:') ? scopedKey.slice(4) : scopedKey;
    const sep = parsed.indexOf('|');
    const roomId = sep >= 0 ? parsed.slice(sep + 1) : parsed;
    const activeMatch = activeRooms.find((r) => r.scoped_key === scopedKey);
    const resolvedGame = gameName || (activeMatch && activeMatch.game_name) || null;
    const info = formatRoomLabel(roomId, resolvedGame);

    el('chatRoomTitle').textContent = info.title;
    const idBtn = el('chatRoomKindBtn');
    if (idBtn) {
      idBtn.textContent = info.kind;
      idBtn.dataset.copyValue = info.kind;
      idBtn.title = CO.t('Нажмите, чтобы скопировать ID сервера (', 'Click to copy server ID (') + info.fullId + ')';
    }
    const count = onlineMembers ? onlineMembers.length : 0;
    el('chatOnlineCount').textContent = count + CO.t(' онлайн', ' online');
    if (el('membersPopCount')) {
      el('membersPopCount').textContent = String(count);
    }

    const popList = el('membersPopoverList');
    if (popList) {
      while (popList.firstChild) popList.removeChild(popList.firstChild);
      if (onlineMembers && onlineMembers.length > 0) {
        for (const m of onlineMembers) {
          const item = mk('button', 'member-pop-item');
          item.type = 'button';
          const left = mk('span', 'member-pop-name');
          CO.renderIdentityInline(left, m, {
            iconSize: 12,
            showGlobe: Boolean(m.from_web),
            globeTip: CO.t('Сейчас в сеансе с браузера', 'In session from browser')
          });
          const handle = m.external_username || m.username;
          const right = mk('span', 'member-pop-sub', '@' + handle);
          item.appendChild(left);
          item.appendChild(right);
          item.addEventListener('click', () => {
            if (!msgInput.disabled) {
              const cur = msgInput.value;
              const add = '@' + handle + ' ';
              msgInput.value = cur + (cur && !cur.endsWith(' ') ? ' ' : '') + add;
              updateCharCounter();
              msgInput.focus();
            }
            el('membersPopover').classList.add('hidden');
            el('btnMembersToggle').setAttribute('aria-expanded', 'false');
          });
          popList.appendChild(item);
        }
      } else {
        popList.appendChild(mk('div', 'rooms-section-label', CO.t('Нет активных игроков в комнате', 'No active players in this room')));
      }
    }
  }

  function typingDisplayNick(evt) {
    if (evt.custom_nick && evt.custom_nick.trim()) return evt.custom_nick.trim();
    return evt.display_name || evt.external_username || evt.username || 'Player';
  }

  function renderTypingIndicator() {
    if (!typingIndicator) return;
    const now = Date.now();
    for (const [uid, p] of typingPeers.entries()) {
      if (p.expiresAt <= now) typingPeers.delete(uid);
    }
    if (!selectedScopedKey || typingPeers.size === 0) {
      typingIndicator.classList.add('hidden');
      while (typingIndicator.firstChild) typingIndicator.removeChild(typingIndicator.firstChild);
      return;
    }
    const entries = Array.from(typingPeers.values()).sort((a, b) =>
      a.name.toLowerCase().localeCompare(b.name.toLowerCase())
    );
    const anyWeb = entries.some((e) => e.fromWeb);
    const text = entries.length === 1
      ? entries[0].name + CO.t(' печатает…', ' is typing…')
      : entries.length === 2
        ? entries[0].name + ', ' + entries[1].name + CO.t(' печатают…', ' are typing…')
        : CO.t('Печатают (', 'Typing (') + entries.length + ')…';

    while (typingIndicator.firstChild) typingIndicator.removeChild(typingIndicator.firstChild);
    if (anyWeb) {
      const gWrap = mk('span', 'typing-indicator-globe');
      gWrap.title = CO.t('Печатает с браузера', 'Typing from browser');
      gWrap.appendChild(CO.createWebGlobeSvg(12));
      typingIndicator.appendChild(gWrap);
    }
    typingIndicator.appendChild(document.createTextNode(text));
    typingIndicator.classList.remove('hidden');
  }

  function clearTypingPeers() {
    typingPeers.clear();
    if (typingCleanupTimer) {
      clearInterval(typingCleanupTimer);
      typingCleanupTimer = null;
    }
    renderTypingIndicator();
  }

  function handleIncomingTyping(evt) {
    if (!selectedScopedKey || evt.scoped_key !== selectedScopedKey) return;
    if (!evt.user_id) return;
    if (selectedProfileUserId && evt.user_id === selectedProfileUserId) return;
    if (evt.is_typing) {
      typingPeers.set(evt.user_id, {
        name: typingDisplayNick(evt),
        fromWeb: Boolean(evt.from_web),
        expiresAt: Date.now() + 6000
      });
      if (!typingCleanupTimer) {
        typingCleanupTimer = setInterval(() => {
          renderTypingIndicator();
          if (typingPeers.size === 0 && typingCleanupTimer) {
            clearInterval(typingCleanupTimer);
            typingCleanupTimer = null;
          }
        }, 1000);
      }
    } else {
      typingPeers.delete(evt.user_id);
    }
    renderTypingIndicator();
  }

  function sendPresence(scopedKey, active, useKeepalive) {
    if (!isWebUser || !scopedKey) return;
    if (active && !selectedProfileUserId) return;
    const body = JSON.stringify({
      scoped_key: scopedKey,
      profile_user_id: selectedProfileUserId || null,
      active: Boolean(active)
    });
    CO.api('/api/web/sessions/presence', {
      method: 'POST',
      body,
      keepalive: Boolean(useKeepalive)
    }).catch(() => {});
  }

  function startPresenceHeartbeat(scopedKey) {
    stopPresenceHeartbeat();
    if (!isWebUser || !scopedKey || !selectedProfileUserId) return;
    sendPresence(scopedKey, true);
    presenceTimer = setInterval(() => {
      if (isWebUser && selectedScopedKey === scopedKey && selectedProfileUserId && !document.hidden) {
        sendPresence(scopedKey, true);
      }
    }, 15000);
  }

  function stopPresenceHeartbeat() {
    if (presenceTimer) {
      clearInterval(presenceTimer);
      presenceTimer = null;
    }
  }

  function sendTypingSignal(isTyping, useKeepalive) {
    if (!isWebUser || !selectedScopedKey || !selectedProfileUserId) return;
    const now = Date.now();
    if (isTyping) {
      if (lastTypingActive && now - lastTypingSentAt < 2800) return;
      lastTypingSentAt = now;
      lastTypingActive = true;
    } else {
      if (!lastTypingActive) return;
      lastTypingActive = false;
      lastTypingSentAt = 0;
    }
    CO.api('/api/web/sessions/typing', {
      method: 'POST',
      body: JSON.stringify({
        scoped_key: selectedScopedKey,
        profile_user_id: selectedProfileUserId,
        is_typing: Boolean(isTyping)
      }),
      keepalive: Boolean(useKeepalive)
    }).catch(() => {});
  }

  function closeMobileChat(opts) {
    const o = opts || {};
    if (selectedScopedKey) {
      sendTypingSignal(false);
      sendPresence(selectedScopedKey, false);
    }
    stopPresenceHeartbeat();
    clearTypingPeers();
    closeProfileMenu();
    if (el('membersPopover')) el('membersPopover').classList.add('hidden');
    if (el('btnMembersToggle')) el('btnMembersToggle').setAttribute('aria-expanded', 'false');
    selectedScopedKey = null;
    currentMessages = [];
    currentAnnouncements = [];
    currentOnlineMemberIds = new Set();
    currentOnlineSynced = false;
    setMobileChatOpen(false);
    el('chatWorkspace').classList.add('hidden');
    el('chatEmptyState').classList.remove('hidden');
    renderRoomsList();
    if (!o.fromHistory && window.location.hash.startsWith('#room=')) {
      if (window.history && window.history.state && window.history.state.room) {
        window.history.back();
      } else if (window.history && window.history.replaceState) {
        window.history.replaceState(null, '', window.location.pathname + window.location.search);
      }
    }
  }

  async function selectRoom(scopedKey, opts) {
    const o = opts || {};
    if (selectedScopedKey && selectedScopedKey !== scopedKey) {
      sendTypingSignal(false);
    }
    selectedScopedKey = scopedKey;
    clearTypingPeers();
    currentOnlineMemberIds = new Set();
    currentOnlineSynced = false;
    renderRoomsList();
    setMobileChatOpen(true);
    el('chatEmptyState').classList.add('hidden');
    el('chatWorkspace').classList.remove('hidden');
    startPresenceHeartbeat(scopedKey);

    if (!o.fromHistory && isMobileLayout() && window.history && window.history.pushState) {
      const nextHash = '#room=' + encodeURIComponent(scopedKey);
      if (window.location.hash !== nextHash) {
        if (window.history.state && window.history.state.room) {
          window.history.replaceState({ room: scopedKey }, '', nextHash);
        } else {
          window.history.pushState({ room: scopedKey }, '', nextHash);
        }
      }
    }

    try {
      const data = await CO.api('/api/web/sessions/messages?scoped_key=' + encodeURIComponent(scopedKey));
      if (selectedScopedKey !== scopedKey) return;
      currentMessages = data.messages || [];
      currentAnnouncements = data.announcements || [];
      syncOnlineMembers(data.online_members || []);
      renderRoomHeader(scopedKey, data.online_members || [], data.game_name);
      renderMessages(true);
      if (!msgInput.disabled && !isMobileLayout()) msgInput.focus();
    } catch (e) {
      if (e.status === 401) {
        showAuthed(false);
        return;
      }
      showToast('Ошибка загрузки комнаты: ' + e.message, true);
    }
  }

  async function loadSessions() {
    if (!isWebUser) return;
    try {
      const data = await CO.api('/api/web/sessions');
      activeRooms = (data.active_rooms || []).filter((r) => (r.online_count || 0) > 0);
      hiddenServersCount = Number(data.hidden_servers_count || 0);
      hiddenInGameCount = Number(data.hidden_in_game_count || 0);
      if (Array.isArray(data.profiles)) {
        linkedProfiles = data.profiles;
      }
      renderComposerIdentity();
      renderRoomsList();
      if (!selectedScopedKey) {
        const hashRoom = readRoomHash();
        if (hashRoom && activeRooms.some((r) => r.scoped_key === hashRoom)) {
          selectRoom(hashRoom, { fromHistory: true });
          return;
        }
      }
      if (selectedScopedKey) {
        const activeMatch = activeRooms.find((r) => r.scoped_key === selectedScopedKey);
        if (!activeMatch) {
          stopPresenceHeartbeat();
          clearTypingPeers();
          selectedScopedKey = null;
          currentMessages = [];
          currentAnnouncements = [];
          currentOnlineMemberIds = new Set();
          currentOnlineSynced = false;
          setMobileChatOpen(false);
          el('chatWorkspace').classList.add('hidden');
          el('chatEmptyState').classList.remove('hidden');
          if (window.location.hash.startsWith('#room=') && window.history && window.history.replaceState) {
            window.history.replaceState(null, '', window.location.pathname + window.location.search);
          }
        } else {
          const onlineChanged = syncOnlineMembers(activeMatch.members || []);
          renderRoomHeader(selectedScopedKey, activeMatch.members || [], activeMatch.game_name);
          if (onlineChanged) {
            const nearBottom = (chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight) < 80;
            renderMessages(nearBottom);
          }
        }
      }
    } catch (e) {
      if (e.status === 401) {
        showAuthed(false);
        return;
      }
      showToast('Ошибка списка сессий: ' + e.message, true);
    }
  }

  async function refreshSelectedRoomMessages() {
    if (!selectedScopedKey || !isWebUser) return;
    const keyAtStart = selectedScopedKey;
    try {
      const data = await CO.api('/api/web/sessions/messages?scoped_key=' + encodeURIComponent(keyAtStart));
      if (selectedScopedKey !== keyAtStart) return;
      const incomingMsgs = data.messages || [];
      const incomingAnns = data.announcements || [];
      const onlineChanged = syncOnlineMembers(data.online_members || []);
      let changed = incomingMsgs.length !== currentMessages.length || incomingAnns.length !== currentAnnouncements.length;
      if (!changed) {
        const existingIds = new Set(currentMessages.map((m) => m.id));
        const existingAnnIds = new Set(currentAnnouncements.map((a) => a.id));
        changed = incomingMsgs.some((m) => !existingIds.has(m.id)) || incomingAnns.some((a) => !existingAnnIds.has(a.id));
      }
      if (changed || onlineChanged) {
        const nearBottom = (chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight) < 80;
        currentMessages = incomingMsgs;
        currentAnnouncements = incomingAnns;
        renderMessages(nearBottom);
      }
      renderRoomHeader(keyAtStart, data.online_members || [], data.game_name);
    } catch (e) {
      if (e && (e.status === 403 || e.status === 404)) {
        loadSessions();
      }
    }
  }

  function scheduleRoomsRefresh() {
    if (roomsRefreshTimer) return;
    roomsRefreshTimer = setTimeout(() => {
      roomsRefreshTimer = null;
      loadSessions();
    }, 180);
  }

  function handleIncomingRoomMessage(scopedKey, message) {
    const item = activeRooms.find((r) => r.scoped_key === scopedKey);
    if (item) {
      item.last_message_at = message.created_at;
      item.last_preview = (message.author.display_name || message.author.username) + ': ' + message.text;
    }
    renderRoomsList();

    if (selectedScopedKey === scopedKey) {
      if (message && message.author && message.author.id && typingPeers.delete(message.author.id)) {
        renderTypingIndicator();
      }
      if (!currentMessages.some((m) => m.id === message.id)) {
        const nearBottom = (chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight) < 80;
        if (currentMessages.length === 0 && currentAnnouncements.length === 0) {
          while (chatFeed.firstChild) chatFeed.removeChild(chatFeed.firstChild);
        }
        currentMessages.push(message);
        const msgRow = buildMessageRow(message);
        msgRow.classList.add('is-new-msg');
        chatFeed.appendChild(msgRow);
        if (nearBottom) {
          chatFeed.scrollTop = chatFeed.scrollHeight;
        }
      }
    }
  }

  function startFallbackPoll() {
    if (fallbackPollTimer) return;
    fallbackPollTimer = setInterval(() => {
      if (!isWebUser) return;
      if (!CO.isSseOpen()) {
        if (selectedScopedKey) refreshSelectedRoomMessages();
        loadSessions();
      }
    }, 5000);
  }

  function stopFallbackPoll() {
    if (fallbackPollTimer) {
      clearInterval(fallbackPollTimer);
      fallbackPollTimer = null;
    }
    if (roomsRefreshTimer) {
      clearTimeout(roomsRefreshTimer);
      roomsRefreshTimer = null;
    }
  }

  async function sendMessage(e) {
    e.preventDefault();
    if (!selectedScopedKey || !isWebUser) return;
    const text = msgInput.value.trim();
    if (!text) return;

    el('btnSendMsg').disabled = true;
    try {
      const payload = {
        scoped_key: selectedScopedKey,
        text
      };
      if (selectedProfileUserId) {
        payload.profile_user_id = selectedProfileUserId;
      }
      const res = await CO.api('/api/web/sessions/send', {
        method: 'POST',
        body: JSON.stringify(payload)
      });
      msgInput.value = '';
      updateCharCounter();
      sendTypingSignal(false);
      if (res && res.message) {
        handleIncomingRoomMessage(selectedScopedKey, res.message);
        chatFeed.scrollTop = chatFeed.scrollHeight;
      }
    } catch (err) {
      showToast('Ошибка отправки: ' + err.message, true);
    } finally {
      el('btnSendMsg').disabled = false;
      msgInput.focus();
    }
  }

  function updateCharCounter() {
    const len = Array.from(msgInput.value || '').length;
    charCounter.textContent = len + '/256';
    charCounter.classList.toggle('warn', len >= 200 && len < 250);
    charCounter.classList.toggle('danger', len >= 250);
  }

  // Composer Telegram-style profile selector popover
  const compWrap = el('composerIdentityWrap');
  const compBtn = el('composerIdentityBtn');
  const profPop = el('profileMenuPopover');
  if (compWrap && compBtn && profPop) {
    compBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      if (linkedProfiles.length <= 1) return;
      const hidden = profPop.classList.toggle('hidden');
      compBtn.setAttribute('aria-expanded', hidden ? 'false' : 'true');
    });
    document.addEventListener('click', (e) => {
      if (!compWrap.contains(e.target)) closeProfileMenu();
    });
  }

  // Members popover
  const membersWrap = el('membersWrap');
  const membersPopover = el('membersPopover');
  const btnMembersToggle = el('btnMembersToggle');
  let membersHoverTimer = null;
  if (membersWrap && membersPopover && btnMembersToggle) {
    const openMembersPop = () => {
      if (membersHoverTimer) { clearTimeout(membersHoverTimer); membersHoverTimer = null; }
      membersPopover.classList.remove('hidden');
      btnMembersToggle.setAttribute('aria-expanded', 'true');
    };
    const closeMembersPopSoon = () => {
      if (membersHoverTimer) clearTimeout(membersHoverTimer);
      membersHoverTimer = setTimeout(() => {
        membersPopover.classList.add('hidden');
        btnMembersToggle.setAttribute('aria-expanded', 'false');
      }, 150);
    };
    btnMembersToggle.addEventListener('click', (e) => {
      e.stopPropagation();
      if (membersPopover.classList.contains('hidden')) openMembersPop();
      else {
        membersPopover.classList.add('hidden');
        btnMembersToggle.setAttribute('aria-expanded', 'false');
      }
    });
    membersWrap.addEventListener('mouseenter', () => {
      if (window.matchMedia && window.matchMedia('(hover: hover) and (pointer: fine)').matches) {
        openMembersPop();
      }
    });
    membersWrap.addEventListener('mouseleave', () => {
      if (window.matchMedia && window.matchMedia('(hover: hover) and (pointer: fine)').matches) {
        closeMembersPopSoon();
      }
    });
    document.addEventListener('click', (e) => {
      if (!membersWrap.contains(e.target)) {
        membersPopover.classList.add('hidden');
        btnMembersToggle.setAttribute('aria-expanded', 'false');
      }
    });
  }

  if (btnMobileBackRooms) {
    btnMobileBackRooms.addEventListener('click', () => closeMobileChat());
  }

  window.addEventListener('popstate', () => {
    if (!isWebUser) return;
    const hashRoom = readRoomHash();
    if (!hashRoom && selectedScopedKey) {
      closeMobileChat({ fromHistory: true });
    } else if (hashRoom && hashRoom !== selectedScopedKey && activeRooms.some((r) => r.scoped_key === hashRoom)) {
      selectRoom(hashRoom, { fromHistory: true });
    }
  });

  if (el('chatRoomKindBtn')) {
    el('chatRoomKindBtn').addEventListener('click', () => {
      const btn = el('chatRoomKindBtn');
      const val = btn.dataset.copyValue || btn.textContent || '';
      if (!val || val === '—') return;
      navigator.clipboard.writeText(val).then(() => {
        btn.classList.add('is-copied');
        showToast('ID сервера ' + val + ' скопирован');
        setTimeout(() => btn.classList.remove('is-copied'), 1200);
      });
    });
  }

  el('roomFilterInput').addEventListener('input', renderRoomsList);
  el('btnRefreshRooms').addEventListener('click', loadSessions);
  el('btnReloadMessages').addEventListener('click', () => {
    if (selectedScopedKey) selectRoom(selectedScopedKey);
  });
  el('composerForm').addEventListener('submit', sendMessage);
  msgInput.addEventListener('input', () => {
    updateCharCounter();
    const hasText = msgInput.value.trim().length > 0;
    sendTypingSignal(hasText);
  });
  msgInput.addEventListener('blur', () => {
    sendTypingSignal(false);
  });
  window.addEventListener('pagehide', () => {
    if (selectedScopedKey) {
      sendTypingSignal(false, true);
      sendPresence(selectedScopedKey, false, true);
    }
  });
  document.addEventListener('visibilitychange', () => {
    if (!isWebUser || !selectedScopedKey) return;
    if (document.hidden) {
      sendTypingSignal(false);
    } else if (selectedProfileUserId) {
      sendPresence(selectedScopedKey, true);
    }
  });

  selectedProfileUserId = localStorage.getItem('co_active_profile') || '';

  CO.bindAuthConsentGate('btnSessionsGoogleLogin', 'authConsentCheck', 'authConsentLabel', 'authConsentError');
  CO.boot({
    onMe: (me) => {
      const btnGoogle = el('btnSessionsGoogleLogin');
      if (btnGoogle) {
        btnGoogle.classList.toggle('is-disabled', Boolean(me && me.google_enabled === false));
      }
      if (me && me.authenticated) {
        linkedProfiles = me.profiles || [];
        showAuthed(true);
        renderComposerIdentity();
        loadSessions();
      } else {
        showAuthed(false);
        renderComposerIdentity();
      }
    },
    onLogout: () => {
      showAuthed(false);
      renderComposerIdentity();
    },
    onSseOpen: (wasConnected) => {
      if (wasConnected && isWebUser) {
        loadSessions();
        if (selectedScopedKey) refreshSelectedRoomMessages();
      }
    },
    onSseEvent: (evt) => {
      if (!isWebUser) return;
      if (evt.type === 'room_message' && evt.scoped_key && evt.message) {
        handleIncomingRoomMessage(evt.scoped_key, evt.message);
      } else if (evt.type === 'room_typing' && evt.scoped_key) {
        handleIncomingTyping(evt);
      } else if (evt.type === 'room_announcement' && evt.announcement) {
        handleIncomingAnnouncement(evt.scoped_key, evt.announcement);
      } else if (evt.type === 'announcement_removed' && evt.announcement_id) {
        handleRemovedAnnouncement(evt.announcement_id);
      } else if (evt.type === 'rooms_changed' || evt.type === 'presence_changed') {
        scheduleRoomsRefresh();
      }
    },
    onLangChange: () => {
      if (!isWebUser) return;
      renderComposerIdentity();
      renderRoomsList();
      if (selectedScopedKey) {
        const activeMatch = activeRooms.find((r) => r.scoped_key === selectedScopedKey);
        renderRoomHeader(selectedScopedKey, activeMatch ? activeMatch.members : [], activeMatch ? activeMatch.game_name : null);
        renderMessages(false);
      }
    }
  });
})();
