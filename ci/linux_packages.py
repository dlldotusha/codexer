"""Build distro packages from verified static Linux release executables."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import struct
import subprocess
import tarfile
import tempfile
import urllib.request
import zipfile


NFPM = "2.49.2"
DOWNLOADS = {
    "Linux": ("tar.gz", "494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15"),
    "Windows": ("zip", "bff0281ea31e9606b203809750309073b7a721bac09e6d866b9b917125c73aa0"),
}
# nFPM architecture, ELF class, ELF e_machine
TARGETS = {
    "amd64": ("amd64", 2, 62),
    "arm64": ("arm64", 2, 183),
    "riscv64": ("riscv64", 2, 243),
    "i686": ("386", 1, 3),
    "armv7": ("arm7", 1, 40),
    "armv7sf": (None, 1, 40),
    "armv6": ("arm6", 1, 40),
    "armv6sf": (None, 1, 40),
    "loong64": ("loong64", 2, 258),
    "ppc64le": ("ppc64le", 2, 21),
    "ppc64": ("ppc64", 2, 21),
}


def _nfpm(work: Path) -> Path:
    override = os.environ.get("NFPM") or shutil.which("nfpm")
    if override:
        return Path(override).resolve(strict=True)
    system = platform.system()
    if system not in DOWNLOADS or platform.machine().lower() not in ("amd64", "x86_64"):
        raise RuntimeError("Set NFPM to the path of a local nFPM executable")
    ext, digest = DOWNLOADS[system]
    archive = work / f"nfpm_{NFPM}_{system}_x86_64.{ext}"
    url = f"https://github.com/goreleaser/nfpm/releases/download/v{NFPM}/{archive.name}"
    with urllib.request.urlopen(url, timeout=90) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"SHA256 mismatch for {archive.name}")
    archive.write_bytes(data)
    if ext == "zip":
        exe = work / "nfpm.exe"
        with zipfile.ZipFile(archive) as src:
            exe.write_bytes(src.read(exe.name))
    else:
        exe = work / "nfpm"
        with tarfile.open(archive, "r:gz") as src:
            exe.write_bytes(src.extractfile(exe.name).read())
    exe.chmod(0o755)
    return exe


def _check_static(data: bytes, cpu: str) -> None:
    _, elf, machine = TARGETS[cpu]
    endian = ">" if cpu == "ppc64" else "<"
    if (len(data) < 64 or data[:6] != b"\x7fELF" + bytes([elf, 2 if endian == ">" else 1])
            or struct.unpack_from(endian + "H", data, 18)[0] != machine):
        raise ValueError(f"Expected a {cpu} Linux executable")
    offset = struct.unpack_from(endian + ("Q" if elf == 2 else "I"), data, 32 if elf == 2 else 28)[0]
    stride, count = struct.unpack_from(endian + "HH", data, 54 if elf == 2 else 42)
    if not count or stride < 32 or offset + count * stride > len(data):
        raise ValueError("Invalid ELF program header table")
    for i in range(count):
        if struct.unpack_from(endian + "I", data, offset + i * stride)[0] == 3:  # PT_INTERP
            raise ValueError(f"Refusing a dynamically linked {cpu} executable")


def generate(dist: Path, out: Path, version: str, base_url: str):
    """Create packages for supported CPU and distribution combinations."""
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("Expected a numeric major.minor.patch package version")
    builds = {cpu: dist / f"codexer-linux-{cpu}-musl.tar.gz" for cpu in TARGETS}
    if not any(path.is_file() for path in builds.values()):
        return
    destination = out.resolve() / "linux"
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        nfpm = _nfpm(work)
        for cpu, path in builds.items():
            if not path.is_file() or TARGETS[cpu][0] is None:
                continue
            with tarfile.open(path, "r:gz") as archive:
                for name in ("codexer", "LICENSE"):
                    member = archive.getmember(name)
                    if not member.isfile() or not 0 < member.size <= 128 * 1024 * 1024:
                        raise ValueError(f"Invalid {name} in {path}")
                    data = archive.extractfile(member).read()
                    if name == "codexer":
                        _check_static(data, cpu)
                    (work / name).write_bytes(data)
            config = {
                "name": "codexer", "version": version, "release": "2",
                "arch": TARGETS[cpu][0], "platform": "linux",
                "description": "Manage Codex CLI accounts and quotas in the terminal.",
                "homepage": "https://github.com/dlldotusha/codexer",
                "maintainer": "dlldotusha <120504611+dlldotusha@users.noreply.github.com>",
                "license": "AGPL-3.0-only",
                "contents": [
                    {"src": "codexer", "dst": "/usr/bin/codexer", "file_info": {"mode": 0o755}},
                    {"src": "LICENSE", "dst": "/usr/share/licenses/codexer/LICENSE",
                     "file_info": {"mode": 0o644}},
                ],
            }
            if cpu == "i686":
                config["rpm"] = {"arch": "i686"}
            (work / "nfpm.yaml").write_text(json.dumps(config), encoding="utf-8")
            for packager in ("deb", "rpm", "apk", "ipk", "archlinux"):
                # ARMv6 and ARMv7 share the same armhf package name for DEB/IPK.
                if cpu == "armv6" and packager in ("deb", "ipk"):
                    continue
                subprocess.run([nfpm, "package", "-p", packager, "-t", destination],
                               cwd=work, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dist", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("version")
    args = parser.parse_args()
    generate(args.dist, args.out, args.version, "")
