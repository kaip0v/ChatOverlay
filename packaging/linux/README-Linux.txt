ChatOverlay for Linux (Beta Build, x86_64)
========================================

1. Запуск AppImage / Running AppImage
-------------------------------------
Сделайте файл исполняемым и запустите:
  chmod +x ChatOverlay-linux-x86_64-beta.AppImage
  ./ChatOverlay-linux-x86_64-beta.AppImage

2. X11 vs Wayland
-----------------
Для корректного прокликивания (click-through) и привязки к окну игры (Sober)
ChatOverlay автоматически выбирает бэкенд X11/XWayland при наличии DISPLAY:
  WINIT_UNIX_BACKEND=x11

На чистом Wayland (без XWayland) позиционирование поверх других окон и
глобальный перехват клавиши / ограничены самой системой.

3. Логи Sober (Roblox)
----------------------
ChatOverlay автоматически ищет логи Sober в:
  ~/.var/app/org.vinegarhq.Sober/data/sober/roblox/logs
  ~/.local/share/sober/roblox/logs

4. Обратная связь / Support
---------------------------
Это тестовая Beta-сборка. Если нашли ошибку:
- GitHub Issues: https://github.com/kaip0v/ChatOverlay/issues
- Telegram: https://t.me/getoverlay?direct
