"""Verify quota headers are attributed to the account that served the request.
Usage: python tests/quota_routing.py path/to/codexer.exe
"""
import base64
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler
from loopback import ThreadingHTTPServer

binary = Path(sys.argv[1]).resolve(strict=True)
events = []
reset_at = int(time.time()) + 3600
success_stream = (
    b'data: {"type":"response.created","response":{"id":"fixture"}}\r\n\r\n'
    b'data: {"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":87,"window_minutes":300},'
    b'"secondary":{"used_percent":70,"window_minutes":10080}}}\r\n\r\n'
    b'data: {"type":"response.completed","response":{"id":"fixture","usage":'
    b'{"input_tokens":800,"input_tokens_details":{"cached_tokens":600},"output_tokens":30}}}\r\n\r\n'
)


class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        auth = self.headers.get("Authorization")
        events.append(auth)
        if auth == "Bearer synthetic-a":
            body = json.dumps({"error": {"type": "usage_limit_reached", "resets_at": reset_at,
                                         "limit_window_minutes": 300}}).encode()
            self.send_response(429)
        else:
            body = success_stream
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("x-codex-primary-used-percent", "37")
            self.send_header("x-codex-primary-window-minutes", "300")
            self.send_header("x-codex-secondary-used-percent", "12")
            self.send_header("x-codex-secondary-window-minutes", "10080")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


server = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
threading.Thread(target=server.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix="codexer-quota-") as tmp:
        root = Path(tmp)
        profiles = []
        for token in ("synthetic-a", "synthetic-b"):
            identifier = str(uuid.uuid4())
            home = root / "profiles" / identifier
            home.mkdir(parents=True)
            claims = {"https://api.openai.com/auth": {"user_id": token, "chatgpt_account_id": token}}
            payload = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
            (home / "auth.json").write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
                "access_token": token, "id_token": "fixture." + payload + ".fixture", "account_id": token
            }}))
            profiles.append({"id": identifier, "watched_home": None, "name": None, "email": None,
                             "signed_in": True, "usage": {"session": {}, "weekly": {}, "ordinary_allowed": None},
                             "checked_at": None, "error": None, "archived": False})
        (root / "state.json").write_text(json.dumps({"profiles": profiles, "active": profiles[0]["id"]}))
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            port = reserve.getsockname()[1]
        secret = "local-test-key-" + "x" * 40
        env = os.environ | {"CODEXER_HOME": str(root), "CODEX_HOME": str(root / "empty-codex"), "CODEXER_LOCAL_BEARER": secret,
                            "CODEXER_TEST_UPSTREAM": f"http://127.0.0.1:{server.server_port}",
                            "NO_PROXY": "127.0.0.1,localhost"}
        subprocess.run([binary, "profile", "list"], env=env, check=True, capture_output=True, timeout=15)
        process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        try:
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError("gateway did not start")
                    time.sleep(.05)
            request = urllib.request.Request(f"http://127.0.0.1:{port}/v1/responses", data=b'{"input":"test"}',
                                             headers={"Authorization": "Bearer " + secret,
                                                      "Content-Type": "application/json", "thread-id": str(uuid.uuid4())}, method="POST")
            with urllib.request.urlopen(request, timeout=10) as response:
                assert response.status == 200 and response.read() == success_stream
            assert events == ["Bearer synthetic-a", "Bearer synthetic-b"], events
            state = json.loads((root / "state.json").read_text())
            by_id = {p["id"]: p for p in state["profiles"]}
            a, b = (by_id[p["id"]] for p in profiles)
            assert a["usage"]["session"].get("remaining") == 0, a
            assert a["usage"]["session"].get("reset") == reset_at, a
            assert a["usage"]["limit_reset_at"] == reset_at, a
            assert a["usage"]["weekly"].get("remaining") != 88, a
            assert b["usage"]["session"].get("remaining") == 13, b
            assert b["usage"]["weekly"].get("remaining") == 30, b
            print("PASS: SSE quota supersedes older headers, with unchanged response bytes and correct login.")
            def history(profile):
                folder = root / "usage" / profile["id"]
                return [json.loads(row)[1] for path in folder.glob("*.jsonl")
                        for row in path.read_bytes().splitlines() if row.endswith(b"]")]
            deadline = time.monotonic() + 5
            while not any(row["tokens"] for row in history(b)) and time.monotonic() < deadline:
                time.sleep(.05)
            assert not any(row["tokens"] for row in history(a))
            assert any(row["short"] == 87 and row["week"] == 70 for row in history(b))
            assert [row["tokens"] for row in history(b) if row["tokens"]] == [
                {"input": 800, "cached": 600, "output": 30, "reasoning": 0}]
            print("PASS: token and quota history follows the serving account.")
            process.terminate()
            process.wait(timeout=5)
            subprocess.run([binary, "daemon", "stop"], env=env, capture_output=True, timeout=10, check=True)
            state["active"] = profiles[0]["id"]
            next(p for p in state["profiles"] if p["id"] == profiles[1]["id"])["archived"] = True
            (root / "state.json").write_text(json.dumps(state))
            events.clear()
            process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env,
                                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError("restarted gateway did not start")
                    time.sleep(.05)
            try:
                urllib.request.urlopen(request, timeout=10)
                raise AssertionError("gateway retried a login before its recorded reset")
            except urllib.error.HTTPError as error:
                assert error.code == 503
            assert not events, events
            print("PASS: reset deadline survives a backend restart.")
        finally:
            process.terminate()
            process.wait(timeout=5)
            subprocess.run([binary, "daemon", "stop"], env=env, capture_output=True, timeout=10)
finally:
    server.shutdown()
    server.server_close()
