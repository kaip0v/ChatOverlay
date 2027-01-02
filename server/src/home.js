(() => {
  'use strict';

  const CO = window.CO;
  const el = CO.el;

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return '—';
    const mb = bytes / (1024 * 1024);
    return mb >= 1 ? mb.toFixed(1) + ' ' + CO.t('МБ', 'MB') : Math.round(bytes / 1024) + ' ' + CO.t('КБ', 'KB');
  }

  let previewProfiles = [];
  let previewTab = 'general';
  let isPassive = false;
  let isSettings = false;
  let isCollapsed = false;
  let isCornerMenuOpen = false;
  let isDotsHovered = false;
  let lastOverviewPayload = null;
  let detectedOs = 'windows';
  let activeDownloadTab = 'windows';
  let urlForcedDownloadTab = null;

  function detectClientOsSync() {
    try {
      const uad = navigator.userAgentData;
      if (uad && typeof uad.platform === 'string') {
        const p = uad.platform.toLowerCase();
        if (p.includes('mac')) return 'macos';
        if (p.includes('win')) return 'windows';
        if (p.includes('android')) return 'mobile';
      }
    } catch (_) {}
    const ua = (navigator.userAgent || '').toLowerCase();
    const plat = (navigator.platform || '').toLowerCase();
    if (/android|iphone|ipad|ipod/.test(ua)) return 'mobile';
    if (plat.includes('mac') || ua.includes('macintosh') || ua.includes('mac os x')) return 'macos';
    if (plat.includes('win') || ua.includes('windows')) return 'windows';
    return 'windows';
  }

  async function refineClientOs() {
    detectedOs = detectClientOsSync();
    if (navigator.userAgentData && navigator.userAgentData.getHighEntropyValues) {
      try {
        const hints = await navigator.userAgentData.getHighEntropyValues(['platform']);
        const p = String(hints.platform || '').toLowerCase();
        if (p === 'macos') detectedOs = 'macos';
        else if (p === 'windows') detectedOs = 'windows';
        else if (p === 'android') detectedOs = 'mobile';
      } catch (_) {}
    }
    const preferredTab = detectedOs === 'macos' ? 'macos' : 'windows';
    if (!urlForcedDownloadTab) {
      setDownloadOsTab(preferredTab, false);
    }
    updateDetectedOsBadges();
  }

  function updateDetectedOsBadges() {
    const isWin = detectedOs === 'windows';
    const isMac = detectedOs === 'macos';
    if (el('dlDetectedWin')) el('dlDetectedWin').classList.toggle('hidden', !isWin);
    if (el('dlDetectedMac')) el('dlDetectedMac').classList.toggle('hidden', !isMac);

    const heroLbl = el('heroDownloadLabel');
    const bottomLbl = el('bottomDownloadLabel');
    const dlText = isMac
      ? CO.t('Скачать для macOS', 'Download for macOS')
      : (isWin
        ? CO.t('Скачать для Windows', 'Download for Windows')
        : CO.t('Скачать ChatOverlay', 'Download ChatOverlay'));
    if (heroLbl) heroLbl.textContent = dlText;
    if (bottomLbl) bottomLbl.textContent = dlText;

    const heroOs = el('heroOsSummary');
    if (heroOs) {
      heroOs.textContent = isMac
        ? 'macOS · Windows 10/11'
        : 'Windows 10/11 · macOS';
    }
  }

  function setDownloadOsTab(os, animate) {
    const nextTab = os === 'macos' ? 'macos' : 'windows';
    const changed = nextTab !== activeDownloadTab;
    activeDownloadTab = nextTab;
    const isMac = activeDownloadTab === 'macos';

    if (el('dlTabWindows')) {
      el('dlTabWindows').classList.toggle('is-active', !isMac);
      el('dlTabWindows').setAttribute('aria-selected', !isMac ? 'true' : 'false');
    }
    if (el('dlTabMacos')) {
      el('dlTabMacos').classList.toggle('is-active', isMac);
      el('dlTabMacos').setAttribute('aria-selected', isMac ? 'true' : 'false');
    }

    const stage = el('dlPanelStage');
    const winPanel = el('dlPanelWindows');
    const macPanel = el('dlPanelMacos');
    if (!winPanel || !macPanel) return;

    const showPanel = isMac ? macPanel : winPanel;
    const hidePanel = isMac ? winPanel : macPanel;

    if (!stage || !animate || !changed) {
      if (stage) stage.style.height = '';
      showPanel.classList.remove('is-hidden');
      showPanel.classList.add('is-visible');
      showPanel.removeAttribute('aria-hidden');
      hidePanel.classList.remove('is-visible');
      hidePanel.classList.add('is-hidden');
      hidePanel.setAttribute('aria-hidden', 'true');
      return;
    }

    const startH = stage.getBoundingClientRect().height || hidePanel.offsetHeight;
    stage.style.height = startH.toFixed(1) + 'px';

    hidePanel.classList.remove('is-visible');
    hidePanel.classList.add('is-hidden');
    hidePanel.setAttribute('aria-hidden', 'true');

    showPanel.classList.remove('is-hidden');
    showPanel.classList.add('is-visible');
    showPanel.removeAttribute('aria-hidden');

    const targetH = showPanel.offsetHeight;
    void stage.offsetHeight;
    window.requestAnimationFrame(() => {
      stage.style.height = targetH.toFixed(1) + 'px';
    });

    const onEnd = (ev) => {
      if (ev.target !== stage || ev.propertyName !== 'height') return;
      stage.removeEventListener('transitionend', onEnd);
      stage.style.height = '';
    };
    stage.addEventListener('transitionend', onEnd);
    setTimeout(() => {
      stage.removeEventListener('transitionend', onEnd);
      stage.style.height = '';
    }, 340);
  }

  function openDownloadModal(osOverride) {
    const targetOs = osOverride || (detectedOs === 'macos' ? 'macos' : 'windows');
    setDownloadOsTab(targetOs, false);
    const backdrop = el('downloadModalBackdrop');
    if (backdrop) {
      backdrop.classList.remove('hidden');
      document.body.style.overflow = 'hidden';
      const closeBtn = el('btnCloseDownloadModal');
      if (closeBtn) closeBtn.focus();
    }
  }

  function closeDownloadModal() {
    const backdrop = el('downloadModalBackdrop');
    if (backdrop && !backdrop.classList.contains('hidden')) {
      backdrop.classList.add('hidden');
      document.body.style.overflow = '';
    }
  }

  function wireCopyCommand(btnId) {
    const btn = el(btnId);
    if (!btn) return;
    btn.addEventListener('click', async () => {
      const cmd = 'xattr -cr /Applications/ChatOverlay.app';
      try {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          await navigator.clipboard.writeText(cmd);
        }
      } catch (_) {}
      const orig = CO.t('Копировать', 'Copy');
      btn.textContent = CO.t('Скопировано!', 'Copied!');
      setTimeout(() => {
        btn.textContent = orig;
      }, 1600);
    });
  }

  const FALLBACK_PROFILES = [
    { username: 'Nikita_V', display_name: 'Nikita', role_color: null, verified: false, active_badge: null },
    { username: 'Dasha_K', display_name: 'Dasha', role_color: null, verified: false, active_badge: null },
    { username: 'Egor_M', display_name: 'Egor', role_color: null, verified: false, active_badge: null },
    { username: 'Artem_S', display_name: 'Artem', role_color: null, verified: false, active_badge: null }
  ];

  const PREVIEW_SCRIPTS = {
    ru: {
      general: [
        { kind: 'normal', globe: false, offline: false, text: 'Всем привет! Кто сейчас пойдёт на центральную площадь?' },
        { kind: 'rp', globe: false, offline: false, text: '*осматривается по сторонам и убирает рацию*' },
        { kind: 'ooc', globe: false, offline: true, mentionedIdx: 0, text: '// я ненадолго отойду, скоро вернусь в игру' },
        { kind: 'normal', globe: true, offline: false, text: 'удобно отвечать с телефона прямо через сайт' }
      ],
      dm: [
        { kind: 'normal', globe: false, offline: false, profileIdx: 1, dmDir: 'from', text: 'заходи на наш сервер, мы уже на месте' }
      ]
    },
    en: {
      general: [
        { kind: 'normal', globe: false, offline: false, text: 'Hey everyone! Who is heading to the central square?' },
        { kind: 'rp', globe: false, offline: false, text: '*looks around and holsters the radio*' },
        { kind: 'ooc', globe: false, offline: true, mentionedIdx: 0, text: '// brb for a few mins, coming right back' },
        { kind: 'normal', globe: true, offline: false, text: 'super handy to reply from mobile right on the site' }
      ],
      dm: [
        { kind: 'normal', globe: false, offline: false, profileIdx: 1, dmDir: 'from', text: 'hop onto our server, we are already here' }
      ]
    }
  };
  const userPreviewLines = [];
  const userDmLines = [];

  function profileShownName(p) {
    if (!p) return 'Player';
    return (p.custom_nick && p.custom_nick.trim())
      ? p.custom_nick.trim()
      : (p.display_name || p.username || 'Player');
  }

  function activePool() {
    const out = [];
    for (let i = 0; i < 4; i++) {
      out.push(previewProfiles[i] || FALLBACK_PROFILES[i]);
    }
    return out;
  }

  function appendTextWithMentions(parent, text, pool) {
    const str = String(text || '');
    const candidates = [];
    for (const u of (pool || [])) {
      for (const raw of [u.custom_nick, u.display_name, u.external_username, u.username]) {
        const s = raw && String(raw).trim();
        if (s && candidates.indexOf(s) === -1) candidates.push(s);
      }
    }
    candidates.sort((a, b) => b.length - a.length);

    let i = 0;
    let buf = '';
    while (i < str.length) {
      if (str[i] === '@') {
        const rest = str.slice(i + 1);
        const lowerRest = rest.toLowerCase();
        let matched = '';
        for (const c of candidates) {
          if (lowerRest.startsWith(c.toLowerCase())) {
            const nextCh = rest.slice(c.length, c.length + 1);
            if (!nextCh || !/[A-Za-z0-9_А-Яа-яёЁ]/.test(nextCh)) {
              matched = rest.slice(0, c.length);
              break;
            }
          }
        }
        if (!matched) {
          const m = rest.match(/^[A-Za-z0-9_А-Яа-яёЁ]+/);
          if (m) matched = m[0];
        }
        if (matched) {
          if (buf) {
            parent.appendChild(document.createTextNode(buf));
            buf = '';
          }
          const pill = document.createElement('span');
          pill.className = 'real-mention-pill';
          pill.textContent = '@' + matched;
          parent.appendChild(pill);
          i += 1 + matched.length;
          continue;
        }
      }
      buf += str[i];
      i += 1;
    }
    if (buf) parent.appendChild(document.createTextNode(buf));
  }

  function appendPreviewIdentity(inline, p, opts) {
    const o = opts || {};
    return CO.renderIdentityInline(inline, p, {
      iconSize: 13,
      showGlobe: Boolean(o.globe),
      showOffline: Boolean(o.offline)
    });
  }

  function renderPreviewMessages() {
    const box = el('chatMessages');
    if (!box) return;
    while (box.firstChild) box.removeChild(box.firstChild);

    const pool = activePool();
    const firstShown = profileShownName(pool[0]);
    const dmPeerShown = profileShownName(pool[1]);
    const typerA = profileShownName(pool[1]);
    const typerB = profileShownName(pool[2]);
    const dmMenuName = el('previewDmName');
    if (dmMenuName) {
      while (dmMenuName.firstChild) dmMenuName.removeChild(dmMenuName.firstChild);
      appendPreviewIdentity(dmMenuName, pool[1]);
    }
    if (el('chatTyping')) {
      el('chatTyping').textContent = previewTab === 'dm'
        ? dmPeerShown + CO.t(' печатает...', ' is typing...')
        : typerA + ', ' + typerB + CO.t(' печатают...', ' are typing...');
    }
    updateCornerPill();

    const langScripts = PREVIEW_SCRIPTS[CO.getLang()] || PREVIEW_SCRIPTS.ru;
    const baseList = (langScripts[previewTab] || []).map((entry, idx) => ({
      profile: pool[(entry.profileIdx !== undefined ? entry.profileIdx : idx) % pool.length],
      kind: entry.kind,
      globe: entry.globe,
      offline: entry.offline,
      dmDir: entry.dmDir || null,
      mentioned: entry.mentionedIdx !== undefined,
      text: entry.mentionedIdx !== undefined
        ? ('@' + firstShown + ' ' + entry.text.replace(/^\/\/\s*/, '// '))
        : entry.text
    }));
    const combined = previewTab === 'general'
      ? baseList.concat(userPreviewLines)
      : (previewTab === 'dm' ? baseList.concat(userDmLines) : baseList);

    for (const m of combined) {
      const row = document.createElement('div');
      row.className = 'real-msg-line' + (m.mentioned ? ' is-mentioned' : '') + (m.offline ? ' is-offline' : '');

      const inline = document.createElement('div');
      inline.className = 'real-msg-inline';

      if (previewTab === 'dm' && m.dmDir) {
        const dmTag = document.createElement('span');
        dmTag.className = 'real-dm-tag';
        dmTag.textContent = m.dmDir === 'to' ? '[PM к] ' : '[PM от] ';
        inline.appendChild(dmTag);
      }

      appendPreviewIdentity(inline, m.profile, { globe: m.globe, offline: m.offline });

      const colon = document.createElement('span');
      colon.className = 'real-colon';
      if (!m.offline) {
        const shown = profileShownName(m.profile);
        colon.style.color = CO.nickEndColor(
          m.profile.role_color,
          m.profile.external_username || m.profile.username || shown
        );
      }
      colon.textContent = ':';
      inline.appendChild(colon);

      const text = document.createElement('span');
      text.className = 'real-text' + (m.kind === 'rp' ? ' is-rp' : (m.kind === 'ooc' ? ' is-ooc' : ''));
      appendTextWithMentions(text, m.text, pool);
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
      el('previewSettingsRobloxId').textContent = p.external_user_id ? ('Roblox ID: ' + p.external_user_id) : CO.t('Профиль в игре', 'In-game profile');
    }
    const line = el('previewSettingsProfileLine');
    if (line) {
      while (line.firstChild) line.removeChild(line.firstChild);
      appendPreviewIdentity(line, p);
    }
  }

  function handleOverview(data) {
    lastOverviewPayload = data;
    const inGame = data.in_game_online ?? 0;
    const rooms = data.active_rooms ?? 0;
    const total = data.total_online ?? 0;

    if (el('liveInGameCount')) el('liveInGameCount').textContent = String(inGame);
    if (el('liveRoomsCount')) el('liveRoomsCount').textContent = String(rooms);
    if (el('liveTotalOnline')) el('liveTotalOnline').textContent = String(total);
    if (el('previewServerCount')) el('previewServerCount').textContent = String(Math.max(1, inGame));
    if (el('previewMenuOnlineBadge')) {
      el('previewMenuOnlineBadge').textContent = Math.max(1, inGame) + ' ' + CO.t('онл.', 'onl.');
    }

    if (Array.isArray(data.preview_profiles) && data.preview_profiles.length > 0 && previewProfiles.length === 0) {
      previewProfiles = data.preview_profiles;
      renderPreviewMessages();
      renderPreviewSettingsProfile();
    }

    if (data.latest_release) {
      const rel = data.latest_release;
      const verStr = 'v' + rel.version;
      const sizeStr = formatBytes(rel.size_bytes);
      const platforms = rel.platforms || {};
      const winAsset = platforms['windows-x64'];
      const macAsset = platforms['macos-universal'];
      const macTgzAsset = platforms['macos-universal-targz'];

      if (el('relVersion')) el('relVersion').textContent = verStr;
      if (el('relSize')) el('relSize').textContent = sizeStr;
      if (el('dlModalVersion')) el('dlModalVersion').textContent = verStr;
      if (el('dlWinSize')) el('dlWinSize').textContent = sizeStr;
      if (el('dlMacSize')) {
        el('dlMacSize').textContent = (macAsset && macAsset.size_bytes) ? formatBytes(macAsset.size_bytes) : '.dmg';
      }
      if (el('footerReleaseMeta')) {
        el('footerReleaseMeta').textContent = verStr + ' · ' + sizeStr + ' · Windows 10/11 & macOS';
      }

      const winHref = (winAsset && winAsset.download_url) || rel.download_url || '/releases/ChatOverlay.exe';
      const macHref = (macAsset && macAsset.download_url) || '/releases/ChatOverlay-macos-universal.dmg';
      const macTgzHref = (macTgzAsset && macTgzAsset.download_url) || '/releases/ChatOverlay-macos-universal.app.tar.gz';
      const winMirror = (winAsset && winAsset.mirror_url) || rel.mirror_url || data.github_releases_url || 'https://github.com/kaip0v/ChatOverlay/releases/latest';

      if (el('dlWinPrimaryBtn')) el('dlWinPrimaryBtn').href = winHref;
      if (el('dlWinMirrorBtn')) el('dlWinMirrorBtn').href = winMirror;
      if (el('dlMacPrimaryBtn')) el('dlMacPrimaryBtn').href = macHref;
      if (el('dlMacArchiveBtn')) el('dlMacArchiveBtn').href = macTgzHref;
      if (el('dlFooterGithub') && data.github_releases_url) el('dlFooterGithub').href = data.github_releases_url;

      const primaryHref = detectedOs === 'macos' ? macHref : winHref;
      if (el('btnDownloadExe')) el('btnDownloadExe').href = primaryHref;
      if (el('btnDownloadExeBottom')) el('btnDownloadExeBottom').href = primaryHref;
    }
  }

  function updateCornerPill() {
    const pill = el('previewCornerPill');
    if (!pill) return;
    while (pill.firstChild) pill.removeChild(pill.firstChild);
    if (isDotsHovered) {
      pill.classList.remove('hidden');
      pill.textContent = CO.t('Чаты и настройки', 'Chats & settings');
      return;
    }
    if (previewTab === 'dm') {
      const pool = activePool();
      const dot = document.createElement('span');
      dot.className = 'real-corner-pill-dot';
      const lbl = document.createElement('span');
      lbl.className = 'real-corner-pill-nick';
      CO.renderIdentityInline(lbl, pool[1], { iconSize: 11 });
      pill.appendChild(dot);
      pill.appendChild(lbl);
      pill.classList.remove('hidden');
      return;
    }
    pill.classList.add('hidden');
  }

  function updateCornerMenuI18n() {
    if (el('previewMenuSettingsLabel')) el('previewMenuSettingsLabel').textContent = CO.t('Настройки', 'Settings');
    if (el('previewMenuServerLbl')) el('previewMenuServerLbl').textContent = CO.t('СЕРВЕР', 'SERVER');
    if (el('previewMenuDmLbl')) el('previewMenuDmLbl').textContent = CO.t('ЛИЧНЫЕ (1)', 'DIRECT MESSAGES (1)');
    const onlineCnt = lastOverviewPayload ? Math.max(1, lastOverviewPayload.in_game_online ?? 14) : 14;
    if (el('previewMenuOnlineBadge')) el('previewMenuOnlineBadge').textContent = onlineCnt + ' ' + CO.t('онл.', 'onl.');
    const toggleLbl = isCollapsed
      ? CO.t('Открыть чат', 'Open chat')
      : CO.t('Закрыть чат', 'Close chat');
    if (el('previewToggleTip')) el('previewToggleTip').textContent = toggleLbl;
    if (el('previewToggleBtn')) el('previewToggleBtn').setAttribute('aria-label', toggleLbl);
    if (el('previewCornerBtn')) el('previewCornerBtn').setAttribute('aria-label', CO.t('Чаты и настройки', 'Chats & settings'));
    updateCornerPill();
  }

  function setCornerMenuOpen(open) {
    isCornerMenuOpen = open;
    if (el('previewCornerMenu')) el('previewCornerMenu').classList.toggle('hidden', !open);
    if (el('previewCornerBtn')) {
      el('previewCornerBtn').classList.toggle('is-open', open);
      el('previewCornerBtn').setAttribute('aria-expanded', open ? 'true' : 'false');
    }
    updateCornerPill();
  }

  function setPreviewCollapsed(collapsed) {
    isCollapsed = collapsed;
    if (collapsed) {
      setCornerMenuOpen(false);
      if (isSettings) setPreviewSettings(false);
    }
    if (el('realOverlayWrap')) el('realOverlayWrap').classList.toggle('is-collapsed', collapsed);
    if (el('previewToggleBtn')) {
      el('previewToggleBtn').classList.toggle('is-open', !collapsed);
      el('previewToggleBtn').setAttribute('aria-expanded', collapsed ? 'false' : 'true');
    }
    updateCornerMenuI18n();
  }

  function setPreviewSettings(open) {
    isSettings = open;
    if (open) setCornerMenuOpen(false);
    if (open && isCollapsed) setPreviewCollapsed(false);
    el('realChatView').classList.toggle('hidden', open);
    el('chatSettingsView').classList.toggle('hidden', !open);
  }

  function setPreviewPassive(passive) {
    isPassive = passive;
    if (isPassive) {
      setCornerMenuOpen(false);
      if (isSettings) setPreviewSettings(false);
    }
    el('realOverlayWrap').classList.toggle('is-passive', isPassive);
    el('modeToggleBtn').setAttribute('aria-pressed', isPassive ? 'true' : 'false');
    el('modeIndicatorBadge').textContent = isPassive
      ? CO.t('Пассивный (клики в игру)', 'Passive (clicks pass through)')
      : CO.t('Активный ввод (/)', 'Active input (/)');
    el('modeToggleLabel').textContent = isPassive
      ? CO.t('Вернуть активный ввод', 'Restore active input')
      : CO.t('Проверить пассивный режим (клики в игру)', 'Test passive mode (click-through)');
  }

  document.querySelectorAll('.real-tab').forEach((tab) => {
    tab.addEventListener('click', () => {
      if (isSettings) setPreviewSettings(false);
      previewTab = tab.dataset.tab || 'general';
      document.querySelectorAll('.real-tab').forEach((t) => {
        const active = t.dataset.tab === previewTab;
        t.classList.toggle('is-active', active);
        t.setAttribute('aria-checked', active ? 'true' : 'false');
      });
      setCornerMenuOpen(false);
      renderPreviewMessages();
    });
  });

  if (el('previewToggleBtn')) {
    el('previewToggleBtn').addEventListener('click', (e) => {
      e.stopPropagation();
      setPreviewCollapsed(!isCollapsed);
    });
  }
  if (el('previewCornerBtn')) {
    el('previewCornerBtn').addEventListener('mouseenter', () => {
      isDotsHovered = true;
      updateCornerPill();
    });
    el('previewCornerBtn').addEventListener('mouseleave', () => {
      isDotsHovered = false;
      updateCornerPill();
    });
    el('previewCornerBtn').addEventListener('click', (e) => {
      e.stopPropagation();
      if (isPassive) setPreviewPassive(false);
      setCornerMenuOpen(!isCornerMenuOpen);
    });
  }
  if (el('previewCornerPill')) {
    el('previewCornerPill').addEventListener('click', (e) => {
      e.stopPropagation();
      if (previewTab === 'dm') {
        setCornerMenuOpen(!isCornerMenuOpen);
      }
    });
  }
  if (el('previewSettingsBtn')) el('previewSettingsBtn').addEventListener('click', (e) => {
    e.stopPropagation();
    if (isPassive) setPreviewPassive(false);
    setPreviewSettings(!isSettings);
  });
  if (el('previewSettingsBackBtn')) el('previewSettingsBackBtn').addEventListener('click', () => setPreviewSettings(false));
  if (el('modeToggleBtn')) el('modeToggleBtn').addEventListener('click', () => setPreviewPassive(!isPassive));

  if (el('chatInput') && el('previewCounter')) {
    el('chatInput').addEventListener('input', () => {
      const len = el('chatInput').value.length;
      const counter = el('previewCounter');
      counter.textContent = String(len);
      counter.classList.toggle('is-empty', len === 0);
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
      const msgObj = {
        profile: p,
        globe: false,
        offline: false,
        dmDir: previewTab === 'dm' ? 'to' : null,
        kind,
        text: body
      };
      if (previewTab === 'dm') {
        userDmLines.push(msgObj);
      } else {
        userPreviewLines.push(msgObj);
      }
      el('chatInput').value = '';
      el('previewCounter').textContent = '0';
      el('previewCounter').classList.add('is-empty');
      renderPreviewMessages();
    });
  }

  function syncPreviewStageScale() {
    const inner = el('previewStageInner');
    const stage = el('previewStage2k');
    if (!inner || !stage) return;
    const w = inner.clientWidth || 1192;
    const isNarrow = window.innerWidth <= 640;
    const zoom = isNarrow ? 1.65 : 1.0;
    const scale = (w / 1280) * zoom;
    stage.style.setProperty('--stage-scale', scale.toFixed(6));
  }

  function initPreviewReveals() {
    const inner = el('previewStageInner');
    const frame = el('previewFrame');
    syncPreviewStageScale();
    if (inner && typeof ResizeObserver !== 'undefined') {
      const ro = new ResizeObserver(syncPreviewStageScale);
      ro.observe(inner);
    }
    window.addEventListener('resize', syncPreviewStageScale, { passive: true });

    let pointerInsidePreview = false;
    if (frame) {
      frame.addEventListener('mouseenter', () => { pointerInsidePreview = true; });
      frame.addEventListener('mouseleave', () => { pointerInsidePreview = false; });
    }
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') {
        if (isCornerMenuOpen) setCornerMenuOpen(false);
        if (isSettings) setPreviewSettings(false);
        return;
      }
      if (
        e.key === '/' &&
        pointerInsidePreview &&
        document.activeElement &&
        document.activeElement.tagName !== 'INPUT' &&
        document.activeElement.tagName !== 'TEXTAREA'
      ) {
        e.preventDefault();
        if (isCollapsed) setPreviewCollapsed(false);
        if (isPassive) setPreviewPassive(false);
        if (isSettings) setPreviewSettings(false);
        if (el('chatInput')) el('chatInput').focus();
      }
    });

    document.addEventListener('click', (e) => {
      if (
        isCornerMenuOpen &&
        el('previewCornerMenu') &&
        !el('previewCornerMenu').contains(e.target) &&
        el('previewCornerBtn') &&
        !el('previewCornerBtn').contains(e.target)
      ) {
        setCornerMenuOpen(false);
      }
    });

    if (inner) {
      inner.addEventListener('click', (e) => {
        if (!isPassive) return;
        const ripple = el('previewClickRipple');
        if (!ripple) return;
        const rect = inner.getBoundingClientRect();
        ripple.style.left = (e.clientX - rect.left) + 'px';
        ripple.style.top = (e.clientY - rect.top) + 'px';
        ripple.classList.remove('is-popping');
        void ripple.offsetWidth;
        ripple.classList.add('is-popping');
      });
    }
  }

  try {
    const qDl = new URLSearchParams(window.location.search).get('download');
    if (qDl === 'macos' || qDl === 'windows') {
      urlForcedDownloadTab = qDl;
    }
  } catch (_) {}

  detectedOs = detectClientOsSync();
  setDownloadOsTab(urlForcedDownloadTab || (detectedOs === 'macos' ? 'macos' : 'windows'), false);
  refineClientOs();

  if (urlForcedDownloadTab) {
    openDownloadModal(urlForcedDownloadTab);
  }

  if (el('btnDownloadExe')) {
    el('btnDownloadExe').addEventListener('click', (e) => {
      e.preventDefault();
      openDownloadModal();
    });
  }
  if (el('btnDownloadExeBottom')) {
    el('btnDownloadExeBottom').addEventListener('click', (e) => {
      e.preventDefault();
      openDownloadModal();
    });
  }
  if (el('btnCloseDownloadModal')) {
    el('btnCloseDownloadModal').addEventListener('click', closeDownloadModal);
  }
  if (el('downloadModalBackdrop')) {
    el('downloadModalBackdrop').addEventListener('click', (e) => {
      if (e.target === el('downloadModalBackdrop')) closeDownloadModal();
    });
  }
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') closeDownloadModal();
  });
  if (el('dlTabWindows')) el('dlTabWindows').addEventListener('click', () => setDownloadOsTab('windows', true));
  if (el('dlTabMacos')) el('dlTabMacos').addEventListener('click', () => setDownloadOsTab('macos', true));
  wireCopyCommand('btnCopyModalMacCmd');

  renderPreviewMessages();
  renderPreviewSettingsProfile();
  updateCornerMenuI18n();
  initPreviewReveals();
  CO.boot({
    onOverview: handleOverview,
    onLangChange: () => {
      renderPreviewMessages();
      renderPreviewSettingsProfile();
      updateCornerMenuI18n();
      setPreviewPassive(isPassive);
      updateDetectedOsBadges();
      if (lastOverviewPayload) handleOverview(lastOverviewPayload);
    }
  });
  updateDetectedOsBadges();
})();
