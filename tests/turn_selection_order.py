"""Verify daemon turn selection and explicit user selection in isolated state."""
import base64
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import uuid

binary = Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory(prefix='codexer-turn-order-', ignore_cleanup_errors=True) as temp:
    root = Path(temp)
    empty_home = root / 'ordinary'
    empty_home.mkdir()
    profiles = []
    now = int(time.time())
    for name, remaining, reset in [('late', 40, 9000), ('limited', 0, 4000), ('early', 30, 6000)]:
        identifier = str(uuid.uuid4())
        account = 'fixture-' + name
        home = root / 'profiles' / identifier
        home.mkdir(parents=True)
        claims = {'https://api.openai.com/auth': {'chatgpt_user_id': account, 'chatgpt_account_id': account}}
        encoded = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip('=')
        token = 'fixture.' + encoded + '.fixture'
        (home / 'auth.json').write_text(json.dumps({'auth_mode': 'chatgpt', 'tokens': {
            'id_token': token, 'access_token': account, 'account_id': account}}))
        identity = hashlib.sha256(json.dumps([account, account], separators=(',', ':')).encode()).hexdigest()
        profiles.append({'id': identifier, 'signed_in': True, 'archived': False,
            'login_fingerprint': identity, 'checked_at': now, 'routed_checked_at': now,
            'usage': {'session': {}, 'weekly': {'remaining': remaining, 'reset': now + reset}, 'ordinary_allowed': None}})
    (root / 'state.json').write_text(json.dumps({'profiles': profiles, 'active': profiles[0]['id']}))
    env = os.environ | {'CODEXER_HOME': str(root), 'CODEX_HOME': str(empty_home)}
    try:
        subprocess.run([binary, 'daemon', 'start'], env=env, capture_output=True, check=True, timeout=15)
        endpoint = json.loads((root / 'endpoint.json').read_text())
        def command(request):
            with socket.create_connection(('127.0.0.1', endpoint['port']), timeout=5) as conn:
                conn.sendall(json.dumps({'token': endpoint['token'], 'request': request}).encode() + b'\n')
                result = json.loads(conn.makefile('rb').readline())
                assert 'error' not in result, result
                return result['result']
        picked = command('SelectForTurn')
        assert picked['active'] == profiles[2]['id'], 'expected earliest eligible reset'
        command({'Select': profiles[0]['id']})
        picked = command('SelectForTurn')
        assert picked['active'] == profiles[0]['id'], 'manual selection must be respected'
        command({'Select': profiles[1]['id']})
        picked = command('SelectForTurn')
        assert picked['active'] == profiles[2]['id'], 'limited manual selection must fall back'
        print('PASS: automatic order, exhausted account and explicit manual choice')
    finally:
        subprocess.run([binary, 'daemon', 'stop'], env=env, capture_output=True, timeout=10)
