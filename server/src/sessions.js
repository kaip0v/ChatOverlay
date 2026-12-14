(() => {
  'use strict';

  let csrfToken = '';
  let adminCsrfToken = sessionStorage.getItem('co_csrf') || '';
  let isWebUser = false;
  let linkedProfiles = [];
  let selectedProfileUserId = '';
  let eventSource = null;
  let sseWasConnected = false;
  let fallbackPollTimer = null;
  let roomsRefreshTimer = null;
  let activeRooms = [];
  let selectedScopedKey = null;
  let currentMessages = [];
  let webSenderProfile = null;

  const el = (id) => document.getElementById(id);
  const statusEl = el('status');
  const loginBox = el('loginBox');
  const sessionsBody = el('sessionsBody');
  const topNav = el('topNav');
  const btnLogout = el('btnLogout');
  const chatFeed = el('chatFeed');
  const msgInput = el('msgInput');
  const charCounter = el('charCounter');

  function setStatus(msg, isError) {
    statusEl.textContent = msg;
    statusEl.classList.toggle('error', Boolean(isError));
  }

  function showAuthed(authed) {
    loginBox.classList.toggle('hidden', authed);
    sessionsBody.classList.toggle('hidden', !authed);
    topNav.classList.toggle('hidden', !authed);
    btnLogout.classList.toggle('hidden', !authed);
    if (authed) {
      connectEvents();
    } else {
      disconnectEvents();
    }
  }

  async function api(path, opts = {}) {
    const headers = Object.assign({ 'Content-Type': 'application/json' }, opts.headers || {});
    if (opts.method && opts.method !== 'GET') {
      const tok = csrfToken || adminCsrfToken;
      if (tok) headers['X-CSRF-Token'] = tok;
    }
    const res = await fetch(path, Object.assign({}, opts, { headers, credentials: 'same-origin' }));
    const data = await res.json().catch(() => ({}));
    if ((res.status === 401 || res.status === 403) && path !== '/api/web/me' && path !== '/api/admin/session') {
      showAuthed(false);
    }
    if (!res.ok) {
      throw new Error(data.message || ('HTTP ' + res.status));
    }
    return data;
  }

  function mk(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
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

  function createWebGlobeSvg(sizePx) {
    const sz = sizePx || 13;
    const svg = mkSvg('svg', {
      viewBox: '0 0 24 24',
      width: sz,
      height: sz,
      class: 'web-globe-svg',
      'aria-label': 'Веб-версия'
    });
    const title = document.createElementNS('http://www.w3.org/2000/svg', 'title');
    title.textContent = 'Отправлено с сайта';
    svg.appendChild(title);
    svg.appendChild(mkSvg('circle', {
      cx: 12, cy: 12, r: 9.5,
      fill: 'none', stroke: 'currentColor', 'stroke-width': '1.9'
    }));
    svg.appendChild(mkSvg('ellipse', {
      cx: 12, cy: 12, rx: 4.3, ry: 9.5,
      fill: 'none', stroke: 'currentColor', 'stroke-width': '1.6'
    }));
    svg.appendChild(mkSvg('line', {
      x1: 2.5, y1: 12, x2: 21.5, y2: 12,
      stroke: 'currentColor', 'stroke-width': '1.6'
    }));
    svg.appendChild(mkSvg('path', {
      d: 'M4.8 7.5 Q12 9.4 19.2 7.5 M4.8 16.5 Q12 14.6 19.2 16.5',
      fill: 'none', stroke: 'currentColor', 'stroke-width': '1.4'
    }));
    return svg;
  }

  function createBadgeSvg(badgeId, sizePx) {
    const sz = sizePx || 13;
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
        fill: 'none', stroke: '#FFFFFF', 'stroke-width': '3.1',
        'stroke-linecap': 'round', 'stroke-linejoin': 'round'
      }));
    } else if (badgeId === 'alpha_tester') {
      svg.appendChild(mkSvg('polygon', { points: '14,1 27,14 14,27 1,14', fill: '#2ECC71' }));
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
    const toHex = (v) => Math.max(0, Math.min(255, Math.round((v + m) * 255.0))).toString(16).padStart(2, '0').toUpperCase();
    return '#' + toHex(r1) + toHex(g1) + toHex(b1);
  }

  function applyNickColor(span, spec, seedNick) {
    const raw = String(spec || '').trim();
    if (!raw) {
      span.style.color = proceduralNickHex(seedNick);
      return;
    }
    if (raw.startsWith('grad:') || raw.startsWith('shimmer:')) {
      const stops = raw.split(':')[1].split(',').map((s) => s.trim()).filter(Boolean);
      if (stops.length >= 2) {
        span.classList.add('msg-nick-grad');
        span.style.backgroundImage = 'linear-gradient(90deg, ' + stops.join(', ') + ')';
        return;
      }
    }
    span.style.color = raw;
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
    if (sec < 60) return 'только что';
    const min = Math.floor(sec / 60);
    if (min < 60) return min + ' мин назад';
    const hrs = Math.floor(min / 60);
    if (hrs < 24) return hrs + ' ч назад';
    return Math.floor(hrs / 24) + ' д назад';
  }

  function formatRoomLabel(roomId) {
    if (roomId.startsWith('inst:')) {
      const parts = roomId.split(':');
      const place = parts[1] || '?';
      const job = parts[2] || '';
      const shortJob = job.length > 8 ? job.slice(0, 8) : job;
      return { kind: 'Сервер', title: 'Place ' + place + (shortJob ? ' · ' + shortJob : '') };
    }
    if (roomId.startsWith('world:')) {
      return { kind: 'Мир', title: 'Place ' + roomId.slice(6) };
    }
    if (roomId.startsWith('dm:')) {
      return { kind: 'ЛС', title: roomId };
    }
    if (roomId.startsWith('chan:')) {
      return { kind: 'Канал', title: roomId.slice(5) };
    }
    return { kind: 'Комната', title: roomId };
  }

  function renderComposerIdentity(sender) {
    const slot = el('composerIdentitySlot');
    const selectEl = el('profileSelect');
    const noProfNotice = el('noProfileNotice');
    while (slot.firstChild) slot.removeChild(slot.firstChild);

    if (isWebUser) {
      if (linkedProfiles.length === 0) {
        slot.appendChild(createWebGlobeSvg(13));
        slot.appendChild(mk('span', 'msg-nick', 'Нет профиля'));
        if (selectEl) selectEl.classList.add('hidden');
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

      if (selectEl) {
        while (selectEl.firstChild) selectEl.removeChild(selectEl.firstChild);
        for (const p of linkedProfiles) {
          const opt = document.createElement('option');
          opt.value = p.user_id;
          const label = (p.summary && (p.summary.custom_nick || p.summary.display_name)) || p.roblox_display_name || p.roblox_username;
          opt.textContent = label + ' (@' + p.roblox_username + ')';
          if (p.user_id === selectedProfileUserId) opt.selected = true;
          selectEl.appendChild(opt);
        }
        selectEl.classList.remove('hidden');
      }

      const active = linkedProfiles.find((p) => p.user_id === selectedProfileUserId) || linkedProfiles[0];
      const u = active.summary || {
        username: active.roblox_username,
        display_name: active.roblox_display_name,
      };
      slot.appendChild(createWebGlobeSvg(13));
      if (u.active_badge && u.active_badge !== 'verified') {
        slot.appendChild(createBadgeSvg(u.active_badge, 12));
      }
      if (linkedProfiles.length === 1) {
        const nickText = (u.custom_nick && u.custom_nick.trim()) ? u.custom_nick.trim() : (u.display_name || u.username);
        const nickSpan = mk('span', 'msg-nick', nickText);
        applyNickColor(nickSpan, u.role_color, u.external_username || u.username);
        slot.appendChild(nickSpan);
        if (selectEl) selectEl.classList.add('hidden');
      }
      if (u.verified && !u.hide_verification) {
        slot.appendChild(createBadgeSvg('verified', 12));
      }
      return;
    }

    if (selectEl) selectEl.classList.add('hidden');
    if (noProfNotice) noProfNotice.classList.add('hidden');
    msgInput.disabled = false;
    el('btnSendMsg').disabled = false;

    slot.appendChild(createWebGlobeSvg(13));
    const u = sender || {
      username: 'kaip0v',
      display_name: 'kaip0v',
      verified: true,
      hide_verification: false,
      active_badge: 'developer',
      role_color: null,
      custom_nick: null
    };
    const nickText = (u.custom_nick && u.custom_nick.trim()) ? u.custom_nick.trim() : (u.display_name || u.username);
    if (u.active_badge && u.active_badge !== 'verified') {
      slot.appendChild(createBadgeSvg(u.active_badge, 12));
    }
    const nickSpan = mk('span', 'msg-nick', nickText);
    applyNickColor(nickSpan, u.role_color, u.external_username || u.username);
    slot.appendChild(nickSpan);
    if (u.verified && !u.hide_verification) {
      slot.appendChild(createBadgeSvg('verified', 12));
    }
  }

  function renderRoomsList() {
    const container = el('roomsList');
    while (container.firstChild) container.removeChild(container.firstChild);

    const filter = el('roomFilterInput').value.trim().toLowerCase();
    const matchesFilter = (r) => {
      if (!filter) return true;
      if (r.room_id.toLowerCase().includes(filter)) return true;
      if (r.version_tag && r.version_tag.toLowerCase().includes(filter)) return true;
      if (r.last_preview && r.last_preview.toLowerCase().includes(filter)) return true;
      if (r.members && r.members.some((m) => (m.display_name || '').toLowerCase().includes(filter) || (m.username || '').toLowerCase().includes(filter))) {
        return true;
      }
      return false;
    };

    const filteredActive = activeRooms.filter((r) => (r.online_count || 0) > 0 && matchesFilter(r));

    const totalOnline = activeRooms.reduce((acc, r) => acc + (r.online_count || 0), 0);
    el('sessionsSummary').textContent = filteredActive.length + ' акт. · ' + totalOnline + ' в комнатах';

    if (filteredActive.length === 0) {
      container.appendChild(mk('div', 'rooms-section-label', 'Нет активных серверов'));
      return;
    }

    container.appendChild(mk('div', 'rooms-section-label', 'Активные сессии'));
    for (const room of filteredActive) {
      const info = formatRoomLabel(room.room_id);
      const btn = mk('button', 'room-item' + (room.scoped_key === selectedScopedKey ? ' active' : ''));
      btn.type = 'button';

      const top = mk('div', 'room-item-top');
      top.appendChild(mk('span', 'room-item-title', info.kind + ' · ' + info.title));
      const chip = mk('span', 'room-online-chip', room.online_count + ' онлайн');
      top.appendChild(chip);
      btn.appendChild(top);

      if (room.last_preview) {
        btn.appendChild(mk('div', 'room-item-preview', room.last_preview));
      }

      const meta = mk('div', 'room-item-meta');
      meta.appendChild(mk('span', '', room.version_tag ? ('build ' + room.version_tag.slice(0, 8)) : 'build —'));
      meta.appendChild(mk('span', '', fmtRelative(room.last_message_at)));
      btn.appendChild(meta);

      btn.addEventListener('click', () => selectRoom(room.scoped_key));
      container.appendChild(btn);
    }
  }

  function buildMessageRow(msg) {
    const row = mk('div', 'msg-row');
    const content = mk('div', 'msg-content');

    const prefixWrap = mk('span', 'msg-prefix-wrap');
    if (msg.from_web) {
      prefixWrap.appendChild(createWebGlobeSvg(13));
    }
    const customPrefix = msg.author.custom_prefix && msg.author.custom_prefix.trim();
    if (customPrefix) {
      const pSpan = mk('span', 'msg-nick', customPrefix);
      applyNickColor(pSpan, msg.author.custom_prefix_color || '#FFFFFF', customPrefix);
      prefixWrap.appendChild(pSpan);
    } else if (msg.author.active_badge && msg.author.active_badge !== 'verified') {
      prefixWrap.appendChild(createBadgeSvg(msg.author.active_badge, 13));
    }
    if (prefixWrap.childNodes.length > 0) {
      content.appendChild(prefixWrap);
    }

    const shownNick = (msg.author.custom_nick && msg.author.custom_nick.trim())
      ? msg.author.custom_nick.trim()
      : (msg.author.display_name || msg.author.username);
    const nickSpan = mk('span', 'msg-nick', shownNick);
    applyNickColor(nickSpan, msg.author.role_color, msg.author.external_username || msg.author.username);
    content.appendChild(nickSpan);

    const customSuffix = msg.author.custom_suffix && msg.author.custom_suffix.trim();
    if (customSuffix) {
      const sSpan = mk('span', 'msg-nick', ' ' + customSuffix);
      applyNickColor(sSpan, msg.author.custom_suffix_color || '#FFFFFF', customSuffix);
      content.appendChild(sSpan);
    } else if (msg.author.verified && !msg.author.hide_verification) {
      const vw = mk('span', 'msg-verified-wrap');
      vw.appendChild(createBadgeSvg('verified', 12));
      content.appendChild(vw);
    }

    const colon = mk('span', 'msg-colon', ':');
    colon.style.color = nickSpan.style.color || '#d0d7e3';
    content.appendChild(colon);

    let bodyCls = 'msg-body';
    if (msg.kind === 'rp_action') bodyCls += ' rp';
    else if (msg.kind === 'ooc') bodyCls += ' ooc';
    else if (msg.kind === 'system') bodyCls += ' sys';
    content.appendChild(mk('span', bodyCls, msg.text));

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
    if (!selectedScopedKey) return;
    const nearBottom = (chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight) < 80;
    if (currentMessages.length === 0) {
      while (chatFeed.firstChild) chatFeed.removeChild(chatFeed.firstChild);
    }
    chatFeed.appendChild(buildAnnouncementRow(ann));
    if (nearBottom) {
      chatFeed.scrollTop = chatFeed.scrollHeight;
    }
  }

  function renderMessages(scrollBottom) {
    while (chatFeed.firstChild) chatFeed.removeChild(chatFeed.firstChild);
    if (currentMessages.length === 0) {
      chatFeed.appendChild(mk('div', 'rooms-section-label', 'В этой комнате пока нет сообщений.'));
    } else {
      for (const m of currentMessages) {
        chatFeed.appendChild(buildMessageRow(m));
      }
    }
    if (scrollBottom) {
      chatFeed.scrollTop = chatFeed.scrollHeight;
    }
  }

  function renderRoomHeader(scopedKey, onlineMembers) {
    const parsed = scopedKey.startsWith('ver:') ? scopedKey.slice(4) : scopedKey;
    const sep = parsed.indexOf('|');
    const ver = sep >= 0 ? parsed.slice(0, sep) : '';
    const roomId = sep >= 0 ? parsed.slice(sep + 1) : parsed;
    const info = formatRoomLabel(roomId);

    el('chatRoomKind').textContent = info.kind;
    el('chatRoomTitle').textContent = roomId;
    el('chatRoomVer').textContent = ver ? ('build ' + ver.slice(0, 10)) : '—';
    el('chatOnlineCount').textContent = (onlineMembers ? onlineMembers.length : 0) + ' онлайн';

    const membersRow = el('chatMembersRow');
    while (membersRow.firstChild) membersRow.removeChild(membersRow.firstChild);
    if (onlineMembers && onlineMembers.length > 0) {
      for (const m of onlineMembers) {
        const chip = mk('span', 'member-chip');
        const dot = mk('span', 'dot-live');
        chip.appendChild(dot);
        chip.appendChild(mk('span', '', m.display_name + ' (@' + m.username + ')'));
        membersRow.appendChild(chip);
      }
    } else {
      membersRow.appendChild(mk('span', 'member-chip', 'Нет активных игроков в комнате'));
    }
  }

  async function selectRoom(scopedKey) {
    selectedScopedKey = scopedKey;
    renderRoomsList();
    el('chatEmptyState').classList.add('hidden');
    el('chatWorkspace').classList.remove('hidden');

    try {
      const data = await api('/api/web/sessions/messages?scoped_key=' + encodeURIComponent(scopedKey));
      if (selectedScopedKey !== scopedKey) return;
      currentMessages = data.messages || [];
      renderRoomHeader(scopedKey, data.online_members || []);
      renderMessages(true);
      msgInput.focus();
    } catch (e) {
      setStatus('Ошибка загрузки комнаты: ' + e.message, true);
    }
  }

  async function loadSessions() {
    try {
      const data = await api('/api/web/sessions');
      activeRooms = (data.active_rooms || []).filter((r) => (r.online_count || 0) > 0);
      if (Array.isArray(data.profiles)) {
        if (isWebUser) linkedProfiles = data.profiles;
      }
      if (data.web_sender) {
        webSenderProfile = data.web_sender;
      }
      renderComposerIdentity(webSenderProfile);
      renderRoomsList();
      if (selectedScopedKey) {
        const activeMatch = activeRooms.find((r) => r.scoped_key === selectedScopedKey);
        if (activeMatch) {
          renderRoomHeader(selectedScopedKey, activeMatch.members || []);
        } else {
          renderRoomHeader(selectedScopedKey, []);
        }
      }
      setStatus('Подключено (Live)');
    } catch (e) {
      setStatus('Ошибка списка сессий: ' + e.message, true);
    }
  }

  async function refreshSelectedRoomMessages() {
    if (!selectedScopedKey) return;
    const keyAtStart = selectedScopedKey;
    try {
      const data = await api('/api/web/sessions/messages?scoped_key=' + encodeURIComponent(keyAtStart));
      if (selectedScopedKey !== keyAtStart) return;
      const incoming = data.messages || [];
      let changed = incoming.length !== currentMessages.length;
      if (!changed) {
        const existingIds = new Set(currentMessages.map((m) => m.id));
        changed = incoming.some((m) => !existingIds.has(m.id));
      }
      if (changed) {
        const nearBottom = (chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight) < 80;
        currentMessages = incoming;
        renderMessages(nearBottom);
      }
      renderRoomHeader(keyAtStart, data.online_members || []);
    } catch (_) {}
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
      if (!currentMessages.some((m) => m.id === message.id)) {
        const nearBottom = (chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight) < 80;
        if (currentMessages.length === 0) {
          while (chatFeed.firstChild) chatFeed.removeChild(chatFeed.firstChild);
        }
        currentMessages.push(message);
        chatFeed.appendChild(buildMessageRow(message));
        if (nearBottom) {
          chatFeed.scrollTop = chatFeed.scrollHeight;
        }
      }
    }
  }

  function connectEvents() {
    if (eventSource || typeof EventSource === 'undefined') return;
    const es = new EventSource('/api/web/events');
    eventSource = es;
    es.onopen = () => {
      setStatus('Подключено (Live)');
      if (sseWasConnected) {
        loadSessions();
        if (selectedScopedKey) refreshSelectedRoomMessages();
      }
      sseWasConnected = true;
    };
    es.addEventListener('web_update', (ev) => {
      try {
        const evt = JSON.parse(ev.data || '{}');
        if (evt.type === 'room_message' && evt.scoped_key && evt.message) {
          handleIncomingRoomMessage(evt.scoped_key, evt.message);
        } else if (evt.type === 'room_announcement' && evt.announcement) {
          handleIncomingAnnouncement(evt.scoped_key, evt.announcement);
        } else if (evt.type === 'rooms_changed' || evt.type === 'presence_changed') {
          scheduleRoomsRefresh();
        }
      } catch (_) {}
    });
    es.onerror = () => {
      if (sessionsBody.classList.contains('hidden')) {
        disconnectEvents();
      } else {
        setStatus('Переподключение (Live)…', true);
      }
    };
    if (!fallbackPollTimer) {
      fallbackPollTimer = setInterval(() => {
        if (sessionsBody.classList.contains('hidden')) return;
        if (!eventSource || eventSource.readyState !== EventSource.OPEN) {
          if (selectedScopedKey) refreshSelectedRoomMessages();
          loadSessions();
        }
      }, 5000);
    }
  }

  function disconnectEvents() {
    sseWasConnected = false;
    if (fallbackPollTimer) {
      clearInterval(fallbackPollTimer);
      fallbackPollTimer = null;
    }
    if (roomsRefreshTimer) {
      clearTimeout(roomsRefreshTimer);
      roomsRefreshTimer = null;
    }
    if (eventSource) {
      eventSource.close();
      eventSource = null;
    }
  }

  async function sendMessage(e) {
    e.preventDefault();
    if (!selectedScopedKey) return;
    const text = msgInput.value.trim();
    if (!text) return;

    el('btnSendMsg').disabled = true;
    try {
      const payload = {
        scoped_key: selectedScopedKey,
        text
      };
      if (isWebUser && selectedProfileUserId) {
        payload.profile_user_id = selectedProfileUserId;
      }
      const res = await api('/api/web/sessions/send', {
        method: 'POST',
        body: JSON.stringify(payload)
      });
      msgInput.value = '';
      updateCharCounter();
      if (res && res.message) {
        handleIncomingRoomMessage(selectedScopedKey, res.message);
        chatFeed.scrollTop = chatFeed.scrollHeight;
      }
    } catch (err) {
      setStatus('Ошибка отправки: ' + err.message, true);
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

  async function loginWithKey(rawKey) {
    const key = String(rawKey || '').trim();
    if (key.length < 32) {
      setStatus('Файл не содержит корректного ключа доступа', true);
      return;
    }
    try {
      const data = await api('/api/admin/session', {
        method: 'POST',
        body: JSON.stringify({ admin_key: key })
      });
      adminCsrfToken = data.csrf_token || '';
      sessionStorage.setItem('co_csrf', adminCsrfToken);
      showAuthed(true);
      await loadSessions();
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
      const firstLine = (String(reader.result || '').trim().split(/\r?\n/)[0] || '').trim();
      if (el('keyFileInput')) el('keyFileInput').value = '';
      loginWithKey(firstLine);
    };
    reader.readAsText(file);
  }

  async function logout() {
    disconnectEvents();
    try { await api('/api/web/auth/logout', { method: 'POST', body: '{}' }); } catch (_) {}
    try { await api('/api/admin/logout', { method: 'POST', body: '{}' }); } catch (_) {}
    csrfToken = '';
    adminCsrfToken = '';
    isWebUser = false;
    linkedProfiles = [];
    sessionStorage.removeItem('co_csrf');
    showAuthed(false);
    setStatus('Требуется вход');
  }

  async function init() {
    const params = new URLSearchParams(window.location.search);
    const paramProf = params.get('profile');
    selectedProfileUserId = paramProf || localStorage.getItem('co_active_profile') || '';

    renderComposerIdentity(null);
    try {
      const me = await api('/api/web/me');
      if (me.admin_csrf_token) {
        adminCsrfToken = me.admin_csrf_token;
        sessionStorage.setItem('co_csrf', adminCsrfToken);
      }
      if (me.admin_web_sender) {
        webSenderProfile = me.admin_web_sender;
      }
      if (me.authenticated) {
        isWebUser = true;
        csrfToken = me.csrf_token || '';
        linkedProfiles = me.profiles || [];
        showAuthed(true);
        await loadSessions();
        return;
      }
      if (me.admin_preview) {
        isWebUser = false;
        showAuthed(true);
        await loadSessions();
        return;
      }
    } catch (_) {}
    showAuthed(false);
    setStatus('Требуется вход');
  }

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

  if (el('profileSelect')) {
    el('profileSelect').addEventListener('change', (e) => {
      selectedProfileUserId = e.target.value;
      renderComposerIdentity(webSenderProfile);
    });
  }
  el('roomFilterInput').addEventListener('input', renderRoomsList);
  el('btnRefreshRooms').addEventListener('click', loadSessions);
  el('btnReloadMessages').addEventListener('click', () => {
    if (selectedScopedKey) selectRoom(selectedScopedKey);
  });
  el('composerForm').addEventListener('submit', sendMessage);
  msgInput.addEventListener('input', updateCharCounter);
  btnLogout.addEventListener('click', logout);

  init();
})();
