#!/bin/sh
# Invoked inside a disposable BSD VM.
set -eu
os=$1
cpu=$2
version=$(cat bsd-version.txt)
CODEXER_BUILD_ID=$(cat bsd-build-id.txt)
export CODEXER_BUILD_ID
case "$(uname -s):$(uname -m):$os:$cpu" in
    FreeBSD:amd64:freebsd:amd64|FreeBSD:arm64:freebsd:arm64|\
    OpenBSD:amd64:openbsd:amd64|OpenBSD:arm64:openbsd:arm64|\
    OpenBSD:riscv64:openbsd:riscv64) ;;
    *) uname -a; exit 1 ;;
esac
uname -a
rustc -Vv
cargo -V
work=$(mktemp -d /var/tmp/codexer.XXXXXXXX)
out=$PWD/bsd-dist
stage=$work/stage
prefix=$stage/usr/local
mkdir -p "$out" "$prefix/bin" "$prefix/share/doc/codexer"
# Only copy the release deliverables back to the host.
export CARGO_TARGET_DIR="$work/target" CODEXER_HOME="$work/state"
export CARGO_BUILD_JOBS=2
# Foreign CPU guests use full-system emulation. Avoid expensive LLVM
# optimization passes while keeping the same locked source and release cfg.
if [ "$cpu" != amd64 ]; then
    export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_OPT_LEVEL=1
fi
if [ "$os" = openbsd ]; then
    ulimit -d unlimited
    ulimit -n 1024
fi
cargo build --locked --release --bin codexer
export CODEXER_PAYLOAD="$CARGO_TARGET_DIR/release/codexer"
cargo build --locked --release --bin codexer-setup --features installer
installer="$CARGO_TARGET_DIR/release/codexer-setup"
"$installer" --install-dir "$work/check"
cmp "$CODEXER_PAYLOAD" "$work/check/codexer"
cp "$installer" "$out/codexer-setup-$os-$cpu"
cp "$CODEXER_PAYLOAD" "$out/codexer-$os-$cpu"
install -m 755 "$CARGO_TARGET_DIR/release/codexer" "$prefix/bin/codexer"
install -m 644 LICENSE "$prefix/share/doc/codexer/LICENSE"
"$prefix/bin/codexer" --version
"$prefix/bin/codexer" --license > "$work/terms"
cmp "$work/terms" LICENSE
"$prefix/bin/codexer" --help
cp "$prefix/bin/codexer" "$work/codexer"
cp LICENSE "$work/LICENSE"
cp LICENSE "$out/LICENSE"
cd "$work"
tar czf "$out/codexer-$os-$cpu.tar.gz" codexer LICENSE

case "$os" in
    freebsd)
        cat >manifest <<EOF
name: codexer
version: "$version"
origin: "devel/codexer"
comment: "Codex account manager"
desc: "Manage multiple local Codex CLI profiles."
maintainer: "120504611+dlldotusha@users.noreply.github.com"
www: "https://github.com/dlldotusha/codexer"
prefix: "/usr/local"
abi: "$(pkg config ABI)"
files: {
  "/usr/local/bin/codexer": "",
  "/usr/local/share/doc/codexer/LICENSE": ""
}
EOF
        pkg create -M manifest -r "$stage" -o "$work"
        pkg add "$work/codexer-$version.pkg"
        mv "codexer-$version.pkg" "$out/codexer-$version-freebsd14-$cpu.pkg"
        ;;
    openbsd)
        printf '%s\n' '@bin bin/codexer' 'share/doc/codexer/' 'share/doc/codexer/LICENSE' >PLIST
        printf '%s\n' 'Manage multiple local Codex CLI profiles.' >DESCR
        pkg_create -A "$(machine -a)" -B "$stage" -p /usr/local \
            -D COMMENT="Codex account manager" -D FULLPKGPATH=devel/codexer \
            -D PORTSDIR=/usr/ports -f PLIST -d DESCR "codexer-$version.tgz"
        # Test only the unsigned package we just built inside this VM.
        pkg_add -D unsigned "./codexer-$version.tgz"
        mv "codexer-$version.tgz" "$out/codexer-$version-openbsd8.0-$cpu.tgz"
        ;;
esac
cmp "$work/codexer" /usr/local/bin/codexer
/usr/local/bin/codexer --version
