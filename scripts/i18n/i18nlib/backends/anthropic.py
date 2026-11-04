"""Anthropic Messages API with a forced tool call whose input schema is the reply schema."""

import json

from . import BackendError, Task
from .http import post_json

API_VERSION = "2023-06-01"


class AnthropicBackend:
    """`POST {base_url}/v1/messages`; the reply is the forced tool call's `input`."""

    def __init__(self, config, key, timeout, cap, sleep):
        """Holds the section, the key from the environment and the call limits."""
        self.config, self.key, self.timeout, self.cap, self.sleep = config, key, timeout, cap, sleep

    def call(self, task: Task) -> dict:
        """One Messages request; the forced tool call's input is the reply."""
        tool = f"submit_{task.name}"
        body = {
            "model": self.config.model,
            "max_tokens": self.config.max_tokens,
            "system": task.instructions,
            "messages": [{"role": "user", "content": json.dumps(task.payload, ensure_ascii=False)}],
            "tools": [{"name": tool, "description": "Submit the answer for every entry.",
                       "input_schema": task.schema}],
            "tool_choice": {"type": "tool", "name": tool},
        }
        headers = {"Content-Type": "application/json", "anthropic-version": API_VERSION}
        reply = post_json(self.config.base_url.rstrip("/") + "/v1/messages", body, headers,
                          {"x-api-key": self.key}, self.timeout, self.cap, self.sleep, label="anthropic",
                          secrets=[self.key])
        if reply.get("stop_reason") == "max_tokens":
            raise BackendError("reply truncated (stop_reason=max_tokens)")
        for block in reply.get("content") or []:
            if isinstance(block, dict) and block.get("type") == "tool_use" and block.get("name") == tool:
                if isinstance(block.get("input"), dict):
                    return block["input"]
        raise BackendError(f"reply has no {tool} tool call")
