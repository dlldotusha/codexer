# Building codexer

The [GitHub Actions workflow](../.github/workflows/release.yml) builds, tests and packages codexer. It saves the results as workflow artifacts using read-only repository access. Signing, publishing releases and submitting packages to registries are separate steps.

## Build triggers

| Trigger | Targets |
| --- | --- |
| Pull request or push to `main` or `master` | Windows AMD64, Linux AMD64 with musl, macOS ARM64 |
| Push to `ci/**` or a release tag such as `v67.0.1` | Full build matrix, including BSD |
| Manual run | Full build matrix with an option to skip BSD. Enabling BSD also builds the experimental OpenBSD RISC-V target. |

## Versions and licensing

In a CI build, `codexer --version` prints a build ID such as `v67#abcdef0`. The number is the major version, and the seven characters after `#` identify the commit. Packages use a numeric version such as `67.0.1`. The workflow reads it from the tag or, for untagged builds, from `Cargo.toml`. Increment the package version for each new release.

Run `codexer --license` to read the AGPLv3 terms. Distribute the corresponding source, build scripts and license with each release. Package manifests point to [public releases of dlldotusha/codexer](https://github.com/dlldotusha/codexer/releases). Keep the filenames in the manifests and verify that the downloads work without signing in.

## Artifacts

Download `codexer-<version>-<run-number>` from the workflow run. The `assets` directory contains executables and archives. The `packages` directory contains native packages, manifests and [packaging recipes](recipes.md). BSD builds have separate `build-<os>-<cpu>` artifacts. From the root of each extracted artifact, run `sha256sum -c SHA256SUMS` to check the files.

| Platform | Builds |
| --- | --- |
| [Windows](windows-packages.md) | AMD64, ARM64 and x86, plus separate AMD64 and x86 builds targeting Windows 7 |
| macOS | Intel targeting macOS 10.14 and Apple silicon targeting macOS 11.0, with one archive per architecture |
| [Linux](linux-packages.md) | glibc and static musl builds for AMD64, ARM64 and RV64GC. Additional static builds for i686 with SSE2, ARMv6 and ARMv7 with hard-float and soft-float ABIs, LoongArch64 and both little-endian and big-endian PowerPC64 |
| [FreeBSD and OpenBSD](bsd.md) | AMD64 and ARM64, with package installation tests inside each guest OS |

Choose a file for your OS and CPU. On Unix, make the downloaded executable runnable with `chmod +x <filename>`.

- **Installer** — Run `codexer-setup-<target>` to install the bundled application. The installer offers to add its directory to your user `PATH` and asks before replacing an existing executable.
- **Portable binary** — Run `codexer-<target>` directly or save it as `codexer` (`codexer.exe` on Windows) in a directory on your `PATH`.
- **Local npm package** — Run `npm install -g --offline ./packages/npm/codexer-0.3.1.tgz` using the version you downloaded. The archive includes binaries for the Node.js platforms built in that run. Installation requires no additional downloads.

Install a compatible Codex CLI separately. Open a new terminal, run `codexer login` or `codexer auth` to add an account, then run `codexer` to open the panel.

## Local build

This example targets Linux AMD64 with glibc. Run it from the root of a Git checkout with Rust and Python 3.10 or later installed.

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

For multiple targets, build the application and installer for each target, then run `portable` for each one. Run `assemble` once after all assets are ready. Start with a fresh output directory so `dist/packages` does not already exist. The available package formats depend on which assets you built.

For Windows 7, run `ci/win7.ps1` in PowerShell. CI checks imports and exercises the application with a simulated Codex CLI on modern Windows. Verify compatibility with older kernels, the target operating system and a working Codex CLI on the intended machine.
