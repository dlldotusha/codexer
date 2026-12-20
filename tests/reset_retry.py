"""A limited login is retried at the reset advertised by the server, not before."""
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
requests = []


class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        requests.append(1)
        if len(requests) == 1:
            # Start the window only when the upstream actually rejects a request.
            self.server.reset = int(time.time()) + 4
            data = json.dumps({"error": {"type": "usage_limit_reached", "resets_at": self.server.reset}}).encode()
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
    with tempfile.TemporaryDirectory(prefix="codexer-reset-") as temp:
        root = Path(temp)
        ident = str(uuid.uuid4())
        home = root / "profiles" / ident
        home.mkdir(parents=True)
        (home / "auth.json").write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {"access_token": "fixture"}}))
        profile = {"id": ident, "watched_home": None, "name": None, "email": None, "signed_in": True,
                   "usage": {"session": {}, "weekly": {}, "ordinary_allowed": None}, "checked_at": None,
                   "error": None, "archived": False}
        (root / "state.json").write_text(json.dumps({"profiles": [profile], "active": ident}))
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            port = reserve.getsockname()[1]
        secret = "local-test-key-" + "x" * 40
        env = os.environ | {"CODEXER_HOME": str(root), "CODEX_HOME": str(root / "empty"),
                            "CODEXER_LOCAL_BEARER": secret,
                            "CODEXER_TEST_UPSTREAM": f"http://127.0.0.1:{server.server_port}",
                            "NO_PROXY": "127.0.0.1,localhost"}
        process = subprocess.Popen([binary, "backend", "serve", str(port)], env=env,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)

        def request():
            req = urllib.request.Request(f"http://127.0.0.1:{port}/v1/responses", data=b'{}',
                headers={"Authorization": "Bearer " + secret, "thread-id": str(uuid.uuid4())}, method="POST")
            try:
                with urllib.request.urlopen(req, timeout=5) as response:
                    return response.status
            except urllib.error.HTTPError as error:
                return error.code

        try:
            end = time.monotonic() + 8
            while True:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > end:
                        raise AssertionError("gateway did not start")
                    time.sleep(.05)
            assert request() == 429
            assert request() == 503 and len(requests) == 1, requests
            time.sleep(max(0, server.reset - time.time()) + 1.1)
            assert request() == 200 and len(requests) == 2, requests
            print("PASS: no retry before server reset; next request works after reset.")
        finally:
            process.terminate()
            process.wait(timeout=5)
finally:
    server.shutdown()
    server.server_close()
