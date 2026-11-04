"""Translation backends: one `call(task) -> dict` contract over HTTP or a command."""

from collections.abc import Callable, Mapping
from dataclasses import dataclass
from typing import Protocol


class BackendError(RuntimeError):
    """This batch failed (network, 429/5xx after retries, bad output); the run continues."""


class BackendUnavailable(RuntimeError):
    """The backend cannot work at all (missing program, auth refused, redirect); exit 3."""


CATALOGUE_REVIEW = "catalogue-review"


@dataclass(frozen=True)
class Task:
    """One model call: `name` is "translate", "review" (security back-translation)
    or CATALOGUE_REVIEW; `payload` is the request object and `schema` the JSON
    Schema the reply must match."""

    name: str
    instructions: str
    payload: dict
    schema: dict


class Backend(Protocol):
    """Anything that turns a Task into a decoded JSON object (not yet validated)."""

    def call(self, task: Task) -> dict:
        """Run one model call; raises BackendError or BackendUnavailable."""
        ...


def redact(text: str, secrets: list[str | None]) -> str:
    """`text` with every secret replaced, so errors never echo a key."""
    for secret in secrets:
        if secret:
            text = text.replace(secret, "[redacted]")
    return text


def make_backend(config, env: Mapping[str, str], sleep: Callable[[float], None]) -> Backend:
    """The backend `config` selects; reads the API key from `env` (ConfigError if
    unset), and a command backend's program sees an allowlisted part of `env`."""
    from ..config import api_key

    if config.command is not None:
        from .command import CommandBackend

        return CommandBackend(config.command, config.timeout_s, config.max_response_bytes, env)
    key = api_key(config, env)
    if config.backend == "anthropic":
        from .anthropic import AnthropicBackend

        return AnthropicBackend(config.http, key, config.timeout_s, config.max_response_bytes, sleep)
    from .openai import OpenAIBackend

    return OpenAIBackend(config.http, key, config.timeout_s, config.max_response_bytes, sleep)
