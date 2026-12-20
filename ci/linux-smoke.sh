#!/usr/bin/env bash
# Fresh Ubuntu x86_64 runner. Use a user-space emulator for other architectures.
set -euo pipefail
binary="target/$1/release/codexer"
command=()
packages=()
case "$1" in
  x86_64-*) ;;
  i686-*) command=(qemu-i386) ;;
  aarch64-*) command=(qemu-aarch64) ;;
  armv7-*) command=(qemu-arm -cpu cortex-a8) ;;
  arm-*) command=(qemu-arm -cpu arm1176) ;;
  powerpc64-*) command=(qemu-ppc64) ;;
  powerpc64le-*) command=(qemu-ppc64le) ;;
  loongarch64-*) command=(qemu-loongarch64) ;;
  riscv64gc-*) command=(qemu-riscv64) ;;
  *) exit 1 ;;
esac
if [[ ${#command[@]} != 0 ]]; then
  case "$1" in
    aarch64-*-gnu) packages=(libc6-arm64-cross libgcc-s1-arm64-cross); command+=(-L /usr/aarch64-linux-gnu) ;;
    riscv64gc-*-gnu) packages=(libc6-riscv64-cross libgcc-s1-riscv64-cross); command+=(-L /usr/riscv64-linux-gnu) ;;
  esac
  sudo apt-get update -qq
  sudo apt-get install -y --no-install-recommends qemu-user "${packages[@]}"
fi
"${command[@]}" "$binary" --version | grep -F "$CODEXER_BUILD_ID"
"${command[@]}" "$binary" --help | grep -F 'codexer profile restore'
work=$(mktemp -d)
"${command[@]}" "$binary-setup" --install-dir "$work"
cmp "$binary" "$work/codexer"
