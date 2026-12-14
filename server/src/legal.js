(() => {
  'use strict';

  const CO = window.CO;
  const tabs = document.querySelectorAll('.legal-tab');
  const panels = document.querySelectorAll('[data-legal-panel]');

  function switchDoc(docKey) {
    tabs.forEach((t) => {
      const active = t.dataset.legalTab === docKey;
      t.classList.toggle('is-active', active);
      t.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    panels.forEach((p) => {
      p.classList.toggle('hidden', p.dataset.legalPanel !== docKey);
    });
  }

  tabs.forEach((t) => {
    t.addEventListener('click', () => {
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

  CO.boot();
})();
