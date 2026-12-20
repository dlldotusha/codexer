"""Verify late responses cannot undo a manual account selection."""
import base64
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler
from loopback import ThreadingHTTPServer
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

binary = Path(sys.argv[1]).resolve(strict=True)
arrived, release = threading.Event(), threading.Event()
sent = []


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        sent.append((self.headers.get("Authorization"), body))
        if b"held-request" in body:
            arrived.set()
            assert release.wait(10)
        data = b'data: {"type":"response.completed"}\n\n'
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
threading.Thread(target=server.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix="codexer-selection-") as temp:
        root = Path(temp)
        profiles = []
        for token in ("fixture-a", "fixture-b"):
            ident = str(uuid.uuid4())
            directory = root / "profiles" / ident
            directory.mkdir(parents=True)
            claims = {"https://api.openai.com/auth": {"user_id": token, "chatgpt_account_id": token}}
            encoded = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
            (directory / "auth.json").write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
                "access_token": token, "id_token": "fixture." + encoded + ".fixture", "account_id": token}}))
            profiles.append({"id": ident, "signed_in": True, "archived": False,
                             "usage": {"session": {}, "weekly": {}, "ordinary_allowed": None}})
        (root / "state.json").write_text(json.dumps({"profiles": profiles, "active": profiles[0]["id"]}))
        env = os.environ | {"CODEXER_HOME": str(root), "CODEX_HOME": str(root / "ordinary"),
                            "CODEXER_TEST_UPSTREAM": f"http://127.0.0.1:{server.server_port}",
                            "NO_PROXY": "127.0.0.1,localhost"}
        try:
            subprocess.run([binary, "daemon", "start"], env=env, capture_output=True, check=True, timeout=15)
            endpoint = json.loads((root / "endpoint.json").read_text())

            def post(value):
                request = urllib.request.Request(
                    f"http://127.0.0.1:{endpoint['backend_port']}/v1/responses",
                    data=json.dumps({"input": value}).encode(),
                    headers={"Authorization": "Bearer " + endpoint["token"], "thread-id": str(uuid.uuid4())})
                with urllib.request.urlopen(request, timeout=15) as result:
                    return result.read()

            def select(ident):
                packet = {"token": endpoint["token"], "request": {"Select": ident}}
                with socket.create_connection(("127.0.0.1", endpoint["port"]), timeout=5) as conn:
                    conn.sendall(json.dumps(packet).encode() + b"\n")
                    result = json.loads(conn.makefile("rb").readline())
                    assert result.get("result") == "ok", result

            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                state = json.loads((root / "state.json").read_text())
                if all(p.get("login_fingerprint") for p in state["profiles"]):
                    break
                time.sleep(.05)
            else:
                raise AssertionError("profiles were not inspected")
            with ThreadPoolExecutor(max_workers=1) as executor:
                slow = executor.submit(post, "held-request")
                try:
                    assert arrived.wait(5)
                    select(profiles[1]["id"])
                finally:
                    release.set()
                assert b"response.completed" in slow.result(timeout=10)
            assert json.loads((root / "state.json").read_text())["active"] == profiles[1]["id"]
            assert b"response.completed" in post("after-selection")
            assert sent[0][0] == "Bearer fixture-a" and sent[-1][0] == "Bearer fixture-b"
            print("PASS: delayed response cannot overwrite a manual account selection.")
        finally:
            release.set()
            subprocess.run([binary, "daemon", "stop"], env=env, capture_output=True, timeout=10)
finally:
    server.shutdown()
    server.server_close()
