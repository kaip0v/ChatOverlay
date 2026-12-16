(function () {
  'use strict';

  const ERROR_STATES = {
    '404': {
      code: '404',
      badge: 'Не найдено',
      badgeClass: 'tag tag-mint',
      title: 'Страница не найдена',
      desc: 'Вы перешли на несуществующий адрес — ссылка устарела, перемещена или была набрана с опечаткой. Проверьте адрес или вернитесь на главную.',
      btnText: 'На главную',
      btnHref: '/',
      reload: false
    },
    '403': {
      code: '403',
      badge: 'Доступ ограничен',
      badgeClass: 'tag tag-red',
      title: 'Доступ временно заблокирован',
      desc: 'IP-адрес временно ограничен на 1 час после неверной попытки входа в админ-панель либо отсутствуют права доступа.',
      btnText: 'На главную',
      btnHref: '/',
      reload: false
    },
    '500': {
      code: '500',
      badge: 'Сбой сервера',
      badgeClass: 'tag tag-amber',
      title: 'Временная ошибка сервиса',
      desc: 'Сервер сейчас обновляется или временно перегружен. Попробуйте повторить запрос через несколько секунд.',
      btnText: 'Повторить',
      btnHref: '#retry',
      reload: true
    }
  };

  const codeEl = document.getElementById('errorCodeText');
  const badgeEl = document.getElementById('errorBadge');
  const titleEl = document.getElementById('errorTitle');
  const descEl = document.getElementById('errorDesc');
  const primaryBtn = document.getElementById('errorPrimaryBtn');

  const params = new URLSearchParams(window.location.search);
  const requested = params.get('code');
  if (requested && ERROR_STATES[requested]) {
    const cfg = ERROR_STATES[requested];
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
  }

  if (primaryBtn) {
    primaryBtn.addEventListener('click', function (e) {
      if (primaryBtn.dataset.reload === '1') {
        e.preventDefault();
        window.location.reload();
      }
    });
  }
})();
