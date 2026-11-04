import json
import os
import sys
from pathlib import Path

import pytest

from i18nlib.backends import BackendError, BackendUnavailable, Task
from i18nlib.backends.command import CommandBackend, run_capped
from i18nlib.config import CommandConfig

FAKE = str(Path(__file__).with_name("fake_backend.py"))
REQUEST = {"schema": "tililix-i18n-request/1", "language": {"code": "fr", "nplurals": 2},
           "entries": [{"key": "20913a622bb16ad0", "msgid": "New Tab", "msgid_plural": None}]}
TASK = Task("translate", "Translate.", REQUEST, {"type": "object"})


def backend(*args, stdin="prompt", pointer=None, timeout=10.0, cap=1_000_000):
    """A CommandBackend running fake_backend.py with `args` under this interpreter."""
    return CommandBackend(CommandConfig((sys.executable, FAKE, *args), stdin, pointer), timeout, cap)


def test_prompt_mode_round_trip_in_an_empty_temp_dir(tmp_path):
    record = tmp_path / "record.jsonl"
    reply = backend("--record", str(record)).call(TASK)
    assert reply["translations"] == [{"key": "20913a622bb16ad0", "msgstr": ["≈ New Tab"]}]
    seen = json.loads(record.read_text())
    assert seen["listing"] == [] and seen["cwd"] != os.getcwd()
    assert not Path(seen["cwd"]).exists()
    assert seen["stdin"].startswith("Translate.")


def test_request_json_mode_and_claude_wrapped_output():
    reply = backend("--mode", "claude-wrap", stdin="request-json", pointer="/result").call(TASK)
    assert reply["language"] == "fr"


@pytest.mark.parametrize("mode, needle", [("garbage", "not JSON"), ("fail", "exited with 4: boom")])
def test_bad_output_fails_the_batch(mode, needle):
    with pytest.raises(BackendError, match=needle):
        backend("--mode", mode).call(TASK)


def test_output_cap_kills_the_process():
    with pytest.raises(BackendError, match="larger than"):
        backend("--mode", "huge", cap=100_000).call(TASK)


def test_timeout_kills_the_process():
    with pytest.raises(BackendError, match="timed out"):
        backend("--sleep", "30", timeout=0.5).call(TASK)


def test_missing_program_is_unavailable():
    with pytest.raises(BackendUnavailable):
        CommandBackend(CommandConfig(("no-such-program-tililix",), "prompt", None), 5, 100).call(TASK)


def test_no_shell_interpretation(tmp_path):
    marker = tmp_path / "pwned"
    out = run_capped(["echo", f"; touch {marker}"], b"", 5, 1000)
    assert out == f"; touch {marker}\n".encode() and not marker.exists()


PASSED = {"PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_TIME", "TERM", "TMPDIR", "XDG_CONFIG_HOME",
          "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "CLAUDE_CONFIG_DIR", "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
          "SSL_CERT_FILE"}
WITHHELD = {"MISTRAL_API_KEY", "ANTHROPIC_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_AUTH_TOKEN", "GITHUB_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CODE_SESSION_SECRET", "MY_SECRET_THING", "xdg_api_key",
            "XDG_SECRET_DIR", "LC_TOKEN", "AWS_ACCESS_KEY_ID", "PYTHONPATH", "LD_PRELOAD", "http_proxy",
            "HTTPS_PROXY", "CLAUDECODE", "TILILIX_I18N_CONFIG"}


def test_the_command_sees_only_an_allowlisted_environment(tmp_path, monkeypatch):
    for name in PASSED | WITHHELD:
        monkeypatch.setenv(name, "1" if name != "PATH" else os.environ["PATH"])
    record = tmp_path / "record.jsonl"
    backend("--record", str(record)).call(TASK)
    env = json.loads(record.read_text())["env"]
    assert PASSED <= set(env), PASSED - set(env)
    assert not WITHHELD & set(env), WITHHELD & set(env)
