"""Windows relay integration test; synthetic accounts and loopback only.

Usage: python tests/relay_switch_windows.py target/debug/codexer.exe
Requires pywinpty, websockets and rustc.
"""
import base64, json, os, subprocess, sys, tempfile, time, uuid, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_POST(self):
        body=self.rfile.read(int(self.headers.get("Content-Length", 0)))
        account=self.headers.get("ChatGPT-Account-Id", "missing")
        if account == "fixture-b" and body == b'{"limit":true}':
            data=b'{"error":{"type":"usage_limit_reached"}}'
            self.send_response(429); self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data); return
        data=account.encode()
        self.send_response(200); self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
server=ThreadingHTTPServer(("127.0.0.1",0),Fixture)
threading.Thread(target=server.serve_forever,daemon=True).start()
from pathlib import Path
from winpty import PtyProcess

here = Path(__file__).resolve().parent
binary = Path(sys.argv[1]).resolve(strict=True)
def encode(value):
    return base64.urlsafe_b64encode(json.dumps(value).encode()).decode().rstrip("=")
with tempfile.TemporaryDirectory(prefix="codex-timeout-", ignore_cleanup_errors=True) as d:
    root = Path(d) / "state"
    home = Path(d) / "home"
    root.mkdir(); home.mkdir()
    launcher = Path(d) / "fake-relay.exe"
    subprocess.run(["rustc", "--edition=2021", str(here / "fake_relay_launcher.rs"), "-o", str(launcher)], check=True)
    profile_id = str(uuid.uuid4())
    second_id = str(uuid.uuid4())
    ph = root / "profiles" / profile_id
    ph.mkdir(parents=True)
    token = encode({"alg":"none"}) + "." + encode({"sub":"fixture-a",
        "https://api.openai.com/auth":{"chatgpt_user_id":"fixture-a", "chatgpt_account_id":"fixture-a"}}) + ".fixture"
    auth = {"auth_mode":"chatgpt", "tokens":{"access_token":token,"id_token":token,"account_id":"fixture-a"}}
    (ph / "auth.json").write_text(json.dumps(auth))
    (home / "auth.json").write_text(json.dumps(auth))
    ph2 = root / "profiles" / second_id
    ph2.mkdir(parents=True)
    token2 = encode({"alg":"none"}) + "." + encode({"sub":"fixture-b", "https://api.openai.com/auth":{"chatgpt_user_id":"fixture-b", "chatgpt_account_id":"fixture-b"}}) + ".fixture"
    auth2 = {"auth_mode":"chatgpt", "tokens":{"access_token":token2,"id_token":token2,"account_id":"fixture-b"}}
    (ph2 / "auth.json").write_text(json.dumps(auth2))
    (root / "state.json").write_text(json.dumps({"profiles":[{"id":profile_id,"signed_in":True,
        "archived":False,"usage":{"session":{},"weekly":{},"ordinary_allowed":None}},{"id":second_id,"signed_in":True,"archived":False,"usage":{"session":{},"weekly":{},"ordinary_allowed":None}}],"active":profile_id}))
    env = os.environ | {"CODEXER_HOME":str(root), "CODEX_HOME":str(home), "CODEX_SQLITE_HOME":str(home),
        "CODEXER_CODEX":str(launcher), "CODEXER_TEST_PYTHON":os.sys.executable,
        "CODEXER_TEST_FAKE":str(here / "fake_relay.py"), "CODEXER_TEST_PROFILE_B":second_id, "CODEXER_TEST_UPSTREAM":f"http://127.0.0.1:{server.server_port}", "CODEXER_TEST_TRACE":str(Path(d) / "trace"),
        "HTTP_PROXY":"http://127.0.0.1:9", "HTTPS_PROXY":"http://127.0.0.1:9", "ALL_PROXY":"http://127.0.0.1:9",
        "NO_PROXY":"localhost,127.0.0.1"}
    for name in ("OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"):
        env.pop(name, None)
    proc = None
    try:
        proc = PtyProcess.spawn([str(binary),"run","--observe-status"], cwd=d, env=env, dimensions=(35,120))
        deadline = time.monotonic() + 25
        trace = Path(env["CODEXER_TEST_TRACE"])
        while time.monotonic() < deadline:
            data = trace.read_text() if trace.exists() else ""
            if "test done" in data: break
            if not proc.isalive(): raise AssertionError("CLI exited early: " + data)
            time.sleep(.2)
        else: raise AssertionError("relay did not close in time: " + data)
        print("observed:", data, flush=True)
        assert "first fixture-a" in data, data
        assert "second fixture-a" in data, data
        assert "child fixture-a" in data, data
        assert "fallback fixture-a" in data, data
        assert "after-fallback fixture-a" in data, data
        assert "observed-quota fixture-a" in data, data
        assert "next-turn fixture-a" in data, data
        assert "compact fixture-a" in data, data
        assert "login fixture-b" in data, data
        print("PASS: selection, child turn, quota failover, status and compaction")
    finally:
        if proc and proc.isalive():
            subprocess.run(["taskkill","/PID",str(proc.pid),"/T","/F"],capture_output=True,timeout=10)
        if proc: proc.close(force=True)
        subprocess.run([binary,"daemon","stop"],env=env,capture_output=True,timeout=10)
        if trace.exists():
            for line in trace.read_text().splitlines():
                parts = line.split()
                if parts[:2] == ["appserver", "pid"] and len(parts) >= 3 and parts[2].isdigit():
                    subprocess.run(["taskkill","/PID",parts[2],"/T","/F"],capture_output=True,timeout=10)
        time.sleep(1)
