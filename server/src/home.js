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
  let lastOverviewPayload = null;
  let detectedOs = 'windows';
  let activeDownloadTab = 'windows';
  let activeGuideTab = 'windows';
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
    setLaunchGuideTab(preferredTab);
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
        ? 'macOS 12+ (Universal) · Windows 10/11'
        : 'Windows 10/11 · macOS (Universal)';
    }
  }

  function setLaunchGuideTab(os) {
    activeGuideTab = os === 'macos' ? 'macos' : 'windows';
    const isMac = activeGuideTab === 'macos';
    if (el('guideTabWin')) {
      el('guideTabWin').classList.toggle('is-active', !isMac);
      el('guideTabWin').setAttribute('aria-selected', !isMac ? 'true' : 'false');
    }
    if (el('guideTabMac')) {
      el('guideTabMac').classList.toggle('is-active', isMac);
      el('guideTabMac').setAttribute('aria-selected', isMac ? 'true' : 'false');
    }
    if (el('guideBodyWin')) el('guideBodyWin').classList.toggle('hidden', isMac);
    if (el('guideBodyMac')) el('guideBodyMac').classList.toggle('hidden', !isMac);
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
        { kind: 'normal', globe: false, offline: false, text: '[ЛС] заходи на наш сервер, мы уже на месте' }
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
        { kind: 'normal', globe: false, offline: false, text: '[DM] hop onto our server, we are already here' }
      ]
    }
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
    const firstShown = (pool[0].custom_nick && pool[0].custom_nick.trim()) || pool[0].display_name || pool[0].username;
    if (el('previewDmTab')) el('previewDmTab').textContent = '@' + firstShown;
    if (el('chatTyping')) el('chatTyping').textContent = firstShown + CO.t(' печатает...', ' is typing...');

    const langScripts = PREVIEW_SCRIPTS[CO.getLang()] || PREVIEW_SCRIPTS.ru;
    const baseList = (langScripts[previewTab] || []).map((entry, idx) => ({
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

      appendPreviewIdentity(inline, m.profile, { globe: m.globe, offline: m.offline });

      const colon = document.createElement('span');
      colon.className = 'real-colon';
      if (!m.offline) {
        const shown = (m.profile.custom_nick && m.profile.custom_nick.trim())
          ? m.profile.custom_nick.trim()
          : (m.profile.display_name || m.profile.username || 'Player');
        colon.style.color = CO.nickEndColor(
          m.profile.role_color,
          m.profile.external_username || m.profile.username || shown
        );
      }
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
        el('dlMacSize').textContent = (macAsset && macAsset.size_bytes) ? formatBytes(macAsset.size_bytes) : 'Universal · .dmg';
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
    const previewFrame = el('previewFrame');
    const previewBgWrap = el('previewBgWrap');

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

  try {
    const qDl = new URLSearchParams(window.location.search).get('download');
    if (qDl === 'macos' || qDl === 'windows') {
      urlForcedDownloadTab = qDl;
    }
  } catch (_) {}

  detectedOs = detectClientOsSync();
  setDownloadOsTab(urlForcedDownloadTab || (detectedOs === 'macos' ? 'macos' : 'windows'), false);
  setLaunchGuideTab(detectedOs === 'macos' ? 'macos' : 'windows');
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
  if (el('guideTabWin')) el('guideTabWin').addEventListener('click', () => setLaunchGuideTab('windows'));
  if (el('guideTabMac')) el('guideTabMac').addEventListener('click', () => setLaunchGuideTab('macos'));
  wireCopyCommand('btnCopyGuideMacCmd');
  wireCopyCommand('btnCopyModalMacCmd');

  renderPreviewMessages();
  renderPreviewSettingsProfile();
  initPreviewReveals();
  CO.boot({
    onOverview: handleOverview,
    onLangChange: () => {
      renderPreviewMessages();
      renderPreviewSettingsProfile();
      setPreviewPassive(isPassive);
      updateDetectedOsBadges();
      if (lastOverviewPayload) handleOverview(lastOverviewPayload);
    }
  });
  updateDetectedOsBadges();
})();
