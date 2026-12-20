"""Verify fallback ordering against a loopback-only fake upstream."""
import base64
import hashlib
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
attempts = []

class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.rfile.read(int(self.headers['Content-Length']))
        account = self.headers['ChatGPT-Account-Id']
        attempts.append(account)
        if account == 'fixture-a':
            status, payload = 429, b'{"error":{"type":"usage_limit_reached"}}'
        else:
            status, payload = 200, b'data: {"type":"response.completed"}\n\n'
        self.send_response(status)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def encoded(data):
    return base64.urlsafe_b64encode(json.dumps(data).encode()).decode().rstrip('=')


with ThreadingHTTPServer(('127.0.0.1', 0), Upstream) as upstream:
    server_thread = threading.Thread(target=upstream.serve_forever, daemon=True)
    server_thread.start()
    with tempfile.TemporaryDirectory(prefix='codexer-order-') as tmp:
        root = Path(tmp)
        profiles = []
        now = int(time.time())
        # B sorts before C but has an exhausted five-hour window. The
        # fallback must skip B and use the next eligible entry in list order.
        for account, reset in [('fixture-a', 5000), ('fixture-b', 6000), ('fixture-c', 7000)]:
            identifier = str(uuid.uuid4())
            home = root / 'profiles' / identifier
            home.mkdir(parents=True)
            claims = {'https://api.openai.com/auth': {'chatgpt_user_id': account, 'chatgpt_account_id': account}}
            token = 'fixture.' + encoded(claims) + '.fixture'
            (home / 'auth.json').write_text(json.dumps({'auth_mode': 'chatgpt', 'tokens': {
                'id_token': token, 'access_token': account, 'account_id': account}}))
            identity = hashlib.sha256(json.dumps([account, account], separators=(',', ':')).encode()).hexdigest()
            session = {'remaining': 0, 'reset': now + 3000} if account == 'fixture-b' else {}
            profiles.append({'id': identifier, 'signed_in': True, 'archived': False,
                'login_fingerprint': identity, 'usage': {'session': session,
                'weekly': {'remaining': 50, 'reset': now + reset}, 'ordinary_allowed': None}})
        (root / 'state.json').write_text(json.dumps({'profiles': profiles, 'active': profiles[0]['id']}))
        with socket.socket() as reserve:
            reserve.bind(('127.0.0.1', 0))
            port = reserve.getsockname()[1]
        key = 'synthetic-only-bearer-' + 'x' * 40
        env = os.environ | {'CODEXER_HOME': str(root), 'CODEX_HOME': str(root / 'empty'),
            'CODEXER_LOCAL_BEARER': key, 'CODEXER_TEST_UPSTREAM': f'http://127.0.0.1:{upstream.server_port}',
            'HTTP_PROXY':'http://127.0.0.1:9', 'HTTPS_PROXY':'http://127.0.0.1:9',
            'ALL_PROXY':'http://127.0.0.1:9', 'NO_PROXY':'127.0.0.1,localhost'}
        process = subprocess.Popen([binary, 'backend', 'serve', str(port)], env=env,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        try:
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(('127.0.0.1', port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise RuntimeError('local backend did not start')
                    time.sleep(.05)
            request = urllib.request.Request(f'http://127.0.0.1:{port}/v1/responses', data=b'{}',
                headers={'Authorization': 'Bearer ' + key, 'thread-id': str(uuid.uuid4())})
            with urllib.request.urlopen(request, timeout=10) as response:
                assert b'response.completed' in response.read()
            assert attempts == ['fixture-a', 'fixture-c'], attempts
            print('PASS: fallback uses the earliest future weekly reset')
        finally:
            process.terminate()
            process.wait(timeout=5)
            upstream.shutdown()
            server_thread.join(timeout=5)
