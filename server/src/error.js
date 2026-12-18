(function () {
  'use strict';

  function detectLang() {
    try {
      const saved = localStorage.getItem('co_lang');
      if (saved === 'en' || saved === 'ru') return saved;
      const langs = navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language || 'ru'];
      for (const l of langs) {
        const s = String(l || '').toLowerCase();
        if (s.startsWith('ru') || s.startsWith('uk') || s.startsWith('be') || s.startsWith('kk')) return 'ru';
        if (s.startsWith('en')) return 'en';
      }
    } catch (_) {}
    return 'ru';
  }

  const lang = detectLang();
  document.documentElement.lang = lang;

  const ERROR_STATES = lang === 'en' ? {
    '404': {
      code: '404',
      badge: 'Not Found',
      badgeClass: 'tag tag-mint',
      title: 'Page not found',
      desc: 'The address you requested does not exist — the link may be outdated, moved, or mistyped. Check the URL or return to the home page.',
      btnText: 'Back to Home',
      btnHref: '/',
      reload: false,
      sessionsText: 'Active Sessions',
      docTitle: 'Page not found — ChatOverlay'
    },
    '403': {
      code: '403',
      badge: 'Access Restricted',
      badgeClass: 'tag tag-red',
      title: 'Access temporarily blocked',
      desc: 'Your IP address is temporarily blocked for 1 hour after an invalid admin key attempt, or you lack access permissions.',
      btnText: 'Back to Home',
      btnHref: '/',
      reload: false,
      sessionsText: 'Active Sessions',
      docTitle: 'Access denied — ChatOverlay'
    },
    '500': {
      code: '500',
      badge: 'Server Error',
      badgeClass: 'tag tag-amber',
      title: 'Temporary service error',
      desc: 'The server is updating or temporarily overloaded. Please try again in a few seconds.',
      btnText: 'Retry',
      btnHref: '#retry',
      reload: true,
      sessionsText: 'Active Sessions',
      docTitle: 'Server error — ChatOverlay'
    }
  } : {
    '404': {
      code: '404',
      badge: 'Не найдено',
      badgeClass: 'tag tag-mint',
      title: 'Страница не найдена',
      desc: 'Вы перешли на несуществующий адрес — ссылка устарела, перемещена или была набрана с опечаткой. Проверьте адрес или вернитесь на главную.',
      btnText: 'На главную',
      btnHref: '/',
      reload: false,
      sessionsText: 'Активные сессии',
      docTitle: 'Страница не найдена — ChatOverlay'
    },
    '403': {
      code: '403',
      badge: 'Доступ ограничен',
      badgeClass: 'tag tag-red',
      title: 'Доступ временно заблокирован',
      desc: 'IP-адрес временно ограничен на 1 час после неверной попытки входа в админ-панель либо отсутствуют права доступа.',
      btnText: 'На главную',
      btnHref: '/',
      reload: false,
      sessionsText: 'Активные сессии',
      docTitle: 'Доступ ограничен — ChatOverlay'
    },
    '500': {
      code: '500',
      badge: 'Сбой сервера',
      badgeClass: 'tag tag-amber',
      title: 'Временная ошибка сервиса',
      desc: 'Сервер сейчас обновляется или временно перегружен. Попробуйте повторить запрос через несколько секунд.',
      btnText: 'Повторить',
      btnHref: '#retry',
      reload: true,
      sessionsText: 'Активные сессии',
      docTitle: 'Ошибка сервера — ChatOverlay'
    }
  };

  const codeEl = document.getElementById('errorCodeText');
  const badgeEl = document.getElementById('errorBadge');
  const titleEl = document.getElementById('errorTitle');
  const descEl = document.getElementById('errorDesc');
  const primaryBtn = document.getElementById('errorPrimaryBtn');
  const sessionsBtn = document.querySelector('.error-actions .btn-glass');

  const params = new URLSearchParams(window.location.search);
  const requested = params.get('code') || '404';
  const cfg = ERROR_STATES[requested] || ERROR_STATES['404'];
  if (cfg) {
    document.title = cfg.docTitle;
    if (codeEl) codeEl.textContent = cfg.code;
    if (badgeEl) {
      badgeEl.className = cfg.badgeClass;
      badgeEl.textContent = cfg.badge;
    }
    if (titleEl) titleEl.textContent = cfg.title;
    if (descEl) descEl.textContent = cfg.desc;
    if (primaryBtn) {
      primaryBtn.textContent = cfg.btnText;
      primaryBtn.href = cfg.btnHref;
      primaryBtn.dataset.reload = cfg.reload ? '1' : '0';
    }
    if (sessionsBtn && cfg.sessionsText) {
      sessionsBtn.textContent = cfg.sessionsText;
    }
  }

  if (primaryBtn) {
    primaryBtn.addEventListener('click', function (e) {
      if (primaryBtn.dataset.reload === '1') {
        e.preventDefault();
        window.location.reload();
      }
    });
  }
  document.documentElement.classList.remove('co-i18n-lock');
})();
