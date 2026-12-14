(() => {
  'use strict';

  let csrfToken = sessionStorage.getItem('co_csrf') || '';
  let eventSource = null;
  let refreshTimer = null;

  const el = (id) => document.getElementById(id);
  const statusEl = el('status');
  const loginBox = el('loginBox');
  const homeBody = el('homeBody');
  const topNav = el('topNav');
  const topLivePill = el('topLivePill');
  const btnLogout = el('btnLogout');
  const menuToggleBtn = el('menuToggleBtn');
  const mobileMenuPanel = el('mobileMenuPanel');

  function setStatus(msg, isError) {
    statusEl.textContent = msg;
    statusEl.classList.toggle('error', Boolean(isError));
  }

  function showAuthed(authed) {
    loginBox.classList.toggle('hidden', authed);
    homeBody.classList.toggle('hidden', !authed);
    topNav.classList.toggle('hidden', !authed);
    topLivePill.classList.toggle('hidden', !authed);
    btnLogout.classList.toggle('hidden', !authed);
    if (menuToggleBtn) menuToggleBtn.classList.toggle('hidden', !authed);
    statusEl.classList.toggle('hidden', authed);
    if (authed) {
      connectEvents();
      initPreviewReveals();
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
    if ((res.status === 401 || res.status === 403) && path !== '/api/web/me' && path !== '/api/admin/session') {
      showAuthed(false);
    }
    if (!res.ok) {
      throw new Error(data.message || ('HTTP ' + res.status));
    }
    return data;
  }

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return '—';
    const mb = bytes / (1024 * 1024);
    return mb >= 1 ? mb.toFixed(1) + ' МБ' : Math.round(bytes / 1024) + ' КБ';
  }

  async function loadOverview() {
    try {
      const data = await api('/api/web/overview');
      const inGame = data.in_game_online ?? 0;
      const rooms = data.active_rooms ?? 0;
      const total = data.total_online ?? 0;

      el('liveInGameCount').textContent = String(inGame);
      el('liveRoomsCount').textContent = String(rooms);
      el('liveTotalOnline').textContent = String(total);
      el('topOnlineCount').textContent = inGame + ' в игре';
      if (el('previewServerCount')) {
        el('previewServerCount').textContent = String(Math.max(1, inGame));
      }

      if (data.github_releases_url) {
        el('btnGithubReleases').href = data.github_releases_url;
      }
      if (data.latest_release) {
        const rel = data.latest_release;
        const verStr = 'v' + rel.version;
        const sizeStr = formatBytes(rel.size_bytes);
        el('relVersion').textContent = verStr;
        el('relSize').textContent = sizeStr;
        el('relNotes').textContent = rel.notes ? ('· ' + rel.notes) : '';
        if (el('footerReleaseMeta')) {
          el('footerReleaseMeta').textContent = verStr + ' · ' + sizeStr + ' · Windows 10/11';
        }
        if (rel.download_url) {
          el('btnDownloadExe').href = rel.download_url;
          if (el('btnDownloadExeBottom')) {
            el('btnDownloadExeBottom').href = rel.download_url;
          }
        }
      }
      setStatus('Подключено');
    } catch (e) {
      setStatus('Ошибка загрузки: ' + e.message, true);
    }
  }

  function scheduleOverviewRefresh() {
    if (refreshTimer) return;
    refreshTimer = setTimeout(() => {
      refreshTimer = null;
      loadOverview();
    }, 180);
  }

  function connectEvents() {
    if (eventSource || typeof EventSource === 'undefined') return;
    const es = new EventSource('/api/web/events');
    eventSource = es;
    es.addEventListener('web_update', (ev) => {
      try {
        const evt = JSON.parse(ev.data || '{}');
        if (evt.type === 'presence_changed' || evt.type === 'rooms_changed') {
          scheduleOverviewRefresh();
        }
      } catch (_) {}
    });
    es.onerror = () => {
      if (homeBody.classList.contains('hidden')) disconnectEvents();
    };
  }

  function disconnectEvents() {
    if (refreshTimer) {
      clearTimeout(refreshTimer);
      refreshTimer = null;
    }
    if (eventSource) {
      eventSource.close();
      eventSource = null;
    }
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
      await loadOverview();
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
    sessionStorage.removeItem('co_csrf');
    showAuthed(false);
    setStatus('Требуется вход');
  }

  /* ================= AUTHENTIC REAL OVERLAY PREVIEW ================= */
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
    const svg = mkSvg('svg', { viewBox: '0 0 28 28', width: sz, height: sz, class: 'badge-svg', 'aria-hidden': 'true' });
    if (badgeId === 'verified') {
      svg.appendChild(mkSvg('polygon', { points: '5.888,0 28,5.924 22.074,28 0,22.11', fill: '#0066FF' }));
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
      svg.appendChild(mkSvg('line', { x1: 7.5, y1: 20.5, x2: 19, y2: 9, stroke: '#FFFFFF', 'stroke-width': '3.2', 'stroke-linecap': 'round' }));
      svg.appendChild(mkSvg('line', { x1: 15, y1: 6, x2: 22, y2: 13, stroke: '#FFFFFF', 'stroke-width': '4', 'stroke-linecap': 'round' }));
    } else if (badgeId === 'bug_hunter') {
      svg.appendChild(mkSvg('circle', { cx: 14, cy: 14, r: 13, fill: '#F39C12' }));
      svg.appendChild(mkSvg('circle', { cx: 14, cy: 14, r: 6.5, fill: 'none', stroke: '#FFFFFF', 'stroke-width': '2.8' }));
    } else if (badgeId === 'globe') {
      svg.setAttribute('viewBox', '0 0 24 24');
      svg.appendChild(mkSvg('circle', { cx: 12, cy: 12, r: 9.5, fill: 'none', stroke: '#8E97A8', 'stroke-width': '1.9' }));
      svg.appendChild(mkSvg('ellipse', { cx: 12, cy: 12, rx: 4.3, ry: 9.5, fill: 'none', stroke: '#8E97A8', 'stroke-width': '1.6' }));
      svg.appendChild(mkSvg('line', { x1: 2.5, y1: 12, x2: 21.5, y2: 12, stroke: '#8E97A8', 'stroke-width': '1.6' }));
    }
    return svg;
  }

  const PREVIEW_MESSAGES = {
    general: [
      { badge: 'developer', nick: 'Tester1', color: '#58B4FF', verified: true, globe: false, kind: 'normal', text: 'Всем привет! Проверяю чат поверх игры' },
      { badge: 'alpha_tester', nick: 'Alex_RP', color: '#F472B6', verified: false, globe: false, kind: 'rp', text: '*достаёт ключи от Bayro и заводит двигатель*' },
      { badge: 'developer', nick: 'Vega', color: '#7C8DFF', verified: false, globe: false, kind: 'ooc', mentioned: true, text: '// @Tester1 всё ровно работает' },
      { badge: '', nick: 'kaip0v', color: '#39D8B0', verified: true, globe: true, kind: 'normal', text: 'сообщения с сайта помечаются серым глобусом' }
    ],
    dm: [
      { badge: 'alpha_tester', nick: 'Alex_RP', color: '#F472B6', verified: false, globe: false, kind: 'normal', text: '[PM от] заходи на сервер, мы у северного портала' }
    ]
  };

  let previewTab = 'general';
  let isPassive = false;
  let isSettings = false;
  let selectedPreviewBadge = 'developer';

  function appendTextWithMentions(parent, text) {
    const parts = String(text || '').split(/(@[A-Za-z0-9_]+)/g);
    for (const part of parts) {
      if (part.startsWith('@') && part.length > 1) {
        const pill = document.createElement('span');
        pill.className = 'real-mention-pill';
        pill.textContent = part;
        parent.appendChild(pill);
      } else if (part) {
        parent.appendChild(document.createTextNode(part));
      }
    }
  }

  function renderPreviewMessages() {
    const box = el('chatMessages');
    if (!box) return;
    while (box.firstChild) box.removeChild(box.firstChild);

    const list = PREVIEW_MESSAGES[previewTab] || [];
    for (const m of list) {
      const row = document.createElement('div');
      row.className = 'real-msg-line' + (m.mentioned ? ' is-mentioned' : '');

      const inline = document.createElement('div');
      inline.className = 'real-msg-inline';

      if (m.globe) {
        const gl = document.createElement('span');
        gl.className = 'real-badge-inline';
        gl.title = 'Отправлено с сайта';
        gl.appendChild(createBadgeSvg('globe', 13));
        inline.appendChild(gl);
      }

      if (m.badge) {
        const b = document.createElement('span');
        b.className = 'real-badge-inline';
        b.appendChild(createBadgeSvg(m.badge, 13));
        inline.appendChild(b);
      }

      const nick = document.createElement('span');
      nick.className = 'real-nick';
      nick.style.color = m.color || '#D6E7ED';
      nick.textContent = m.nick;
      inline.appendChild(nick);

      if (m.verified) {
        const v = document.createElement('span');
        v.className = 'real-verified-inline';
        v.appendChild(createBadgeSvg('verified', 13));
        inline.appendChild(v);
      }

      const colon = document.createElement('span');
      colon.className = 'real-colon';
      colon.style.color = m.color || '#D6E7ED';
      colon.textContent = ':';
      inline.appendChild(colon);

      const text = document.createElement('span');
      text.className = 'real-text' + (m.kind === 'rp' ? ' is-rp' : (m.kind === 'ooc' ? ' is-ooc' : ''));
      appendTextWithMentions(text, m.text);
      inline.appendChild(text);

      row.appendChild(inline);
      box.appendChild(row);
    }
    box.scrollTop = box.scrollHeight;
  }

  function renderPreviewSettingsProfile() {
    const line = el('previewSettingsProfileLine');
    if (line) {
      while (line.firstChild) line.removeChild(line.firstChild);
      if (selectedPreviewBadge) {
        const b = document.createElement('span');
        b.className = 'real-badge-inline';
        b.appendChild(createBadgeSvg(selectedPreviewBadge, 14));
        line.appendChild(b);
      }
      const n = document.createElement('span');
      n.style.color = '#39D8B0';
      n.textContent = 'kaip0v';
      line.appendChild(n);
      const v = document.createElement('span');
      v.className = 'real-verified-inline';
      v.appendChild(createBadgeSvg('verified', 14));
      line.appendChild(v);
    }

    const picker = el('previewBadgePicker');
    if (picker) {
      while (picker.firstChild) picker.removeChild(picker.firstChild);
      for (const bid of ['alpha_tester', 'developer', 'bug_hunter']) {
        const tile = document.createElement('button');
        tile.type = 'button';
        tile.className = 'real-badge-tile' + (selectedPreviewBadge === bid ? ' is-selected' : '');
        tile.appendChild(createBadgeSvg(bid, 16));
        tile.addEventListener('click', () => {
          selectedPreviewBadge = bid;
          renderPreviewSettingsProfile();
        });
        picker.appendChild(tile);
      }
    }
  }

  function setPreviewSettings(open) {
    isSettings = open;
    el('realChatView').classList.toggle('hidden', open);
    el('chatSettingsView').classList.toggle('hidden', !open);
    el('previewChatBtn').classList.toggle('is-active', !open);
    el('previewSettingsBtn').classList.toggle('is-active', open);
  }

  function setPreviewPassive(passive) {
    isPassive = passive;
    if (isPassive && isSettings) setPreviewSettings(false);
    el('realOverlayWrap').classList.toggle('is-passive', isPassive);
    el('modeToggleBtn').setAttribute('aria-pressed', isPassive ? 'true' : 'false');
    el('modeIndicatorBadge').textContent = isPassive ? 'Пассивный (клики в игру)' : 'Активный ввод (/)';
    el('modeToggleLabel').textContent = isPassive ? 'Вернуть активный ввод' : 'Проверить пассивный режим (клики в игру)';
  }

  document.querySelectorAll('.real-tab').forEach((tab) => {
    tab.addEventListener('click', () => {
      if (isSettings) setPreviewSettings(false);
      previewTab = tab.dataset.tab || 'general';
      document.querySelectorAll('.real-tab').forEach((t) => {
        const active = t.dataset.tab === previewTab;
        t.classList.toggle('is-active', active);
        t.setAttribute('aria-selected', active ? 'true' : 'false');
      });
      renderPreviewMessages();
    });
  });

  if (el('previewChatBtn')) el('previewChatBtn').addEventListener('click', () => setPreviewSettings(false));
  if (el('previewSettingsBtn')) el('previewSettingsBtn').addEventListener('click', () => {
    if (isPassive) setPreviewPassive(false);
    setPreviewSettings(!isSettings);
  });
  if (el('previewSettingsBackBtn')) el('previewSettingsBackBtn').addEventListener('click', () => setPreviewSettings(false));
  if (el('modeToggleBtn')) el('modeToggleBtn').addEventListener('click', () => setPreviewPassive(!isPassive));

  if (el('chatInput') && el('previewCounter')) {
    el('chatInput').addEventListener('input', () => {
      el('previewCounter').textContent = String(el('chatInput').value.length);
    });
  }

  if (el('chatForm') && el('chatInput')) {
    el('chatForm').addEventListener('submit', (e) => {
      e.preventDefault();
      const val = el('chatInput').value.trim();
      if (!val) return;
      let kind = 'normal';
      let body = val;
      if (val.startsWith('/me ')) {
        kind = 'rp';
        body = '*' + val.slice(4) + '*';
      } else if (val.startsWith('//') || val.startsWith('((')) {
        kind = 'ooc';
      }
      PREVIEW_MESSAGES[previewTab].push({
        badge: selectedPreviewBadge,
        nick: 'kaip0v',
        color: '#39D8B0',
        verified: true,
        globe: true,
        kind,
        text: body
      });
      el('chatInput').value = '';
      el('previewCounter').textContent = '0';
      renderPreviewMessages();
    });
  }

  /* ================= REVEALS & PARALLAX ================= */
  let revealsInited = false;
  function initPreviewReveals() {
    if (revealsInited) return;
    revealsInited = true;

    const prefersReduced = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    const stepCards = document.querySelectorAll('.reveal-step');
    const downloadOrb = el('downloadOrb');
    const previewFrame = el('previewFrame');
    const previewBgWrap = el('previewBgWrap');

    if (!prefersReduced && 'IntersectionObserver' in window) {
      const stepObserver = new IntersectionObserver((entries, obs) => {
        entries.forEach((entry) => {
          if (entry.isIntersecting) {
            stepCards.forEach((card, i) => {
              setTimeout(() => card.classList.add('is-visible'), i * 90);
            });
            obs.disconnect();
          }
        });
      }, { threshold: 0.2 });
      if (stepCards.length) stepObserver.observe(stepCards[0]);

      if (downloadOrb) {
        const orbObserver = new IntersectionObserver((entries, obs) => {
          entries.forEach((entry) => {
            if (entry.isIntersecting) {
              downloadOrb.classList.add('is-visible');
              obs.disconnect();
            }
          });
        }, { threshold: 0.2 });
        orbObserver.observe(downloadOrb);
      }
    } else {
      stepCards.forEach((c) => c.classList.add('is-visible'));
      if (downloadOrb) downloadOrb.classList.add('is-visible');
    }

    if (!prefersReduced && previewFrame && previewBgWrap) {
      let ticking = false;
      window.addEventListener('scroll', () => {
        if (!ticking) {
          window.requestAnimationFrame(() => {
            const rect = previewFrame.getBoundingClientRect();
            const vh = window.innerHeight || 800;
            if (rect.bottom > 0 && rect.top < vh) {
              const progress = (rect.top + rect.height * 0.5 - vh * 0.5) / vh;
              const shift = Math.max(-36, Math.min(36, progress * -42));
              previewBgWrap.style.transform = 'translate3d(0, ' + shift.toFixed(1) + 'px, 0)';
            }
            ticking = false;
          });
          ticking = true;
        }
      }, { passive: true });
    }
  }

  /* ================= MOBILE MENU & ADMIN AUTH ================= */
  if (menuToggleBtn && mobileMenuPanel) {
    menuToggleBtn.addEventListener('click', () => {
      const isHidden = mobileMenuPanel.classList.toggle('hidden');
      menuToggleBtn.setAttribute('aria-expanded', isHidden ? 'false' : 'true');
    });
    mobileMenuPanel.querySelectorAll('a').forEach((link) => {
      link.addEventListener('click', () => {
        mobileMenuPanel.classList.add('hidden');
        menuToggleBtn.setAttribute('aria-expanded', 'false');
      });
    });
  }

  async function init() {
    renderPreviewMessages();
    renderPreviewSettingsProfile();
    try {
      const me = await api('/api/web/me');
      if (me.authenticated || me.admin_preview) {
        if (me.csrf_token || me.admin_csrf_token) {
          csrfToken = me.csrf_token || me.admin_csrf_token;
          sessionStorage.setItem('co_csrf', csrfToken);
        }
        showAuthed(true);
        await loadOverview();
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

  btnLogout.addEventListener('click', logout);
  init();
})();
