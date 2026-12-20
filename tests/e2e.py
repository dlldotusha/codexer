"""Exercise a passive monitor using synthetic files and no network client."""
import base64
import datetime
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import time

exe = Path(sys.argv[1]).resolve(strict=True)
fixture_script = Path(__file__).with_name("fake_codex.py")

def login(home, owner="test-owner", workspace="test-workspace"):
    claims = {
        "name": "OpenAI Fixture",
        "email": "same@example.com",
        "https://api.openai.com/auth": {"chatgpt_user_id": owner, "chatgpt_account_id": workspace},
    }
    encoded = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
    path = home / "auth.json"
    pending = home / "auth-temp.json"
    pending.write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
        "id_token": "fixture." + encoded + ".fixture", "account_id": workspace,
    }}), encoding="utf-8")
    pending.replace(path)

def create_rollout(directory, name, owner="test-owner", workspace="test-workspace"):
    path = directory / f"rollout-{name}.jsonl"
    with path.open("w", encoding="utf-8") as f:
        f.write(json.dumps({"type": "session_meta", "payload": {
            "creator_user_id": owner, "creator_account_id": workspace, "model_provider": "openai"
        }}) + "\n")
    return path

def snapshot(path, used, timestamp):
    data = {"type": "event_msg", "timestamp": datetime.datetime.fromtimestamp(timestamp, datetime.timezone.utc).isoformat(),
            "payload": {"type": "token_count", "rate_limits": {
                "limit_id": "codex",
                "primary": {"used_percent": used, "window_minutes": 300, "resets_at": timestamp + 5000},
                "secondary": {"used_percent": 39, "window_minutes": 10080, "resets_at": timestamp + 600000},
            }}}
    with path.open("a", encoding="utf-8") as f:
        f.write(json.dumps(data) + "\n")

with tempfile.TemporaryDirectory(prefix="codexer-e2e-") as tmp:
    root = Path(tmp)
    usual = root / "usual"
    usual.mkdir()
    login(usual)
    manual = root / "profiles" / "2e6634d0-a6d9-4bf1-9af0-3143268fa999"
    manual.mkdir(parents=True)
    login(manual)
    directory = manual / "sessions" / "2026" / "12" / "17"
    directory.mkdir(parents=True)
    thread = create_rollout(directory, "fixture")
    stamp = int(time.time()) - 25
    snapshot(thread, 33, stamp)
    wrong = create_rollout(directory, "other-account", owner="another-owner")
    snapshot(wrong, 5, stamp + 1)
    for index in range(35):
        unrelated = create_rollout(directory, f"unrelated-{index}", owner="unrelated")
        snapshot(unrelated, 7, stamp + 2)

    launcher = root / ("fixture.cmd" if os.name == "nt" else "fixture")
    if os.name == "nt":
        launcher.write_text(f'@echo off\n"{sys.executable}" "{fixture_script}" %*\n', encoding="utf-8")
    else:
        launcher.write_text(f'#!/bin/sh\nexec {shlex.quote(sys.executable)} {shlex.quote(str(fixture_script))} "$@"\n', encoding="utf-8")
        launcher.chmod(0o700)
    env = os.environ | {"CODEXER_HOME": str(root), "CODEX_HOME": str(usual), "CODEXER_CODEX": str(launcher)}
    legacy_id = "1a1bba44-83a3-4f4c-ad9a-790e9729a1f2"
    (root / "state.json").write_text(json.dumps({"active": legacy_id, "profiles": [{
        "id": legacy_id, "watched_home": str(usual), "signed_in": True, "archived": False,
        "usage": {"session": {}, "weekly": {}, "ordinary_allowed": None}
    }]}), encoding="utf-8")

    def cli(*args):
        process = subprocess.run([exe, *args], env=env, capture_output=True, encoding="utf-8", timeout=15)
        assert process.returncode == 0, (args, process.stdout, process.stderr)
        return process.stdout.strip()

    def await_watched(check):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            profiles = json.loads(cli("profile", "list"))
            if profiles and check(profiles[0]):
                return profiles[0]
            time.sleep(.1)
        raise AssertionError(profiles)

    def stop():
        cli("daemon", "stop")
        end = time.monotonic() + 5
        while (root / "endpoint.json").exists() and time.monotonic() < end:
            time.sleep(.05)
        assert not (root / "endpoint.json").exists()

    try:
        cli("daemon", "start")
        assert json.loads(cli("profile", "list")) == []
        assert (usual / "auth.json").exists()
        added = cli("login").splitlines()[-1]
        profile_home = root / "profiles" / added
        directory.rename(profile_home / "rollouts-under-test")
        dated = profile_home / "sessions" / "2026" / "12" / "17"
        dated.parent.mkdir(parents=True)
        (profile_home / "rollouts-under-test").rename(dated)
        thread = dated / thread.name
        cli("profile", "refresh", added)
        watched = await_watched(lambda p: p["checked_at"] == stamp)
        assert watched["name"] == "OpenAI Fixture"
        assert watched["email"] == "same@example.com"
        assert watched["usage"]["session"]["remaining"] == 67
        assert watched["usage"]["weekly"]["remaining"] == 61
        id = watched["id"]
        assert not (root / "unexpected-process").exists()

        snapshot(thread, 100, stamp + 5)
        watched = await_watched(lambda p: p["checked_at"] == stamp + 5)
        assert watched["usage"]["session"]["remaining"] == 0

        login(profile_home, owner="another-owner")
        watched = await_watched(lambda p: p["checked_at"] == stamp + 1)
        assert watched["usage"]["session"]["remaining"] == 95
        login(profile_home, owner="unknown-owner")
        assert await_watched(lambda p: p["checked_at"] is None)["id"] == id
        older = profile_home / "sessions" / "2025" / "01" / "01"
        older.mkdir(parents=True)
        other = create_rollout(older, "resumed", owner="unknown-owner")
        snapshot(other, 50, stamp + 10)
        assert await_watched(lambda p: p["checked_at"] == stamp + 10)["usage"]["session"]["remaining"] == 50

        a = cli("profile", "add").splitlines()[-1]
        (root / "fixture-other-owner").touch()
        b = cli("auth").splitlines()[-1]
        assert len({id, a, b}) == 3
        assert [p["id"] for p in json.loads(cli("profile", "list"))] == [id, a, b]
        cli("profile", "archive", a)
        assert [p["id"] for p in json.loads(cli("profile", "list"))] == [id, b]
        cli("profile", "restore", a)
        assert [p["id"] for p in json.loads(cli("profile", "list"))] == [id, a, b]

        stop()
        cli("daemon", "start")
        assert await_watched(lambda p: p["checked_at"] == stamp + 10)["id"] == id
        assert not (root / "unexpected-process").exists()
        print("PASS: file notification, actual snapshot timestamps, account attribution, resumed files, stable UUIDs and no background Codex processes.")
    finally:
        if (root / "endpoint.json").exists():
            stop()
