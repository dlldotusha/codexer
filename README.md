<div align="center">
  <img src="assets/readme-hero.svg" alt="codexer — сессии, квоты и маршрутизация в одном терминале" width="100%">
  <br><br>
  <strong>Видеть лимиты. Выбирать вход. Продолжать работу.</strong>
  <p>codexer собирает входы и квоты Codex CLI в одной терминальной панели<br>и направляет запросы через локальный бэкенд.</p>
  <p><a href="#user-content-quickstart"><strong>Начать работу →</strong></a> &nbsp;&nbsp; <a href="#user-content-panel">Посмотреть панель</a> &nbsp;&nbsp; <a href="#user-content-details">Документация</a></p>
  <p><a href="https://github.com/dlldotusha/codexer/releases"><img src="https://img.shields.io/badge/GitHub-Releases-3941FF?style=flat-square" alt="GitHub Releases"></a> <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024-7A9DFF?style=flat-square" alt="Rust 2024"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPLv3-B1A7FF?style=flat-square" alt="AGPLv3"></a></p>
</div>
<br>
<hr>
<br>
<table>
  <tr>
    <td width="33%" valign="top"><sub>01 / МОНИТОРИНГ</sub><h3>Квоты перед глазами</h3><p>Пять часов и семь дней, время сброса и возраст снимка для каждого входа.</p></td>
    <td width="33%" valign="top"><sub>02 / УПРАВЛЕНИЕ</sub><h3>Выбор в одно нажатие</h3><p>Добавляйте входы, переключайтесь между ними и обновляйте квоты с клавиатуры.</p></td>
    <td width="33%" valign="top"><sub>03 / МАРШРУТИЗАЦИЯ</sub><h3>Работа продолжается</h3><p>Локальный бэкенд выбирает доступный вход и может повторить запрос при явном исчерпании квоты.</p></td>
  </tr>
</table>
<br>
<h2 id="panel">Одна панель для всех входов</h2>
<p>Откройте codexer, чтобы увидеть состояние отдельно добавленных входов. Панель можно закрыть — фоновый процесс продолжит работу.</p>
<div align="center">
  <img src="assets/panel-demo.png" width="900" alt="Демонстрационная панель codexer с входами, остатками квот и временами сброса">
  <p><sub>Демонстрационный режим · вымышленные данные</sub></p>
</div>
<br>
<h2 id="quickstart">От установки до первого запроса</h2>
<p>Для работы нужны установленный Codex CLI и действующий вход ChatGPT. <a href="ci/README.md">Сборки и пакеты</a> для Windows, macOS, Linux, FreeBSD и OpenBSD готовятся для публикации на GitHub Releases.</p>
<table>
  <tr><td valign="top"><strong>01</strong></td><td><strong>Установите codexer</strong><br>Запустите <code>codexer-setup</code> из <a href="https://github.com/dlldotusha/codexer/releases">раздела релизов</a>, оставьте включённым добавление в PATH и откройте новый терминал. Установщик содержит приложение. Для ручной установки есть отдельный бинарник.</td></tr>
  <tr><td valign="top"><strong>02</strong></td><td><strong>Добавьте вход</strong><br>Выполните <code>codexer login</code> или <code>codexer auth</code>. В панели <code>codexer</code> используйте <kbd>F2</kbd>.</td></tr>
  <tr><td valign="top"><strong>03</strong></td><td><strong>Запустите Codex</strong><br>В другом терминале выполните <code>codexer run</code>. Запросы пойдут через локальный бэкенд.</td></tr>
</table>
<pre><code>codexer
codexer run</code></pre>
<p>Исполняемый файл должен быть в <code>PATH</code> либо запускаться по полному пути. Если Codex CLI не найден, задайте полный путь к нему в <code>CODEXER_CODEX</code> до запуска фонового процесса.</p>
<br>
<hr>
<br>
<h2 id="details">Документация</h2>
<details>
  <summary><strong>Клавиши панели</strong></summary>
  <br>
  <table>
    <tr><th>Клавиши</th><th>Действие</th></tr>
    <tr><td><kbd>↑</kbd> <kbd>↓</kbd></td><td>Выбрать вход</td></tr>
    <tr><td><kbd>←</kbd> <kbd>→</kbd></td><td>Переключить страницы</td></tr>
    <tr><td><kbd>F2</kbd></td><td>Добавить вход через браузер</td></tr>
    <tr><td><kbd>F3</kbd> / <kbd>Del</kbd></td><td>Удалить вход и его локальные файлы после подтверждения</td></tr>
    <tr><td><kbd>F4</kbd> / <kbd>Enter</kbd></td><td>Выбрать вход для следующих запросов</td></tr>
    <tr><td><kbd>F5</kbd></td><td>Обновить квоту выбранного входа</td></tr>
    <tr><td><kbd>F6</kbd></td><td>Обновить квоты всех входов</td></tr>
    <tr><td><kbd>F7</kbd></td><td>Прогреть выбранный вход</td></tr>
    <tr><td><kbd>Esc</kbd></td><td>Отменить удаление или закрыть панель</td></tr>
  </table>
  <p>Прогрев отправляет короткий запрос выбранным входом и расходует квоту. Успешный ответ сам по себе не подтверждает начало нового окна квоты. Проверьте время сброса.</p>
</details>
<details>
  <summary><strong>Выбор входа и повтор запроса</strong></summary>
  <p><code>codexer run</code> запускает установленный Codex CLI через локальный бэкенд. Обычная команда <code>codex</code> продолжает работать со своей конфигурацией. Панель показывает отдельно добавленные входы.</p>
  <p>Входы сортируются по времени недельного сброса, а если оно неизвестно — пятчасового. Перед новым ходом выбирается первый доступный вход. Ручной выбор остаётся приоритетным до отказа по лимиту. Во время текущего хода вход закреплён за сессией.</p>
  <p>При явном исчерпании квоты бэкенд может повторить запрос с другим входом. После начала текста частичный ответ может быть заменён до передачи вызова инструмента. При сетевом сбое с неизвестным результатом автоматический повтор не выполняется.</p>
  <p>Остатки поступают из локальной истории, заголовков и событий ответов модели. Если время сброса прошло, серые <code>100%</code> показывают предположение до получения нового снимка. Точное время отображается в системном часовом поясе или в UTC, если системный пояс определить не удалось.</p>
  <p>Продолжить диалог можно через <code>codexer run resume &lt;UUID&gt;</code> или <code>codexer run exec resume &lt;UUID&gt; &lt;сообщение&gt;</code>. История должна быть доступна установленному CLI в его действующем <code>CODEX_HOME</code>.</p>
  <p>Для интерактивного запуска с дополнительными аргументами и наблюдением <code>/status</code> используйте <code>codexer run --observe-status [аргументы]</code>. HTTP-бэкенд отклоняет WebSocket upgrade с кодом <code>426</code>. Переход на HTTP наблюдался в проверенном CLI, совместимость с другими версиями зависит от их поведения.</p>
</details>
<details>
  <summary><strong>Входы и хранение данных</strong></summary>
  <pre><code>codexer login
codexer auth --device-auth
codexer profile add
codexer profile list
codexer profile refresh [UUID]
codexer profile archive &lt;UUID&gt;
codexer profile restore &lt;UUID&gt;</code></pre>
  <p><code>profile add</code> открывает официальный вход Codex в отдельном каталоге. Архивирование убирает вход из панели и сохраняет файлы, восстановление возвращает запись с тем же UUID. Повторное добавление того же аккаунта отклоняется.</p>
  <p>На Windows входы хранятся в <code>%LOCALAPPDATA%\codexer\profiles\&lt;UUID&gt;</code>, список и снимки квот — в <code>%LOCALAPPDATA%\codexer\state.json</code>. Переменная <code>CODEXER_HOME</code> переопределяет корневой каталог.</p>
  <p>Каталоги входов содержат данные авторизации. На Windows используются унаследованные разрешения, отдельный ACL codexer не устанавливает. Ограничьте доступ к каталогу своим пользователем и не публикуйте его содержимое.</p>
</details>
<details>
  <summary><strong>Сборка, проверки и автозапуск</strong></summary>
  <pre><code>cargo build --locked --release
cargo test --locked</code></pre>
  <p>На Windows исполняемый файл находится в <code>target\release\codexer.exe</code>. CI запускает тесты Rust, мониторинга и HTTP-шлюза. Перед установкой сверяйте контрольные суммы из <code>SHA256SUMS</code>.</p>
  <p>Локальные интеграционные тесты требуют Python 3 и используют временные каталоги и синтетические учётные данные. На Windows добавьте <code>.exe</code> к пути исполняемого файла.</p>
  <pre><code>python tests/e2e.py target/release/codexer
python tests/gateway_http.py target/release/codexer
python tests/concurrent_profiles.py target/release/codexer
python tests/quota_routing.py target/release/codexer
python tests/login_change.py target/release/codexer
python tests/reset_retry.py target/release/codexer</code></pre>
  <p>Для автозапуска в Windows укажите абсолютный путь к codexer и аргументы <code>daemon run</code> в Планировщике заданий. Команда <code>codexer daemon stop</code> останавливает фоновый процесс.</p>
</details>
<br>
<hr>
<br>
<div align="center">
  <img src="assets/codexer-logo.svg" width="72" alt="Логотип codexer">
  <p><strong>codexer</strong><br><sub>by B2B AI SaaS LLC</sub></p>
  <p>Copyright © 2026 B2B AI SaaS LLC. Проект распространяется на условиях GNU AGPL версии 3. Полный текст доступен по команде <code>codexer --license</code>.</p>
  <p><a href="LICENSE">AGPLv3</a>, <a href="#user-content-quickstart">Наверх к запуску ↑</a></p>
</div>
