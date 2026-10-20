"""OpenAI-compatible chat completions (OpenAI, llama.cpp, vLLM, Ollama…)."""

import json

from ..prompt import DecodeError, decode_object, instructions
from . import CATALOGUE_REVIEW, BackendError, Task
from .http import post_json


def message_text(content) -> str:
    """The reply text of `message.content`: a string, or the joined `text` chunks of a
    chunk list (reasoning models such as Mistral's put `thinking` chunks before them).

    Raises TypeError when there is no text to decode.
    """
    if isinstance(content, str):
        return content
    if not isinstance(content, list):
        raise TypeError("content is neither a string nor a list")
    texts = [c.get("text") for c in content if isinstance(c, dict) and c.get("type") == "text"]
    if not texts or not all(isinstance(t, str) for t in texts):
        raise TypeError("content has no text chunk")
    return "".join(texts)


class OpenAIBackend:
    """`POST {base_url}/chat/completions`; `json_schema` sends a strict response_format,
    `reasoning_effort` (when configured) is sent as is, `review_reasoning_effort`
    in its place for catalogue reviews."""

    def __init__(self, config, key, timeout, cap, sleep):
        """Holds the section, the key (None for keyless local servers) and the call limits."""
        self.config, self.key, self.timeout, self.cap, self.sleep = config, key, timeout, cap, sleep

    def call(self, task: Task) -> dict:
        """One chat-completions request; the message's text is decoded as JSON."""
        body = {
            "model": self.config.model,
            "messages": [
                {"role": "system", "content": instructions(task.instructions, task.schema)},
                {"role": "user", "content": json.dumps(task.payload, ensure_ascii=False)},
            ],
        }
        effort = (self.config.review_reasoning_effort if task.name == CATALOGUE_REVIEW
                  else self.config.reasoning_effort)
        if effort is not None:
            body["reasoning_effort"] = effort
        if self.config.json_schema:
            body["response_format"] = {"type": "json_schema", "json_schema": {
                "name": f"tililix_{task.name}", "strict": True, "schema": task.schema}}
        secret = {"Authorization": f"Bearer {self.key}"} if self.key else {}
        reply = post_json(self.config.base_url.rstrip("/") + "/chat/completions", body,
                          {"Content-Type": "application/json"}, secret, self.timeout, self.cap, self.sleep,
                          label="openai")
        try:
            choice = reply["choices"][0]
            if choice.get("finish_reason") == "length":
                raise BackendError("reply truncated (finish_reason=length)")
            return decode_object(message_text(choice["message"]["content"]))
        except (KeyError, IndexError, TypeError):
            raise BackendError("unexpected chat-completions reply shape") from None
        except DecodeError as err:
            raise BackendError(str(err)) from None
