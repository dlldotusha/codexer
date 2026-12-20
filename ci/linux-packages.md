# Пакеты Linux

Скрипт принимает каталог архивов, пустой выходной каталог и числовую версию. Для запуска нужен Python 3.10 или новее.

```sh
python ci/linux_packages.py dist target/packages 67.0.1
```

Для архивов musl скрипт проверяет архитектуру ELF и отсутствие динамического загрузчика. В корне архива должны лежать файлы `codexer` и `LICENSE`. Пакеты устанавливают их в `/usr/bin/codexer` и `/usr/share/licenses/codexer/LICENSE`. Совместимый Codex CLI устанавливается отдельно.

Пять форматов создаются для AMD64, ARM64, RISC-V 64, i686, ARMv7 hard-float, LoongArch64 и обеих архитектур PowerPC64. Для ARMv6 hard-float создаются APK, RPM и архив pacman. Имена DEB и IPK для ARMv6 совпадают с ARMv7, поэтому для ARMv6 и для обоих вариантов soft-float есть отдельные переносимые архивы.

Скрипт использует путь из переменной `NFPM` или программу `nfpm` из `PATH`. Если её нет, на Windows и Linux x86-64 скрипт загружает [nFPM 2.49.2](https://github.com/goreleaser/nfpm/releases/tag/v2.49.2) во временную папку и сверяет SHA-256 до распаковки.

В `target/packages/linux/` появятся пакеты для каждого доступного процессора.

| Файл | Менеджер |
| --- | --- |
| `.deb` | APT, dpkg |
| `.rpm` | DNF, Zypper, rpm |
| `.pkg.tar.zst` | pacman |
| `.apk` | Alpine apk |
| `.ipk` | opkg |

Пакеты не подписаны, репозитории дистрибутивов не обновляются. Перед установкой проверьте контрольные суммы и архитектуру. Для opkg учитывайте названия архитектур из `opkg print-architecture` на целевой системе. Наличие пакета не подтверждает совместимость системы с Codex CLI.
