from pathlib import Path

import pytest

from i18nlib.config import ConfigError, api_key, check_url, config_path, parse_config

CLAUDE = ["claude", "-p", "--output-format", "json", "--tools", "", "--max-turns", "1", "--strict-mcp-config"]


def test_spec_command_example_parses():
    config = parse_config({"backend": "command", "timeout_s": 300, "max_response_bytes": 4194304,
                           "command": {"argv": CLAUDE, "stdin": "prompt", "result_pointer": "/result"}})
    assert config.command.argv == tuple(CLAUDE)
    assert config.model_label == "command/claude"


@pytest.mark.parametrize("argv, needle", [
    ([a for a in CLAUDE if a != "--strict-mcp-config"], "--strict-mcp-config"),
    (CLAUDE[:4] + CLAUDE[6:], '--tools ""'),
    (CLAUDE[:6] + CLAUDE[8:], "--max-turns 1"),
    (CLAUDE + ["--mcp-config", "x.json"], "--mcp-config"),
    (CLAUDE + ["--allowedTools=Bash"], "--allowedTools"),
    (CLAUDE + ["--dangerously-skip-permissions"], "dangerously"),
    (CLAUDE + ["--tools", "Bash"], '--tools ""'),
    (CLAUDE + ["--tools=Bash,Write"], '--tools ""'),
    (CLAUDE[:4] + ["--tools=Bash,Write"] + CLAUDE[6:], '--tools ""'),
    (CLAUDE[:6] + ["Bash"] + CLAUDE[6:], '--tools ""'),
    (CLAUDE + ["--max-turns", "50"], "--max-turns 1"),
    (CLAUDE + ["--max-turns=50"], "--max-turns 1"),
    (CLAUDE + ["--allow-dangerously-skip-permissions"], "dangerously"),
    (CLAUDE + ["--permission-prompt-tool", "mcp__x"], "--permission-prompt-tool"),
    (CLAUDE + ["--agent", "x"], "--agent"),
])
def test_unsafe_claude_argv_is_refused(argv, needle):
    with pytest.raises(ConfigError, match=needle):
        parse_config({"backend": "command", "command": {"argv": argv}})


def test_equals_forms_of_the_safety_flags_are_accepted():
    argv = ["claude", "-p", "--tools=", "--max-turns=1", "--strict-mcp-config"]
    assert parse_config({"backend": "command", "command": {"argv": argv}}).command.argv == tuple(argv)


def test_other_programs_are_not_second_guessed():
    assert parse_config({"backend": "command", "command": {"argv": ["my-llm"]}}).command.stdin == "prompt"


_UNSAFE_CLAUDE = ["claude", "-p", "--tools", "Bash", "--max-turns", "50"]


@pytest.mark.parametrize("argv", [
    ["env", "X=1"] + _UNSAFE_CLAUDE,
    ["/usr/bin/env", "-i", "/usr/local/bin/claude", "-p", "--tools", "Bash"],
    ["env", "-S", "claude -p --tools Bash"],
    ["nice", "-n", "5"] + _UNSAFE_CLAUDE,
    ["timeout", "300"] + _UNSAFE_CLAUDE,
    ["nohup"] + _UNSAFE_CLAUDE,
    ["setsid"] + _UNSAFE_CLAUDE,
    ["stdbuf", "-o0"] + _UNSAFE_CLAUDE,
    ["sudo", "-u", "me"] + _UNSAFE_CLAUDE,
    ["doas"] + _UNSAFE_CLAUDE,
    ["bash", "-c", "claude -p --tools Bash"],
    ["sh", "-c", "exec claude -p --dangerously-skip-permissions"],
    ["/bin/sh", "-c", "/opt/Claude/bin/claude -p"],
    ["xargs", "-0"] + _UNSAFE_CLAUDE,
    ["sh", "-c", "cd /tmp && claude -p --tools Bash"],
    ["bash", "-c", "x=1;claude -p"],
    # Even an argv that would pass the flag check is refused behind a wrapper:
    # the wrapper's own options decide what claude actually receives.
    ["env", "X=1"] + CLAUDE,
    ["timeout", "300"] + CLAUDE,
])
def test_claude_behind_a_wrapper_or_shell_is_refused(argv):
    with pytest.raises(ConfigError, match="argv\\[0\\]"):
        parse_config({"backend": "command", "command": {"argv": argv}})


def test_a_claude_path_as_the_program_is_still_checked():
    with pytest.raises(ConfigError, match='--tools ""'):
        parse_config({"backend": "command", "command": {"argv": ["/usr/local/bin/claude"] + _UNSAFE_CLAUDE[1:]}})
    argv = ["/usr/local/bin/claude"] + CLAUDE[1:]
    assert parse_config({"backend": "command", "command": {"argv": argv}}).command.argv == tuple(argv)


def test_other_programs_may_mention_claude_in_other_words():
    argv = ["python3", "fake_backend.py", "--mode", "claude-wrap", "--out", "/tmp/claude.json"]
    assert parse_config({"backend": "command", "command": {"argv": argv}}).command.argv == tuple(argv)


def test_a_safe_claude_may_name_a_claude_model():
    argv = CLAUDE + ["--model", "claude-sonnet-4-5"]
    assert parse_config({"backend": "command", "command": {"argv": argv}}).command.argv == tuple(argv)


def test_http_sections():
    config = parse_config({"backend": "anthropic", "anthropic": {
        "base_url": "https://api.anthropic.com", "model": "m-1", "api_key_env": "ANTHROPIC_API_KEY"}})
    assert config.model_label == "anthropic/m-1"
    assert config.http.max_tokens == 16000
    local = parse_config({"backend": "openai", "openai": {"base_url": "http://127.0.0.1:8080/v1", "model": "q"}})
    assert local.http.api_key_env is None


@pytest.mark.parametrize("url", ["http://api.example.com/v1", "ftp://x", "file:///etc/passwd", "https://", ""])
def test_urls_refused(url):
    with pytest.raises(ConfigError):
        check_url(url)


@pytest.mark.parametrize("url", ["https://api.openai.com/v1", "http://localhost:1234", "http://[::1]:8000/v1"])
def test_urls_allowed(url):
    assert check_url(url) == url


@pytest.mark.parametrize("data, needle", [
    ({"backend": "gemini"}, "backend"),
    ({"backend": "openai", "openai": {"base_url": "https://x.example", "model": "m"}}, "api_key_env"),
    ({"backend": "anthropic", "anthropic": {"base_url": "http://localhost", "model": "m"}}, "api_key_env"),
    ({"backend": "openai", "openai": {"base_url": "https://x.example", "model": "m", "api_key": "sk"}}, "unknown"),
    ({"backend": "command", "command": {"argv": "claude -p"}}, "argv"),
    ({"backend": "openai", "openai": {"base_url": "http://localhost", "model": "m", "json_schema": "false"}},
     "json_schema"),
    ({"backend": "command", "command": {"argv": ["x"], "stdin": "file"}}, "stdin"),
    ({"backend": "command", "timeout_s": 0, "command": {"argv": ["x"]}}, "timeout_s"),
    ({"backend": "command", "secret": 1, "command": {"argv": ["x"]}}, "unknown"),
])
def test_bad_configs(data, needle):
    with pytest.raises(ConfigError, match=needle):
        parse_config(data)


def test_api_key_only_from_env():
    config = parse_config({"backend": "openai", "openai": {
        "base_url": "https://x.example", "model": "m", "api_key_env": "K"}})
    assert api_key(config, {"K": "secret"}) == "secret"
    with pytest.raises(ConfigError, match="K is not set"):
        api_key(config, {})


def test_config_path_precedence(tmp_path):
    assert config_path("a.toml", {"TILILIX_I18N_CONFIG": "b.toml"}, tmp_path) == Path("a.toml")
    assert config_path(None, {"TILILIX_I18N_CONFIG": "b.toml"}, tmp_path) == Path("b.toml")
    assert config_path(None, {}, tmp_path) == tmp_path / ".config/tililix-i18n/translate.toml"


def _openai(**extra):
    """An openai section with `extra` keys merged in."""
    return {"backend": "openai", "openai": {"base_url": "http://localhost", "model": "m", **extra}}


def test_reasoning_effort_is_read_from_the_openai_section():
    assert parse_config(_openai(reasoning_effort="none")).http.reasoning_effort == "none"
    assert parse_config(_openai()).http.reasoning_effort is None


@pytest.mark.parametrize("value", ["", "max", "NONE", 1, True])
def test_an_unknown_reasoning_effort_is_refused(value):
    with pytest.raises(ConfigError, match="reasoning_effort must"):
        parse_config(_openai(reasoning_effort=value))


def test_the_anthropic_section_refuses_reasoning_effort():
    with pytest.raises(ConfigError, match="unknown keys"):
        parse_config({"backend": "anthropic", "anthropic": {
            "base_url": "https://api.anthropic.com", "model": "m", "api_key_env": "K", "reasoning_effort": "low"}})


def test_review_reasoning_effort_defaults_to_reasoning_effort():
    assert parse_config(_openai(reasoning_effort="none")).http.review_reasoning_effort == "none"
    assert parse_config(_openai()).http.review_reasoning_effort is None
    config = parse_config(_openai(reasoning_effort="none", review_reasoning_effort="low"))
    assert (config.http.reasoning_effort, config.http.review_reasoning_effort) == ("none", "low")


@pytest.mark.parametrize("value", ["", "max", 1])
def test_an_unknown_review_reasoning_effort_is_refused(value):
    with pytest.raises(ConfigError, match="review_reasoning_effort must"):
        parse_config(_openai(review_reasoning_effort=value))


def test_the_anthropic_section_refuses_review_reasoning_effort():
    with pytest.raises(ConfigError, match="unknown keys"):
        parse_config({"backend": "anthropic", "anthropic": {
            "base_url": "https://api.anthropic.com", "model": "m", "api_key_env": "K",
            "review_reasoning_effort": "low"}})
