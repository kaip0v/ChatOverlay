(() => {
  'use strict';

  const BADGE_LABELS = {
    verified: 'Верифицированный игрок',
    alpha_tester: 'Альфа-тестер',
    developer: 'Разработчик ChatOverlay',
    bug_hunter: 'Охотник за багами',
    mod: 'Модератор',
    vip: 'VIP'
  };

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
    const label = BADGE_LABELS[badgeId] || badgeId;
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
      const isShimmer = raw.startsWith('shimmer:');
      const stops = (raw.split(':')[1] || '').split(',').map((s) => s.trim()).filter((s) => /^#[0-9a-fA-F]{6}$/.test(s));
      if (stops.length >= 2) {
        span.classList.add('msg-nick-grad');
        if (isShimmer) {
          span.classList.add('msg-nick-shimmer');
          const loopStops = stops.concat([stops[0]]);
          span.style.backgroundImage = 'linear-gradient(90deg, ' + loopStops.join(', ') + ')';
        } else {
          span.style.backgroundImage = 'linear-gradient(90deg, ' + stops.join(', ') + ')';
        }
        return;
      }
    }
    if (/^#[0-9a-fA-F]{6}$/.test(raw)) {
      span.style.color = raw;
      return;
    }
    span.style.color = proceduralNickHex(seedNick);
  }

  function verifiedTooltipText(u) {
    const note = u && u.verified_note ? String(u.verified_note).trim() : '';
    return note ? ('Верифицированный аккаунт:\n' + note) : 'Верифицированный аккаунт';
  }

  function renderIdentityInline(container, u, opts) {
    const o = opts || {};
    const sz = o.iconSize || 13;
    const customPrefix = u.custom_prefix && u.custom_prefix.trim();
    if (o.showOffline) {
      const offWrap = mk('span', 'id-icon-wrap');
      offWrap.appendChild(createOfflineRingSvg(Math.max(10, sz - 2)));
      container.appendChild(offWrap);
    }
    if (o.showGlobe) {
      const gWrap = mk('span', 'id-icon-wrap');
      gWrap.setAttribute('data-tip', 'Отправлено с браузера');
      gWrap.appendChild(createWebGlobeSvg(sz));
      container.appendChild(gWrap);
    }
    if (customPrefix) {
      const pSpan = mk('span', 'msg-nick', customPrefix);
      applyNickColor(pSpan, u.custom_prefix_color || '#FFFFFF', customPrefix);
      if (o.spaceAfterPrefix !== false) pSpan.textContent = customPrefix + ' ';
      container.appendChild(pSpan);
    } else if (u.active_badge && u.active_badge !== 'verified') {
      const bWrap = mk('span', 'id-icon-wrap');
      bWrap.setAttribute('data-tip', 'Значок: ' + (BADGE_LABELS[u.active_badge] || u.active_badge));
      bWrap.appendChild(createBadgeSvg(u.active_badge, sz));
      container.appendChild(bWrap);
    }
    const shownNick = (u.custom_nick && u.custom_nick.trim())
      ? u.custom_nick.trim()
      : (u.display_name || u.username || 'Player');
    const nickSpan = mk('span', 'msg-nick', shownNick);
    applyNickColor(nickSpan, u.role_color, u.external_username || u.username || shownNick);
    container.appendChild(nickSpan);

    const customSuffix = u.custom_suffix && u.custom_suffix.trim();
    if (customSuffix) {
      const sSpan = mk('span', 'msg-nick', ' ' + customSuffix);
      applyNickColor(sSpan, u.custom_suffix_color || '#FFFFFF', customSuffix);
      container.appendChild(sSpan);
    } else if (u.verified && !u.hide_verification) {
      const vWrap = mk('span', 'id-icon-wrap is-verified');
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
    const pill = el('topOnlineCount');
    if (!pill || !data) return;
    const inGame = data.in_game_online ?? 0;
    const total = data.total_online ?? 0;
    pill.textContent = inGame + ' в игре · ' + total + ' онлайн';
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

  function initFloatingTooltips() {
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

  function boot(pageHooks) {
    hooks = pageHooks || {};
    initFloatingTooltips();
    wireMenuAndLogout();
    connectEvents();
    loadOverview();
    return loadMe();
  }

  window.CO = {
    BADGE_LABELS,
    el,
    mk,
    mkSvg,
    api,
    createBadgeSvg,
    createWebGlobeSvg,
    createOfflineRingSvg,
    verifiedTooltipText,
    proceduralNickHex,
    applyNickColor,
    renderIdentityInline,
    loadOverview,
    loadMe,
    reconnectEvents,
    logout,
    boot,
    isSseOpen: () => Boolean(eventSource && eventSource.readyState === EventSource.OPEN)
  };
})();
