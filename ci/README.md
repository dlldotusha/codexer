# Сборка Codexer

[GitHub Actions](../.github/workflows/release.yml) сохраняет результаты в артефактах запуска. Права на запись в репозиторий и ключи реестров для этого не нужны. Публикация, подпись, создание релиза и установка на компьютер пользователя выполняются отдельно.

## Когда запускается сборка

- Для pull request, `main` и `master` проверяются Windows AMD64, Linux AMD64 musl и macOS ARM64.
- Ветки `ci/**`, теги вида `v67.0.1` и ручной запуск включают полную матрицу. При ручном запуске можно отключить виртуальные машины BSD. Включение BSD вручную добавляет экспериментальный OpenBSD RISC-V.
- `codexer --version` выдаёт короткую метку вида `v67#abcdef0`. Первое число берётся из старшего компонента версии, семь символов после решётки — из хеша коммита. Тег и пакеты используют числовую версию вроде `67.0.1`. Для новой публикации увеличьте её. Без тега версия пакетов берётся из Cargo.toml.
- `codexer --license` выводит условия AGPLv3. Храните исходный код, скрипты сборки и лицензию вместе с распространяемой версией. Манифесты ссылаются на [публичные релизы dlldotusha/codexer](https://github.com/dlldotusha/codexer/releases). Загружайте файлы под именами из манифестов и проверяйте доступ к ним без авторизации.

## Артефакты

Для выбранной системы и архитектуры доступны два отдельных файла. `codexer-setup-…` открывает терминальный установщик со встроенным приложением. Он предлагает добавить каталог в пользовательский PATH и запрашивает подтверждение перед заменой. Файл `codexer-…` запускается напрямую. В Unix после скачивания дайте файлу право на запуск командой `chmod +x`. Для ручной установки сохраните приложение под именем `codexer` (в Windows `codexer.exe`) в каталоге из PATH. В новом терминале запустите `codexer`, затем добавьте аккаунт командой `codexer login` или `codexer auth`. Установщик не содержит сам Codex CLI.

| Система | Варианты |
| --- | --- |
| [Windows](windows-packages.md) | AMD64, ARM64, x86. Отдельно AMD64 и x86 с целью Windows 7. |
| macOS | Intel с целевой версией 10.14 и Apple silicon с 11.0. По одному архиву на архитектуру. |
| [Linux](linux-packages.md) | glibc на AMD64, ARM64 и RV64GC. Статический musl на тех же процессорах, i686 с SSE2, ARMv6 и ARMv7 с hard/soft-float, LoongArch64, PowerPC64 LE и BE. |
| [FreeBSD и OpenBSD](bsd.md) | AMD64 и ARM64 в виртуальных машинах. Пакеты тестируются внутри гостевой ОС. |

Выберите в артефактах запуска `codexer-<версия>-<номер запуска>`. Каталог `assets` содержит исполняемые файлы и архивы. В `packages` находятся пакеты, манифесты и [рецепты](recipes.md). Файлы BSD хранятся в отдельных артефактах `build-<система>-<архитектура>`. Контрольные суммы проверяются из корневого каталога каждого распакованного набора командой `sha256sum -c SHA256SUMS`.

Для установки из локального npm-пакета выполните `npm install -g --offline ./packages/npm/codexer-0.3.0.tgz`, подставив свою версию. В архив входят собранные в этом запуске бинарники для поддерживаемых архитектур Node.js. В процессе установки дополнительные файлы не скачиваются.

## Локальная сборка

Из корня проекта с Rust и Python 3.10+ выполните, например, на Linux AMD64 следующие команды.

```sh
cargo test --locked
cargo build --locked --release --target x86_64-unknown-linux-gnu
export CODEXER_PAYLOAD="$PWD/target/x86_64-unknown-linux-gnu/release/codexer"
cargo build --locked --release --target x86_64-unknown-linux-gnu --features installer --bin codexer-setup
python3 ci/check_setup.py target/x86_64-unknown-linux-gnu/release
python3 ci/check.py target/x86_64-unknown-linux-gnu/release/codexer
python3 ci/dist.py portable x86_64-unknown-linux-gnu
python3 ci/dist.py assemble dist --sha "$(git rev-parse HEAD)"
python3 ci/dist.py checksums dist
```

Для нескольких архитектур повторите сборку и `portable` перед одним вызовом `assemble`. Упаковщику нужен новый каталог без старых пакетов. Для Windows 7 используйте `ci/win7.ps1` в PowerShell. Тесты Windows 7 на современных системах проверяют импорты и работу с имитатором Codex. Поддержка старого ядра, конкретной системы и совместимого Codex CLI требует проверки на целевой машине.
