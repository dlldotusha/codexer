"""Run integration tests with isolated fake Codex profiles."""
import os
from pathlib import Path
import subprocess
import sys

binary = Path(sys.argv[1]).resolve(strict=True)
expected = Path("LICENSE").read_text(encoding="utf-8")
actual = subprocess.check_output([binary, "--license"], encoding="utf-8", timeout=10)
if actual != expected:
    raise RuntimeError("The executable and source tree have different license terms")
tests = [
    "language_cli", "e2e", "gateway_http", "concurrent_profiles",
    "selection_race", "quota_routing", "login_change", "reset_retry",
    "fallback_reset_order", "turn_selection_order",
]
if os.name == "posix":
    tests.append("tui_posix")
for test in tests:
    print(f"Testing {test}", flush=True)
    subprocess.run([sys.executable, "-X", "utf8", f"tests/{test}.py", binary],
                   timeout=180, check=True)
