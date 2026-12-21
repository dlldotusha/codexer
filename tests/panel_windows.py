"""Verify panel login and deletion using a fake Codex login in Windows ConPTY."""
import json
import os
from pathlib import Path
import queue
import socket
import subprocess
import sys
import tempfile
import threading
import time

from winpty import PtyProcess
import pyte

binary = Path(sys.argv[1]).resolve(strict=True)
fixture = Path(__file__).with_name("fake_codex.py").resolve(strict=True)

with tempfile.TemporaryDirectory(prefix="codexer-panel-") as temp:
    root = Path(temp)
    ordinary = root / "ordinary"
    ordinary.mkdir()
    launcher = root / "login.cmd"
    launcher.write_text(f'@echo off\n"{sys.executable}" "{fixture}" %*\n', encoding="utf-8")
    env = os.environ | {"CODEXER_HOME": str(root), "CODEX_HOME": str(ordinary),
                        "CODEXER_CODEX": str(launcher), "CODEXER_FIXTURE_USAGE": "1"}
    subprocess.run([sys.executable, fixture, "login"], env=env, capture_output=True, check=True)
    ordinary_bytes = (ordinary / "auth.json").read_bytes()

    def entries():
        return json.loads((root / "state.json").read_text(encoding="utf-8"))["profiles"]

    def snapshot():
        endpoint = json.loads((root / "endpoint.json").read_text(encoding="utf-8"))
        with socket.create_connection(("127.0.0.1", endpoint["port"]), timeout=5) as conn:
            packet = {"token": endpoint["token"], "request": "Snapshot"}
            conn.sendall(json.dumps(packet).encode() + b"\n")
            return json.loads(conn.makefile("rb").readline())["result"]

    panel = PtyProcess.spawn([str(binary)], env=env, dimensions=(26, 120))
    screen = pyte.Screen(120, 26)
    stream = pyte.Stream(screen)
    chunks = queue.Queue()

    def consume():
        try:
            while panel.isalive():
                chunks.put(panel.read(8192))
        except (EOFError, OSError):
            pass

    threading.Thread(target=consume, daemon=True).start()

    def wait_text(text):
        deadline = time.monotonic() + 10
        while not any(text in line for line in screen.display):
            if time.monotonic() >= deadline or not panel.isalive():
                raise AssertionError((text, [line.strip() for line in screen.display if line.strip()]))
            try:
                stream.feed(chunks.get(timeout=.25))
            except queue.Empty:
                continue

    try:
        wait_text("F2")
        assert not entries()
        panel.write("\x1bOQ")
        wait_text("Account added")
        account, = entries()
        assert account["checked_at"] is None
        auth_file = root / "profiles" / account["id"] / "auth.json"
        assert auth_file.is_file()
        wait_text("Name")
        wait_text("Reset")
        wait_text("Updated")
        panel.write("\x1bOQ")
        wait_text("This account has already been added")
        panel.write("\x1b[18~")
        wait_text("Request completed, quota updated")
        assert (auth_file.parent / "fixture-warm-complete").exists()
        panel.write("\x1b[15~")
        wait_text("Quota updated")
        wait_text("13%")
        assert entries()[0]["usage"]["weekly"]["remaining"] == 30
        panel.write("\x1b[19~")
        wait_text("Last observed usage   5 h 87%   7 d 70%")
        panel.write("7")
        wait_text("7 days")
        panel.write("\t")
        wait_text("Local Codex sessions")
        panel.write("c")
        wait_text("excl. cache")
        panel.write("\x1b")
        wait_text("F8 usage")
        (auth_file.parent / "fixture-no-weekly").touch()
        panel.write("\x1b[15~")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and entries()[0]["usage"]["weekly"]["remaining"] is not None:
            time.sleep(.05)
        assert entries()[0]["usage"]["weekly"]["remaining"] is None
        (auth_file.parent / "fixture-no-weekly").unlink()
        (auth_file.parent / "fixture-quota-error").touch()
        snapshot_before_error = entries()[0]["usage"]
        panel.write("\x1b[15~")
        wait_text("Codex request")
        assert entries()[0]["usage"] == snapshot_before_error
        (auth_file.parent / "fixture-quota-error").unlink()
        generation = snapshot()["selection_generation"]
        panel.write("\r")
        wait_text("Account selected")
        selected = snapshot()
        assert selected["active"] == account["id"]
        assert selected["selection_generation"] == generation + 1
        panel.write("\x1b[17~")  # F6 must leave the quota alone.
        time.sleep(.6)
        assert entries()[0]["usage"]["weekly"]["remaining"] is None
        panel.write("\x1b[15;2~")
        wait_text("Quotas updated: 1/1")
        assert entries()[0]["usage"]["weekly"]["remaining"] == 30
        panel.write("\x1bOQ")
        wait_text("This account has already been added")
        assert len(entries()) == 1
        assert len(list((root / "profiles").iterdir())) == 1, "duplicate login directory was not removed"
        (root / "fixture-other-owner").touch()
        panel.write("\x1bOQ")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and len(entries()) < 2:
            time.sleep(.05)
        assert len(entries()) == 2
        second = next(p for p in entries() if p['id'] != account['id'])
        panel.write("\x1b[18;2~")
        wait_text("Requests and quotas updated: 2/2")
        assert (root / "profiles" / second['id'] / "fixture-warm-complete").exists()
        (auth_file.parent / "fixture-warm-error").touch()
        panel.write("\x1b[18;2~")
        wait_text("Requests and quotas updated: 1/2")
        (auth_file.parent / "fixture-warm-error").unlink()
        panel.write("\x1b[15;2~")
        wait_text("Quotas updated: 2/2")
        panel.write("\x1b[3;2~")
        wait_text("Delete all accounts")
        panel.write("\x1b")
        time.sleep(.25)
        assert len(entries()) == 2
        (auth_file.parent / "fixture-quota-error").touch()
        panel.write("\x1b[15;2~")
        wait_text("Quotas updated: 1/2")
        (auth_file.parent / "fixture-quota-error").unlink()
        panel.write("\x1b[B")
        time.sleep(.2)
        panel.write("\x1b[3~")
        wait_text("Enter delete")
        panel.write("\r")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and len(entries()) != 1:
            time.sleep(.05)
        assert len(entries()) == 1
        panel.write("\x1b[3~")
        wait_text("Enter delete")
        panel.write("\x1b")
        time.sleep(.25)
        assert auth_file.exists()
        panel.write("\x1b[3~")
        wait_text("Enter delete")
        panel.write("\r")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and entries():
            time.sleep(.05)
        assert entries() == []
        assert not auth_file.exists()
        assert (ordinary / "auth.json").read_bytes() == ordinary_bytes
        (root / "fixture-other-owner").unlink()
        panel.write("\x1bOQ")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and len(entries()) != 1:
            time.sleep(.05)
        assert len(entries()) == 1
        (root / "fixture-other-owner").touch()
        panel.write("\x1bOQ")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and len(entries()) != 2:
            time.sleep(.05)
        assert len(entries()) == 2
        panel.write("\x1b[3;2~")
        wait_text("Delete all accounts")
        panel.write("\r")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and entries():
            time.sleep(.05)
        assert entries() == []
        assert (ordinary / "auth.json").read_bytes() == ordinary_bytes
        print("PASS: panel controls, warm-up, Shift bulk actions and confirmed bulk deletion.")
    finally:
        panel.close(force=True)
        subprocess.run([binary, "daemon", "stop"], env=env, capture_output=True, timeout=10)
