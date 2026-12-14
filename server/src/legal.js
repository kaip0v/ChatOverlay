(function () {
  'use strict';

  const tabs = document.querySelectorAll('.legal-tab');
  const panels = document.querySelectorAll('[data-legal-panel]');

  function switchDoc(docKey) {
    tabs.forEach(function (t) {
      const active = t.dataset.legalTab === docKey;
      t.classList.toggle('is-active', active);
      t.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    panels.forEach(function (p) {
      p.classList.toggle('hidden', p.dataset.legalPanel !== docKey);
    });
  }

  tabs.forEach(function (t) {
    t.addEventListener('click', function () {
      const key = t.dataset.legalTab || 'privacy';
      switchDoc(key);
      if (history.replaceState) {
        history.replaceState(null, '', key === 'rules' ? '/rules' : '/privacy');
      }
    });
  });

  if (window.location.pathname === '/rules' || window.location.hash === '#rules') {
    switchDoc('rules');
  }

  const menuToggleBtn = document.getElementById('menuToggleBtn');
  const mobileMenuPanel = document.getElementById('mobileMenuPanel');
  if (menuToggleBtn && mobileMenuPanel) {
    menuToggleBtn.addEventListener('click', function () {
      const h = mobileMenuPanel.classList.toggle('hidden');
      menuToggleBtn.setAttribute('aria-expanded', h ? 'false' : 'true');
    });
  }
})();
