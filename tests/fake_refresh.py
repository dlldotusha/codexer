"""Synthetic Codex App Server for the local backend tests."""
import json
import os
from pathlib import Path
import sys

home = Path(os.environ["CODEX_HOME"])
assert sys.argv[1:] == ["app-server", "--listen", "stdio://"]
for line in sys.stdin:
    request = json.loads(line)
    if request.get("method") == "initialize":
        print(json.dumps({"id": request["id"], "result": {}}), flush=True)
    elif request.get("method") == "account/read":
        assert request["params"]["refreshToken"]
        path = home / "auth.json"
        doc = json.loads(path.read_text())
        doc["tokens"]["access_token"] = "synthetic-refreshed"
        path.write_text(json.dumps(doc))
        with (home / "refresh-count").open("a") as out:
            out.write("refresh\n")
        print(json.dumps({"id": request["id"], "result": {"account": {"type": "chatgpt"}}}), flush=True)
