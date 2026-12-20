# Пакеты Windows

Функция `ci.windows_packages.generate(dist, out, version, base_url)` принимает два пути `Path`, числовую версию вроде `67.0.1` и HTTPS-каталог файлов релиза. Используйте пустой выходной каталог для каждой сборки. Скрипт проверяет архитектуру каждого имеющегося `codexer-windows-{amd64,x86,arm64}.exe` и вычисляет SHA-256. Сборки Windows 7 распространяются отдельно. Пакеты включают только Codexer. Для работы нужен совместимый Codex CLI.

Из каталога пакетов в PowerShell можно проверить результаты без установки.

```powershell
winget validate --manifest .\winget\manifests\b\B2BAISaaSLLC\codexer\67.0.1
choco search codexer --source="$(Resolve-Path .\chocolatey)" --exact
```

Chocolatey хранит все доступные архитектуры в одном `.nupkg`, проверяет хеш выбранного файла и добавляет команду `codexer` через shim. Для локальной установки выполните `choco install codexer --source="$(Resolve-Path .\chocolatey)"`.

WinGet и Scoop скачивают файлы по URL из манифестов. После размещения файлов по этим адресам можно использовать `scoop install .\scoop\codexer.json` или `winget install --manifest .\winget\manifests\b\B2BAISaaSLLC\codexer\67.0.1`, если в WinGet разрешены локальные манифесты. Для установки по имени нужна отдельная публикация в соответствующий каталог.
