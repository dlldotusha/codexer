"""Package recipes for the exact archives in one release."""
import argparse
import hashlib
import json
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

HOME = "https://github.com/dlldotusha/codexer"
SUMMARY = "Manage Codex CLI accounts from the terminal"
# Nix, Gentoo, Snap, Void
ARCH = {
    "amd64": ("x86_64", "amd64", "amd64", ("x86_64", "x86_64-musl")),
    "arm64": ("aarch64", "arm64", "arm64", ("aarch64", "aarch64-musl")),
    "riscv64": ("riscv64", "riscv", "riscv64", ()),
    "armv7": ("armv7l", "arm", "armhf", ("armv7l", "armv7l-musl")),
    "i686": ("i686", "x86", None, ("i686",)),
}


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data.strip() + "\n", encoding="utf-8", newline="\n")


def generate(dist: Path, out: Path, version: str, base_url: str):
    base_url = base_url.rstrip("/")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) or not re.fullmatch(
        r"https://[A-Za-z0-9._:/%+-]+", base_url
    ):
        raise ValueError("Recipes require a numeric version and an HTTPS release URL")
    root = out / "recipes"
    linux, mac = {}, {}
    for family, assets in (("macos", mac), ("linux", linux)):
        for cpu in (["amd64", "arm64"] if family == "macos" else ARCH):
            suffix = "-musl" if family == "linux" else ""
            archive = dist / f"codexer-{family}-{cpu}{suffix}.tar.gz"
            if archive.is_file():
                digest = hashlib.sha256(archive.read_bytes()).hexdigest()
                assets[cpu] = (base_url + "/" + archive.name, digest)
    if mac or linux:
        _nix(root, version, mac, linux)
        _brew(root, version, mac, linux)
    if mac:
        _macports(root, version, base_url, mac)
    if linux:
        _linux(root, version, linux, dist)


def _brew(root, version, mac, linux):
    blocks = []
    for system, assets in (("macos", mac), ("linux", linux)):
        for cpu, arch in (("amd64", "intel"), ("arm64", "arm")):
            if cpu in assets:
                url, digest = assets[cpu]
                blocks.append(f'''  on_{system} do
    on_{arch} do
      url "{url}"
      sha256 "{digest}"
    end
  end''')
    if blocks:
        sections = "\n\n".join(blocks)
        write(root / "homebrew/Formula/codexer.rb", f'''
class Codexer < Formula
  desc "{SUMMARY}"
  homepage "{HOME}"
  version "{version}"
  revision 1
  license "AGPL-3.0-only"

{sections}

  def install
    bin.install "codexer"
    doc.install "LICENSE"
  end

  test do
    assert_match "codexer", shell_output("#{{bin}}/codexer --help")
  end
end
''')


def _macports(root, version, base, mac):
    ports = {"amd64": "x86_64", "arm64": "arm64"}
    sections = []
    for cpu, (url, digest) in mac.items():
        sections.append(f'''if {{$build_arch eq "{ports[cpu]}"}} {{
    distfiles {url.rsplit("/", 1)[1]}
    checksums sha256 {digest}
}}''')
    switches = "\n".join(sections)
    write(root / "macports/sysutils/codexer/Portfile", f'''
PortSystem 1.0
name codexer
version {version}
categories sysutils
maintainers nomaintainer
license AGPL-3
description {SUMMARY}
long_description $description
homepage {HOME}
master_sites {base}/
dist_subdir $name/$version
supported_archs {" ".join(ports[cpu] for cpu in mac)}
universal_variant no
{switches}

extract.mkdir yes
use_configure no
build {{}}
destroot {{
    xinstall -m 755 $worksrcpath/codexer $destroot$prefix/bin/
    xinstall -d $destroot$prefix/share/doc/codexer
    xinstall -m 644 $worksrcpath/LICENSE $destroot$prefix/share/doc/codexer/
}}
''')


def _nix(root, version, mac, linux):
    entries = []
    for family, assets in (("darwin", mac), ("linux", linux)):
        for cpu, (url, digest) in assets.items():
            system = ARCH[cpu][0] + "-" + family
            entries.append(f'''      "{system}" = {{
        url = "{url}";
        sha256 = "{digest}";
      }};''')
    systems = "\n".join(entries)
    write(root / "nix/flake.nix", f'''
{{
  description = "{SUMMARY}";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  outputs = {{ self, nixpkgs }}: let
    releases = {{
{systems}
    }};
  in {{
    packages = builtins.mapAttrs (system: asset: let
      pkgs = nixpkgs.legacyPackages.${{system}};
    in {{
      default = pkgs.stdenvNoCC.mkDerivation {{
        pname = "codexer";
        version = "{version}";
        src = pkgs.fetchurl asset;
        sourceRoot = ".";
        dontStrip = true;
        dontPatchELF = true;
        installPhase = ''
          install -Dm755 codexer "$out/bin/codexer"
          install -Dm644 LICENSE "$out/share/licenses/codexer/LICENSE"
        '';
        meta.mainProgram = "codexer";
        meta.license = pkgs.lib.licenses.agpl3Only;
      }};
    }}) releases;
  }};
}}
''')


def _linux(root, version, assets, dist):
    aur, uris, keywords, manifest, names = [], [], [], [], []
    checksums = []
    for cpu, (url, digest) in assets.items():
        arch, keyword, snap, void = ARCH[cpu]
        arch = "armv7h" if cpu == "armv7" else arch
        names.append(arch)
        filename = f"codexer-{version}-{digest[:12]}-{cpu}.tar.gz"
        data = (dist / url.rsplit("/", 1)[1]).read_bytes()
        checksums.append(f"DIST {filename} {len(data)} BLAKE2B {hashlib.blake2b(data).hexdigest()} "
                         f"SHA512 {hashlib.sha512(data).hexdigest()}")
        aur.append(f"source_{arch}=('{filename}::{url}')\nsha256sums_{arch}=('{digest}')")
        keywords.append(keyword)
        uris.append(f"    {keyword}? ( {url} -> {filename} )")
        manifest.append(dict(cpu=cpu, url=url, sha256=digest, snap=snap, void=void))

    write(root / "linux.json", json.dumps(dict(version=version, assets=manifest), indent=2))
    sources = "\n".join(aur)
    write(root / "aur/PKGBUILD", f'''
pkgname=codexer-bin
pkgver={version}
pkgrel=2
pkgdesc='{SUMMARY}'
url='{HOME}'
license=('AGPL-3.0-only')
arch=({" ".join(names)})
provides=("codexer=$pkgver")
conflicts=('codexer')
options=('!strip')
{sources}

package() {{
    install -Dm755 codexer "$pkgdir/usr/bin/codexer"
    install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}}
''')
    distfiles = "\n".join(uris)
    write(root / "gentoo/app-misc/codexer-bin/Manifest", "\n".join(sorted(checksums)))
    write(root / f"gentoo/app-misc/codexer-bin/codexer-bin-{version}-r1.ebuild", f'''
EAPI=8
DESCRIPTION="{SUMMARY}"
HOMEPAGE="{HOME}"
SRC_URI="
{distfiles}
"
S="$WORKDIR"
LICENSE="AGPL-3"
SLOT="0"
KEYWORDS="{" ".join("~"+k for k in keywords)}"
RESTRICT="strip mirror"

src_install() {{
    dobin codexer
    dodoc LICENSE
}}
''')
    if "amd64" in assets:
        url, digest = assets["amd64"]
        write(root / "solus/package.yml", f'''
name       : codexer
version    : "{version}"
release    : 2
source     :
    - {url} : {digest}
homepage   : {HOME}
license    : AGPL-3.0-only
component  : system.utils
summary    : {SUMMARY}
description: |
    View account quotas and switch between Codex CLI accounts.
install    : |
    install -Dm755 codexer "$installdir/usr/bin/codexer"
    install -Dm644 LICENSE "$installdir/usr/share/licenses/codexer/LICENSE"
''')


def pack(dist: Path, out: Path, snap: bool, xbps: bool):
    """Run on Linux with snapd and/or Void's static XBPS tools."""
    plan = out / "recipes/linux.json"
    if not plan.exists():
        return
    manifest = json.loads(plan.read_text(encoding="utf-8"))
    version = manifest["version"]
    for row in manifest["assets"]:
        archive = dist / row["url"].rsplit("/", 1)[1]
        if hashlib.sha256(archive.read_bytes()).hexdigest() != row["sha256"]:
            raise ValueError(f"Checksum mismatch: {archive}")
        with tempfile.TemporaryDirectory() as work:
            stage = Path(work) / "stage"
            with tarfile.open(archive, "r:gz") as archive_file:
                for name, path in (("codexer", "usr/bin/codexer"),
                                   ("LICENSE", "usr/share/licenses/codexer/LICENSE")):
                    info = archive_file.getmember(name)
                    if not info.isfile() or not 0 < info.size <= 128 * 1024 * 1024:
                        raise ValueError(f"Expected regular file {name}")
                    target = stage / path
                    target.parent.mkdir(parents=True, exist_ok=True)
                    with archive_file.extractfile(info) as inp, target.open("wb") as file:
                        shutil.copyfileobj(inp, file)
                    target.chmod(0o755 if name == "codexer" else 0o644)
            if xbps:
                tool = shutil.which("xbps-create") or "xbps-create.static"
                for arch in row["void"]:
                    subprocess.run([tool, "-A", arch, "-n", f"codexer-{version}_2",
                                    "-s", SUMMARY, "-H", HOME, "-l", "AGPL-3.0-only",
                                    str(stage)], check=True, cwd=out)
            if snap and row["snap"]:
                write(stage / "meta/snap.yaml", f'''
name: codexer
version: "{version}"
summary: {SUMMARY}
description: View account quotas and switch between Codex CLI accounts.
license: AGPL-3.0-only
base: core24
confinement: classic
grade: devel
architectures: [{row["snap"]}]
apps:
  codexer:
    command: usr/bin/codexer
''')
                subprocess.run(["snap", "pack", str(stage), str(out)], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=pack.__doc__)
    parser.add_argument("dist", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--snap", action="store_true")
    parser.add_argument("--xbps", action="store_true")
    args = parser.parse_args()
    pack(args.dist, args.out, args.snap, args.xbps)
