(() => {
  'use strict';

  const CO = window.CO;
  const el = CO.el;

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return '—';
    const mb = bytes / (1024 * 1024);
    return mb >= 1 ? mb.toFixed(1) + ' МБ' : Math.round(bytes / 1024) + ' КБ';
  }

  let previewProfiles = [];
  let previewTab = 'general';
  let isPassive = false;
  let isSettings = false;

  const FALLBACK_PROFILES = [
    { username: 'Nikita_V', display_name: 'Nikita', role_color: null, verified: false, active_badge: null },
    { username: 'Dasha_K', display_name: 'Dasha', role_color: null, verified: false, active_badge: null },
    { username: 'Egor_M', display_name: 'Egor', role_color: null, verified: false, active_badge: null },
    { username: 'Artem_S', display_name: 'Artem', role_color: null, verified: false, active_badge: null }
  ];

  const PREVIEW_SCRIPTS = {
    general: [
      { kind: 'normal', globe: false, offline: false, text: 'Всем привет! Кто сейчас пойдёт на центральную площадь?' },
      { kind: 'rp', globe: false, offline: false, text: '*осматривается по сторонам и убирает рацию*' },
      { kind: 'ooc', globe: false, offline: true, mentionedIdx: 0, text: '// я ненадолго отойду, скоро вернусь в игру' },
      { kind: 'normal', globe: true, offline: false, text: 'удобно отвечать с телефона прямо через сайт' }
    ],
    dm: [
      { kind: 'normal', globe: false, offline: false, text: '[ЛС] заходи на наш сервер, мы уже на месте' }
    ]
  };
  const userPreviewLines = [];

  function activePool() {
    const out = [];
    for (let i = 0; i < 4; i++) {
      out.push(previewProfiles[i] || FALLBACK_PROFILES[i]);
    }
    return out;
  }

  function appendTextWithMentions(parent, text) {
    const parts = String(text || '').split(/(@[A-Za-z0-9_А-Яа-яёЁ]+)/g);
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

  function appendPreviewIdentity(inline, p, opts) {
    const o = opts || {};
    if (o.globe) {
      const gl = document.createElement('span');
      gl.className = 'real-badge-inline';
      gl.setAttribute('data-tip', 'Отправлено с браузера');
      gl.appendChild(CO.createWebGlobeSvg(13));
      inline.appendChild(gl);
    }

    const customPrefix = p.custom_prefix && p.custom_prefix.trim();
    if (customPrefix) {
      const pref = document.createElement('span');
      pref.className = 'real-nick';
      pref.textContent = customPrefix + ' ';
      CO.applyNickColor(pref, p.custom_prefix_color || '#FFFFFF', customPrefix);
      inline.appendChild(pref);
    } else if (p.active_badge && p.active_badge !== 'verified') {
      const bWrap = document.createElement('span');
      bWrap.className = 'real-badge-inline';
      bWrap.setAttribute('data-tip', 'Значок: ' + (CO.BADGE_LABELS[p.active_badge] || p.active_badge));
      bWrap.appendChild(CO.createBadgeSvg(p.active_badge, 13));
      inline.appendChild(bWrap);
    }

    const shown = (p.custom_nick && p.custom_nick.trim())
      ? p.custom_nick.trim()
      : (p.display_name || p.username || 'Player');
    const nick = document.createElement('span');
    nick.className = 'real-nick';
    nick.textContent = shown;
    CO.applyNickColor(nick, p.role_color, p.external_username || p.username || shown);
    inline.appendChild(nick);

    const customSuffix = p.custom_suffix && p.custom_suffix.trim();
    if (customSuffix) {
      const suf = document.createElement('span');
      suf.className = 'real-nick';
      suf.textContent = ' ' + customSuffix;
      CO.applyNickColor(suf, p.custom_suffix_color || '#FFFFFF', customSuffix);
      inline.appendChild(suf);
    } else if (p.verified && !p.hide_verification) {
      const v = document.createElement('span');
      v.className = 'real-verified-inline';
      v.setAttribute('data-tip', CO.verifiedTooltipText(p));
      v.appendChild(CO.createBadgeSvg('verified', 13));
      inline.appendChild(v);
    }

    return nick;
  }

  function renderPreviewMessages() {
    const box = el('chatMessages');
    if (!box) return;
    while (box.firstChild) box.removeChild(box.firstChild);

    const pool = activePool();
    const firstShown = (pool[0].custom_nick && pool[0].custom_nick.trim()) || pool[0].display_name || pool[0].username;
    if (el('previewDmTab')) el('previewDmTab').textContent = '@' + firstShown;
    if (el('chatTyping')) el('chatTyping').textContent = firstShown + ' печатает...';

    const baseList = (PREVIEW_SCRIPTS[previewTab] || []).map((entry, idx) => ({
      profile: pool[idx % pool.length],
      kind: entry.kind,
      globe: entry.globe,
      offline: entry.offline,
      mentioned: entry.mentionedIdx !== undefined,
      text: entry.mentionedIdx !== undefined
        ? ('@' + firstShown + ' ' + entry.text.replace(/^\/\/\s*/, '// '))
        : entry.text
    }));
    const combined = previewTab === 'general' ? baseList.concat(userPreviewLines) : baseList;

    for (const m of combined) {
      const row = document.createElement('div');
      row.className = 'real-msg-line' + (m.mentioned ? ' is-mentioned' : '') + (m.offline ? ' is-offline' : '');

      const inline = document.createElement('div');
      inline.className = 'real-msg-inline';

      if (m.offline) {
        const off = document.createElement('span');
        off.className = 'real-offline-icon';
        off.appendChild(CO.createOfflineRingSvg(12));
        inline.appendChild(off);
      }

      const nickEl = appendPreviewIdentity(inline, m.profile, { globe: m.globe });

      const colon = document.createElement('span');
      colon.className = 'real-colon';
      colon.style.color = nickEl.style.color || '#d0d7e3';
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
    const pool = activePool();
    const p = pool[0];
    if (el('previewSettingsRobloxId')) {
      el('previewSettingsRobloxId').textContent = p.external_user_id ? ('Roblox ID: ' + p.external_user_id) : 'Профиль в игре';
    }
    const line = el('previewSettingsProfileLine');
    if (line) {
      while (line.firstChild) line.removeChild(line.firstChild);
      appendPreviewIdentity(line, p);
    }
  }

  function handleOverview(data) {
    const inGame = data.in_game_online ?? 0;
    const rooms = data.active_rooms ?? 0;
    const total = data.total_online ?? 0;

    if (el('liveInGameCount')) el('liveInGameCount').textContent = String(inGame);
    if (el('liveRoomsCount')) el('liveRoomsCount').textContent = String(rooms);
    if (el('liveTotalOnline')) el('liveTotalOnline').textContent = String(total);
    if (el('previewServerCount')) el('previewServerCount').textContent = String(Math.max(1, inGame));

    if (Array.isArray(data.preview_profiles) && data.preview_profiles.length > 0 && previewProfiles.length === 0) {
      previewProfiles = data.preview_profiles;
      renderPreviewMessages();
      renderPreviewSettingsProfile();
    }

    if (data.github_releases_url && el('btnGithubReleases')) {
      el('btnGithubReleases').href = data.github_releases_url;
    }
    if (data.latest_release) {
      const rel = data.latest_release;
      const verStr = 'v' + rel.version;
      const sizeStr = formatBytes(rel.size_bytes);
      if (el('relVersion')) el('relVersion').textContent = verStr;
      if (el('relSize')) el('relSize').textContent = sizeStr;
      if (el('footerReleaseMeta')) {
        el('footerReleaseMeta').textContent = verStr + ' · ' + sizeStr + ' · Windows 10/11';
      }
      if (rel.download_url) {
        if (el('btnDownloadExe')) el('btnDownloadExe').href = rel.download_url;
        if (el('btnDownloadExeBottom')) el('btnDownloadExeBottom').href = rel.download_url;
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
      const p = activePool()[0];
      userPreviewLines.push({
        profile: p,
        globe: true,
        offline: false,
        kind,
        text: body
      });
      el('chatInput').value = '';
      el('previewCounter').textContent = '0';
      if (previewTab !== 'general') {
        previewTab = 'general';
        document.querySelectorAll('.real-tab').forEach((t) => {
          const active = t.dataset.tab === 'general';
          t.classList.toggle('is-active', active);
          t.setAttribute('aria-selected', active ? 'true' : 'false');
        });
      }
      renderPreviewMessages();
    });
  }

  function initPreviewReveals() {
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
              const offset = ((rect.top + rect.height * 0.5) - vh * 0.5) * 0.04;
              const clamped = Math.max(-18, Math.min(18, offset));
              previewBgWrap.style.transform = 'translate3d(0,' + clamped.toFixed(1) + 'px,0)';
            }
            ticking = false;
          });
          ticking = true;
        }
      }, { passive: true });
    }
  }

  renderPreviewMessages();
  renderPreviewSettingsProfile();
  initPreviewReveals();
  CO.boot({
    onOverview: handleOverview
  });
})();
