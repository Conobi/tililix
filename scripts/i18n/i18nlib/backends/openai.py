"""OpenAI-compatible chat completions (OpenAI, llama.cpp, vLLM, Ollama…)."""

import json
import re

from ..prompt import DecodeError, decode_object, instructions
from . import CATALOGUE_REVIEW, BackendError, Task, redact
from .http import post_json


# finish_reason values for a reply cut off by the token budget or the context window.
_TRUNCATED = ("length", "model_length")
_JSON_TYPES = {dict: "object", list: "array", str: "string", int: "number", float: "number", bool: "boolean",
               type(None): "null"}
_IDENTIFIER_RE = re.compile(r"[A-Za-z0-9_.-]{1,24}")
_MAX_ITEMS = 8


def message_text(content) -> str:
    """The reply text of `message.content`: a string, or the joined `text` chunks of a
    chunk list (reasoning models such as Mistral's put `thinking` chunks before them).

    Raises TypeError, saying what is missing, when there is no text to decode.
    """
    if isinstance(content, str):
        return content
    if content is None:
        raise TypeError("reply has no content")
    if not isinstance(content, list):
        raise TypeError("content is neither a string nor an array")
    chunks = [c for c in content if isinstance(c, dict)]
    texts = [c.get("text") for c in chunks if c.get("type") == "text"]
    if not all(isinstance(t, str) for t in texts):
        raise TypeError("a text chunk's text is not a string")
    if texts:
        return "".join(texts)
    if any(c.get("type") == "thinking" for c in chunks):
        raise TypeError("reply has only reasoning, no answer text")
    raise TypeError("content has no text chunk")


def _kind(value) -> str:
    """The JSON type of `value`."""
    return _JSON_TYPES.get(type(value), "other")


def _name(value) -> str:
    """A key or tag as an ASCII literal when it is a short identifier; any
    other string only as its length, so no part of a long one (a key, model
    text) is ever shown; any other value as its JSON type."""
    if not isinstance(value, str):
        return _kind(value)
    return ascii(value) if _IDENTIFIER_RE.fullmatch(value) else f"<string of {len(value)} chars>"


def _listing(values: list, show) -> str:
    """The first few of `values` through `show`, with a count of the rest."""
    shown = ", ".join(map(show, values[:_MAX_ITEMS]))
    more = f", +{len(values) - _MAX_ITEMS} more" if len(values) > _MAX_ITEMS else ""
    return f"[{shown}{more}]"


def _chunk_tag(chunk) -> str:
    """A chunk's `type` tag (and the JSON type of a text chunk's non-string `text`)."""
    if not isinstance(chunk, dict):
        return _kind(chunk)
    tag = _name(chunk.get("type"))
    if chunk.get("type") == "text" and not isinstance(chunk.get("text"), str):
        tag += f" with {_kind(chunk.get('text'))} text"
    return tag


def reply_shape(reply: dict) -> str:
    """What a chat-completions reply is made of, for an error message: key names,
    the number of choices, finish_reason and the content's type and chunk tags.

    Never any text the model wrote (content, reasoning, refusal) nor any value
    but finish_reason; at most a few names, each a short identifier (`_name`).
    """
    parts = [f"keys {_listing(sorted(reply), _name)}"]
    choices = reply.get("choices")
    if not isinstance(choices, list):
        return "; ".join([*parts, f"choices {'missing' if choices is None else _kind(choices)}"])
    parts.append(f"{len(choices)} choice{'' if len(choices) == 1 else 's'}")
    if not choices or not isinstance(choices[0], dict):
        return "; ".join(parts + ([f"choice {_kind(choices[0])}"] if choices else []))
    parts.append(f"finish_reason {_name(choices[0].get('finish_reason'))}")
    message = choices[0].get("message")
    if not isinstance(message, dict):
        return "; ".join([*parts, f"message {'missing' if message is None else _kind(message)}"])
    parts.append(f"message keys {_listing(sorted(message), _name)}")
    content = message.get("content")
    tags = f" {_listing(content, _chunk_tag)}" if isinstance(content, list) else ""
    return "; ".join([*parts, f"content {_kind(content)}{tags}"])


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
                          label="openai", secrets=[self.key])

        def failed(why: str) -> BackendError:
            """`why`, followed by the reply's shape with the key redacted."""
            return BackendError(f"{why} ({redact(reply_shape(reply), [self.key])})")
        choices = reply.get("choices")
        if not (isinstance(choices, list) and choices and isinstance(choices[0], dict)
                and isinstance(choices[0].get("message"), dict)):
            raise failed("unexpected chat-completions reply shape")
        choice, message = choices[0], choices[0]["message"]
        if choice.get("finish_reason") in _TRUNCATED:
            raise failed("reply truncated")
        if message.get("refusal"):
            raise failed("model refused the request")
        try:
            text = message_text(message.get("content"))
        except TypeError as err:
            raise failed(str(err)) from None
        try:
            return decode_object(text)
        except DecodeError as err:
            raise BackendError(str(err)) from None
