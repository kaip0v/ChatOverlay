# Руководство по адаптации ChatOverlay под macOS и Linux

> Документ описывает архитектуру портирования клиента **ChatOverlay** на **macOS** и **Linux**, требования к сборке (CI/CD и локально), ограничения операционных систем, обновление схемы релизов и оптимальный UX скачивания на сайте `chatoverlay.online`.

---

## 1. Что уже готово и что нужно дописать

Проект изначально спроектирован с чётким разделением на общую логику и системный слой:

### Общий код (переписывать не нужно, ~85–90% клиента)
* **`shared/`** — протокол WebSocket/MessagePack (`protocol.rs`), санитизация (`sanitize.rs`), структура манифеста обновлений (`UpdateManifest`).
* **`server/`** — бэкенд, БД, веб-портал и админ-панель. Потребуется только расширить маршруты раздачи релизов и формат манифеста обновлений (раздел 5).
* **`client/src/` (кроссплатформенные модули):**
  * `ui.rs` — весь интерфейс чата, настроек, ретро/обычный стили, меню `⋯`, ЛС, группы, рендер ников/градиентов (`egui` / `eframe`).
  * `net.rs` — сетевой клиент (HTTPS + WSS/MessagePack).
  * `emoji.rs`, `logger.rs`, `blur.rs` (GL-шейдеры `glow`), `config.rs` (кроме функции автозапуска).
  * `client/build.rs` — уже отключает Windows-ресурсы (`app.rc`) при `CARGO_CFG_TARGET_OS != "windows"`.

### Платформенно-зависимые модули в `client/src/`

Сейчас они реализованы только под `#[cfg(windows)]` (во многих уже есть пустые заглушки `#[cfg(not(windows))]`):

| Модуль | Что делает на Windows | Что нужно для macOS | Что нужно для Linux |
| :--- | :--- | :--- | :--- |
| **`win32.rs`** | Прозрачное `HWND_TOPMOST` окно, по-элементный `WS_EX_TRANSPARENT`, `GetCursorPos`, горячая клавиша `/`, трекинг окна Roblox. | **Новый модуль `macos.rs`**: `NSWindow` (`NSFloatingWindowLevel` / `ScreenSaverWindowLevel`), `ignoresMouseEvents` (динамический hit-test), `CGWindowListCopyWindowInfo`, глобальный event tap / hotkey (`/`). | **Новый модуль `linux.rs`**: для **X11** — `XShapeCombineRectangles` для click-through, `_NET_WM_STATE_ABOVE`, трекинг окна через X11/EWMH, XInput2 для `/`. *(См. ограничения Wayland в разделе 2)*. |
| **`game_adapter.rs`** | Читает `%LOCALAPPDATA%\Roblox\logs\*.log` и `appStorage.json`. | Искать логи в `~/Library/Logs/Roblox/` и данные в `~/Library/Application Support/Roblox/`. Сам парсер строк логов **общий**. | Нативного Roblox нет; искать логи **Sober** (Flatpak: `~/.var/app/org.vinegarhq.Sober/data/sober/roblox/logs/` и варианты пути) + поддержать ручной выбор папки в настройках. |
| **`tray.rs`** | Win32 `Shell_NotifyIconW`. | `NSStatusBar` / крейт `tray-icon` (иконка в верхнем меню-баре). | StatusNotifierItem / `ksni` или крейт `tray-icon` (AppIndicator). |
| **`hwid.rs`** | `MachineGuid` (реестр) + серийник тома `C:\`. | `IOPlatformUUID` (через `ioreg` или IOKit). | `/etc/machine-id` (с fallback на `/var/lib/dbus/machine-id`). |
| **`discord_rpc.rs`** | `\\.\pipe\discord-ipc-0..9` + fallback `ws://127.0.0.1:6463..6472`. | Unix domain socket `$TMPDIR/discord-ipc-0..9` и `/tmp/discord-ipc-0..9` + уже готовый WS fallback. | Unix socket `$XDG_RUNTIME_DIR/discord-ipc-0..9` (и подпути Flatpak/Snap `app/com.discordapp.Discord/discord-ipc-N`) + WS fallback. |
| **`ui.rs` (`open_external_url`)** | `ShellExecuteW`. | `Command::new("open").arg(url)` (сейчас под `not(windows)` стоит `xdg-open`, для macOS нужно разделить `target_os = "macos"` и `"linux"`). | `xdg-open` (уже написано в `#[cfg(not(windows))]`). |
| **`i18n.rs`** | `GetUserDefaultUILanguage()`. | В macOS GUI-приложениях `LANG` часто пустой; читать `AppleLanguages` (`defaults read -g AppleLanguages` или `NSLocale`). | `LC_ALL` → `LC_MESSAGES` → `LANG` (уже частично есть). |
| **`config.rs` (`autostart`)** | Реестр `HKCU\...\Run`. | `~/Library/LaunchAgents/online.chatoverlay.plist`. | `~/.config/autostart/chatoverlay.desktop`. |
| **`config.rs` (`keyring`)** | Windows Credential Manager (`keyring = "3"`). | Включить фичу `apple-native` у `keyring` (macOS Keychain). | Включить `sync-secret-service` / `crypto-rust` (или использовать уже готовый файл `device_key` если D-Bus keyring недоступен). |
| **`updater.rs`** | Подмена `.exe` через `.old` / `.new` и перезапуск. | Скачивание нового `.app`/архива, проверка SHA-256 + Ed25519, атомарная замена бандла `.app` (или открытие инструкции/установщика при правах `/Applications`). | Скачивание нового `AppImage`/бинарника, проверка SHA-256 + Ed25519, `chmod +x` и замена файла по аналогии с Windows. |

### Рекомендуемый рефакторинг перед портированием
Вынести интерфейс из `win32.rs` в единый платформенный модуль:
* `client/src/platform/mod.rs` — общий типаж/структура `PlatformOverlay` и `TargetWindowState`;
* `client/src/platform/windows.rs` — текущий `win32.rs` без изменения логики;
* `client/src/platform/macos.rs` — реализация на AppKit/CoreGraphics;
* `client/src/platform/linux.rs` — реализация на X11 (+ graceful fallback при Wayland).

---

## 2. Критичные ограничения macOS и Linux (прочитать до начала кода)

### Особенности macOS
1. **Две архитектуры CPU:**
   * **Apple Silicon (M1/M2/M3/M4)** — `aarch64-apple-darwin`.
   * **Intel Mac** — `x86_64-apple-darwin`.
   * Удобнее всего склеивать оба бинарника утилитой `lipo` в **один Universal Binary** (`ChatOverlay.dmg`), чтобы пользователю не приходилось угадывать процессор.
2. **Системные разрешения (Privacy & Security):**
   * Для отслеживания положения окна Roblox, координат курсора поверх других программ и глобальной горячей клавиши `/` macOS требует вручную выдать права **Accessibility (Универсальный доступ)** и **Input Monitoring (Мониторинг ввода)** в *Системных настройках*.
   * В оверлее нужно сделать понятную кнопку/подсказку «Выдать разрешение Accessibility», если API возвращает отказ.
3. **Нативный полноэкранный режим (Spaces):**
   * Если развернуть игру зелёной кнопкой macOS в отдельный Space, система изолирует полноэкранное пространство. Окно оверлея должно иметь `NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary` и уровень `NSStatusWindowLevel` / `NSScreenSaverWindowLevel`, а в подсказке к настройкам стоит рекомендовать оконный или borderless-режим при проблемах с Metal fullscreen.
4. **Gatekeeper и цифровая подпись (Notarization):**
   * Без платного аккаунта Apple Developer ($99/год) и нотаризации macOS при запуске скачанного из интернета `.app` / `.dmg` показывает жёсткую блокировку (*«Файл повреждён»* или *«Неизвестный разработчик»* из-за карантина `com.apple.quarantine`).
   * В идеале настроить `codesign` + `xcrun notarytool` в CI; если подписи временно нет — на сайте рядом со ссылкой должна быть инструкция по первому запуску (`ПКМ → Открыть` или `xattr -cr`).

### Особенности Linux
1. **X11 против Wayland (главный технический барьер):**
   * **На X11** оверлей реализуется полноценно: прозрачность через ARGB visual, `always on top`, по-элементный click-through через расширение **XShape** (`XShapeCombineRectangles` с типом `ShapeInput`), чтение геометрии окна игры через EWMH (`_NET_CLIENT_LIST`, `_NET_ACTIVE_WINDOW`) и глобальный перехват `/` через XInput2.
   * **На Wayland** модель безопасности намеренно запрещает сторонним окнам:
     * узнавать координаты и размеры чужих окон;
     * позиционировать себя поверх окна игры в произвольной точке экрана;
     * делать избирательный click-through поверх чужого приложения или перехватывать глобальные клавиши без системного диалога.
   * **Вывод для документации/сайта:** полноценный автоматический оверлей поверх игры на Linux гарантированно работает в **X11-сессии** (или через **XWayland** / **Gamescope**). На чистом Wayland возможен только режим отдельного окна / прикреплённого виджета без автопривязки к геометрии окна игры, либо запуск клиента под XWayland (`WINIT_UNIX_BACKEND=x11`).
2. **Roblox на Linux:**
   * Официального нативного клиента Roblox для Linux нет. Пользователи играют через **Sober** (Flatpak) или реже через Wine/Vinegar.
   * При запуске в Flatpak логи Sober лежат внутри `~/.var/app/org.vinegarhq.Sober/data/sober/roblox/logs/`. При тестировании нужно убедиться, какой именно формат логов пишет Sober (обычно это стандартный Roblox engine log, совпадающий по маркерам с `game_adapter.rs`).
3. **Совместимость `glibc`:**
   * Собирать релизный Linux-бинарник нужно на **Ubuntu 22.04 LTS** (или в контейнере со старым `glibc`, например 2.35), иначе сборка с Ubuntu 24.04 не запустится на Debian 12, SteamOS и более старых дистрибутивах.

---

## 3. Что нужно для сборки (локально и через GitHub Actions)

Собирать нативные оверлей-приложения с привязкой к AppKit (macOS) и X11/GL (Linux) прямо с одной Windows-машины неудобно (а macOS-сборка без macOS SDK и линковщика Apple официально невозможна).

**Оптимальная схема:** единый workflow `.github/workflows/release.yml` на **GitHub Actions**, который при создании тега `v*` параллельно собирает и подписывает все платформы из одной кодовой базы.

### Матрица сборок и зависимости

| Платформа | Раннер CI | Целевой таргет Rust | Выходной артефакт | Системные пакеты / инструменты |
| :--- | :--- | :--- | :--- | :--- |
| **Windows x64** | `windows-latest` | `x86_64-pc-windows-msvc` | `ChatOverlay.exe` | MSVC Build Tools, Windows SDK (`rc.exe`, уже используется в `tools/build-release.ps1`). |
| **macOS ARM64** | `macos-14` / `macos-latest` | `aarch64-apple-darwin` | `ChatOverlay-macos-universal-beta.dmg` *(или `.tar.gz`)* | Xcode CLT, `lipo` (для склейки ARM64 + x64), `hdiutil`, `iconutil`, ad-hoc `codesign`. |
| **macOS Intel** | `macos-13` или `macos-14` | `x86_64-apple-darwin` | *(склеивается в Universal)* | `rustup target add x86_64-apple-darwin aarch64-apple-darwin`. |
| **Linux x64** | `ubuntu-22.04` | `x86_64-unknown-linux-gnu` | `ChatOverlay-linux-x86_64-beta.AppImage` + `.tar.gz` | `build-essential`, `pkg-config`, `libx11-dev`, `libxi-dev`, `libxext-dev`, `libxfixes-dev`, `libxrandr-dev`, `libxcursor-dev`, `libgl1-mesa-dev`, `libdbus-1-dev`, `libwayland-dev`, `libxkbcommon-dev`, `appimagetool`. |

### Секреты сборки (CI / Environment Variables)
`client/build.rs` уже считывает эти переменные окружения и вшивает их в бинарник при компиляции:
* `CHATOVERLAY_BUILD_CODE` — секретный код официальной сборки (32–128 символов, должен быть прописан в `ALLOWED_BUILD_CODES` на сервере).
* `CHATOVERLAY_API_BASE` — `https://chatoverlay.online`.
* `CHATOVERLAY_WS_URL` — `wss://chatoverlay.online/ws`.
* `CHATOVERLAY_DISCORD_APP_ID` — ID Discord-приложения (`1582899016533020826`).
* `CHATOVERLAY_UPDATE_PUBLIC_KEY` — публичный ключ Ed25519 (hex, 64 символа).
* `CHATOVERLAY_RELEASE_SIGNING_KEY` — приватный ключ Ed25519 (base64 PKCS#8), используется утилитой `release-signer` для подписи **каждого** платформенного файла.

---

## 4. Скачивание на сайте: автоопределение ОС vs окно выбора

### Нужно ли автоопределение или окно выбора?
**Лучший вариант — совместить оба подхода («Умная главная кнопка + модальное окно выбора платформы»):**

1. **Автоопределение ОС по умолчанию (для 90% пользователей — 1 клик):**
   * На главной странице ([home.html](file:///D:/other/razrabotka/ChatOverlay/server/src/home.html) + [home.js](file:///D:/other/razrabotka/ChatOverlay/server/src/home.js)) скрипт сразу при загрузке определяет ОС посетителя и подставляет нужный текст и действие для главной кнопки `#btnDownloadExe`:
     * **Windows:** `Скачать для Windows (.exe)` → сразу запускает скачивание `ChatOverlay.exe` без лишних всплывающих окон (сохраняется текущий быстрый сценарий).
     * **macOS:** `Скачать для macOS (.dmg)` →
       * если собирается **Universal Binary**, качает один общий `.dmg` сразу в 1 клик;
       * если раздельные сборки (ARM64 и Intel), открывает компактное окно выбора архитектуры (почему это нужно — см. ниже).
     * **Linux:** `Скачать для Linux (.AppImage)` → скачивает `.AppImage` (или открывает окно с выбором `.AppImage` / `.tar.gz` и короткой подсказкой `chmod +x` + X11/Sober).
     * **Android / iOS (телефоны):** не предлагает качать `.exe`! Главная кнопка меняет текст на `Открыть веб-чат (/sessions)`, а рядом ссылка `Скачать для ПК`.

2. **Окно выбора платформы (модалка) — когда нужно и зачем:**
   * Прямо под главной кнопкой (в блоке `.hero-meta` или отдельной ссылкой `Другие платформы: Windows · macOS · Linux`) размещается кнопка **«Все платформы и версии»**.
   * По клику открывается единое тёмное модальное окно в стиле сайта с карточками:
     * **Windows 10/11 (x64)** — `ChatOverlay.exe` (размер, версия, без установщика);
     * **macOS (Apple Silicon M1–M4 / Intel)** — `.dmg` + 2 строки о разрешении Accessibility;
     * **Linux (x64, X11 / Sober)** — `.AppImage` / `.tar.gz` + команда запуска;
     * **Веб-версия (телефоны и браузер)** — ссылка на `/sessions`.
   * Зачем это обязательно даже при автоопределении:
     1. Пользователь часто заходит с телефона или чужого ПК, чтобы скачать версию для дома.
     2. **Важное ограничение браузеров на macOS:** Safari и Firefox (а также Chrome без Client Hints) возвращают `navigator.platform === "MacIntel"` даже на новых MacBook с чипом M1/M2/M3/M4! То есть **браузер не может надёжно отличить Apple Silicon от Intel**. Поэтому для Mac нужно либо делать **Universal Binary** (один `.dmg` для всех), либо в окне выбора показывать две кнопки: `Apple Silicon (M1–M4)` и `Intel Mac`.
     3. На Linux браузер не знает дистрибутив пользователя (Ubuntu/Arch/Fedora/SteamOS) и используемую сессию (X11/Wayland), поэтому универсальный `AppImage` + краткая памятка в модальном окне избавят от вопросов в поддержке.

### Пример логики автоопределения ОС на фронтенде (для `home.js`)
```js
async function detectClientOs() {
  // 1. Современный API (Chrome / Edge / Opera) — умеет отдавать и архитектуру
  if (navigator.userAgentData && navigator.userAgentData.getHighEntropyValues) {
    try {
      const hints = await navigator.userAgentData.getHighEntropyValues(['platform', 'architecture']);
      const p = String(hints.platform || '').toLowerCase();
      if (p === 'windows') return { os: 'windows', arch: hints.architecture || 'x86_64' };
      if (p === 'macos') return { os: 'macos', arch: hints.architecture || 'unknown' };
      if (p === 'linux') return { os: 'linux', arch: hints.architecture || 'x86_64' };
      if (p === 'android') return { os: 'mobile', arch: 'arm' };
    } catch (_) {}
  }

  // 2. Fallback для Safari / Firefox / мобильных браузеров
  const ua = (navigator.userAgent || '').toLowerCase();
  const plat = (navigator.platform || '').toLowerCase();
  if (/android|iphone|ipad|ipod/.test(ua)) return { os: 'mobile', arch: 'unknown' };
  if (plat.includes('win') || ua.includes('windows')) return { os: 'windows', arch: 'x86_64' };
  // В Safari на M1-M4 navigator.platform == "MacIntel", поэтому arch === 'unknown'!
  if (plat.includes('mac') || ua.includes('macintosh')) return { os: 'macos', arch: 'unknown' };
  if (plat.includes('linux') || ua.includes('linux')) return { os: 'linux', arch: 'x86_64' };
  return { os: 'windows', arch: 'x86_64' };
}
```

---

## 5. Изменения на сервере и в формате `latest.json` (обратная совместимость)

Сейчас сервер ([server/src/routes/mod.rs](file:///D:/other/razrabotka/ChatOverlay/server/src/routes/mod.rs)) раздаёт только:
* `GET /releases/ChatOverlay.exe`
* `GET /api/update/latest` (отдаёт единый `UpdateManifest` из `releases/latest.json`).

Чтобы **не сломать автообновление уже установленных Windows-клиентов (`v0.1.x`)**, нельзя просто удалить верхние поля `download_url`, `sha256`, `signature` из `UpdateManifest`.

### Рекомендуемый вариант расширения
1. **В `shared/src/protocol.rs` добавить опциональную карту `platforms` в `UpdateManifest`:**
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct PlatformReleaseAsset {
       pub download_url: String,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub mirror_url: Option<String>,
       pub sha256: String,
       pub signature: String,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub size_bytes: Option<u64>,
   }

   pub struct UpdateManifest {
       pub version: String,
       // Поля верхнего уровня остаются для Windows-клиентов (обратная совместимость)
       pub download_url: String,
       pub mirror_url: Option<String>,
       pub sha256: String,
       pub signature: String,
       pub mandatory: bool,
       pub notes: Option<String>,
       pub published_at: Option<String>,
       pub size_bytes: Option<u64>,
       // Новое поле: "windows-x64", "macos-universal", "macos-arm64", "macos-x64", "linux-x64"
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub platforms: Option<std::collections::BTreeMap<String, PlatformReleaseAsset>>,
   }
   ```
   *(Формат подписи `update_signing_payload(version, sha256)` остаётся прежним — каждый бинарник проверяется по собственному `sha256` и `signature`.)*

2. **На сервере (`server/src/routes/mod.rs`) добавить раздачу артефактов:**
   * Оставить `/releases/ChatOverlay.exe` как алиас;
   * Добавить `/releases/{asset}` со строгим белым списком допустимых имён файлов:
     * `ChatOverlay.exe`
     * `ChatOverlay-macos-universal.dmg` (или `ChatOverlay-macos-arm64.dmg` / `ChatOverlay-macos-x64.dmg`)
     * `ChatOverlay-linux-x86_64.AppImage`
     * `ChatOverlay-linux-x86_64.tar.gz`
   * В `/api/web/overview` возвращать `latest_release` со списком доступных платформ (размер и URL каждой сборки), чтобы модальное окно выбора ОС на сайте всегда показывало актуальные версии и размеры файлов.

---

## 6. Пошаговая дорожная карта внедрения

1. **Этап 1 — Рефакторинг платформенного слоя (без изменения функциональности Windows):**
   * Вынести интерфейс из `win32.rs` в `client/src/platform/mod.rs`.
   * Разделить `open_external_url`, `detect_system_lang`, `set_autostart`, пути в `game_adapter.rs` и сокет в `discord_rpc.rs` по `target_os = "windows" / "macos" / "linux"`.
2. **Этап 2 — Реализация под macOS (`macos.rs`):**
   * Прозрачный `NSWindow` поверх окон + динамический `ignoresMouseEvents` (hit-testing).
   * Трекинг окна Roblox (`CGWindowListCopyWindowInfo`), hotkey `/`, экран-подсказка Accessibility.
   * Логи `~/Library/Logs/Roblox/`, локальный `IOPlatformUUID`, Unix-сокет Discord IPC.
3. **Этап 3 — Реализация под Linux (`linux.rs`):**
   * X11: прозрачное окно + `XShapeCombineRectangles` для click-through + EWMH трекинг окна + XInput2 hotkey `/`.
   * Поддержка путей логов **Sober** (Flatpak) + понятное предупреждение при запуске под Wayland.
4. **Этап 4 — CI/CD, сервер и сайт:**
   * Добавить `.github/workflows/release.yml` для параллельной сборки Windows / macOS / Linux.
   * Расширить `UpdateManifest` и `/releases/{asset}` на сервере.
   * Обновить `home.html` / `home.js`: автоопределение ОС для главной кнопки + ссылка/модальное окно выбора платформы.
