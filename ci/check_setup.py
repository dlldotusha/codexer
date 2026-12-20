"""Check the self-contained installer on native targets, without changing PATH."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

build = Path(sys.argv[1]).resolve(strict=True)
suffix = ".exe" if os.name == "nt" else ""
installer = build / ("codexer-setup" + suffix)
app = build / ("codexer" + suffix)
with tempfile.TemporaryDirectory() as tmp:
    directory = Path(tmp) / "offline setup"
    command = [installer, "--install-dir", directory]
    subprocess.run(command, check=True, timeout=30)
    destination = directory / app.name
    assert destination.read_bytes() == app.read_bytes()
    assert subprocess.run(command, capture_output=True, timeout=10).returncode != 0
    assert destination.read_bytes() == app.read_bytes()
    env = os.environ | {"PATH": str(directory) + os.pathsep + os.environ.get("PATH", "")}
    # CreateProcess resolves executables using the parent PATH on Windows.
    # Start a clean interpreter with the new PATH, outside the install folder.
    lookup = "import subprocess; subprocess.run(['codexer', '--version'], check=True)"
    result = subprocess.check_output([sys.executable, "-c", lookup], env=env, cwd=tmp, timeout=10)
    assert result == subprocess.check_output([app, "--version"], timeout=10)
    assert subprocess.check_output([installer, "--license"], encoding="utf-8") == Path("LICENSE").read_text(encoding="utf-8")
    print("PASS: offline install, exact payload, command and overwrite protection")
