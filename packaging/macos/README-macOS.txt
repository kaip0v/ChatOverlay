ChatOverlay for macOS (Universal arm64 + x64)
=============================================

1. Установка / Install
----------------------
Перетащите ChatOverlay.app в папку Программы (Applications).
Drag ChatOverlay.app into the Applications folder.

2. Обход Gatekeeper (если нет подписи Apple Developer ID)
--------------------------------------------------------
Так как сборка пока не подписана платным сертификатом Apple:
- При первом запуске нажмите Control + клик (ПКМ) по ChatOverlay.app -> «Открыть».
- Если macOS пишет «Файл повреждён» или «Не удаётся проверить разработчика»,
  откройте Терминал (Terminal) и выполните:
    xattr -cr /Applications/ChatOverlay.app
  После этого приложение откроется обычным двойным кликом.

English:
- Right-click (or Control+click) ChatOverlay.app -> Open -> Open.
- If macOS warns the app is damaged/unverified, run in Terminal:
    xattr -cr /Applications/ChatOverlay.app

3. Разрешения (для работы оверлея поверх Roblox)
------------------------------------------------
Откройте: Системные настройки -> Конфиденциальность и безопасность:
- «Универсальный доступ» (Accessibility) — включите ChatOverlay
- «Мониторинг ввода» (Input Monitoring) — включите ChatOverlay (нужно для клавиши /)
Если Roblox открыт в нативном полноэкранном режиме (отдельный Space), переключите его в оконный / borderless режим.

4. Обновления и обратная связь / Updates & Support
--------------------------------------------------
На macOS новые версии скачиваются вручную с сайта https://chatoverlay.online/?download=macos
(клиент уведомит о выходе обновления и откроет страницу загрузки в браузере).
Если нашли ошибку:
- GitHub Issues: https://github.com/kaip0v/ChatOverlay/issues
- Telegram: https://t.me/getoverlay?direct
