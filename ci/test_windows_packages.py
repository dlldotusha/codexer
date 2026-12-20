"""Offline checks for Windows package layout. No executable payloads run."""
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import unittest
from xml.etree import ElementTree
from zipfile import ZipFile

if __package__:
    from .windows_packages import generate
else:
    from windows_packages import generate


class WindowsPackageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dist = Path(temp.name)
        self.out = self.dist / "packages"
        self.base = "https://github.com/dlldotusha/codexer/releases/download/v67.0.1"

    def stage(self, cpu, machine):
        # Only the DOS and PE signature and architecture fields are read.
        data = struct.pack("<60sI4sH", b"MZ", 64, b"PE\0\0", machine)
        path = self.dist / f"codexer-windows-{cpu}.exe"
        path.write_bytes(data)
        return path

    def test_skip_missing_and_reject_mismatch(self):
        (self.dist / "codexer-win7-amd64.exe").write_bytes(b"separate archive")
        generate(self.dist, self.out, "67.0.1", self.base)
        self.assertFalse(self.out.exists())
        self.stage("arm64", 0x8664)
        with self.assertRaisesRegex(ValueError, "arm64"):
            generate(self.dist, self.out, "67.0.1", self.base)
        self.assertFalse(self.out.exists())

    def test_all_formats_match(self):
        targets = {
            "amd64": (0x8664, "x64", "64bit"),
            "x86": (0x14C, "x86", "32bit"),
            "arm64": (0xAA64, "arm64", "arm64"),
        }
        paths = {cpu: self.stage(cpu, machine) for cpu, (machine, _, _) in targets.items()}
        generate(self.dist, self.out, "67.0.1", self.base)
        manifest = next(self.out.rglob("*.installer.yaml")).read_text(encoding="utf-8")
        scoop = json.loads((self.out / "scoop/codexer.json").read_bytes())
        with ZipFile(self.out / "chocolatey/codexer.67.0.1.nupkg") as package:
            self.assertIsNone(package.testzip())
            for name in ("_rels/.rels", "[Content_Types].xml", "codexer.nuspec"):
                ElementTree.fromstring(package.read(name))
            script = package.read("tools/chocolateyInstall.ps1").decode()
            for cpu, (_, winget, key) in targets.items():
                path = paths[cpu]
                data = path.read_bytes()
                sha = hashlib.sha256(data).hexdigest()
                url = self.base + "/" + path.name
                self.assertIn(f'- Architecture: {winget}\n  InstallerUrl: "{url}"\n'
                              f'  InstallerSha256: {sha.upper()}', manifest)
                self.assertEqual(scoop["architecture"][key], {"url": url + "#/codexer.exe", "hash": sha})
                self.assertEqual(package.read("tools/" + path.name), data)
                self.assertIn("tools/" + path.name + ".ignore", package.namelist())
                self.assertIn(f"'{cpu}' = '{sha}'", script)

    def test_single_architecture(self):
        self.stage("arm64", 0xAA64)
        generate(self.dist, self.out, "67.0.1", self.base)
        manifest = json.loads((self.out / "scoop/codexer.json").read_bytes())
        self.assertEqual(list(manifest["architecture"]), ["arm64"])
        with self.assertRaises(ValueError):
            generate(self.dist, self.out, "67#abcdefg", self.base)
        with self.assertRaises(ValueError):
            generate(self.dist, self.out, "67.0.1", self.base.replace("https:", "http:"))


if __name__ == "__main__":
    unittest.main()
