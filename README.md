<p align="center">
  <img src="assets/logo/chatoverlay-app-icon.svg" alt="ChatOverlay" width="72" height="72" />
</p>

<h1 align="center">ChatOverlay</h1>

<p align="center">
  Удобный игровой чат поверх окна Roblox для Windows 10/11.<br/>
  Один файл <b>ChatOverlay.exe</b> — скачал, запустил и общаешься.
</p>

<p align="center">
  <a href="https://github.com/kaip0v/ChatOverlay/releases/latest"><b>Скачать ChatOverlay.exe (последняя версия)</b></a>
</p>

<div align="center">

[![Платформа](https://img.shields.io/badge/Платформа-Windows-0078D4.svg?style=flat-square&logo=windows&logoColor=white)](README.md)
[![Сеть](https://img.shields.io/badge/Сеть-VPN_не_нужен-2ea44f.svg?style=flat-square&logo=shield&logoColor=white)](README.md)
[![Размер](https://img.shields.io/badge/Размер-~16.8_МБ_(Rust)-8A2BE2.svg?style=flat-square&logo=rust&logoColor=white)](https://github.com/kaip0v/ChatOverlay/releases)
[![Лицензия](https://img.shields.io/badge/Лицензия-MIT-informational.svg?style=flat-square)](LICENSE)

<p align="center">
  <a href="#как-начать">Как начать</a> •
  <a href="#как-это-выглядит">Скриншоты</a> •
  <a href="#что-умеет-chatoverlay">Возможности</a> •
  <a href="#приватность-и-безопасность">Безопасность</a> •
  <a href="#для-разработчиков">Для разработчиков</a>
</p>

</div>

---

## Как начать

1. Скачайте **`ChatOverlay.exe`** из раздела [**Releases**](https://github.com/kaip0v/ChatOverlay/releases/latest).
2. Запустите файл и откройте Roblox — чат сам появится поверх игры и подключится к вашему серверу.
3. Нажмите **`/`** (или **`.`** в русской раскладке), чтобы написать сообщение, и **`Enter`** для отправки.

> **Если Windows Defender / SmartScreen показывает предупреждение:**  
> Это нормально для новых программ без платной цифровой подписи Microsoft — система предупреждает о любом незнакомом `.exe` из интернета (особенно у оверлеев, которые отслеживают клавишу `/` для открытия чата).  
> Если вы скачали файл с официального раздела **Releases**, нажмите **«Подробнее» → «Выполнить в любом случае»**. Весь код открыт в этом репозитории и доступен для проверки.

### Бета-версии для macOS и Linux (Experimental / Beta)

Сборки для **macOS** и **Linux** сейчас находятся в **тестовой (Beta) стадии** и публикуются в разделе [**Releases**](https://github.com/kaip0v/ChatOverlay/releases/latest) рядом с основной Windows-версией:

* **macOS 12+ (Apple Silicon M1–M4 и Intel):** `ChatOverlay-macos-universal-beta.dmg` (или `.app.tar.gz`)  
  *Без платной подписи Apple при первом запуске откройте приложение через **ПКМ (Control + клик) → Открыть** или выполните `xattr -cr /Applications/ChatOverlay.app`, а также выдайте разрешения **Универсальный доступ (Accessibility)** и **Мониторинг ввода (Input Monitoring)** в Системных настройках. Игру рекомендуется запускать в оконном или borderless-режиме.*
* **Linux (x86_64):** `ChatOverlay-linux-x86_64-beta.AppImage` (или `.tar.gz`)  
  *Сделайте файл исполняемым (`chmod +x ChatOverlay-linux-x86_64-beta.AppImage`) и запустите. Оверлей автоматически использует `X11 / XWayland` при наличии `DISPLAY` и ищет логи **Sober** (Flatpak / XDG). На чистом Wayland без XWayland позиционирование поверх окон игры ограничено.*

Если при тестировании macOS или Linux-сборок вы нашли баг или что-то работает некорректно, пожалуйста, напишите в [**GitHub Issues**](https://github.com/kaip0v/ChatOverlay/issues) или в [**техническую поддержку в Telegram**](https://t.me/getoverlay?direct).

---

## Как это выглядит

<table>
  <tr>
    <td align="center" width="50%">
      <img src="assets/screenshots/chat-passive.png" alt="Чат поверх игры" width="100%" /><br/>
      <sub>Прозрачный чат поверх игры — клики проходят сквозь фон</sub>
    </td>
    <td align="center" width="50%">
      <img src="assets/screenshots/chat-input.png" alt="Ввод сообщения" width="100%" /><br/>
      <sub>Ввод сообщений и подсветка упоминаний <code>@ник</code></sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="assets/screenshots/chat-emoji.png" alt="Подсказки эмодзи" width="100%" /><br/>
      <sub>Подсказки эмодзи по <code>:названию:</code></sub>
    </td>
    <td align="center" width="50%">
      <img src="assets/screenshots/chat-settings.png" alt="Настройки оверлея" width="100%" /><br/>
      <sub>Настройки профиля, значков и ролеплей-режима</sub>
    </td>
  </tr>
</table>

---

## Что умеет ChatOverlay

* **Не мешает играть:** когда вы не пишете и не наводите мышку на чат, клики свободно проходят в игру.
* **Чат вашего сервера:** общайтесь с игроками, которые находятся с вами на одном игровом сервере.
* **Единое меню чатов (`⋯`), ЛС и группы:** в правом верхнем углу чата собраны общий чат, личные переписки (со скрытием диалогов и автоочисткой через 7 дней неактивности) и закрытые группы до 20 участников по приглашениям с живыми статусами онлайна в игре.
* **Два стиля чата («Обычный» и «Ретро»):** в разделе `Настройки → Вид` можно выбрать современный безрамочный интерфейс или классический ретро-стиль со шрифтом Source Sans 3, никами в `[скобках]` (включая префиксы, бейджи и галочки внутри) и серой строкой ввода со счётчиком символов.
* **Удобный веб-чат и мобильная версия (`/sessions`):** общайтесь со своего сервера с ПК или телефона — на мобильных устройствах реализован раздельный двухэкранный режим (список серверов ↔ окно чата) с кнопкой возврата.
* **Личные сообщения и упоминания:** нажмите правой кнопкой мыши по сообщению или введите `/pm ник` (с автодополнением по `Tab`), чтобы упомянуть игрока (`@ник`), написать в ЛС или отправить жалобу.
* **Ролеплей-режим:** поддержка `*действий*`, `/me`, `/b` и `//`.
* **Discord Rich Presence (по желанию):** включён по умолчанию (переключатель находится в настройках оверлея) — показывает текущую игру, её иконку, счётчик участников ChatOverlay на сервере и кнопки со ссылками на сайт и новости; на скрытых серверах детали сервера не раскрываются.
* **Язык интерфейса (RU / EN):** автоматически подстраивается под язык системы (Windows / macOS / Linux) или переключается вручную в настройках.
* **Подстройка под экран:** автоматически масштабируется под Full HD, 2K и 4K, размер текста можно менять в настройках.
* **Автообновления:** при выходе новой версии оверлей сам предложит обновиться в один клик.

---

## Приватность и безопасность

* **Не трогает игру:** никаких инжектов, модов или вмешательства в файлы/память Roblox.
* **Не просит пароль:** доступ к аккаунту Roblox и cookies не используется.
* **Изоляция истории серверов:** переписка на игровом сервере живёт в оперативной памяти только пока на нём есть игроки — после выхода всех участников заново в игру старые сообщения не подгружаются. Для разбора жалоб модерацией история хранится на сервере 7 дней и автоматически удаляется (при открытой жалобе диалог удерживается до завершения проверки).
* **Обезличенная игровая статистика (без текстов):** для будущих персональных итогов года в кабинете учитываются только компактные счётчики времени в игре, любимых игр и совместных сессий — тексты переписок туда не попадают.
* **Проверенные обновления:** перед установкой новой версии проверяется цифровая подпись разработчика.

---

<a id="для-разработчиков"></a>
<details>
<summary><b>Для разработчиков: сборка из исходников и лицензии</b></summary>

### Структура и файлы для сборки
* **Корень workspace:** `Cargo.toml`, `Cargo.lock`, `.cargo/config.toml`
* **Общий протокол и фильтрация (`shared/`):**
  * `shared/Cargo.toml`, `shared/src/lib.rs`, `shared/src/protocol.rs`, `shared/src/sanitize.rs`
* **Клиент (`client/` → `ChatOverlay.exe`, экспериментальные сборки macOS/Linux через GitHub Actions):**
  * Сборка и манифест: `client/Cargo.toml`, `client/build.rs`, `client/assets/app.rc`, `tools/build-release.ps1`, `.github/workflows/build-installers.yml`, `packaging/{macos,linux}/*`
  * Универсальный код клиента: `client/src/{main,ui,net,blur,game_adapter,discord_rpc,i18n,config,emoji,hwid,logger,updater}.rs`, `client/src/bin/release_signer.rs`
  * Платформенные адаптеры ОС: `client/src/platform/{mod,windows,macos,linux,stub}.rs`
  * Ресурсы: `client/assets/fonts/Montserrat-{Medium,SemiBold}.ttf`, `client/assets/fonts/SourceSans3-{Semibold,Bold}.ttf`, `client/assets/emojis/{twemoji_32.png,twemoji_map.tsv}`, `assets/logo/*`, `assets/badges/*`
* **Сервер и веб-интерфейс (`server/` → `chatoverlay-server`):**
  * Манифест и конфиг: `server/Cargo.toml`, `server/.env.example`
  * Код: `server/src/main.rs`, `server/src/config.rs`, `server/src/state.rs`, `server/src/analytics.rs`, `server/src/db.rs`, `server/src/ws.rs`, `server/src/auth.rs`, `server/src/rate_limit.rs`, `server/src/error.rs`, `server/src/routes/{mod.rs,auth_routes.rs,web_routes.rs,admin_routes.rs}`
  * Встраиваемый веб-интерфейс: `server/src/{web_common,home,sessions,profile,admin_panel,legal,error}.{html,css,js}`, `server/src/report_chat.css`, `server/src/scene-voxel.svg`
  * SQLite-миграции: `server/migrations/0001_init.sql` … `server/migrations/0021_group_chats.sql`
* **Утилиты (`tools/`):** `tools/build-release.ps1`, `tools/mod-console.ps1`, `tools/mod-console.cmd`

### Сборка на Windows
Требуется Rust (`stable-x86_64-pc-windows-msvc`) и Visual Studio C++ Build Tools (а для кросс-сборки сервера под Linux — `cargo-zigbuild` и `zig`):
```powershell
cargo test --workspace
cargo build --release -p chatoverlay-client --bin ChatOverlay
cargo build --release -p chatoverlay-server --bin chatoverlay-server
```
Для Linux-сервера (`x86_64-unknown-linux-musl`):
```powershell
cargo zigbuild --release -p chatoverlay-server --target x86_64-unknown-linux-musl
```
По умолчанию самосборка клиента настроена на локальный сервер (`http://127.0.0.1:8080`).

### Лицензии
* Код проекта: [MIT](LICENSE).
* Шрифты и эмодзи: [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

</details>
