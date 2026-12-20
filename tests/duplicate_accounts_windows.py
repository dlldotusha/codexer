"""Exercise duplicate account rejection through independent concurrent logins."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

binary = str(Path(sys.argv[1]).resolve(strict=True))
fixture = Path(__file__).with_name("fake_codex.py").resolve(strict=True)
with tempfile.TemporaryDirectory(prefix="codexer-dedup-") as temp:
    root = Path(temp)
    home = root / "ordinary"
    home.mkdir()
    launcher = root / "login.cmd"
    launcher.write_text(f'@echo off\n"{sys.executable}" "{fixture}" %*\n', encoding="utf-8")
    env = os.environ | {"CODEXER_HOME": str(root), "CODEX_HOME": str(home), "CODEXER_CODEX": str(launcher)}
    def run(*args):
        return subprocess.run([binary, *args], env=env, capture_output=True, timeout=30)
    def profiles():
        return json.loads((root / "state.json").read_text(encoding="utf-8"))["profiles"]
    try:
        assert run("daemon", "start").returncode == 0
        with ThreadPoolExecutor(max_workers=2) as pool:
            results = list(pool.map(lambda _: run("profile", "add"), range(2)))
        assert sorted(p.returncode == 0 for p in results) == [False, True]
        assert len(profiles()) == 1
        assert len(list((root / "profiles").iterdir())) == 1
        first = profiles()[0]["id"]
        (root / "fixture-other-workspace").touch()
        assert run("profile", "add").returncode != 0, "same owner in another workspace is still a duplicate"
        assert len(profiles()) == 1
        (root / "fixture-other-workspace").unlink()
        assert run("profile", "archive", first).returncode == 0
        assert run("profile", "add").returncode != 0, "archived login must still prevent duplicates"
        assert len(profiles()) == 1
        (root / "fixture-other-owner").touch()
        assert run("auth", "--device-auth").returncode == 0
        assert len(profiles()) == 2, "distinct people with same name must both be accepted"
        assert run("profile", "restore", first).returncode == 0
        assert len([p for p in profiles() if not p["archived"]]) == 2
        print("PASS: concurrent duplicate blocked, archived duplicate blocked, distinct owner accepted")
    finally:
        run("daemon", "stop")
