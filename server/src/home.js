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
  const btnLogout = el('btnLogout');

  function setStatus(msg, isError) {
    statusEl.textContent = msg;
    statusEl.classList.toggle('error', Boolean(isError));
  }

  function showAuthed(authed) {
    loginBox.classList.toggle('hidden', authed);
    homeBody.classList.toggle('hidden', !authed);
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

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return '—';
    const mb = bytes / (1024 * 1024);
    return mb >= 1 ? mb.toFixed(1) + ' МБ' : Math.round(bytes / 1024) + ' КБ';
  }

  async function loadOverview() {
    try {
      const data = await api('/api/admin/overview');
      el('liveInGameCount').textContent = String(data.in_game_online ?? 0);
      el('liveRoomsCount').textContent = String(data.active_rooms ?? 0);
      el('liveTotalOnline').textContent = String(data.total_online ?? 0);

      if (data.github_releases_url) {
        el('btnGithubReleases').href = data.github_releases_url;
      }
      if (data.latest_release) {
        const rel = data.latest_release;
        el('relVersion').textContent = 'v' + rel.version;
        el('relSize').textContent = formatBytes(rel.size_bytes);
        el('relNotes').textContent = rel.notes ? ('• ' + rel.notes) : '';
        if (rel.download_url) {
          el('btnDownloadExe').href = rel.download_url;
        }
      }
      setStatus('Админ-сессия активна');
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
    const es = new EventSource('/api/admin/events');
    eventSource = es;
    es.addEventListener('admin_update', (ev) => {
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
    try { await api('/api/admin/logout', { method: 'POST' }); } catch (_) {}
    csrfToken = '';
    sessionStorage.removeItem('co_csrf');
    showAuthed(false);
    setStatus('Требуется ключ администратора');
  }

  async function init() {
    try {
      const sess = await api('/api/admin/session');
      if (sess.authenticated) {
        if (sess.csrf_token) {
          csrfToken = sess.csrf_token;
          sessionStorage.setItem('co_csrf', csrfToken);
        }
        showAuthed(true);
        await loadOverview();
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

  btnLogout.addEventListener('click', logout);
  init();
})();
