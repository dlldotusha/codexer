"""Concurrent loopback routing test using exclusively temporary synthetic profiles."""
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
import urllib.error
import urllib.request
import uuid

binary = Path(sys.argv[1]).resolve(strict=True)
events = []
lock = threading.Lock()
slow_started = threading.Event()
release_slow = threading.Event()


class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        token = self.headers.get('Authorization')
        with lock:
            events.append((token, body))
        if b'hold-before-event' in body:
            slow_started.set()
            if not release_slow.wait(10):
                raise AssertionError('slow request was not released')
        if b'disconnect' in body:
            self.connection.shutdown(socket.SHUT_RDWR)
            self.connection.close()
            return
        if token == 'Bearer synthetic-a':
            status, data = 429, b'{"error":{"type":"usage_limit_reached"}}'
        else:
            status, data = 200, b'data: {"type":"response.completed"}\n\n'
        self.send_response(status)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)


server = ThreadingHTTPServer(('127.0.0.1', 0), Upstream)
threading.Thread(target=server.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix='codexer-concurrent-') as tmp:
        root = Path(tmp)
        profiles = []
        for token in ('synthetic-a', 'synthetic-b'):
            identifier = str(uuid.uuid4())
            home = root / 'profiles' / identifier
            home.mkdir(parents=True)
            claims = base64.urlsafe_b64encode(json.dumps({
                'https://api.openai.com/auth': {'user_id': token, 'chatgpt_account_id': token}
            }).encode()).decode().rstrip('=')
            (home / 'auth.json').write_text(json.dumps({'auth_mode': 'chatgpt', 'tokens': {
                'access_token': token, 'id_token': f'fixture.{claims}.fixture', 'account_id': token
            }}), encoding='utf-8')
            profiles.append({'id': identifier, 'watched_home': None, 'name': None, 'email': None,
                             'signed_in': True, 'usage': {'session': {}, 'weekly': {}, 'ordinary_allowed': None},
                             'checked_at': None, 'error': None, 'archived': False})
        (root / 'state.json').write_text(json.dumps({'profiles': profiles, 'active': profiles[0]['id']}))
        with socket.socket() as reserve:
            reserve.bind(('127.0.0.1', 0))
            port = reserve.getsockname()[1]
        secret = 'local-test-key-' + 'x' * 40
        env = os.environ | {'CODEXER_HOME': str(root), 'CODEX_HOME': str(root / 'empty-codex'), 'CODEXER_LOCAL_BEARER': secret,
                            'CODEXER_TEST_UPSTREAM': f'http://127.0.0.1:{server.server_port}',
                            'NO_PROXY': '127.0.0.1,localhost',
                            'CODEXER_CODEX': str(root / 'nonexistent-codex')}
        process = subprocess.Popen([binary, 'backend', 'serve', str(port)], env=env,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            deadline = time.monotonic() + 10
            while True:
                try:
                    with socket.create_connection(('127.0.0.1', port), timeout=.2):
                        break
                except OSError:
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError('backend did not start')
                    time.sleep(.05)

            def post(value):
                body = json.dumps({'input': value}, separators=(',', ':')).encode()
                req = urllib.request.Request(f'http://127.0.0.1:{port}/v1/responses', data=body,
                    headers={'Authorization': f'Bearer {secret}', 'Content-Type': 'application/json',
                             'thread-id': str(uuid.uuid4())})
                try:
                    with urllib.request.urlopen(req, timeout=15) as response:
                        return response.status, response.read()
                except urllib.error.HTTPError as error:
                    return error.code, error.read()

            with ThreadPoolExecutor(max_workers=8) as executor:
                results = list(executor.map(post, [f'request-{i}' for i in range(16)]))
            assert all(status == 200 and b'response.completed' in body for status, body in results), results
            for i in range(16):
                body = json.dumps({'input': f'request-{i}'}, separators=(',', ':')).encode()
                attempts = [token for token, data in events if data == body]
                assert attempts in (['Bearer synthetic-b'], ['Bearer synthetic-a', 'Bearer synthetic-b']), attempts
            assert any(token == 'Bearer synthetic-a' for token, _ in events)
            before = len(events)
            status, _ = post('disconnect')
            assert status == 502, status
            assert len(events) == before + 1 and events[-1][0] == 'Bearer synthetic-b', events[before:]
            with ThreadPoolExecutor(max_workers=2) as executor:
                slow = executor.submit(post, 'hold-before-event')
                try:
                    assert slow_started.wait(5), 'slow request never reached upstream'
                    fast = executor.submit(post, 'independent')
                    status, body = fast.result(timeout=5)
                    assert status == 200 and b'response.completed' in body
                    assert not slow.done(), 'slow request unexpectedly completed'
                finally:
                    release_slow.set()
                status, body = slow.result(timeout=5)
                assert status == 200 and b'response.completed' in body
            print('PASS: concurrent synthetic requests, isolated profile credentials, sticky routing, no replay after disconnect')
        finally:
            process.terminate()
            process.wait(timeout=5)
finally:
    server.shutdown()
    server.server_close()
