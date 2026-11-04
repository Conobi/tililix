"""Backend configuration (`translate.toml`): parsing, URL policy, key lookup.

Top level: `backend` ("openai", "anthropic" or "command"), `timeout_s`,
`max_response_bytes`. `[openai]` and `[anthropic]` take `base_url`, `model`,
`api_key_env`, `json_schema` and `max_tokens`; `[openai]` also takes an
optional `reasoning_effort` (one of REASONING_EFFORTS), sent as is so a
reasoning model (Mistral, OpenAI) can be told not to think, and an optional
`review_reasoning_effort` (same values) sent instead for catalogue-review
requests only; it defaults to `reasoning_effort`. `[command]` takes
`argv`, `stdin` and `result_pointer`. Unknown keys are refused.

API keys come only from the environment variable the config names; they are
never read from files, written to requests, reports or logs.
"""

import os
import re
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import urlsplit

LOCAL_HOSTS = frozenset({"localhost", "127.0.0.1", "::1"})
BACKENDS = ("openai", "anthropic", "command")
_TOP_KEYS = {"backend", "timeout_s", "max_response_bytes", *BACKENDS}
_HTTP_KEYS = {"base_url", "model", "api_key_env", "json_schema", "max_tokens"}
_SECTION_KEYS = {"openai": _HTTP_KEYS | {"reasoning_effort", "review_reasoning_effort"}, "anthropic": _HTTP_KEYS}
# Chat-completions values OpenAI documents; other providers (Mistral) may accept only a subset.
REASONING_EFFORTS = ("none", "minimal", "low", "medium", "high", "xhigh")
_COMMAND_KEYS = {"argv", "stdin", "result_pointer"}
# Flags that would hand the model tools, MCP servers or permissions.
_CLAUDE_FORBIDDEN = (
    "--mcp-config", "--allowedTools", "--allowed-tools", "--add-dir", "--dangerously-skip-permissions",
    "--allow-dangerously-skip-permissions", "--permission-mode", "--permission-prompt-tool", "--plugin-dir",
    "--agents", "--agent", "--settings", "--chrome", "--ide",
)


# What separates a program name from its neighbours in an argv item or a shell string.
_SHELL_WORD = re.compile(r"[\s;&|()<>'\"`]+")


class ConfigError(ValueError):
    """A configuration problem; the CLI exits 2 before any request."""


@dataclass(frozen=True)
class HttpConfig:
    """An HTTP provider section; `api_key_env` names the variable holding the key.

    `reasoning_effort` and `review_reasoning_effort` (for catalogue reviews,
    already defaulted to `reasoning_effort`) are only ever set for `[openai]`;
    None means the field is left out of the request and the server's default
    applies.
    """

    base_url: str
    model: str
    api_key_env: str | None
    json_schema: bool
    max_tokens: int
    reasoning_effort: str | None = None
    review_reasoning_effort: str | None = None


@dataclass(frozen=True)
class CommandConfig:
    """A `command` section: argv run without a shell, fed on stdin."""

    argv: tuple[str, ...]
    stdin: str
    result_pointer: str | None


@dataclass(frozen=True)
class BackendConfig:
    """The selected backend and its limits; only that backend's section is set."""

    backend: str
    timeout_s: float
    max_response_bytes: int
    http: HttpConfig | None
    command: CommandConfig | None

    @property
    def model_label(self) -> str:
        """`<backend>/<model>` for the tililix-mt tag (`command/<program>` for commands)."""
        if self.command is not None:
            return f"command/{Path(self.command.argv[0]).name}"
        return f"{self.backend}/{self.http.model}"


def config_path(cli_value: str | None, env: Mapping[str, str], home: Path) -> Path:
    """`--config`, else `$TILILIX_I18N_CONFIG`, else `~/.config/tililix-i18n/translate.toml`."""
    if cli_value:
        return Path(cli_value)
    if env.get("TILILIX_I18N_CONFIG"):
        return Path(env["TILILIX_I18N_CONFIG"])
    return home / ".config" / "tililix-i18n" / "translate.toml"


def is_local(url: str) -> bool:
    """Whether `url`'s host is loopback by name or address."""
    return (urlsplit(url).hostname or "") in LOCAL_HOSTS


def check_url(url: str) -> str:
    """Return `url` if it is https, or http to a loopback host; raise otherwise."""
    parts = urlsplit(url)
    if parts.scheme == "https" and parts.hostname:
        return url
    if parts.scheme == "http" and is_local(url):
        return url
    raise ConfigError(f"refusing {url!r}: only https, or http to localhost/127.0.0.1/::1")


def _option_values(argv: tuple[str, ...], flag: str) -> list[str | None]:
    """Every value given to `flag`, as `flag value` or `flag=value` (None when the value is missing).

    A bare word right after `flag value` is reported as a value too: claude
    reads `--tools` as variadic, so `--tools "" Bash` would enable Bash.
    """
    values: list[str | None] = []
    for index, arg in enumerate(argv):
        if arg.startswith(flag + "="):
            values.append(arg[len(flag) + 1:])
        elif arg == flag:
            values.append(argv[index + 1] if index + 1 < len(argv) else None)
            if index + 2 < len(argv) and not argv[index + 2].startswith("-"):
                values.append(argv[index + 2])
    return values


def check_claude_argv(argv: tuple[str, ...]) -> None:
    """Refuse a `claude` argv that could give the model tools, MCP servers or turns.

    `--tools` and `--max-turns` must each appear exactly once, with the empty
    value and 1: a repeat could override the safe value. `claude` must be the
    program itself: an argv that runs it from anywhere else (`env X=1 claude`,
    `sh -c "cd /tmp && claude …"`) is refused, since a wrapper's own options
    decide what claude receives and no list of wrappers is ever complete.
    """
    if Path(argv[0]).name != "claude":
        if any(Path(word).name == "claude" for arg in argv for word in _SHELL_WORD.split(arg)):
            raise ConfigError(
                "claude must be argv[0], run directly: behind a wrapper or shell "
                "(env, nice, timeout, sh -c, …) its flags escape the safety check"
            )
        return
    problems = []
    if "-p" not in argv and "--print" not in argv:
        problems.append("-p")
    if _option_values(argv, "--tools") != [""]:
        problems.append('--tools "" (once)')
    if "--strict-mcp-config" not in argv:
        problems.append("--strict-mcp-config")
    if _option_values(argv, "--max-turns") != ["1"]:
        problems.append("--max-turns 1 (once)")
    forbidden = [a for a in argv if a.split("=", 1)[0] in _CLAUDE_FORBIDDEN]
    if problems or forbidden:
        raise ConfigError(
            f"claude command must pass {', '.join(problems) or 'all safety flags'}"
            + (f" and must not pass {', '.join(forbidden)}" if forbidden else "")
        )


def _section(data: Mapping, name: str, allowed: set[str]) -> Mapping:
    """The `[name]` table, refusing unknown keys."""
    section = data.get(name)
    if not isinstance(section, dict):
        raise ConfigError(f"[{name}] section missing")
    if extra := set(section) - allowed:
        raise ConfigError(f"[{name}]: unknown keys {sorted(extra)}")
    return section


def _positive(value, name: str):
    """`value` if it is a number above zero (bools refused)."""
    if isinstance(value, bool) or not isinstance(value, (int, float)) or value <= 0:
        raise ConfigError(f"{name} must be a positive number")
    return value


def parse_config(data: Mapping) -> BackendConfig:
    """Validate a decoded `translate.toml`."""
    if extra := set(data) - _TOP_KEYS:
        raise ConfigError(f"unknown keys {sorted(extra)}")
    backend = data.get("backend")
    if backend not in BACKENDS:
        raise ConfigError(f"backend must be one of {list(BACKENDS)}")
    timeout = float(_positive(data.get("timeout_s", 300), "timeout_s"))
    cap = int(_positive(data.get("max_response_bytes", 4 * 1024 * 1024), "max_response_bytes"))
    if backend == "command":
        section = _section(data, "command", _COMMAND_KEYS)
        argv = section.get("argv")
        if not isinstance(argv, list) or not argv or not all(isinstance(a, str) for a in argv) or not argv[0]:
            raise ConfigError("[command] argv must be a non-empty list of strings")
        stdin = section.get("stdin", "prompt")
        if stdin not in ("prompt", "request-json"):
            raise ConfigError("[command] stdin must be 'prompt' or 'request-json'")
        pointer = section.get("result_pointer")
        if pointer is not None and (not isinstance(pointer, str) or (pointer and not pointer.startswith("/"))):
            raise ConfigError("[command] result_pointer must be a JSON pointer such as '/result'")
        command = CommandConfig(tuple(argv), stdin, pointer or None)
        check_claude_argv(command.argv)
        return BackendConfig(backend, timeout, cap, None, command)
    section = _section(data, backend, _SECTION_KEYS[backend])
    base_url = check_url(str(section.get("base_url", "")))
    model = section.get("model")
    if not isinstance(model, str) or not model or any(c.isspace() for c in model):
        raise ConfigError(f"[{backend}] model must be a non-empty name without spaces")
    key_env = section.get("api_key_env")
    if key_env is None and (backend == "anthropic" or not is_local(base_url)):
        raise ConfigError(f"[{backend}] api_key_env is required for {base_url}")
    if key_env is not None and (not isinstance(key_env, str) or not key_env):
        raise ConfigError(f"[{backend}] api_key_env must name an environment variable")
    json_schema = section.get("json_schema", True)
    if not isinstance(json_schema, bool):
        raise ConfigError(f"[{backend}] json_schema must be true or false")
    effort = section.get("reasoning_effort")
    if effort is not None and effort not in REASONING_EFFORTS:
        raise ConfigError(f"[{backend}] reasoning_effort must be one of {list(REASONING_EFFORTS)}")
    review_effort = section.get("review_reasoning_effort", effort)
    if review_effort is not None and review_effort not in REASONING_EFFORTS:
        raise ConfigError(f"[{backend}] review_reasoning_effort must be one of {list(REASONING_EFFORTS)}")
    http = HttpConfig(
        base_url=base_url,
        model=model,
        api_key_env=key_env,
        json_schema=json_schema,
        max_tokens=int(_positive(section.get("max_tokens", 16000), "max_tokens")),
        reasoning_effort=effort,
        review_reasoning_effort=review_effort,
    )
    return BackendConfig(backend, timeout, cap, http, None)


def api_key(config: BackendConfig, env: Mapping[str, str] = os.environ) -> str | None:
    """The key from the named variable; raises if it is named but unset or empty."""
    if config.http is None or config.http.api_key_env is None:
        return None
    value = env.get(config.http.api_key_env, "")
    if not value:
        raise ConfigError(f"environment variable {config.http.api_key_env} is not set")
    return value
