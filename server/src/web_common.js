(() => {
  'use strict';

  const BADGE_LABELS = {
    verified: { ru: 'Верифицированный игрок', en: 'Verified player' },
    tolyan: { ru: 'помощник толян', en: 'помощник толян' }
  };

  function detectBrowserLang() {
    try {
      const langs = (navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language || 'ru']);
      for (const l of langs) {
        const s = String(l || '').toLowerCase();
        if (s.startsWith('ru') || s.startsWith('uk') || s.startsWith('be') || s.startsWith('kk')) {
          return 'ru';
        }
        if (s.startsWith('en')) {
          return 'en';
        }
      }
    } catch (_) {}
    return 'ru';
  }

  let currentLang = (() => {
    try {
      const saved = localStorage.getItem('co_lang');
      if (saved === 'ru' || saved === 'en') return saved;
    } catch (_) {}
    return detectBrowserLang();
  })();

  function getLang() {
    return currentLang;
  }

  function t(ru, en) {
    return currentLang === 'en' ? en : ru;
  }

  function badgeLabel(badgeId) {
    const entry = BADGE_LABELS[badgeId];
    if (!entry) return badgeId;
    return currentLang === 'en' ? entry.en : entry.ru;
  }

  const EN_DICT = {
    'nav.home': 'Home',
    'nav.privacy': 'Privacy',
    'nav.sessions': 'Sessions & Chat',
    'nav.cabinet': 'Cabinet',
    'nav.logout': 'Log out',
    'nav.menu': 'Menu',
    'nav.live_title': 'In-game / total online clients',
    'footer.sub': 'Cross-platform chat overlay over Roblox',
    'footer.rules': 'Service Rules',
    'footer.policy': 'Data Policy',
    'footer.status': 'service online',
    'footer.closing_html': 'Runs in background <span class="footer-dot" aria-hidden="true">·</span> No installer <span class="footer-dot" aria-hidden="true">·</span> Windows 10/11 & macOS',

    'home.doc_title': 'ChatOverlay — Portable Gaming Chat Overlay for Windows & macOS',
    'home.subtitle': 'Portable chat overlay over Roblox for Windows and macOS — chat with players on your server while mouse clicks pass freely through empty areas straight into the game.',
    'home.dl': 'Download ChatOverlay.exe',
    'home.dl_auto': 'Download ChatOverlay',
    'home.github_star': '⭐ Star on GitHub',
    'home.no_installer': 'No installer or WebView2',
    'home.preview_hint': 'Live overlay preview · try typing, /me or ⚙',
    'home.tab_general': 'General',
    'home.input_ph': 'Message chat... (/me, // OOC, @nick)',
    'home.mode_active': 'Active input (/)',
    'home.mode_to_passive': 'Test passive mode (click-through)',
    'home.settings_title': 'ChatOverlay Settings',
    'home.on_server': 'On server:',
    'home.profile_card': 'Chat profile',
    'home.profile_hint': 'One-click website cabinet linking',
    'home.behavior_card': 'Behavior & Appearance',
    'home.b1': '✓ Roleplay actions (*text*, /me, /b)',
    'home.b2': '✓ Open input with / or clicking the input bar',
    'home.b3': '✓ Transparency and click-through over the game',
    'home.text_size': 'Text size:',
    'home.telem_label': 'Online right now',
    'home.telem_unit': 'in game',
    'home.telem_rooms': 'Active servers',
    'home.telem_clients': 'Connected clients',
    'home.telem_open': 'Open sessions & web chat',
    'home.steps_heading': 'Get started in 3 steps',
    'home.step1_t': 'Single portable file',
    'home.step1_d': 'Works without an installer or WebView2 — download the build for Windows or macOS and run it right away.',
    'home.step2_t': 'Zero game tampering',
    'home.step2_d': 'Never reads game memory or injects DLLs, and automatically connects you to the chat of your current server.',
    'home.step3_t': 'Click-through overlay',
    'home.step3_html': 'When you are not typing, the backdrop fades out and clicks pass straight through into the game. Press <code>/</code> or click the input bar to chat.',
    'home.guide_title': 'First launch guide',
    'home.smartscreen_html': '<strong>Windows SmartScreen</strong> may show a warning on first launch — this is normal for apps without a paid Microsoft certificate. <span class="smartscreen-action">Click “More info” → “Run anyway”</span> or inspect the source on <a href="https://github.com/kaip0v/ChatOverlay" class="inline-link" target="_blank" rel="noopener noreferrer">GitHub</a>.',
    'home.mac_step1_html': 'Open the <code>.dmg</code> and drag <strong>ChatOverlay.app</strong> into the <strong>Applications</strong> folder.',
    'home.mac_step2_html': 'On first launch, press <strong>Control + Click (Right-click) → Open</strong>. If macOS warns the app is damaged or unverified, run in Terminal:',
    'home.mac_step3_html': 'To display over the game, enable ChatOverlay in <strong>System Settings → Privacy & Security → Accessibility</strong> and <strong>Input Monitoring</strong> (for the <code>/</code> hotkey). If Roblox is in native macOS fullscreen (separate Space), switch it to windowed / borderless mode.',
    'home.modal_title': 'Download ChatOverlay',
    'home.modal_sub': 'Choose your operating system or grab the ready-to-run build',
    'home.your_os': 'Your OS',
    'home.win_spec': 'Windows 10 / 11 · Portable, no installer',
    'home.dl_win_btn': 'Download ChatOverlay.exe',
    'home.dl_mirror': 'GitHub Mirror',
    'home.win_guide_title': 'Launch tip',
    'home.win_guide_html': 'If <strong>Windows SmartScreen</strong> shows a warning on first launch — click <strong>“More info” → “Run anyway”</strong>. To display over Roblox, use Windowed or Borderless Fullscreen mode.',
    'home.mac_spec': 'macOS · Ready-to-run app',
    'home.dl_mac_btn': 'Download ChatOverlay (.dmg)',
    'home.dl_mac_tgz': '.app.tar.gz archive',
    'home.mac_guide_title': 'How to run on macOS (3 steps)',
    'home.mobile_hint': 'On mobile?',
    'home.mobile_web': 'Open web chat',
    'home.all_releases': 'All releases on GitHub',
    'home.priv_heading': 'Privacy & Security',
    'home.priv_p1': 'We never ask for Roblox passwords or session cookies, and never modify the game client.',
    'home.priv_p2': 'To prevent spam, enforce bans, and restore chat history, only your game profile and salted technical hashes are stored; messages are automatically deleted after 7 days.',
    'home.priv_p3': 'Updates are cryptographically signed. No ads or third-party trackers on the website.',
    'home.cta_heading': 'Ready to try it?',

    'legal.doc_title': 'Privacy & Service Rules — ChatOverlay',
    'legal.title': 'Privacy & Service Rules',
    'legal.lead': 'A transparent overview of what data ChatOverlay processes on the website and in the overlay, why it is needed, and how it is protected.',
    'legal.tab_priv': 'Data Policy (/privacy)',
    'legal.tab_rules': 'Service Rules (/rules)',
    'legal.toc': 'Contents',
    'legal.p_t1': '1. What we do NOT collect',
    'legal.p_t2': '2. What data is collected',
    'legal.p_t3': '3. Retention periods',
    'legal.p_t4': '4. Third-party sharing',
    'legal.p_t5': '5. Your rights',
    'legal.p1_h': '1. Data we do NOT collect',
    'legal.p1_p_html': 'ChatOverlay is built on data minimization. We <strong>never</strong> ask for or collect:',
    'legal.p1_li1': 'Passwords, auth tokens, or cookies from third-party gaming accounts (including Roblox).',
    'legal.p1_li2': 'Game process memory — the client detects your current server strictly from local text log files without DLL injection or memory reading.',
    'legal.p1_li3': 'Advertising or marketing profiles, third-party browsing history, or ad-targeting data.',
    'legal.p2_h': '2. Data collected on the website and overlay',
    'legal.p2_li1_html': '<strong>Website cabinet (Google OAuth):</strong> Google ID (<code>sub</code>), email, display name, and linked game profiles — stored until unlinked or deleted.',
    'legal.p2_li2_html': '<strong>Sessions & technical cookies:</strong> <code>HttpOnly</code> browser session cookie and encrypted tokens in Windows DPAPI / Credential Manager — stored until sign-out or expiry.',
    'legal.p2_li3_html': '<strong>Roblox profile:</strong> public <code>Roblox User ID</code> and <code>username / displayName</code> (for profile ownership, badges, and anti-alt protection).',
    'legal.p2_li4_html': '<strong>Security hashes:</strong> one-way salted cryptographic hashes (<code>SHA-256</code>) of IP address and device (<code>HWID</code>) — to prevent ban evasion and restore sessions.',
    'legal.p2_li5_html': '<strong>Chat messages:</strong> stored temporarily for up to <strong>7 days</strong> for room history and report moderation.',
    'legal.p2_li6_html': '<strong>Activity counters (no message text):</strong> daily and yearly aggregated online minutes, message counters, favorite games (<code>PlaceId</code>), and co-session stats — used to build personal annual recaps in your cabinet.',
    'legal.p3_h': '3. Data processing summary',
    'legal.p3_c1': 'Data category',
    'legal.p3_c2': 'Purpose',
    'legal.p3_c3': 'Retention',
    'legal.p3_r1_1': 'Google sub / Email',
    'legal.p3_r1_2': 'Website cabinet authentication',
    'legal.p3_r1_3': 'Until account deletion',
    'legal.p3_r2_1': 'HttpOnly cookie / DPAPI token',
    'legal.p3_r2_2': 'Maintaining a secure session',
    'legal.p3_r2_3': 'Until logout or expiration',
    'legal.p3_r3_1': 'Roblox User ID & username',
    'legal.p3_r3_2': 'Profile linking and badges',
    'legal.p3_r3_3': 'Until unlinked or deleted',
    'legal.p3_r4_1': 'Salted SHA-256 IP & HWID hashes',
    'legal.p3_r4_2': 'Anti-abuse and ban evasion protection',
    'legal.p3_r4_3': 'While service / ban is active',
    'legal.p3_r5_1': 'Room & DM messages',
    'legal.p3_r5_2': 'Chat history and report moderation',
    'legal.p3_r5_3': 'Up to 7 days (or until report closes)',
    'legal.p3_r6_1': 'Activity counters (no text)',
    'legal.p3_r6_2': 'Personal annual recap in cabinet',
    'legal.p3_r6_3': 'Yearly aggregates (until deletion)',
    'legal.p4_h': '4. Sharing with third parties',
    'legal.p4_p_html': 'User data and hashes are never sold, rented, or shared with ad networks or data brokers. Google sign-in only requests basic scopes (<code>openid</code>, <code>email</code>, <code>profile</code>) to identify your cabinet.',
    'legal.p5_h': '5. Your rights and data control',
    'legal.p5_p_html': 'In your <a href="/cabinet" class="inline-link">Cabinet</a>, you can unlink any connected Roblox profile or sign out at any time.',
    'legal.r_t1': '1. General rules',
    'legal.r_t2': '2. Prohibited behavior',
    'legal.r_t3': '3. RP room rules',
    'legal.r_t4': '4. Reports & bans',
    'legal.r1_h': '1. General rules',
    'legal.r1_p': 'By using the ChatOverlay client or website chat, you agree to follow community rules. Our goal is comfortable, safe in-game communication free from spam and threats.',
    'legal.r2_h': '2. Prohibited behavior',
    'legal.r2_li1_html': '<strong>Spam & flooding:</strong> mass repetitive messages, phishing links, or malware.',
    'legal.r2_li2_html': '<strong>Harassment & doxxing:</strong> threats, hate speech, or publishing private personal information.',
    'legal.r2_li3_html': '<strong>Impersonation:</strong> pretending to be developers, moderators, or other well-known players.',
    'legal.r2_li4_html': '<strong>Ban evasion:</strong> creating alt accounts or spoofing environment identifiers to bypass an active ban.',
    'legal.r3_h': '3. Roleplay room rules',
    'legal.r3_p_html': 'In RP rooms, participants respect the separation between in-character actions (<code>/me</code>, <code>*action*</code>) and out-of-character chat (<code>(( OOC ))</code>, <code>//</code>).',
    'legal.r4_h': '4. Reports & bans',
    'legal.r4_p': 'Players can report messages directly inside the overlay. Upon confirmation, moderators may apply bans by account, Roblox ID, IP, or HWID.',

    'sessions.doc_title': 'ChatOverlay — Sessions & Web Chat',
    'sessions.gate_title': 'Sign in to Sessions & Web Chat',
    'sessions.gate_desc': 'Viewing active servers and sending messages is available after signing in with Google.',
    'sessions.google_btn': 'Sign in with Google',
    'sessions.rules_tip_html': 'No passwords are stored. By signing in, you accept the <a href="/rules" class="inline-link" target="_blank" rel="noopener noreferrer">Service Rules</a>.',
    'auth.consent_html': 'I consent to processing my Google data (ID, e-mail, name) under the <a href="/privacy" class="inline-link" target="_blank" rel="noopener noreferrer">Privacy Policy</a>.',
    'auth.consent_err': 'Please check the consent box above to continue.',
    'sessions.title': 'Sessions',
    'sessions.filter_ph': 'Filter by ID or nick…',
    'sessions.refresh': 'Refresh',
    'sessions.back': 'Servers',
    'sessions.empty_title': 'Select a game session on the left',
    'sessions.empty_sub': 'Live room messages and server participants are displayed here. You can send messages directly from the site with a globe icon.',
    'sessions.members_title': 'Players with ChatOverlay',
    'sessions.no_prof': 'Link at least one Roblox profile in your cabinet to send messages.',
    'sessions.open_cabinet': 'Open cabinet',
    'sessions.msg_ph': 'Message room… (*action*, // OOC)',
    'sessions.send': 'Send',

    'cab.doc_title': 'Cabinet — ChatOverlay',
    'cab.gate_title': 'Sign in to Cabinet',
    'cab.gate_sub': 'Link one or more Roblox profiles to chat with players directly from the website.',
    'cab.google_btn': 'Sign in with Google',
    'cab.google_tip_html': 'No passwords are stored — login is secured via <strong>Google</strong>. By signing in, you also accept the <a href="/rules" class="inline-link" target="_blank" rel="noopener noreferrer">Service Rules</a>.',
    'cab.title': 'Cabinet',
    'cab.sub_html': 'You can link multiple Roblox profiles and switch between them freely on the <a href="/sessions" class="inline-link">Sessions & Chat</a> tab.',
    'cab.open_chat': 'Open web chat',
    'cab.email_lbl': 'Cabinet email:',
    'cab.ticket_title': 'Confirm link from ChatOverlay',
    'cab.ticket_tag': 'App request',
    'cab.ticket_desc': 'Verify the profile and match the 6-digit code with your overlay settings window, then click “Confirm link”.',
    'cab.ticket_prof': 'Roblox profile',
    'cab.ticket_code': 'Verification code',
    'cab.ticket_confirm': 'Confirm link',
    'cab.cancel': 'Cancel',
    'cab.linked_title': 'Linked Roblox Profiles',
    'cab.linked_hint': 'All linked profiles are available in the sender dropdown when chatting on the website.',
    'cab.m1_title': 'Method 1 · Via in-game overlay',
    'cab.m1_tag': 'Fast',
    'cab.m1_hint_html': 'Open overlay settings and click <strong>“Link to website”</strong> (opens this cabinet to confirm) — or generate a one-time code below and enter it in overlay settings.',
    'cab.m1_btn': 'Generate code for overlay',
    'cab.m1_ttl': 'Valid for 5 minutes',
    'cab.copy': 'Copy',
    'cab.m2_title': 'Method 2 · Via Roblox About bio',
    'cab.m2_tag': 'Moderation',
    'cab.m2_hint_html': 'If you cannot run the overlay in-game, verify your account through your Roblox profile <strong>About</strong> section. Requests are reviewed manually by a moderator.',
    'cab.m2_btn': 'Link via Roblox About',
    'cab.modal_title': 'Link via Roblox About',
    'cab.modal_sub': 'Paste the code words into your Roblox profile About section and submit the request.',
    'cab.modal_words': 'Code words for Roblox About section',
    'cab.modal_refresh': 'Refresh words',
    'cab.modal_user_ph': 'Your Roblox username (e.g. PlayerOne)',
    'cab.modal_contact_ph': 'Contact (Telegram / Discord, optional)',
    'cab.modal_note': 'Requests are reviewed manually by a moderator — approval may take some time. Do not remove the words from your About section until linked.',
    'cab.modal_submit': 'Submit request',
    'cab.nick_modal_title': 'Change visual nickname',
    'cab.nick_ph': 'New nickname (3–20 chars, EN)',
    'cab.nick_rules': '3 to 20 characters: English letters, digits, _ and single spaces between words (not at start or end). Nicknames pass an automated rules check and can be changed once every 24 hours.',
    'cab.nick_reset': 'Reset nickname',
    'cab.nick_save': 'Save'
  };

  function applyI18n() {
    document.documentElement.lang = currentLang;
    const nodes = document.querySelectorAll('[data-i18n], [data-i18n-html], [data-i18n-ph], [data-i18n-title], [data-i18n-aria]');
    for (const node of nodes) {
      const textKey = node.getAttribute('data-i18n');
      if (textKey) {
        if (node.dataset.i18nRu === undefined) node.dataset.i18nRu = node.textContent;
        node.textContent = (currentLang === 'en' && EN_DICT[textKey] !== undefined) ? EN_DICT[textKey] : node.dataset.i18nRu;
      }
      const htmlKey = node.getAttribute('data-i18n-html');
      if (htmlKey) {
        if (node.dataset.i18nHtmlRu === undefined) node.dataset.i18nHtmlRu = node.innerHTML;
        node.innerHTML = (currentLang === 'en' && EN_DICT[htmlKey] !== undefined) ? EN_DICT[htmlKey] : node.dataset.i18nHtmlRu;
      }
      const phKey = node.getAttribute('data-i18n-ph');
      if (phKey) {
        if (node.dataset.i18nPhRu === undefined) node.dataset.i18nPhRu = node.getAttribute('placeholder') || '';
        node.setAttribute('placeholder', (currentLang === 'en' && EN_DICT[phKey] !== undefined) ? EN_DICT[phKey] : node.dataset.i18nPhRu);
      }
      const titleKey = node.getAttribute('data-i18n-title');
      if (titleKey) {
        if (node.dataset.i18nTitleRu === undefined) node.dataset.i18nTitleRu = node.getAttribute('title') || '';
        node.setAttribute('title', (currentLang === 'en' && EN_DICT[titleKey] !== undefined) ? EN_DICT[titleKey] : node.dataset.i18nTitleRu);
      }
      const ariaKey = node.getAttribute('data-i18n-aria');
      if (ariaKey) {
        if (node.dataset.i18nAriaRu === undefined) node.dataset.i18nAriaRu = node.getAttribute('aria-label') || '';
        node.setAttribute('aria-label', (currentLang === 'en' && EN_DICT[ariaKey] !== undefined) ? EN_DICT[ariaKey] : node.dataset.i18nAriaRu);
      }
    }
    const docKey = document.body && document.body.getAttribute('data-doc-title-i18n');
    if (docKey) {
      if (document.body.dataset.docTitleRu === undefined) document.body.dataset.docTitleRu = document.title;
      document.title = (currentLang === 'en' && EN_DICT[docKey] !== undefined) ? EN_DICT[docKey] : document.body.dataset.docTitleRu;
    }
    const langBtn = el('btnLangSwitch');
    if (langBtn) {
      langBtn.textContent = currentLang === 'en' ? 'EN' : 'RU';
      langBtn.title = t('Switch language to English', 'Переключить язык на русский');
    }
    const mobLangBtn = el('btnMobileLangSwitch');
    if (mobLangBtn) {
      mobLangBtn.textContent = t('Language: English', 'Язык: Русский');
    }
    document.documentElement.classList.remove('co-i18n-lock');
  }

  function setLang(lang) {
    currentLang = lang === 'en' ? 'en' : 'ru';
    try { localStorage.setItem('co_lang', currentLang); } catch (_) {}
    applyI18n();
    if (lastOverviewData) updateTopbarCounts(lastOverviewData);
    if (typeof hooks.onLangChange === 'function') hooks.onLangChange(currentLang);
  }

  function injectLangButtons() {
    const topRight = document.querySelector('.topbar-right');
    if (topRight && !el('btnLangSwitch')) {
      const btn = mk('button', 'btn-lang-switch tabular', currentLang.toUpperCase());
      btn.id = 'btnLangSwitch';
      btn.type = 'button';
      btn.addEventListener('click', () => setLang(currentLang === 'en' ? 'ru' : 'en'));
      const toggle = el('menuToggleBtn');
      if (toggle) topRight.insertBefore(btn, toggle);
      else topRight.appendChild(btn);
    }
    const mob = el('mobileMenuPanel');
    if (mob && !el('btnMobileLangSwitch')) {
      const mbtn = mk('button', 'mobile-menu-link', t('Language: English', 'Язык: Русский'));
      mbtn.id = 'btnMobileLangSwitch';
      mbtn.type = 'button';
      mbtn.style.textAlign = 'left';
      mbtn.addEventListener('click', () => setLang(currentLang === 'en' ? 'ru' : 'en'));
      mob.appendChild(mbtn);
    }
  }

  const el = (id) => document.getElementById(id);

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
      'aria-label': 'Отправлено с браузера'
    });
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

  function createOfflineRingSvg(sizePx) {
    const sz = sizePx || 11;
    const svg = mkSvg('svg', {
      viewBox: '0 0 16 16',
      width: sz,
      height: sz,
      class: 'offline-ring-svg',
      'aria-hidden': 'true'
    });
    svg.appendChild(mkSvg('circle', {
      cx: 8, cy: 8, r: 5.5,
      fill: 'none', stroke: 'currentColor', 'stroke-width': '2'
    }));
    return svg;
  }

  function createBadgeSvg(badgeId, sizePx) {
    const sz = sizePx || 13;
    const label = badgeLabel(badgeId);
    if (badgeId === 'tolyan') {
      const img = document.createElement('img');
      img.src = '/badges/tolyan.png';
      img.width = sz;
      img.height = sz;
      img.alt = label;
      img.className = 'badge-svg badge-img';
      return img;
    }
    const svg = mkSvg('svg', {
      viewBox: '0 0 28 28',
      width: sz,
      height: sz,
      class: 'badge-svg',
      'aria-label': label
    });
    if (badgeId === 'verified') {
      svg.appendChild(mkSvg('polygon', { points: '5.888,0 28,5.924 22.074,28 0,22.11', fill: '#0066FF' }));
      svg.appendChild(mkSvg('polyline', {
        points: '8.54,14.21 11.82,17.48 19.46,9.84',
        fill: 'none', stroke: '#FFFFFF', 'stroke-width': '3.1',
        'stroke-linecap': 'round', 'stroke-linejoin': 'round'
      }));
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

  function parseNickColorSpec(raw, seedNick) {
    const val = String(raw || '').trim();
    const defHex = proceduralNickHex(seedNick || 'Player');
    if (!val) return { mode: 'solid', fullSpan: false, stops: [defHex, '#C084FC'], isDefault: true };
    if (/^(grad|grad-full|shimmer|shimmer-full):/.test(val)) {
      const colon = val.indexOf(':');
      const mode = val.slice(0, colon);
      const fullSpan = mode.endsWith('-full');
      const stops = val
        .slice(colon + 1)
        .split(',')
        .map((s) => s.trim())
        .filter((s) => /^#[0-9a-fA-F]{6}$/.test(s))
        .slice(0, 4)
        .map((s) => s.toUpperCase());
      if (stops.length >= 2) {
        return { mode, fullSpan, stops, isDefault: false };
      }
    }
    if (/^#[0-9a-fA-F]{6}$/.test(val)) {
      return { mode: 'solid', fullSpan: false, stops: [val.toUpperCase(), '#C084FC'], isDefault: false };
    }
    return { mode: 'solid', fullSpan: false, stops: [defHex, '#C084FC'], isDefault: true };
  }

  function applyNickColor(span, spec, seedNick, defaultSolid) {
    span.classList.remove('msg-nick-grad', 'msg-nick-shimmer', 'msg-nick-shimmer-full');
    span.style.backgroundImage = '';
    span.style.backgroundSize = '';
    span.style.color = '';
    const raw = String(spec || '').trim();
    if (!raw && defaultSolid) {
      span.style.color = defaultSolid;
      return;
    }
    const parsed = parseNickColorSpec(raw, seedNick);
    if (parsed.mode === 'grad' || parsed.mode === 'grad-full') {
      span.classList.add('msg-nick-grad');
      span.style.backgroundImage = 'linear-gradient(90deg, ' + parsed.stops.join(', ') + ')';
    } else if (parsed.mode === 'shimmer') {
      span.classList.add('msg-nick-grad', 'msg-nick-shimmer');
      const loopStops = parsed.stops.concat([parsed.stops[0]]);
      span.style.backgroundImage = 'linear-gradient(90deg, ' + loopStops.join(', ') + ')';
    } else if (parsed.mode === 'shimmer-full') {
      const m = parsed.stops.length;
      const bgPct = ((2 * m - 1) / (m - 1)) * 100;
      const dblStops = parsed.stops.concat(parsed.stops);
      span.classList.add('msg-nick-grad', 'msg-nick-shimmer-full');
      span.style.backgroundSize = bgPct.toFixed(3) + '% 100%';
      span.style.backgroundImage = 'linear-gradient(90deg, ' + dblStops.join(', ') + ')';
    } else {
      span.style.color = parsed.stops[0];
    }
  }

  function nickEndColor(spec, seedNick, defaultSolid) {
    const raw = String(spec || '').trim();
    if (!raw && defaultSolid) return defaultSolid;
    const parsed = parseNickColorSpec(raw, seedNick);
    if (parsed.mode === 'grad' || parsed.mode === 'grad-full') {
      return parsed.stops[parsed.stops.length - 1];
    }
    return parsed.stops[0];
  }

  function verifiedTooltipText(u) {
    const note = u && u.verified_note ? String(u.verified_note).trim() : '';
    const base = note
      ? (t('Верифицированный аккаунт', 'Verified account') + ':\n' + note)
      : t('Верифицированный аккаунт', 'Verified account');
    return (u && u.hide_verification)
      ? (base + t(' (скрыта пользователем)', ' (hidden by user)'))
      : base;
  }

  function renderIdentityInline(container, u, opts) {
    const o = opts || {};
    const sz = o.iconSize || 13;
    const shownNick = (u.custom_nick && u.custom_nick.trim())
      ? u.custom_nick.trim()
      : (o.useUsername ? (u.external_username || u.username || u.display_name || 'Player') : (u.display_name || u.username || 'Player'));
    const colorSeed = u.external_username || u.username || shownNick;
    const customPrefix = u.custom_prefix && u.custom_prefix.trim();
    if (o.showOffline) {
      const offWrap = mk('span', 'id-icon-wrap');
      offWrap.appendChild(createOfflineRingSvg(Math.max(10, sz - 2)));
      container.appendChild(offWrap);
    }
    if (o.showGlobe) {
      const gWrap = mk('span', 'id-icon-wrap');
      gWrap.setAttribute('data-tip', o.globeTip || t('Отправлено с браузера', 'Sent from browser'));
      gWrap.appendChild(createWebGlobeSvg(sz));
      container.appendChild(gWrap);
    }
    const roleParsed = parseNickColorSpec(u.role_color, colorSeed);
    const normRole = String(u.role_color || '').trim().toUpperCase();
    const joinPrefix = roleParsed.fullSpan && Boolean(customPrefix)
      && String(u.custom_prefix_color || '').trim().toUpperCase() === normRole;
    const customSuffix = u.custom_suffix && u.custom_suffix.trim();
    const joinSuffix = roleParsed.fullSpan && Boolean(customSuffix)
      && String(u.custom_suffix_color || '').trim().toUpperCase() === normRole;

    if (customPrefix && !joinPrefix) {
      const pSpan = mk('span', 'msg-nick', customPrefix);
      applyNickColor(pSpan, u.custom_prefix_color || '#FFFFFF', colorSeed, '#FFFFFF');
      if (o.spaceAfterPrefix !== false) {
        pSpan.style.marginRight = '4px';
      }
      container.appendChild(pSpan);
    } else if (!customPrefix && u.active_badge && u.active_badge !== 'verified') {
      const bWrap = mk('span', 'id-icon-wrap');
      bWrap.setAttribute('data-tip', badgeLabel(u.active_badge));
      bWrap.appendChild(createBadgeSvg(u.active_badge, sz));
      container.appendChild(bWrap);
    }

    const nickSpan = mk('span', 'msg-nick', shownNick);
    if (joinPrefix || joinSuffix) {
      const joinedWrap = mk('span', 'msg-nick');
      if (joinPrefix) {
        joinedWrap.appendChild(mk('span', 'msg-nick', customPrefix));
        joinedWrap.appendChild(document.createTextNode(' '));
      }
      joinedWrap.appendChild(nickSpan);
      if (joinSuffix) {
        joinedWrap.appendChild(document.createTextNode(' '));
        joinedWrap.appendChild(mk('span', 'msg-nick', customSuffix));
      }
      applyNickColor(joinedWrap, u.role_color, colorSeed);
      container.appendChild(joinedWrap);
    } else {
      applyNickColor(nickSpan, u.role_color, colorSeed);
      container.appendChild(nickSpan);
    }

    if (customSuffix && !joinSuffix) {
      const sSpan = mk('span', 'msg-nick', customSuffix);
      applyNickColor(sSpan, u.custom_suffix_color || '#FFFFFF', colorSeed, '#FFFFFF');
      sSpan.style.marginLeft = '4px';
      container.appendChild(sSpan);
    } else if (!customSuffix && u.verified && (!u.hide_verification || o.showHiddenVerified)) {
      const vWrap = mk('span', 'id-icon-wrap is-verified');
      if (u.hide_verification) {
        vWrap.style.opacity = '0.55';
      }
      vWrap.setAttribute('data-tip', verifiedTooltipText(u));
      vWrap.appendChild(createBadgeSvg('verified', Math.max(11, sz - 1)));
      container.appendChild(vWrap);
    }
    return nickSpan;
  }

  let csrfToken = '';
  let hooks = {};
  let eventSource = null;
  let sseWasConnected = false;
  let overviewTimer = null;
  let lastOverviewData = null;

  async function api(path, opts = {}) {
    const headers = Object.assign({ 'Content-Type': 'application/json' }, opts.headers || {});
    if (opts.method && opts.method !== 'GET' && csrfToken) {
      headers['X-CSRF-Token'] = csrfToken;
    }
    const res = await fetch(path, Object.assign({}, opts, { headers, credentials: 'same-origin' }));
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      const err = new Error(data.message || ('HTTP ' + res.status));
      err.status = res.status;
      throw err;
    }
    return data;
  }

  function updateTopbarCounts(data) {
    lastOverviewData = data;
    const pill = el('topOnlineCount');
    if (!pill || !data) return;
    const inGame = data.in_game_online ?? 0;
    const total = data.total_online ?? 0;
    pill.textContent = inGame + ' ' + t('в игре', 'in game') + ' · ' + total + ' ' + t('онлайн', 'online');
  }

  function setLoggedInUi(authed) {
    const btnLogout = el('btnLogout');
    const btnMobLogout = el('btnMobileLogout');
    if (btnLogout) btnLogout.classList.toggle('hidden', !authed);
    if (btnMobLogout) btnMobLogout.classList.toggle('hidden', !authed);
  }

  async function loadOverview() {
    try {
      const data = await api('/api/web/overview');
      updateTopbarCounts(data);
      if (typeof hooks.onOverview === 'function') hooks.onOverview(data);
    } catch (_) {}
  }

  function scheduleOverview() {
    if (overviewTimer) return;
    overviewTimer = setTimeout(() => {
      overviewTimer = null;
      loadOverview();
    }, 180);
  }

  async function loadMe() {
    try {
      const me = await api('/api/web/me');
      if (me && me.authenticated) {
        csrfToken = me.csrf_token || '';
        setLoggedInUi(true);
      } else {
        csrfToken = '';
        setLoggedInUi(false);
      }
      if (typeof hooks.onMe === 'function') hooks.onMe(me);
      return me;
    } catch (_) {
      csrfToken = '';
      setLoggedInUi(false);
      if (typeof hooks.onMe === 'function') hooks.onMe({ authenticated: false });
      return { authenticated: false };
    }
  }

  function connectEvents() {
    if (eventSource || typeof EventSource === 'undefined') return;
    const es = new EventSource('/api/web/events');
    eventSource = es;
    es.onopen = () => {
      if (typeof hooks.onSseOpen === 'function') hooks.onSseOpen(sseWasConnected);
      sseWasConnected = true;
    };
    es.addEventListener('web_update', (ev) => {
      try {
        const evt = JSON.parse(ev.data || '{}');
        if (evt.type === 'presence_changed' || evt.type === 'rooms_changed') {
          scheduleOverview();
        }
        if (typeof hooks.onSseEvent === 'function') hooks.onSseEvent(evt);
      } catch (_) {}
    });
    es.onerror = () => {
      if (typeof hooks.onSseError === 'function') hooks.onSseError();
    };
  }

  function reconnectEvents() {
    sseWasConnected = false;
    if (eventSource) {
      eventSource.close();
      eventSource = null;
    }
    connectEvents();
  }

  async function logout() {
    try { await api('/api/web/auth/logout', { method: 'POST', body: '{}' }); } catch (_) {}
    csrfToken = '';
    setLoggedInUi(false);
    if (typeof hooks.onLogout === 'function') hooks.onLogout();
    reconnectEvents();
  }

  function wireMenuAndLogout() {
    const menuToggleBtn = el('menuToggleBtn');
    const mobileMenuPanel = el('mobileMenuPanel');
    if (menuToggleBtn && mobileMenuPanel) {
      menuToggleBtn.addEventListener('click', (e) => {
        e.stopPropagation();
        const h = mobileMenuPanel.classList.toggle('hidden');
        menuToggleBtn.setAttribute('aria-expanded', h ? 'false' : 'true');
      });
      mobileMenuPanel.querySelectorAll('a, button').forEach((node) => {
        node.addEventListener('click', () => {
          mobileMenuPanel.classList.add('hidden');
          menuToggleBtn.setAttribute('aria-expanded', 'false');
        });
      });
      document.addEventListener('click', (e) => {
        if (!mobileMenuPanel.contains(e.target) && !menuToggleBtn.contains(e.target)) {
          mobileMenuPanel.classList.add('hidden');
          menuToggleBtn.setAttribute('aria-expanded', 'false');
        }
      });
      document.addEventListener('keydown', (e) => {
        if (e.key === 'Escape' && !mobileMenuPanel.classList.contains('hidden')) {
          mobileMenuPanel.classList.add('hidden');
          menuToggleBtn.setAttribute('aria-expanded', 'false');
          menuToggleBtn.focus();
        }
      });
    }
    if (el('btnLogout')) el('btnLogout').addEventListener('click', logout);
    if (el('btnMobileLogout')) el('btnMobileLogout').addEventListener('click', logout);
  }

  let floatingTipEl = null;
  let floatingTipTarget = null;

  function hideFloatingTip() {
    floatingTipTarget = null;
    if (floatingTipEl) floatingTipEl.classList.add('hidden');
  }

  function showFloatingTip(target) {
    const text = target && target.getAttribute('data-tip');
    if (!text) {
      hideFloatingTip();
      return;
    }
    if (!floatingTipEl) {
      floatingTipEl = mk('div', 'co-floating-tip hidden');
      document.body.appendChild(floatingTipEl);
    }
    floatingTipTarget = target;
    floatingTipEl.textContent = text;
    floatingTipEl.classList.remove('hidden');

    const rect = target.getBoundingClientRect();
    const tipW = floatingTipEl.offsetWidth;
    const tipH = floatingTipEl.offsetHeight;
    let left = rect.left;
    if (left + tipW > window.innerWidth - 8) {
      left = Math.max(8, window.innerWidth - tipW - 8);
    }
    left = Math.max(8, left);
    let top = rect.top - tipH - 6;
    if (top < 8) {
      top = rect.bottom + 6;
    }
    floatingTipEl.style.left = Math.round(left) + 'px';
    floatingTipEl.style.top = Math.round(top) + 'px';
  }

  let cursorInteractionsInited = false;

  function initCursorInteractions() {
    if (cursorInteractionsInited) return;
    cursorInteractionsInited = true;

    if (!window.matchMedia) return;
    const fineHover = window.matchMedia('(hover: hover) and (pointer: fine)');
    const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
    if (!fineHover.matches || reducedMotion.matches) return;

    const RIM_BTN_SEL = [
      '.btn-primary-lit',
      '.btn-glass',
      '.nav-pill',
      '.btn-cabinet-nav',
      '.btn-top-action',
      '.btn-lang-switch',
      '.btn-google',
      '.btn-google-dark',
      '.legal-tab',
      '.btn-members-pill',
      '.btn-cabinet-logout',
      '.admin-main button:not(.no-bubble)',
      '.modal-dialog button:not(.no-bubble)'
    ].join(', ');

    const PRIMARY_SEL = '.btn-primary-lit, .admin-main button.primary, .modal-dialog button.primary';
    const GLOBAL_CTA_SEL = '#btnDownloadExe, #btnDownloadExeBottom, #dlWinPrimaryBtn, #dlMacPrimaryBtn';
    const PROX_BTN = 60;
    const PROX_PULL = 140;
    const PROX_CARD = 72;

    const GLOW_CARD_SEL = [
      '.step-card',
      '.cab-card',
      '.privacy-card',
      '.telemetry-card',
      '.col-pane',
      '.room-item',
      '.user-row-card',
      '.account-card'
    ].join(', ');

    let targetsDirty = true;
    let rimBtns = [];
    let primaryBtns = [];
    let glowCards = [];
    const primaryStates = new WeakMap();
    const activeRims = new Set();

    const refreshTargets = () => {
      targetsDirty = false;
      rimBtns = [];
      document.querySelectorAll(RIM_BTN_SEL).forEach((node) => {
        if (!node || !node.classList) return;
        if (node.closest && node.closest('.chip')) return;
        node.classList.add('co-rim-btn');
        rimBtns.push(node);
      });
      primaryBtns = Array.from(document.querySelectorAll(PRIMARY_SEL));
      primaryBtns.forEach((node) => {
        if (!primaryStates.has(node)) {
          const isGlobal = Boolean(node.matches && node.matches(GLOBAL_CTA_SEL));
          primaryStates.set(node, {
            mx: 50,
            my: 50,
            tmx: 50,
            tmy: 50,
            op: isGlobal ? 0.94 : 0.42,
            top: isGlobal ? 0.94 : 0.42,
            globalTrack: isGlobal
          });
        }
      });
      glowCards = [];
      document.querySelectorAll(GLOW_CARD_SEL).forEach((node) => {
        if (!node || !node.classList) return;
        node.classList.add('co-glow-card');
        glowCards.push(node);
      });
    };

    if (typeof MutationObserver !== 'undefined' && document.body) {
      const mo = new MutationObserver(() => {
        targetsDirty = true;
      });
      mo.observe(document.body, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ['class'],
      });
    }

    let mouseX = 0;
    let mouseY = 0;
    let hasMouse = false;
    let rafId = 0;

    const updateProximity = (node, prox) => {
      if (!node || !node.isConnected) return;
      const rect = node.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;

      const dx = Math.max(rect.left - mouseX, 0, mouseX - rect.right);
      const dy = Math.max(rect.top - mouseY, 0, mouseY - rect.bottom);
      const dist = Math.hypot(dx, dy);

      if (dist <= prox) {
        const rx = mouseX - rect.left;
        const ry = mouseY - rect.top;
        const linear = Math.max(0, Math.min(1, 1 - dist / prox));
        const op = linear * linear;
        node.style.setProperty('--rx', rx.toFixed(1) + 'px');
        node.style.setProperty('--ry', ry.toFixed(1) + 'px');
        node.style.setProperty('--rim-op', op.toFixed(2));
        activeRims.add(node);
      } else if (activeRims.has(node)) {
        node.style.setProperty('--rim-op', '0');
        activeRims.delete(node);
      }
    };

    const tick = () => {
      rafId = 0;
      if (!hasMouse) return;
      if (targetsDirty) refreshTargets();

      let needsMore = false;

      for (const btn of primaryBtns) {
        if (!btn.isConnected || btn.disabled) continue;
        const rect = btn.getBoundingClientRect();
        if (rect.width <= 0 || rect.height <= 0) continue;
        const st = primaryStates.get(btn);
        if (!st) continue;

        const cx = Math.max(0, Math.min(rect.width, mouseX - rect.left));
        const cy = Math.max(0, Math.min(rect.height, mouseY - rect.top));
        const edgeX = (cx / rect.width) * 100;
        const edgeY = (cy / rect.height) * 100;

        if (st.globalTrack) {
          st.tmx = edgeX;
          st.tmy = edgeY;
          st.top = 0.94;
        } else {
          const dx = Math.max(rect.left - mouseX, 0, mouseX - rect.right);
          const dy = Math.max(rect.top - mouseY, 0, mouseY - rect.bottom);
          const dist = Math.hypot(dx, dy);
          const t = Math.max(0, Math.min(1, 1 - dist / PROX_PULL));
          const w = t * t * (3 - 2 * t);
          st.tmx = 50 + (edgeX - 50) * w;
          st.tmy = 50 + (edgeY - 50) * w;
          st.top = 0.42 + (1.0 - 0.42) * w;
        }

        if (
          Math.abs(st.tmx - st.mx) > 0.12 ||
          Math.abs(st.tmy - st.my) > 0.12 ||
          Math.abs(st.top - st.op) > 0.01
        ) {
          st.mx += (st.tmx - st.mx) * 0.14;
          st.my += (st.tmy - st.my) * 0.14;
          st.op += (st.top - st.op) * 0.14;
          btn.style.setProperty('--mx', st.mx.toFixed(1) + '%');
          btn.style.setProperty('--my', st.my.toFixed(1) + '%');
          if (!st.globalTrack) {
            btn.style.setProperty('--lit-op', st.op.toFixed(2));
          }
          needsMore = true;
        }
      }

      for (const btn of rimBtns) {
        if (btn.disabled || btn.classList.contains('is-disabled')) {
          if (activeRims.has(btn)) {
            btn.style.setProperty('--rim-op', '0');
            activeRims.delete(btn);
          }
          continue;
        }
        updateProximity(btn, PROX_BTN);
      }

      for (const card of glowCards) {
        updateProximity(card, PROX_CARD);
      }

      if (needsMore) {
        rafId = window.requestAnimationFrame(tick);
      }
    };

    const scheduleTick = () => {
      if (!rafId) rafId = window.requestAnimationFrame(tick);
    };

    refreshTargets();

    document.addEventListener('pointermove', (e) => {
      if (e.pointerType && e.pointerType !== 'mouse' && e.pointerType !== 'pen') return;
      mouseX = e.clientX;
      mouseY = e.clientY;
      hasMouse = true;
      scheduleTick();
    }, { passive: true });

    document.addEventListener('scroll', () => {
      if (hasMouse) scheduleTick();
    }, { passive: true, capture: true });

    const clearCursorGlow = () => {
      for (const node of activeRims) {
        node.style.setProperty('--rim-op', '0');
      }
      activeRims.clear();
      for (const btn of primaryBtns) {
        const st = primaryStates.get(btn);
        if (!st || st.globalTrack) continue;
        st.tmx = 50;
        st.tmy = 50;
        st.top = 0.42;
        btn.style.setProperty('--mx', '50.0%');
        btn.style.setProperty('--my', '50.0%');
        btn.style.setProperty('--lit-op', '0.42');
      }
    };

    document.addEventListener('pointerleave', clearCursorGlow);

    window.addEventListener('blur', clearCursorGlow);
  }

  function initFloatingTooltips() {
    initCursorInteractions();
    document.addEventListener('mouseover', (e) => {
      const target = e.target && e.target.closest ? e.target.closest('[data-tip]') : null;
      if (target) {
        showFloatingTip(target);
      } else if (floatingTipTarget) {
        hideFloatingTip();
      }
    });
    document.addEventListener('mouseout', (e) => {
      if (!floatingTipTarget) return;
      const related = e.relatedTarget && e.relatedTarget.closest ? e.relatedTarget.closest('[data-tip]') : null;
      if (related !== floatingTipTarget) {
        hideFloatingTip();
      }
    });
    document.addEventListener('scroll', hideFloatingTip, true);
    window.addEventListener('resize', hideFloatingTip);
  }

  function bindAuthConsentGate(buttonId, checkId, labelId, errId) {
    const btn = el(buttonId);
    const chk = el(checkId);
    const lbl = el(labelId);
    const err = el(errId);
    if (!btn || !chk) return () => {};

    const sync = () => {
      const allowed = Boolean(chk.checked);
      btn.classList.toggle('is-consent-locked', !allowed);
      btn.setAttribute('aria-disabled', allowed ? 'false' : 'true');
      if (allowed) {
        if (lbl) lbl.classList.remove('is-error');
        if (err) err.classList.add('hidden');
      }
    };

    chk.addEventListener('change', sync);
    btn.addEventListener('click', (ev) => {
      if (btn.classList.contains('is-disabled')) {
        ev.preventDefault();
        return;
      }
      if (!chk.checked) {
        ev.preventDefault();
        if (lbl) lbl.classList.add('is-error');
        if (err) err.classList.remove('hidden');
        chk.focus();
      }
    });
    sync();
    return sync;
  }

  function boot(pageHooks) {
    hooks = pageHooks || {};
    injectLangButtons();
    applyI18n();
    initFloatingTooltips();
    wireMenuAndLogout();
    connectEvents();
    loadOverview();
    return loadMe();
  }

  window.CO = {
    BADGE_LABELS,
    badgeLabel,
    getLang,
    setLang,
    t,
    applyI18n,
    el,
    mk,
    mkSvg,
    api,
    createBadgeSvg,
    createWebGlobeSvg,
    createOfflineRingSvg,
    verifiedTooltipText,
    proceduralNickHex,
    parseNickColorSpec,
    applyNickColor,
    nickEndColor,
    renderIdentityInline,
    initFloatingTooltips,
    initCursorInteractions,
    bindAuthConsentGate,
    loadOverview,
    loadMe,
    reconnectEvents,
    logout,
    boot,
    isSseOpen: () => Boolean(eventSource && eventSource.readyState === EventSource.OPEN)
  };
})();
