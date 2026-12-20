# Пакеты и рецепты для Linux и macOS

`recipes.generate(dist, out, version, base_url)` берёт из `dist` архивы macOS и статические сборки Linux musl. Для каждого запуска используйте пустой `out` и ссылку на конкретный выпуск. Рецепты из `out/recipes` заработают после загрузки архивов по указанным адресам. Если в теге есть `#`, в ссылке используйте `%23`.

## Локальная упаковка Linux

После генерации рецептов можно собрать пакеты из тех же архивов без сети. В Linux нужны `snap` из snapd, `mksquashfs` из squashfs-tools и `xbps-create` или `xbps-create.static` в PATH.

```sh
python3 ci/recipes.py dist target/packages --snap --xbps
```

Можно оставить один флаг. Перед упаковкой скрипт сравнивает SHA-256 каждого архива с `recipes/linux.json`. В выходном каталоге появятся следующие файлы для доступных архитектур.

- `.snap` для amd64, arm64, armhf и riscv64. Для доступа к установленному Codex CLI нужен режим classic. Локальные пакеты имеют статус devel. Для выпуска в Snap Store потребуется согласовать classic и проверить пакет на целевой системе.
- `.xbps` для x86_64, aarch64 и armv7l в вариантах glibc и musl, а также для i686. Для локального репозитория в Void выполните `xbps-rindex -a ./*.xbps` в каталоге пакетов.

## Проверка рецептов перед публикацией

| Каталог в recipes | Следующий шаг |
| --- | --- |
| `homebrew` | Скопируйте Formula в собственный tap. Установите формулу из него и запустите `brew test codexer`. |
| `macports` | В каталоге с Portfile запустите `port lint` и `sudo port install`. |
| `nix` | В каталоге flake закрепите nixpkgs через `nix flake lock`. Проверьте `nix build`, затем `nix profile install path:.`. |
| `aur` | На Arch выполните `makepkg -si` и `makepkg --printsrcinfo > .SRCINFO`. Имя пакета для AUR — `codexer-bin`. |
| `gentoo` | Перенесите каталог пакета с Manifest в локальный overlay. Проверьте `emerge -av app-misc/codexer-bin` с тестовым ключевым словом нужной архитектуры. ARM требует ARMv7 hard-float, RISC-V требует RV64GC. |
| `solus` | В среде сборки Solus для x86_64 выполните `fakeroot ypkg build package.yml`. Для следующих публикаций увеличивайте поле release по правилам репозитория. |

Пакеты содержат Codexer и лицензию. Совместимый Codex CLI устанавливается отдельно. Регистрация пакетов, подпись и загрузка в публичные репозитории выполняются отдельно.
