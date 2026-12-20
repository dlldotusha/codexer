# BSD artifacts

The release workflow calls [bsd.yml](../.github/workflows/bsd.yml) with a
numeric package version. Each [FreeBSD 14.5](https://github.com/vmactions/freebsd-vm/tree/ce0e1b31d546d0c27ad43c9ec18f10bca2487915)
and [OpenBSD 8.0](https://github.com/vmactions/openbsd-vm/tree/f1ca8bc8ecc5b6ef7218e5b914836e067e1546d3)
guest builds the locked source with the OS Rust compiler. Targets are amd64
and arm64. Manual runs also attempt OpenBSD riscv64. Emulation can take
hours, so the job stops after 330 minutes. The OS package repository must
supply Rust 1.95 or newer. The build identifier is v<major>#<short commit>.

Each successful job uploads `build-<os>-<cpu>`. The portable archive holds
`codexer` and `LICENSE`. The native package is installed in its disposable
guest, compared with the built executable and checked with `--version`.
This smoke test does not check sign-in, which requires a compatible Codex
CLI. No package is submitted to a public repository.

Use the package for the exact OS release and CPU. Verify the release and
file checksum first. The following examples use version 67.0.1 on amd64.

```sh
# FreeBSD, as root
pkg add ./codexer-67.0.1-freebsd14-amd64.pkg

# OpenBSD, only for a trusted, locally verified unsigned package
mv codexer-67.0.1-openbsd8.0-amd64.tgz codexer-67.0.1.tgz
doas pkg_add -D unsigned ./codexer-67.0.1.tgz
```

See [FreeBSD pkg create](https://github.com/freebsd/pkg/blob/main/docs/pkg-create.8)
and [OpenBSD pkg_create](https://man.openbsd.org/pkg_create.1).
