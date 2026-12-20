"""Build metadata, portable assets and package assembly for codexer."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import struct
import tarfile
from urllib.parse import quote

import linux_packages
import recipes
import windows_packages


ROOT = Path(__file__).resolve().parents[1]
# Rust triple -> release suffix, Node platform and architecture (if bundled).
TARGETS = {
    "x86_64-pc-windows-msvc": ("windows-amd64.exe", "win32-x64"),
    "i686-pc-windows-msvc": ("windows-x86.exe", "win32-ia32"),
    "aarch64-pc-windows-msvc": ("windows-arm64.exe", "win32-arm64"),
    "x86_64-win7-windows-msvc": ("win7-amd64.exe", None),
    "i686-win7-windows-msvc": ("win7-x86.exe", None),
    "aarch64-apple-darwin": ("macos-arm64.tar.gz", "darwin-arm64"),
    "x86_64-apple-darwin": ("macos-amd64.tar.gz", "darwin-x64"),
    "x86_64-unknown-linux-gnu": ("linux-amd64-gnu.tar.gz", None),
    "aarch64-unknown-linux-gnu": ("linux-arm64-gnu.tar.gz", None),
    "riscv64gc-unknown-linux-gnu": ("linux-riscv64-gnu.tar.gz", None),
    "x86_64-unknown-linux-musl": ("linux-amd64-musl.tar.gz", "linux-x64"),
    "aarch64-unknown-linux-musl": ("linux-arm64-musl.tar.gz", "linux-arm64"),
    "riscv64gc-unknown-linux-musl": ("linux-riscv64-musl.tar.gz", "linux-riscv64"),
    "i686-unknown-linux-musl": ("linux-i686-musl.tar.gz", "linux-ia32"),
    "armv7-unknown-linux-musleabihf": ("linux-armv7-musl.tar.gz", "linux-arm"),
    "armv7-unknown-linux-musleabi": ("linux-armv7sf-musl.tar.gz", None),
    "arm-unknown-linux-musleabihf": ("linux-armv6-musl.tar.gz", None),
    "arm-unknown-linux-musleabi": ("linux-armv6sf-musl.tar.gz", None),
    "loongarch64-unknown-linux-musl": ("linux-loong64-musl.tar.gz", "linux-loong64"),
    "powerpc64le-unknown-linux-musl": ("linux-ppc64le-musl.tar.gz", "linux-ppc64le"),
    "powerpc64-unknown-linux-musl": ("linux-ppc64-musl.tar.gz", "linux-ppc64"),
}
REPO = "dlldotusha/codexer"


def matrix(full):
    for triple in TARGETS:
        if not full and triple not in ("x86_64-pc-windows-msvc", "aarch64-apple-darwin",
                                       "x86_64-unknown-linux-musl"):
            continue
        if "windows" in triple:
            host = "windows-2022"
        elif "apple" in triple:
            host = "macos-15-intel" if triple.startswith("x86_64") else "macos-15"
        else:
            host = "ubuntu-24.04"
        yield dict(target=triple, runner=host)


def version_info(tag, sha):
    if not re.fullmatch(r"[a-f0-9]{7,64}", sha):
        raise ValueError("Expected a hexadecimal revision")
    build = "v0#" + sha[:7]
    if tag and tag != build:
        raise ValueError(f"Expected tag {build} for this commit")
    # Keep package metadata fixed during release 0. Only the revision changes.
    return "0.0.0", build


def release_base(build):
    return f"https://github.com/{REPO}/releases/download/{quote(build, safe='')}"


def add(tar, name, data, executable=False):
    item = tarfile.TarInfo(name)
    item.mode = 0o755 if executable else 0o644
    item.size = len(data)
    tar.addfile(item, io.BytesIO(data))


def portable(triple, build_dir, dist):
    suffix, _ = TARGETS[triple]
    windows = suffix.endswith(".exe")
    name = "codexer.exe" if windows else "codexer"
    release = build_dir / triple / "release"
    binary = (release / name).read_bytes()
    setup = (release / name.replace("codexer", "codexer-setup")).read_bytes()
    if binary not in setup:
        raise ValueError(f"Installer does not contain the matching executable: {triple}")
    output = dist / ("codexer-" + suffix)
    dist.mkdir(exist_ok=True, parents=True)
    if windows:
        arch = triple.split("-")[0]
        machine = {"x86_64": 0x8664, "i686": 0x14c, "aarch64": 0xaa64}[arch]
        pe = int.from_bytes(binary[60:64], "little")
        if binary[:2] != b"MZ" or binary[pe:pe+6] != struct.pack("<4sH", b"PE\0\0", machine):
            raise ValueError(f"Incorrect PE: {triple}")
    else:
        if "linux" in triple:
            cpu = suffix.split("-")[1]
            if "musl" in triple:
                linux_packages._check_static(binary, cpu)
            elif binary[:4] != b"\x7fELF" or int.from_bytes(binary[18:20], "little") != linux_packages.TARGETS[cpu][2]:
                raise ValueError(f"Incorrect ELF: {triple}")
        else:
            arch = 0x100000c if triple.startswith("aarch64") else 0x1000007
            if binary[:8] != struct.pack("<II", 0xfeedfacf, arch):
                raise ValueError(f"Incorrect Mach-O: {triple}")
        with tarfile.open(output, "w:gz") as archive:
            add(archive, name, binary, True)
            add(archive, "LICENSE", (ROOT / "LICENSE").read_bytes())
    # Package manager recipes use the tarballs. Users can take either file directly.
    raw = suffix.removesuffix(".tar.gz")
    for stem, data in (("codexer-", binary), ("codexer-setup-", setup)):
        file = dist / (stem + raw)
        file.write_bytes(data)
        file.chmod(0o755)
        print(file)


def npm(dist, out, version):
    # One self-contained package. No postinstall, registry lookups or fetching code.
    files = {node: dist / ("codexer-" + suffix) for suffix, node in TARGETS.values()
             if node and (dist / ("codexer-" + suffix)).is_file()}
    if not files:
        return
    directory = out / "npm"
    directory.mkdir(parents=True, exist_ok=True)
    meta = {
        "name": "codexer", "version": version, "license": "AGPL-3.0-only",
        "description": "Manage multiple Codex CLI accounts in the terminal.",
        "repository": "github:" + REPO, "bin": {"codexer": "bin/codexer.cjs"},
        "engines": {"node": ">=18"}, "os": sorted({key.split("-")[0] for key in files}),
    }
    with tarfile.open(directory / f"codexer-{version}.tgz", "w:gz") as tar:
        add(tar, "package/package.json", json.dumps(meta, indent=2).encode())
        add(tar, "package/bin/codexer.cjs", (ROOT / "ci/codexer.cjs").read_bytes(), True)
        add(tar, "package/LICENSE", (ROOT / "LICENSE").read_bytes())
        for node, path in files.items():
            name = "package/native/" + node
            if path.suffix == ".exe":
                add(tar, name + ".exe", path.read_bytes(), True)
            else:
                with tarfile.open(path) as src:
                    item = src.getmember("codexer")
                    if not item.isfile() or not 0 < item.size <= 128 * 1024**2:
                        raise ValueError(path)
                    add(tar, name, src.extractfile(item).read(), True)


def assemble(root, tag, sha):
    version, build = version_info(tag, sha)
    dist, packages = root / "assets", root / "packages"
    if not any((dist / ("codexer-" + suffix)).is_file() for suffix, _ in TARGETS.values()):
        raise ValueError("No matching portable release files")
    packages.mkdir(parents=True, exist_ok=False)
    (root / "LICENSE").write_bytes((ROOT / "LICENSE").read_bytes())
    base = release_base(build)
    for module in (windows_packages, linux_packages, recipes):
        module.generate(dist, packages, version, base)
    npm(dist, packages, version)
    (root / "version.json").write_text(json.dumps({
        "build": build, "version": build, "package_version": version, "revision": sha,
        "assets": sorted(p.name for p in dist.iterdir() if p.is_file()),
    }, indent=2) + "\n", encoding="utf-8")
    # Include the exact project sources, never local profiles or old executables.
    sources = [ROOT / file for file in ("Cargo.toml", "Cargo.lock", "build.rs", "LICENSE", "README.md")]
    for directory, patterns in (("src", ["*.rs"]), ("installer", ["*.rs"]), ("tests", ["*.rs", "*.py"]),
                                ("ci", ["*.py", "*.ps1", "*.sh", "*.cjs", "*.md"]),
                                (".github/workflows", ["*.yml"])):
        for pattern in patterns:
            sources.extend((ROOT / directory).rglob(pattern))
    with tarfile.open(root / "codexer-source.tar.gz", "w:gz") as tar:
        add(tar, "codexer/REVISION", (sha + "\n").encode())
        for path in sorted(sources):
            if path.is_symlink() or not path.resolve().is_relative_to(ROOT):
                raise ValueError(path)
            add(tar, "codexer/" + path.relative_to(ROOT).as_posix(), path.read_bytes())


def checksums(root):
    listing = root / "SHA256SUMS"
    files = sorted(path for path in root.rglob("*") if path.is_file() and path != listing)
    if not files:
        raise ValueError("No files to hash")
    with listing.open("w", encoding="utf-8", newline="\n") as f:
        for path in files:
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            f.write(f"{digest}  {path.relative_to(root).as_posix()}\n")
    print(f"{len(files)} SHA-256 checksums in {listing}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    asset = commands.add_parser("portable")
    asset.add_argument("triple", choices=TARGETS)
    asset.add_argument("--build-dir", type=Path, default=Path("target"))
    asset.add_argument("--dist", type=Path, default=Path("dist/assets"))
    for name in ("metadata", "assemble", "checksums"):
        sub = commands.add_parser(name)
        if name != "metadata":
            sub.add_argument("root", type=Path)
        if name != "checksums":
            sub.add_argument("--tag", default=os.environ.get("RELEASE_TAG", ""))
            sub.add_argument("--sha", default=os.environ.get("GITHUB_SHA", ""))
    args = parser.parse_args()
    if args.action == "metadata":
        version, build = version_info(args.tag, args.sha)
        print(f"version={version}\nbuild={build}")
        targets = list(matrix(os.environ.get("FULL_BUILD") == "true"))
        print("matrix=" + json.dumps({"include": targets}))
    elif args.action == "portable":
        portable(args.triple, args.build_dir, args.dist)
    elif args.action == "assemble":
        assemble(args.root, args.tag, args.sha)
    else:
        checksums(args.root)
