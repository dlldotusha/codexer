"""Package the standard Windows PE releases. No network or external tools."""
import hashlib
import json
from pathlib import Path
import re
import struct
from urllib.parse import urlsplit
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

HOME = "https://github.com/dlldotusha/codexer"
IDENTIFIER = "B2BAISaaSLLC.codexer"
SUMMARY = "Manage Codex CLI accounts and quotas in the terminal."
# Release filename -> PE machine, WinGet architecture, Scoop architecture.
TARGETS = {
    "amd64": (0x8664, "x64", "64bit"),
    "arm64": (0xAA64, "arm64", "arm64"),
    "x86": (0x014C, "x86", "32bit"),
}


def _winget(path, version, builds):
    root = path / "manifests/b/B2BAISaaSLLC/codexer" / version
    root.mkdir(exist_ok=True, parents=True)
    schema = "1.10.0"

    def write(kind, suffix, body):
        content = (
            f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.{kind}.{schema}.schema.json\n\n"
            f"PackageIdentifier: {IDENTIFIER}\nPackageVersion: '{version}'\n"
            f"{body}\nManifestType: {kind}\nManifestVersion: {schema}\n"
        )
        (root / f"{IDENTIFIER}{suffix}.yaml").write_text(content, encoding="utf-8")

    write("version", "", "DefaultLocale: en-US")
    write("defaultLocale", ".locale.en-US", f"""PackageLocale: en-US
Publisher: B2B AI SaaS LLC
PackageName: codexer
PackageUrl: {HOME}
License: AGPL-3.0-only
LicenseUrl: https://www.gnu.org/licenses/agpl-3.0.html
ShortDescription: {SUMMARY}
Moniker: codexer""")
    installers = "\n".join(
        f"- Architecture: {TARGETS[cpu][1]}\n"
        f"  InstallerUrl: {json.dumps(url)}\n  InstallerSha256: {digest.upper()}"
        for cpu, (_, digest, url) in builds.items()
    )
    write("installer", ".installer", f"""InstallerType: portable
MinimumOSVersion: 10.0.0.0
Commands:
- codexer
Installers:
{installers}""")


def _scoop(path, version, builds):
    manifest = {
        "version": version,
        "description": SUMMARY,
        "homepage": HOME,
        "license": "AGPL-3.0-only",
        "architecture": {
            TARGETS[cpu][2]: {"url": url + "#/codexer.exe", "hash": digest}
            for cpu, (_, digest, url) in builds.items()
        },
        "bin": "codexer.exe",
    }
    path.mkdir(exist_ok=True, parents=True)
    (path / "codexer.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


# Disable automatic shims on *all* payloads, then register just the native one.
# Machine environment reports the OS architecture even in an emulated shell.
_CHOCO_PATH = r"""$ErrorActionPreference = 'Stop'
$cpu = [Environment]::GetEnvironmentVariable('PROCESSOR_ARCHITECTURE', 'Machine')
if (!$cpu) { $cpu = $env:PROCESSOR_ARCHITEW6432 }
if (!$cpu) { $cpu = $env:PROCESSOR_ARCHITECTURE }
if ($cpu -notin 'amd64', 'x86', 'arm64') { throw "Unsupported architecture $cpu" }
$exe = Join-Path $PSScriptRoot "codexer-windows-$($cpu.ToLowerInvariant()).exe"
"""
_INSTALL = r"""if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "No codexer build for $cpu" }
if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $hashes[$cpu]) {
    throw 'codexer SHA256 mismatch'
}
Install-BinFile -Name codexer -Path $exe
"""


def _chocolatey(path, version, builds):
    path.mkdir(exist_ok=True, parents=True)
    with ZipFile(path / f"codexer.{version}.nupkg", "w") as package:
        def add(name, data):
            package.writestr(ZipInfo(name), data, compress_type=ZIP_DEFLATED)

        add("_rels/.rels", """<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Type="http://schemas.microsoft.com/packaging/2010/07/manifest" Target="/codexer.nuspec" Id="R1"/>
</Relationships>""")
        types = "\n".join(
            f'<Default Extension="{ext}" ContentType="application/octet-stream"/>'
            for ext in ("nuspec", "exe", "ignore", "ps1", "txt")
        )
        add("[Content_Types].xml", f"""<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
{types}
</Types>""")
        add("codexer.nuspec", f"""<package xmlns="http://schemas.microsoft.com/packaging/2015/06/nuspec.xsd">
  <metadata>
    <id>codexer</id><version>{version}</version><title>codexer</title>
    <authors>B2B AI SaaS LLC</authors>
    <projectUrl>{HOME}</projectUrl><packageSourceUrl>{HOME}</packageSourceUrl>
    <licenseUrl>https://www.gnu.org/licenses/agpl-3.0.html</licenseUrl>
    <requireLicenseAcceptance>false</requireLicenseAcceptance>
    <description>{SUMMARY} A working Codex CLI installation is required.</description>
    <tags>codex cli terminal portable</tags>
  </metadata>
</package>""")
        add("tools/LICENSE.txt", (Path(__file__).resolve().parents[1] / "LICENSE").read_bytes())
        verification = "Compare each bundled executable with its release asset using Get-FileHash -Algorithm SHA256.\n"
        hashes = "$hashes = @{\n"
        for cpu, (data, digest, url) in builds.items():
            name = f"tools/codexer-windows-{cpu}.exe"
            add(name, data)
            add(name + ".ignore", "")
            hashes += f"  '{cpu}' = '{digest}'\n"
            verification += f"\n{url}\nSHA256 {digest}\n"
        add("tools/VERIFICATION.txt", verification)
        add("tools/chocolateyInstall.ps1", _CHOCO_PATH + hashes + "}\n" + _INSTALL)
        add("tools/chocolateyUninstall.ps1", _CHOCO_PATH + "Uninstall-BinFile -Name codexer -Path $exe\n")


def generate(dist: Path, out: Path, version: str, base_url: str):
    """Emit manifests and one offline Chocolatey package for present Windows builds."""
    builds = {}
    for cpu, (machine, _, _) in TARGETS.items():
        binary = dist / f"codexer-windows-{cpu}.exe"
        if not binary.is_file():
            continue
        data = binary.read_bytes()
        offset = int.from_bytes(data[60:64], "little")
        if data[:2] != b"MZ" or offset < 64 or data[offset:offset+6] != struct.pack("<4sH", b"PE\0\0", machine):
            raise ValueError(f"{binary} is not a {cpu} PE executable")
        builds[cpu] = (data, hashlib.sha256(data).hexdigest(), base_url.rstrip("/") + "/" + binary.name)
    if not builds:
        return
    if not re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", version):
        raise ValueError("Windows packages require a numeric version such as 67.0.1")
    url = urlsplit(base_url)
    if url.scheme != "https" or not url.hostname or re.search(r"[\s?#]", base_url):
        raise ValueError("Use an HTTPS release directory without query or fragment")
    _winget(out / "winget", version, builds)
    _scoop(out / "scoop", version, builds)
    _chocolatey(out / "chocolatey", version, builds)
