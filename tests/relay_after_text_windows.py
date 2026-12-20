"""Native CLI compaction via the relay, using synthetic accounts and loopback.

Usage: python tests/relay_native_compact_windows.py target/release/codexer.exe
Requires installed Codex CLI, Git for Windows OpenSSL, pyte, pywinpty and zstandard.
"""
import base64
import hashlib
import json
import os
from pathlib import Path
import queue
import subprocess
import tempfile
import sys
import threading
import ssl
import urllib.request
import io
import zstandard
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

def encode(value):
    return base64.urlsafe_b64encode(json.dumps(value).encode()).decode().rstrip("=")

def token(user):
    return encode({"alg": "none"}) + "." + encode({
        "sub": user, "email": user + "@example.invalid",
        "https://api.openai.com/auth": {"chatgpt_user_id": user, "chatgpt_account_id": user}
    }) + ".fixture"

with tempfile.TemporaryDirectory(prefix="codex-auth-probe-", ignore_cleanup_errors=True) as directory:
    attempted = threading.Event()
    model_requests = []
    retry_requests = []
    hold_response = threading.Event()
    request_arrived = threading.Event()
    release_response = threading.Event()
    cert = str(Path(directory) / "fixture-cert.pem")
    key = str(Path(directory) / "fixture-key.pem")
    ca = str(Path(directory) / "fixture-ca.pem")
    ca_key = str(Path(directory) / "fixture-ca-key.pem")
    csr = str(Path(directory) / "fixture.csr")
    extension = Path(directory) / "fixture.ext"
    extension.write_text("basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n", encoding="utf-8")
    subprocess.run([r"C:\Program Files\Git\usr\bin\openssl.exe", "req", "-x509", "-newkey", "rsa:2048",
                    "-nodes", "-keyout", ca_key, "-out", ca, "-days", "1",
                    "-subj", "/CN=Codexer Fixture CA"],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    subprocess.run([r"C:\Program Files\Git\usr\bin\openssl.exe", "req", "-new", "-newkey", "rsa:2048",
                    "-nodes", "-keyout", key, "-out", csr, "-subj", "/CN=localhost"],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    subprocess.run([r"C:\Program Files\Git\usr\bin\openssl.exe", "x509", "-req", "-in", csr,
                    "-CA", ca, "-CAkey", ca_key, "-CAcreateserial", "-out", cert, "-days", "1",
                    "-extfile", str(extension)],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass
        def do_GET(self):
            account = self.headers.get("ChatGPT-Account-Id", "")
            print("fixture path:", self.path.split("?")[0], flush=True)
            if self.path.split("?")[0] == "/backend-api/wham/usage":
                used = {"fixture-a": 13, "fixture-b": 74}.get(account)
                body = json.dumps({"account_id": account, "plan_type": "plus", "rate_limit": {
                    "allowed": True, "limit_reached": False, "primary_window": {
                        "used_percent": used, "limit_window_seconds": 18000,
                        "reset_after_seconds": 3600, "reset_at": 2000000000
                    }}}).encode()
            else:
                body = json.dumps({"accounts": [{
                    "id": account, "workspace_backend_origin": "NO_CONSTRAINT",
                    "account_routing_override": "NO_CONSTRAINT", "structure": "personal"
                }]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            try:
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
                pass
        def do_POST(self):
            body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
            if self.path.split("?")[0].endswith("/responses"):
                if self.headers.get("Content-Encoding") == "zstd":
                    with zstandard.ZstdDecompressor().stream_reader(io.BytesIO(body)) as decoded:
                        body = decoded.read(8 * 1024 * 1024)
                model_requests.append((self.headers.get("ChatGPT-Account-Id"), body))
                print("model request encoding:", self.headers.get("Content-Encoding", "identity"), flush=True)
                if hold_response.is_set():
                    request_arrived.set()
                    release_response.wait(20)
            if self.path.split("?")[0].endswith("/responses") and b"FOLLOWUP_MARKER" in body and json.loads(body).get("text", {}).get("format", {}).get("type") != "json_schema":
                account = self.headers.get("ChatGPT-Account-Id", "")
                retry_requests.append((account, body))
                assert account == "fixture-b" and b"NEW_FINAL_TEXT" in body
                def ev(v): return b"data: " + json.dumps(v).encode() + b"\n\n"
                item = {"type":"message","role":"assistant","id":"msg-followup","content":[{"type":"output_text","text":"FOLLOWUP_OK"}]}
                payload = ev({"type":"response.created","response":{"id":"resp-followup"}})
                payload += ev({"type":"response.output_item.done","item":item})
                payload += ev({"type":"response.completed","response":{"id":"resp-followup","usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}})
                self.send_response(200); self.send_header("Content-Type","text/event-stream")
                self.send_header("Content-Length",str(len(payload))); self.end_headers(); self.wfile.write(payload); return
            if self.path.split("?")[0].endswith("/responses") and b"fixture-initial" in body and json.loads(body).get("text", {}).get("format", {}).get("type") != "json_schema":
                account = self.headers.get("ChatGPT-Account-Id", "")
                retry_requests.append((account, body))
                def ev(v): return b"data: " + json.dumps(v).encode() + b"\n\n"
                item = {"type":"message","role":"assistant","id":"msg-" + account,"content":[]}
                start = ev({"type":"response.created","response":{"id":"resp-" + account}})
                start += ev({"type":"response.output_item.added","item":item})
                if account == "fixture-a":
                    start += ev({"type":"response.output_text.delta","item_id":item["id"],"delta":"OLD_PARTIAL_LINE\n\n"})
                    if os.environ.get("CODEXER_TEST_DONE_BEFORE_LIMIT"):
                        item["content"] = [{"type":"output_text","text":"OLD_PARTIAL_LINE"}]
                        start += ev({"type":"response.output_item.done","item":item})
                    end = ev({"type":"error","error":{"code":"usage_limit_reached"}})
                else:
                    item["content"] = [{"type":"output_text","text":"NEW_FINAL_TEXT"}]
                    end = ev({"type":"response.output_item.done","item":item})
                    end += ev({"type":"response.completed","response":{"id":"resp-" + account,"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}})
                self.send_response(200)
                if not os.environ.get("CODEXER_TEST_NO_CONTENT_TYPE"):
                    self.send_header("Content-Type","text/event-stream")
                self.send_header("Content-Length",str(len(start)+len(end)))
                self.end_headers(); self.wfile.write(start); self.wfile.flush()
                if account == "fixture-a": time.sleep(2)
                self.wfile.write(end); return
            payload = (
                b'data: {"type":"response.created","response":{"id":"fixture"}}\n\n'
                b'data: {"type":"response.output_item.done","item":{"type":"message","role":"assistant",'
                b'"id":"fixture-message","content":[{"type":"output_text","text":"fixture answer"}]}}\n\n'
                b'data: {"type":"response.completed","response":{"id":"fixture",'
                b'"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}\n\n'
                b'data: [DONE]\n\n'
            )
            if b'"compaction_trigger"' in body:
                payload = (b'data: {"type":"response.created","response":{"id":"fixture-compact"}}\n\n'
                    b'data: {"type":"response.output_item.done","item":{"type":"compaction",'
                    b'"encrypted_content":"fixture-summary"}}\n\n'
                    b'data: {"type":"response.completed","response":{"id":"fixture-compact",'
                    b'"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}\n\n'
                    b'data: [DONE]\n\n')
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            try: self.wfile.write(payload)
            except (BrokenPipeError, ConnectionResetError, ssl.SSLError): pass
    server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    original_accept = server.get_request
    tls_failures = []
    def tracked_accept():
        attempted.set()
        try:
            return original_accept()
        except ssl.SSLError as error:
            tls_failures.append(error.reason)
            raise
    server.get_request = tracked_accept
    threading.Thread(target=server.serve_forever, daemon=True).start()
    check = urllib.request.build_opener(urllib.request.ProxyHandler({}),
        urllib.request.HTTPSHandler(context=ssl.create_default_context(cafile=ca)))
    with check.open(f"https://localhost:{server.server_port}/health", timeout=5) as response:
        assert response.status == 200
    attempted.clear()
    print("local HTTPS fixture responds with process-local CA", flush=True)
    import time
    import socket
    import uuid
    from concurrent.futures import ThreadPoolExecutor
    import pyte
    from winpty import PtyProcess

    binary = Path(sys.argv[1]).resolve(strict=True)
    root = Path(directory) / "state"
    home = Path(directory) / "cli-home"
    root.mkdir()
    home.mkdir()
    profiles = []
    for user in ("fixture-a", "fixture-b"):
        id = str(uuid.uuid4())
        profile_home = root / "profiles" / id
        profile_home.mkdir(parents=True)
        claims = token(user)
        auth = {"auth_mode":"chatgpt", "tokens":{"access_token":claims,
                "id_token":claims,"account_id":user}}
        (profile_home / "auth.json").write_text(json.dumps(auth))
        profile = {"id":id,"signed_in":True,"archived":False,
            "usage":{"session":{},"weekly":{},"ordinary_allowed":None}}
        if os.environ.get("CODEXER_TEST_AUTO_ORDER"):
            stamp = int(time.time())
            identity = hashlib.sha256(json.dumps([user, user], separators=(',', ':')).encode()).hexdigest()
            profile.update(login_fingerprint=identity, checked_at=stamp, routed_checked_at=stamp)
            profile["usage"]["weekly"] = {"remaining": 50, "reset": stamp + (6000 if user == "fixture-a" else 9000)}
        profiles.append(profile)
    (home / "auth.json").write_text((root / "profiles" / profiles[0]["id"] / "auth.json").read_text())
    initial = profiles[1]["id"] if os.environ.get("CODEXER_TEST_AUTO_ORDER") else profiles[0]["id"]
    (root / "state.json").write_text(json.dumps({"profiles":profiles,"active":initial}))
    (home / "config.toml").write_text(f'chatgpt_base_url="https://localhost:{server.server_port}/backend-api"\nmodel="gpt-6.2-sol"\n')
    model_server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    threading.Thread(target=model_server.serve_forever, daemon=True).start()
    env = os.environ | {"CODEXER_HOME":str(root), "CODEX_HOME":str(home), "CODEX_SQLITE_HOME":str(home),
        "CODEXER_TEST_UPSTREAM":f"http://127.0.0.1:{model_server.server_port}",
        "CODEX_CA_CERTIFICATE":ca, "SSL_CERT_FILE":ca,
        "HTTP_PROXY":"http://127.0.0.1:9","HTTPS_PROXY":"http://127.0.0.1:9",
        "ALL_PROXY":"http://127.0.0.1:9","NO_PROXY":"localhost,127.0.0.1", "TERM":"xterm-256color"}
    for var in [key for key in env if key.startswith("CODEX_") and key not in ("CODEX_HOME", "CODEX_SQLITE_HOME", "CODEX_CA_CERTIFICATE")] + ["OPENAI_API_KEY", "CODEXER_CODEX"]:
        env.pop(var, None)
    proc = None
    try:
        proc = PtyProcess.spawn([str(binary), "run", "--observe-status", "--sandbox", "read-only",
            "--ask-for-approval", "never", "fixture-initial"], cwd=directory, env=env, dimensions=(35,120))
        screen = pyte.Screen(120,35)
        stream = pyte.Stream(screen)
        guard = threading.Lock()
        def drain():
            try:
                while proc.isalive():
                    data = proc.read(8192)
                    with guard: stream.feed(data)
            except (OSError, EOFError): pass
        threading.Thread(target=drain, daemon=True).start()
        def wait(marker):
            end=time.monotonic()+30
            current=""
            while time.monotonic()<end and proc.isalive():
                with guard: current="\n".join(screen.display)
                if marker in current: return current
                time.sleep(.05)
            raise AssertionError((marker,current))
        wait("OLD_PARTIAL_LINE")
        current=wait("NEW_FINAL_TEXT")
        assert "OLD_PARTIAL_LINE" not in current, current
        assert [x[0] for x in retry_requests] == ["fixture-a","fixture-b"], [x[0] for x in retry_requests]
        assert retry_requests[0][1] == retry_requests[1][1]
        for char in "FOLLOWUP_MARKER": proc.write(char); time.sleep(.04)
        time.sleep(.5); proc.write("\r")
        wait("FOLLOWUP_OK")
        assert [x[0] for x in retry_requests] == ["fixture-a","fixture-b","fixture-b"]
        print("PASS: real CLI replaced text, preserved context and used the selected account for the next turn")

    finally:
        if proc and proc.isalive():
            subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"],capture_output=True,timeout=10)
        if proc: proc.close(force=True)
        subprocess.run([binary,"daemon","stop"],env=env,capture_output=True,timeout=10)
        model_server.shutdown(); model_server.server_close()
        server.shutdown(); server.server_close()
