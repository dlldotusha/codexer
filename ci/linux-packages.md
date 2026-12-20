# Linux packages

Run the packaging script with Python 3.10 or later. Give it a directory of archives, an empty output directory and a numeric version. In this example the archives are in `dist`. Use `dist/assets` if you generated the archives with `ci/dist.py portable`.

```sh
python ci/linux_packages.py dist target/packages 67.0.1
```

Each `codexer-linux-<cpu>-musl.tar.gz` archive must contain `codexer` and `LICENSE` at its root. The script checks the ELF architecture and rejects executables that require a dynamic loader. The resulting packages install the files at `/usr/bin/codexer` and `/usr/share/licenses/codexer/LICENSE`. Install a compatible Codex CLI separately.

The script uses the executable specified by `NFPM` or looks for `nfpm` on `PATH`. If neither is available on an x86-64 Windows or Linux host, the script downloads [nFPM 2.49.2](https://github.com/goreleaser/nfpm/releases/tag/v2.49.2) to a temporary directory and checks its SHA-256 digest before extraction.

## Package formats

The example writes packages to `target/packages/linux/`.

| File | Package manager |
| --- | --- |
| `.deb` | APT, dpkg |
| `.rpm` | DNF, Zypper, rpm |
| `.pkg.tar.zst` | pacman |
| `.apk` | Alpine apk |
| `.ipk` | opkg |

All five formats are available for AMD64, ARM64, RISC-V 64, i686, ARMv7 hard-float, LoongArch64 and both PowerPC64 byte orders. ARMv6 hard-float produces APK, RPM and pacman packages. Its DEB and IPK filenames would collide with the ARMv7 packages. Use the portable archives for those ARMv6 installations and for ARMv6 or ARMv7 soft-float.

## Before installation

The script creates unsigned packages and leaves distribution repositories unchanged. Verify the checksums and CPU architecture before installation. For opkg, check the architecture names reported by `opkg print-architecture` on the target device. Verify that Codex CLI also runs on that system.
