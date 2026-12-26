# Руководство по адаптации ChatOverlay под macOS и Linux

> Документ описывает архитектуру портирования клиента **ChatOverlay** на **macOS** и **Linux**, реальную схему сборки в CI/CD (`.github/workflows/build-installers.yml`), ограничения ОС, схему расширенного `latest.json` и будущий UX скачивания на сайте `chatoverlay.online`.
>
> **Текущий статус (Beta, `v0.1.15`):** платформенный слой `client/src/platform/` и сборка Beta-артефактов для **macOS** и **Linux** реализованы и опубликованы в GitHub Releases (`v0.1.15`). Основная Windows-сборка (`ChatOverlay.exe`), сервер на VPS и сайт `chatoverlay.online` при этом не менялись и сохраняют полную совместимость.

---

## 1. Архитектура клиента после реорганизации

Клиент **ChatOverlay** разделён на общий кроссплатформенный код и изолированный слой платформенных адаптеров ОС (`client/src/platform/`):

### Общий код (~85–90% клиента)
* **`shared/`** — протокол WebSocket/MessagePack (`protocol.rs`), санитизация (`sanitize.rs`), структура манифеста обновлений (`UpdateManifest` + опциональная карта `platforms: BTreeMap<String, PlatformReleaseAsset>`).
* **`server/`** — бэкенд, БД, веб-портал и админ-панель (для текущей Beta-версии изменений не требовалось; расширение маршрутов `/releases/{asset}` описано в разделе 5 для будущего выхода из Beta).
* **`client/src/` (универсальные модули):**
  * `ui.rs` — интерфейс чата, настроек, ретро/обычный стили, меню `⋯`, ЛС, группы, рендер ников/градиентов (`egui` / `eframe`).
  * `net.rs` — сетевой клиент (HTTPS + WSS/MessagePack).
  * `emoji.rs`, `logger.rs`, `blur.rs` (GL-шейдеры `glow`), `main.rs`, `bin/release_signer.rs`.
  * `client/build.rs` — автоматически отключает Windows-ресурсы (`app.rc`) при `CARGO_CFG_TARGET_OS != "windows"`.

### Платформенно-зависимый слой (`client/src/platform/` и адаптеры)

Прежние Windows-модули `win32.rs` и `tray.rs` заменены на единый слой [`client/src/platform/mod.rs`](client/src/platform/mod.rs) с четырьмя реализациями:

| Область | Windows (`platform/windows.rs`) | macOS (`platform/macos.rs`) | Linux (`platform/linux.rs`) | Stub (`platform/stub.rs`) |
| :--- | :--- | :--- | :--- | :--- |
| **Окно, клик-сквозь, трей** | Win32 (`WS_EX_LAYERED` / `TRANSPARENT`, DWM blur, `Shell_NotifyIconW`, hotkey `/`). | `NSWindow` (`ignoresMouseEvents`, Cocoa/AppKit), CoreGraphics watcher + `NSStatusBar` + меню. | X11/XWayland (`XFixes` click-through, EWMH `_NET_WM_STATE`, трекинг окна) + безопасный Wayland fallback. | Безопасная заглушка без паник для тестов и прочих целей. |
| **`game_adapter.rs`** | `%LOCALAPPDATA%\Roblox\logs\*.log` и `appStorage.json`. | `~/Library/Logs/Roblox/` и `~/Library/Application Support/Roblox/` (общий парсер строк). | **Sober** (Flatpak `~/.var/app/org.vinegarhq.Sober/data/sober/roblox/logs/` и XDG-варианты). | — |
| **`hwid.rs`** | `MachineGuid` (реестр) + серийник тома `C:\`. | `IOPlatformUUID` через `ioreg` / IOKit + SHA-256. | `/etc/machine-id` (fallback `/var/lib/dbus/machine-id`) + SHA-256. | Статичный fallback без дегенеративных ID. |
| **`discord_rpc.rs`** | `\\.\pipe\discord-ipc-0..9` + loopback WS `127.0.0.1:6463..6472`. | Unix socket `$TMPDIR/discord-ipc-0..9` / `/tmp` + WS fallback. | Unix socket `$XDG_RUNTIME_DIR/discord-ipc-0..9` (включая Flatpak/Snap) + WS fallback. | — |
| **`i18n.rs`, URL, `config.rs`** | `GetUserDefaultUILanguage()`, `ShellExecuteW`, Registry `Run`, DPAPI `keyring`. | `AppleLanguages` (`defaults`), `open` (с проверкой `http/https`), `~/Library/LaunchAgents/*.plist`, Keychain / fallback `0600`. | `LC_ALL`/`LANG`, `xdg-open`, `~/.config/autostart/chatoverlay.desktop`, Secret Service / fallback `0600`. | — |
| **`updater.rs`** | Проверка MZ + SHA-256 + Ed25519, `.old` swap + перезапуск. | Проверка Mach-O + SHA-256 + Ed25519; защита `.app`-бандла при обновлении. | Проверка ELF + SHA-256 + Ed25519, `chmod 0755` + `.old`/`.new` swap. | — |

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

**Реализованная схема:** workflow [`.github/workflows/build-installers.yml`](.github/workflows/build-installers.yml) на **GitHub Actions** (`workflow_dispatch` или при теге `v*`) параллельно гоняет тесты, собирает и упаковывает все три платформы из одной кодовой базы. Для уже существующего тега (например, `v0.1.15`) он аккуратно прикрепляет `-beta`-сборки macOS/Linux к релизу, не перезаписывая подписанный `ChatOverlay.exe` и `latest.json`; для нового тега `v*` создаёт полный релиз.

### Матрица сборок и зависимости

| Платформа | Раннер CI | Целевой таргет Rust | Выходные артефакты (Beta) | Системные пакеты / инструменты |
| :--- | :--- | :--- | :--- | :--- |
| **Windows x64** | `windows-latest` | `x86_64-pc-windows-msvc` | `ChatOverlay.exe` + `latest.json` | MSVC Build Tools, Windows SDK (`rc.exe`, локально через `tools/build-release.ps1`). |
| **macOS Universal (ARM64 + Intel)** | `macos-15-intel` (`MACOSX_DEPLOYMENT_TARGET=12.0`) | `aarch64-apple-darwin` + `x86_64-apple-darwin` | `ChatOverlay-macos-universal-beta.dmg` + `.app.tar.gz` + `.sha256` | Xcode CLT, `lipo`, `sips`, `iconutil`, `hdiutil`, ad-hoc `codesign --sign -`. |
| **Linux x64** | `ubuntu-22.04` | `x86_64-unknown-linux-gnu` | `ChatOverlay-linux-x86_64-beta.AppImage` + `.tar.gz` (с `run-x11.sh`) + `.sha256` | `build-essential`, `pkg-config`, `libx11-dev`, `libxi-dev`, `libxext-dev`, `libxfixes-dev`, `libxrandr-dev`, `libxcursor-dev`, `libgl1-mesa-dev`, `libdbus-1-dev`, `libwayland-dev`, `libxkbcommon-dev`, `appimagetool` v1.9.0 (проверяется по SHA-256). |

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

## 6. Дорожная карта внедрения (актуальный статус)

1. **Этап 1 — Рефакторинг платформенного слоя `[выполнено]`:**
   * Логика ОС вынесена из `win32.rs` / `tray.rs` в `client/src/platform/{mod,windows,macos,linux,stub}.rs`.
   * Модули `open_external_url`, `i18n.rs`, `autostart`, `game_adapter.rs`, `discord_rpc.rs`, `hwid.rs`, `logger.rs` и `updater.rs` разделены по ОС с сохранением прежнего поведения Windows.
2. **Этап 2 — Реализация под macOS (`macos.rs`) `[выполнено, в Beta-тесте]`:**
   * Прозрачный `NSWindow` поверх окон + динамический `ignoresMouseEvents` и трей `NSStatusBar`.
   * CoreGraphics трекинг окна Roblox и курсора, hotkey `/`, подсказка про Accessibility/Input Monitoring, логи `~/Library/Logs/Roblox/`, `IOPlatformUUID`, Unix-сокет Discord IPC.
3. **Этап 3 — Реализация под Linux (`linux.rs`) `[выполнено, в Beta-тесте]`:**
   * X11 / XWayland: прозрачное окно + `XFixes` click-through + EWMH трекинг окна + перехват `/` + `run-x11.sh` / `AppRun`.
   * Поддержка путей логов **Sober** (Flatpak / XDG), `/etc/machine-id` и информативное уведомление при чистом Wayland.
4. **Этап 4 — CI/CD, тестирование, сервер и сайт `[частично выполнено]`:**
   * `[x]` Добавлен `.github/workflows/build-installers.yml` и файлы упаковки `packaging/{macos,linux}/*`; все 3 джобы собираются и проходят тесты; Beta-установщики опубликованы в GitHub Release `v0.1.15`.
   * `[x]` В `shared/src/protocol.rs` и `client/src/updater.rs` добавлены `UpdateManifest.platforms` и проверка целевого формата бинарника.
   * `[ ]` Живое Beta-тестирование на реальных машинах с macOS (Apple Silicon / Intel) и Linux (Sober / X11 / XWayland).
   * `[ ]` После успешного Beta-теста: расширить маршруты `/releases/{asset}` на сервере, добавить автоопределение ОС и окно выбора платформ в `home.html` / `home.js` и выпустить общий релиз `v0.1.16` на всех платформах (включая обновлённый `ChatOverlay.exe` и `latest.json` на VPS).
