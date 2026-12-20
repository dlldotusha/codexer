import base64
import json
import os
from pathlib import Path
import sys

home = Path(os.environ["CODEX_HOME"])
if "exec" in sys.argv and os.environ.get("CODEXER_FIXTURE_USAGE") == "1":
    assert sys.argv[1:] == ["--ask-for-approval", "never", "--sandbox", "read-only", "exec", "--ephemeral", "--skip-git-repo-check", "-m", "gpt-6-luna", "-c", 'model_reasoning_effort="low"', "say ."]
    assert (home / "auth.json").exists()
    if (home / "fixture-warm-error").exists():
        sys.exit(7)
    (home / "fixture-warm-complete").touch()
    sys.exit(0)
if sys.argv[1:] == ["app-server", "--listen", "stdio://"] and os.environ.get("CODEXER_FIXTURE_USAGE") == "1":
    auth = json.loads((home / "auth.json").read_text())
    assert auth["tokens"]["account_id"] == "test-workspace"
    assert json.loads(sys.stdin.readline())["method"] == "initialize"
    print(json.dumps({"id": 1, "result": {}}), flush=True)
    assert json.loads(sys.stdin.readline())["method"] == "initialized"
    request = json.loads(sys.stdin.readline())
    assert request["method"] == "account/rateLimits/read"
    assert request["params"] == {"excludeResetCreditDetails": True}
    if (home / "fixture-quota-error").exists():
        print(json.dumps({"id": 2, "error": {"code": -32603, "message": "fixture failure"}}), flush=True)
        sys.exit(0)
    secondary = {"usedPercent": 70, "windowDurationMins": 10080, "resetsAt": 2200005000}
    if (home / "fixture-no-weekly").exists():
        secondary = None
    print(json.dumps({"id": 2, "result": {"accountId": "test-workspace",
        "ordinaryUsageAllowed": True, "rateLimits": {"limitId": "codex",
        "primary": {"usedPercent": 87, "windowDurationMins": 300, "resetsAt": 2200000000},
        "secondary": secondary}}}), flush=True)
    sys.exit(0)
if sys.argv[1:] not in (["login"], ["login", "--device-auth"]):
    (Path(os.environ["CODEXER_HOME"]) / "unexpected-process").write_text("unexpected invocation")
    raise AssertionError(sys.argv[1:])

owner = "test-owner-other" if (Path(os.environ["CODEXER_HOME"]) / "fixture-other-owner").exists() else "test-owner"
workspace = "test-workspace-other" if (Path(os.environ["CODEXER_HOME"]) / "fixture-other-workspace").exists() else "test-workspace"
claims = {
    "name": "OpenAI Fixture",
    "email": "same@example.com",
    "https://api.openai.com/auth": {"chatgpt_user_id": owner, "chatgpt_account_id": workspace},
}
encoded = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
(home / "auth.json").write_text(json.dumps({
    "auth_mode": "chatgpt",
    "tokens": {"id_token": "fixture." + encoded + ".fixture", "account_id": workspace,
               "access_token": "synthetic-panel-login"},
}), encoding="utf-8")
print("Fixture login")
