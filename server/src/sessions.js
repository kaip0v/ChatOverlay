(() => {
  'use strict';

  let csrfToken = sessionStorage.getItem('co_csrf') || '';
  let eventSource = null;
  let roomsRefreshTimer = null;
  let activeRooms = [];
  let recentRooms = [];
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
    if (opts.method && opts.method !== 'GET' && csrfToken) {
      headers['X-CSRF-Token'] = csrfToken;
    }
    const res = await fetch(path, Object.assign({}, opts, { headers, credentials: 'same-origin' }));
    const data = await res.json().catch(() => ({}));
    if ((res.status === 401 || res.status === 403) && path !== '/api/admin/session') {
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
    while (slot.firstChild) slot.removeChild(slot.firstChild);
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

    const filteredActive = activeRooms.filter(matchesFilter);
    const activeKeys = new Set(activeRooms.map((r) => r.scoped_key));
    const filteredRecent = recentRooms.filter((r) => !activeKeys.has(r.scoped_key) && matchesFilter(r));

    const totalOnline = activeRooms.reduce((acc, r) => acc + (r.online_count || 0), 0);
    el('sessionsSummary').textContent = activeRooms.length + ' акт. · ' + totalOnline + ' в комнатах';

    const appendSection = (label, list, isLive) => {
      if (list.length === 0) return;
      container.appendChild(mk('div', 'rooms-section-label', label));
      for (const room of list) {
        const info = formatRoomLabel(room.room_id);
        const btn = mk('button', 'room-item' + (room.scoped_key === selectedScopedKey ? ' active' : ''));
        btn.type = 'button';

        const top = mk('div', 'room-item-top');
        top.appendChild(mk('span', 'room-item-title', info.kind + ' · ' + info.title));
        const chip = mk(
          'span',
          'room-online-chip' + (isLive && room.online_count > 0 ? '' : ' offline'),
          isLive ? (room.online_count + ' онлайн') : (room.message_count + ' сообщ.')
        );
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
    };

    appendSection('Активные сессии', filteredActive, true);
    appendSection('Недавние за 7 дней', filteredRecent, false);

    if (filteredActive.length === 0 && filteredRecent.length === 0) {
      container.appendChild(mk('div', 'rooms-section-label', 'Нет подходящих комнат'));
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
      const data = await api('/api/admin/sessions/messages?scoped_key=' + encodeURIComponent(scopedKey));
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
      const data = await api('/api/admin/sessions');
      activeRooms = data.active_rooms || [];
      recentRooms = data.recent_rooms || [];
      if (data.web_sender) {
        webSenderProfile = data.web_sender;
        renderComposerIdentity(webSenderProfile);
      }
      renderRoomsList();
      if (selectedScopedKey) {
        const activeMatch = activeRooms.find((r) => r.scoped_key === selectedScopedKey);
        if (activeMatch) {
          renderRoomHeader(selectedScopedKey, activeMatch.members || []);
        }
      }
      setStatus('Подключено (Live)');
    } catch (e) {
      setStatus('Ошибка списка сессий: ' + e.message, true);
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
    // Update sidebar preview if room exists in active/recent lists
    const updatePreview = (arr) => {
      const item = arr.find((r) => r.scoped_key === scopedKey);
      if (item) {
        item.last_message_at = message.created_at;
        item.last_preview = (message.author.display_name || message.author.username) + ': ' + message.text;
      }
    };
    updatePreview(activeRooms);
    updatePreview(recentRooms);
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
    const es = new EventSource('/api/admin/events');
    eventSource = es;
    es.addEventListener('admin_update', (ev) => {
      try {
        const evt = JSON.parse(ev.data || '{}');
        if (evt.type === 'room_message' && evt.scoped_key && evt.message) {
          handleIncomingRoomMessage(evt.scoped_key, evt.message);
        } else if (evt.type === 'rooms_changed' || evt.type === 'presence_changed') {
          scheduleRoomsRefresh();
        }
      } catch (_) {}
    });
    es.onerror = () => {
      if (sessionsBody.classList.contains('hidden')) disconnectEvents();
    };
  }

  function disconnectEvents() {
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
      const res = await api('/api/admin/sessions/send', {
        method: 'POST',
        body: JSON.stringify({
          scoped_key: selectedScopedKey,
          text
        })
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
      csrfToken = data.csrf_token || '';
      sessionStorage.setItem('co_csrf', csrfToken);
      showAuthed(true);
      renderComposerIdentity(webSenderProfile);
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
    try { await api('/api/admin/logout', { method: 'POST' }); } catch (_) {}
    csrfToken = '';
    sessionStorage.removeItem('co_csrf');
    showAuthed(false);
    setStatus('Требуется ключ администратора');
  }

  async function init() {
    renderComposerIdentity(null);
    try {
      const sess = await api('/api/admin/session');
      if (sess.authenticated) {
        if (sess.csrf_token) {
          csrfToken = sess.csrf_token;
          sessionStorage.setItem('co_csrf', csrfToken);
        }
        showAuthed(true);
        await loadSessions();
        return;
      }
    } catch (_) {}
    showAuthed(false);
    setStatus('Требуется ключ администратора');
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
