"""Check explicit language selection and persistence without a daemon."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory(prefix="codexer-language-") as temp:
    env = os.environ | {"CODEXER_HOME": temp}
    def run(*args):
        return subprocess.run([binary, *args], env=env, capture_output=True, encoding="utf-8", timeout=10)
    assert run("language", "en").returncode == 0
    assert "account panel" in run("--help").stdout
    assert run("language", "ru").returncode == 0
    assert "терминальная панель" in run("--help").stdout
    assert run("language", "auto").returncode == 0
    assert (Path(temp) / "language").read_text(encoding="utf-8") == "auto"
    if os.name != "nt":
        for locale, expected in (("en_US.UTF-8", "account panel"), ("ru_RU.UTF-8", "терминальная панель")):
            localized_env = env | {"LC_ALL": locale}
            result = subprocess.run([binary, "--help"], env=localized_env, capture_output=True, encoding="utf-8", timeout=10)
            assert result.returncode == 0 and expected in result.stdout, locale
    assert run("language", "unsupported").returncode != 0
print("PASS: language override, restart persistence and system default")
