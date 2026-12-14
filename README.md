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
[![Размер](https://img.shields.io/badge/Размер-~14.7_МБ_(Rust)-8A2BE2.svg?style=flat-square&logo=rust&logoColor=white)](https://github.com/kaip0v/ChatOverlay/releases)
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
* **Личные сообщения и упоминания:** нажмите правой кнопкой мыши по сообщению, чтобы упомянуть игрока (`@ник`), написать в ЛС или отправить жалобу.
* **Ролеплей-режим:** поддержка `*действий*`, `/me`, `/b` и `//`.
* **Подстройка под экран:** автоматически масштабируется под Full HD, 2K и 4K, размер текста можно менять в настройках.
* **Автообновления:** при выходе новой версии оверлей сам предложит обновиться в один клик.

---

## Приватность и безопасность

* **Не трогает игру:** никаких инжектов, модов или вмешательства в файлы/память Roblox.
* **Не просит пароль:** доступ к аккаунту Roblox и cookies не используется.
* **Временное хранение для модерации:** история сообщений хранится на сервере 7 дней и автоматически удаляется (при открытой жалобе диалог сохраняется до завершения проверки).
* **Проверенные обновления:** перед установкой новой версии проверяется цифровая подпись разработчика.

---

<a id="для-разработчиков"></a>
<details>
<summary><b>Для разработчиков: сборка из исходников и лицензии</b></summary>

### Структура проекта
* `client/` — нативный Windows-клиент (`eframe` / `egui` + Win32).
* `server/` — сервер (`Axum` + `Tokio` + `SQLite`).
* `shared/` — общий протокол (`MessagePack`) и фильтрация текста.
* `tools/` — утилиты модерации и сборки релизов.

### Сборка на Windows
Требуется Rust (`stable-x86_64-pc-windows-msvc`) и Visual Studio C++ Build Tools:
```powershell
cargo test --workspace
cargo build --release -p chatoverlay-client --bin ChatOverlay
```
По умолчанию самосборка настроена на локальный сервер (`http://127.0.0.1:8080`).

### Лицензии
* Код проекта: [MIT](LICENSE).
* Шрифты и эмодзи: [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

</details>
