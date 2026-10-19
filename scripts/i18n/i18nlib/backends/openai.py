"""OpenAI-compatible chat completions (OpenAI, llama.cpp, vLLM, Ollama…)."""

import json

from ..prompt import DecodeError, decode_object, instructions
from . import BackendError, Task
from .http import post_json


class OpenAIBackend:
    """`POST {base_url}/chat/completions`; `json_schema` sends a strict response_format."""

    def __init__(self, config, key, timeout, cap, sleep):
        """Holds the section, the key (None for keyless local servers) and the call limits."""
        self.config, self.key, self.timeout, self.cap, self.sleep = config, key, timeout, cap, sleep

    def call(self, task: Task) -> dict:
        """One chat-completions request; the message content is decoded as JSON."""
        body = {
            "model": self.config.model,
            "messages": [
                {"role": "system", "content": instructions(task.instructions, task.schema)},
                {"role": "user", "content": json.dumps(task.payload, ensure_ascii=False)},
            ],
        }
        if self.config.json_schema:
            body["response_format"] = {"type": "json_schema", "json_schema": {
                "name": f"tililix_{task.name}", "strict": True, "schema": task.schema}}
        secret = {"Authorization": f"Bearer {self.key}"} if self.key else {}
        reply = post_json(self.config.base_url.rstrip("/") + "/chat/completions", body,
                          {"Content-Type": "application/json"}, secret, self.timeout, self.cap, self.sleep)
        try:
            choice = reply["choices"][0]
            if choice.get("finish_reason") == "length":
                raise BackendError("reply truncated (finish_reason=length)")
            return decode_object(choice["message"]["content"])
        except (KeyError, IndexError, TypeError):
            raise BackendError("unexpected chat-completions reply shape") from None
        except DecodeError as err:
            raise BackendError(str(err)) from None
