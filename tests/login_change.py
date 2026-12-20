"""A delayed quota error must not limit a replacement login in the same profile."""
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
import urllib.error
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler
from loopback import ThreadingHTTPServer

binary = Path(sys.argv[1]).resolve(strict=True)
entered, release = threading.Event(), threading.Event()
events = []


class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        token = self.headers.get("Authorization")
        events.append(token)
        if token == "Bearer synthetic-old":
            entered.set()
            if not release.wait(10):
                return
            data = b'{"error":{"type":"usage_limit_reached"}}'
            self.send_response(429)
        else:
            data = b'data: {"type":"response.completed"}\n\n'
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


server = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
threading.Thread(target=server.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix="codexer-login-") as temp:
        root = Path(temp)
        ident = str(uuid.uuid4())
        home = root / "profiles" / ident
        home.mkdir(parents=True)

        def write_auth(token):
            claims = {"https://api.openai.com/auth": {"user_id": token, "chatgpt_account_id": token}}
            payload = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
            contents = {"auth_mode": "chatgpt", "tokens": {"access_token": token,
                        "id_token": "fixture." + payload + ".fixture", "account_id": token}}
            replacement = home / "auth.new"
            replacement.write_text(json.dumps(contents))
            replacement.replace(home / "auth.json")

        write_auth("synthetic-old")
        profile = {"id": ident, "watched_home": None, "name": None, "email": None,
                   "signed_in": True, "usage": {"session": {}, "weekly": {}, "ordinary_allowed": None},
                   "checked_at": None, "error": None, "archived": False}
        (root / "state.json").write_text(json.dumps({"profiles": [profile], "active": ident}))
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            port = reserve.getsockname()[1]
        secret = "local-test-key-" + "x" * 40
        env = os.environ | {"CODEXER_HOME": str(root), "CODEX_HOME": str(root / "empty-codex"), "CODEXER_LOCAL_BEARER": secret,
                            "CODEXER_TEST_UPSTREAM": f"http://127.0.0.1:{server.server_port}",
                            "NO_PROXY": "127.0.0.1,localhost"}
        subprocess.run([binary, "profile", "list"], env=env, check=True, capture_output=True, timeout=15)
        old_identity = json.loads((root / "state.json").read_text())["profiles"][0].get("login_fingerprint")
        assert old_identity, "daemon did not inspect the initial login"
        process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)

        def request():
            req = urllib.request.Request(f"http://127.0.0.1:{port}/v1/responses", data=b'{}',
                headers={"Authorization": "Bearer " + secret, "thread-id": str(uuid.uuid4())}, method="POST")
            try:
                with urllib.request.urlopen(req, timeout=15) as response:
                    return response.status
            except urllib.error.HTTPError as error:
                return error.code

        try:
            end = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > end:
                        raise AssertionError("gateway did not start")
                    time.sleep(.05)
            results = []
            worker = threading.Thread(target=lambda: results.append(request()))
            worker.start()
            assert entered.wait(10), "old login did not reach upstream"
            write_auth("synthetic-new")
            subprocess.run([binary, "profile", "refresh", ident], env=env, check=True, capture_output=True, timeout=10)
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                state = json.loads((root / "state.json").read_text())
                if state["profiles"][0].get("login_fingerprint") not in (None, old_identity):
                    break
                time.sleep(.05)
            else:
                raise AssertionError("daemon did not observe the replacement login")
            release.set()
            worker.join(timeout=15)
            assert not worker.is_alive() and results == [429], results
            assert request() == 200
            state = json.loads((root / "state.json").read_text())
            assert state["profiles"][0]["usage"]["ordinary_allowed"] is not False, state
            assert events == ["Bearer synthetic-old", "Bearer synthetic-new"], events
            print("PASS: delayed quota error does not limit replacement login.")
        finally:
            release.set()
            process.terminate()
            process.wait(timeout=5)
            subprocess.run([binary, "daemon", "stop"], env=env, capture_output=True, timeout=10)
finally:
    server.shutdown()
    server.server_close()
