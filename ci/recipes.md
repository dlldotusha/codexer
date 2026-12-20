# Linux and macOS packaging recipes

`recipes.generate(dist, out, version, base_url)` reads macOS archives and static Linux musl builds from `dist`. Use an empty `out` directory and the HTTPS download URL for a specific release. The generated recipes in `out/recipes` fetch the archives by filename, so upload them to the matching URLs before testing. Encode any literal `#` in a URL path as `%23`.

## Build Linux packages offline

After generating the recipes, use the same local archives to build Snap and XBPS packages on Linux. For Snap, put `snap` from snapd and `mksquashfs` from squashfs-tools on `PATH`. For XBPS, provide `xbps-create` or `xbps-create.static`.

This example uses `dist` for the archive directory and `target/packages` for the output directory containing `recipes/linux.json`.

```sh
python3 ci/recipes.py dist target/packages --snap --xbps
```

Use either flag alone to build just one format. The script checks each archive against the SHA-256 digest in `recipes/linux.json` before packaging.

- **Snap** — The script produces `.snap` files for amd64, arm64, armhf and riscv64. These builds use classic confinement to launch the host's Codex CLI and set `grade: devel`. Before a stable Snap Store release, obtain approval for classic confinement, test the package on the target system and set the grade to `stable`.
- **XBPS** — The script produces `.xbps` files for x86_64, aarch64 and armv7l on both glibc and musl, plus i686. To create a local Void repository, run `xbps-rindex -a ./*.xbps` in the package directory.

## Check the recipes before publishing

| Directory under `recipes` | How to test |
| --- | --- |
| `homebrew` | Copy the `Formula` directory into your tap. Install the formula from the tap and run `brew test codexer`. |
| `macports` | In the directory containing the `Portfile`, run `port lint` and `sudo port install`. |
| `nix` | In the flake directory, pin nixpkgs with `nix flake lock`. Run `nix build`, then `nix profile install path:.`. |
| `aur` | On Arch, run `makepkg -si` and `makepkg --printsrcinfo > .SRCINFO`. The AUR package name is `codexer-bin`. |
| `gentoo` | Copy the package directory, including `Manifest`, into a local overlay. Enable the testing keyword for your architecture and run `emerge -av app-misc/codexer-bin`. ARM requires ARMv7 hard-float. RISC-V requires RV64GC. |
| `solus` | Run `fakeroot ypkg build package.yml` in an x86_64 Solus build environment. Increment the `release` field for subsequent submissions according to repository policy. |

The packages include codexer and its license. Install a compatible Codex CLI separately. Package registration, signing and upload to public repositories are separate steps.
