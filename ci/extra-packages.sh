#!/usr/bin/env bash
# Run only on a fresh x86_64 Ubuntu runner.
set -euo pipefail
sudo apt-get update -qq
sudo apt-get install -y --no-install-recommends snapd squashfs-tools
url=https://repo-default.voidlinux.org/static/xbps-static-static-0.60.4_1.x86_64-musl.tar.xz
archive="$RUNNER_TEMP/xbps.tar.xz"
curl -fsSL --retry 3 "$url" -o "$archive"
echo "603b3c55e9cabd5af79b461b929b14e1556a443c97b5714d188681c2172d9e28  $archive" | sha256sum -c -
tar -xJf "$archive" -C "$RUNNER_TEMP" --strip-components=3 ./usr/bin/xbps-create.static
PATH="$RUNNER_TEMP:$PATH" python3 ci/recipes.py "$1/assets" "$1/packages" --snap --xbps
