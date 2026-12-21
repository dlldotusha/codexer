"""Exercise the local HTTP backend against synthetic upstream credentials."""
import json
import base64
import os
from pathlib import Path
import socket
import subprocess
import shlex
import sys
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
import time
import urllib.error
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler
from loopback import ThreadingHTTPServer

binary = Path(sys.argv[1]).resolve(strict=True)
events = []
slow_started = threading.Event()
slow_release = threading.Event()


class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_response(404)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_POST(self):
        data = self.rfile.read(int(self.headers.get("content-length", "0")))
        events.append((self.path, self.headers.get("Authorization"), data))
        if data == b'{"input":"slow"}':
            slow_started.set()
            assert slow_release.wait(20)
        if data == b'{"input":"ambiguous-disconnect"}':
            self.connection.shutdown(socket.SHUT_RDWR)
            self.connection.close()
            return
        if data == b'{"input":"generic-throttle"}':
            payload = b'{"error":{"code":"rate_limit_exceeded"}}'
            self.send_response(429)
        elif self.headers.get("Authorization") == "Bearer synthetic-sse-limit":
            payload = (b'data: {"type":"error","error":{"type":"usage_limit_reached"}}\n\n'
                       b'data: [DONE]\n\n')
            self.send_response(200)
        elif self.headers.get("Authorization") == "Bearer synthetic-unauthorized":
            payload = b'{"error":{"code":"invalid_token"}}'
            self.send_response(401)
        elif self.headers.get("Authorization") == "Bearer synthetic-a":
            payload = b'{"error":{"type":"usage_limit_reached"}}'
            self.send_response(429)
        else:
            payload = (
                b'data: {"type":"response.created","response":{"id":"resp-fixture"}}\n\n'
                b'data: {"type":"response.output_item.done","item":{"type":"message","role":"assistant",'
                b'"id":"msg-fixture","content":[{"type":"output_text","text":"fixture success"}]}}\n\n'
                b'data: {"type":"response.completed","response":{"id":"resp-fixture",'
                b'"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}\n\n'
                b'data: [DONE]\n\n'
            )
            self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


upstream = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
threading.Thread(target=upstream.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix="codexer-gateway-") as tmp:
        root = Path(tmp)
        profiles = []
        for token in ("synthetic-a", "synthetic-b"):
            identifier = str(uuid.uuid4())
            home = root / "profiles" / identifier
            home.mkdir(parents=True)
            (home / "auth.json").write_text(json.dumps({
                "auth_mode": "chatgpt",
                "tokens": {"access_token": token, "id_token": "fixture." + base64.urlsafe_b64encode(json.dumps({"name":"Fixture","https://api.openai.com/auth":{"user_id":token,"chatgpt_account_id":"workspace-"+token}}).encode()).decode().rstrip("=") + ".fixture", "account_id": "workspace-" + token},
            }))
            profiles.append({
                "id": identifier, "watched_home": None, "name": None, "email": None,
                "signed_in": True, "usage": {"session": {}, "weekly": {}, "ordinary_allowed": None},
                "checked_at": None, "error": None, "archived": False,
            })
        (root / "state.json").write_text(json.dumps({"profiles": profiles, "active": profiles[0]["id"]}))
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            port = reserve.getsockname()[1]
        secret = "local-test-key-" + "x" * 40
        env = os.environ | {
            "CODEXER_HOME": str(root), "CODEX_HOME": str(root / "empty-codex"), "CODEXER_LOCAL_BEARER": secret,
            "CODEXER_TEST_UPSTREAM": f"http://127.0.0.1:{upstream.server_port}",
            "NO_PROXY": "127.0.0.1,localhost",
        }
        fixture = Path(__file__).with_name("fake_refresh.py")
        launcher = root / ("refresh.cmd" if os.name == "nt" else "refresh")
        if os.name == "nt":
            launcher.write_text(f'@echo off\n"{sys.executable}" "{fixture}" %*\n')
        else:
            launcher.write_text(f'#!/bin/sh\nexec {shlex.quote(sys.executable)} {shlex.quote(str(fixture))} "$@"\n')
            launcher.chmod(0o700)
        env["CODEXER_CODEX"] = str(launcher)
        process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError(process.stderr.read().decode(errors="replace"))
                    time.sleep(.05)

            def post(key, payload):
                request = urllib.request.Request(f"http://127.0.0.1:{port}/v1/responses", data=payload,
                    headers={"Authorization": f"Bearer {key}", "Content-Type": "application/json",
                             "thread-id": str(uuid.uuid4())}, method="POST")
                return urllib.request.urlopen(request, timeout=5)

            try:
                post("invalid", b"{}")
                raise AssertionError("unauthorized request succeeded")
            except urllib.error.HTTPError as error:
                assert error.code == 401
            with post("synthetic-a", b'{"input":"synthetic"}') as response:
                assert response.status == 200 and b"response.completed" in response.read()
            assert [(path, auth) for path, auth, _ in events] == [
                ("/codex/responses", "Bearer synthetic-a"),
                ("/codex/responses", "Bearer synthetic-b"),
            ], events
            assert all(data == b'{"input":"synthetic"}' for _, _, data in events)
            with post(secret, b'{"input":"next"}') as response:
                assert response.status == 200
            assert len(events) == 3 and events[-1][1] == "Bearer synthetic-b"
            state_path = root / "state.json"
            state = json.loads(state_path.read_text())
            state["profiles"][0]["archived"] = True
            state_path.write_text(json.dumps(state))
            try:
                post("synthetic-a", b"{}")
                raise AssertionError("archived login authenticated")
            except urllib.error.HTTPError as error:
                assert error.code == 401
            state["profiles"][0]["archived"] = False
            state_path.write_text(json.dumps(state))
            print("PASS: loopback authentication, explicit quota failover, streaming and account affinity.")

            # A heartbeat must complete while a model request is still waiting
            # for response headers, without changing the account for that turn.
            base = f"http://127.0.0.1:{port}/relay/{uuid.uuid4()}"
            def relay(path, data=None, timeout=15):
                req = urllib.request.Request(base + path, data=data, headers={
                    "Authorization": "Bearer " + secret, "Content-Type": "application/json",
                    "thread-id": str(uuid.uuid4()),
                })
                with urllib.request.urlopen(req, timeout=timeout) as response:
                    return response.read()

            pin = {"profile": profiles[1]["id"], "generation": 1}
            relay("/pin", json.dumps(pin).encode())
            with ThreadPoolExecutor(max_workers=1) as pool:
                waiting = pool.submit(relay, "/v1/responses", b'{"input":"slow"}')
                try:
                    assert slow_started.wait(3)
                    assert relay("/pin", timeout=2) == b""
                    assert not waiting.done()
                finally:
                    slow_release.set()
                assert b"response.completed" in waiting.result(timeout=5)
            assert json.loads(relay("/pin")) == pin
            print("PASS: heartbeat succeeds during a slow request and preserves the pinned account.")

            process.terminate()
            process.wait(timeout=5)
            events.clear()
            process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError(process.stderr.read().decode(errors="replace"))
                    time.sleep(.05)
            try:
                post(secret, b'{"input":"generic-throttle"}')
                raise AssertionError("generic throttle succeeded")
            except urllib.error.HTTPError as error:
                assert error.code == 429 and b"rate_limit_exceeded" in error.read()
            assert len(events) == 1, events
            events.clear()
            try:
                post(secret, b'{"input":"ambiguous-disconnect"}')
                raise AssertionError("disconnect succeeded")
            except urllib.error.HTTPError as error:
                assert error.code == 502
            assert len(events) == 1, events
            print("PASS: generic throttling and uncertain disconnect do not replay requests.")
            process.terminate()
            process.wait(timeout=5)
            events.clear()
            first_home = root / "profiles" / profiles[0]["id"]
            token_payload = base64.urlsafe_b64encode(json.dumps({"exp": 1}).encode()).decode().rstrip("=")
            first_auth = first_home / "auth.json"
            first_auth.write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
                "access_token": f"synthetic.{token_payload}.signature", "account_id": "workspace-a"
            }}))
            process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError(process.stderr.read().decode(errors="replace"))
                    time.sleep(.05)
            with post(secret, b'{"input":"expired"}') as response:
                assert response.status == 200 and b"response.completed" in response.read()
            assert [auth for _, auth, _ in events] == ["Bearer synthetic-refreshed"], events
            assert (first_home / "refresh-count").read_text().splitlines() == ["refresh"]
            process.terminate()
            process.wait(timeout=5)
            events.clear()
            first_auth.write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
                "access_token": "synthetic-unauthorized", "account_id": "workspace-a"
            }}))
            process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError(process.stderr.read().decode(errors="replace"))
                    time.sleep(.05)
            with post(secret, b'{"input":"401"}') as response:
                assert response.status == 200
            assert [auth for _, auth, _ in events] == [
                "Bearer synthetic-unauthorized", "Bearer synthetic-refreshed"
            ], events
            assert len((first_home / "refresh-count").read_text().splitlines()) == 2
            print("PASS: expired credential and 401 are refreshed once through Codex.")
            process.terminate()
            process.wait(timeout=5)
            events.clear()
            first_auth.write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
                "access_token": "synthetic-sse-limit", "account_id": "workspace-a"
            }}))
            process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError(process.stderr.read().decode(errors="replace"))
                    time.sleep(.05)
            with post(secret, b'{"input":"sse-limit"}') as response:
                assert response.status == 200 and b"response.completed" in response.read()
            assert [auth for _, auth, _ in events] == [
                "Bearer synthetic-sse-limit", "Bearer synthetic-b"
            ], events
            print("PASS: pre-output SSE quota rejection resumes on another account.")
            if "--codex" not in sys.argv[2:]:
                sys.exit(0)
            process.terminate()
            process.wait(timeout=5)
            events.clear()
            first_auth.write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
                "access_token": "synthetic-a", "account_id": "workspace-a"
            }}))
            process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError(process.stderr.read().decode(errors="replace"))
                    time.sleep(.05)

            codex_home = root / "codex-home"
            codex_home.mkdir()
            (codex_home / "config.toml").write_text(
                'model_provider = "codexer"\n'
                'model = "gpt-6.2-sol"\n'
                '[model_providers.codexer]\n'
                'name = "codexer"\n'
                f'base_url = "http://127.0.0.1:{port}/v1"\n'
                'env_key = "CODEXER_TEST_BEARER"\n'
                'wire_api = "responses"\n'
                'supports_websockets = false\n',
                encoding="utf-8",
            )
            codex_env = env | {"CODEX_HOME": str(codex_home), "CODEXER_TEST_BEARER": secret}
            result = subprocess.run(
                ["codex", "exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "fixture task"],
                cwd=root, env=codex_env, capture_output=True, encoding="utf-8", timeout=60,
            )
            assert result.returncode == 0, (result.stdout, result.stderr)
            assert "fixture success" in result.stdout, (result.stdout, result.stderr)
            assert "Reconnecting" not in result.stdout, result.stdout
            assert [auth for path, auth, _ in events if path == "/codex/responses"] == [
                "Bearer synthetic-a", "Bearer synthetic-b"
            ], events
            print("PASS: installed Codex CLI completes one turn through both synthetic accounts.")
            process.terminate()
            process.wait(timeout=5)
            events.clear()
            for profile, token in zip(profiles, ("synthetic-a", "synthetic-b")):
                path = root / "profiles" / profile["id"] / "auth.json"
                payload = base64.urlsafe_b64encode(json.dumps({"name": "Fixture", "https://api.openai.com/auth": {
                    "user_id": token, "chatgpt_account_id": "workspace-" + token
                }}).encode()).decode().rstrip("=")
                path.write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
                    "access_token": token, "id_token": "fixture." + payload + ".fixture", "account_id": "workspace-" + token
                }}))
            (root / "state.json").write_text(json.dumps({"profiles": profiles, "active": profiles[0]["id"]}))
            (codex_home / "config.toml").write_text('model = "gpt-6.2-sol"\n', encoding="utf-8")
            wrapper_env = env | {"CODEX_HOME": str(codex_home)}
            wrapper_env.pop("CODEXER_CODEX", None)
            result = subprocess.run(
                [binary, "run", "exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "fixture task"],
                cwd=root, env=wrapper_env, capture_output=True, encoding="utf-8", timeout=60,
            )
            assert result.returncode == 0, (result.stdout, result.stderr)
            assert "fixture success" in result.stdout, (result.stdout, result.stderr)
            assert "Reconnecting" not in result.stdout, result.stdout
            assert [auth for path, auth, _ in events if path == "/codex/responses"] == [
                "Bearer synthetic-a", "Bearer synthetic-b"
            ], events
            active = json.loads(subprocess.check_output([binary, "profile", "list"], env=wrapper_env, encoding="utf-8"))
            a = next(item for item in active if item["id"] == profiles[0]["id"])
            assert a["usage"]["ordinary_allowed"] is False, a
            print("PASS: codexer run launches Codex and switches accounts on quota exhaustion.")
            started = next(json.loads(line) for line in result.stdout.splitlines()
                           if json.loads(line).get("type") == "thread.started")
            thread_id = started["thread_id"]
            follow = subprocess.run(
                [binary, "run", "exec", "resume", "--json", "--skip-git-repo-check",
                 thread_id, "continue fixture task"],
                cwd=root, env=wrapper_env, capture_output=True, encoding="utf-8", timeout=60,
            )
            assert follow.returncode == 0 and "fixture success" in follow.stdout, (follow.stdout, follow.stderr)
            resumed = next(json.loads(line) for line in follow.stdout.splitlines()
                           if json.loads(line).get("type") == "thread.started")
            assert resumed["thread_id"] == thread_id, (resumed, thread_id)
            assert events[-1][1] == "Bearer synthetic-b", events
            assert b"fixture task" in events[-1][2], "resumed request lacks prior context"
            print("PASS: same thread resumes with prior context and selected account.")
            stock_home = root / "stock-home"
            stock_home.mkdir()
            stock_env = wrapper_env | {"CODEX_HOME": str(stock_home), "OPENAI_API_KEY": "synthetic-b"}
            stock = subprocess.run(
                ["codex", "-c", f'openai_base_url="http://127.0.0.1:{upstream.server_port}/v1"',
                 "exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "original stock task"],
                cwd=root, env=stock_env, capture_output=True, encoding="utf-8", timeout=60,
            )
            assert stock.returncode == 0, (stock.stdout, stock.stderr)
            stock_id = next(json.loads(line)["thread_id"] for line in stock.stdout.splitlines()
                            if json.loads(line).get("type") == "thread.started")
            migrated = subprocess.run(
                [binary, "run", "exec", "resume", "--json", "--skip-git-repo-check",
                 stock_id, "continue stock task"],
                cwd=root, env=stock_env, capture_output=True, encoding="utf-8", timeout=60,
            )
            subprocess.run([binary, "daemon", "stop"], env=wrapper_env, capture_output=True, timeout=10)
            assert migrated.returncode == 0, (migrated.stdout, migrated.stderr)
            assert b"original stock task" in events[-1][2], "stock context lost"
            print("PASS: existing native Codex thread resumes through codexer.")
        finally:
            if "wrapper_env" in locals():
                subprocess.run([binary, "daemon", "stop"], env=wrapper_env, capture_output=True, timeout=10)
                end = time.monotonic() + 5
                while (root / "endpoint.json").exists() and time.monotonic() < end:
                    time.sleep(.05)
            process.terminate()
            process.wait(timeout=5)
finally:
    upstream.shutdown()
    upstream.server_close()
