import http.server
import json
import threading
import time

import pytest

from i18nlib.backends import BackendError, BackendUnavailable, Task
from i18nlib.backends.anthropic import AnthropicBackend
from i18nlib.backends.http import post_json, retry_delay
from i18nlib.backends.openai import OpenAIBackend
from i18nlib.config import ConfigError, HttpConfig


class Server:
    """A loopback HTTP server answering from a scripted list of (status, headers, body)."""

    def __init__(self):
        self.script, self.seen = [], []
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                length = int(self.headers.get("Content-Length", 0))
                outer.seen.append((self.path, {k.lower(): v for k, v in self.headers.items()}, json.loads(self.rfile.read(length) or b"null")))
                status, headers, body = outer.script.pop(0) if outer.script else (500, {}, b"")
                self.send_response(status)
                if callable(body):
                    body(self)
                    return
                for k, v in headers.items():
                    self.send_header(k, v)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *args):
                pass

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.httpd.server_port}"
        threading.Thread(target=self.httpd.serve_forever, args=(0.05,), daemon=True).start()

    def reply(self, status=200, body=None, **headers):
        """Queue one answer; `body` is bytes, a JSON value, or a callable writing headers and body itself."""
        raw = body if isinstance(body, bytes) or callable(body) else json.dumps(body or {}).encode()
        self.script.append((status, headers, raw))


@pytest.fixture
def server():
    """A scripted loopback server, shut down after the test."""
    s = Server()
    yield s
    s.httpd.shutdown()


def _post(url, sleeps, cap=10_000, secret="sk-SECRET", timeout=5):
    """post_json with a fixed body and secret; `sleeps` records the backoff delays."""
    return post_json(url, {"q": 1}, {"Content-Type": "application/json"}, {"x-api-key": secret}, timeout, cap,
                     sleeps.append, secrets=[secret])


@pytest.mark.parametrize("raw", [
    b'{"a": ' + b"1" * 5000 + b"}",
    b"[" * 100_000 + b"]" * 100_000,
    b'{"a": "\xff\xfe"}',
], ids=["huge-int", "deep-nesting", "not-utf8"])
def test_hostile_reply_body_fails_the_batch(server, raw):
    server.reply(200, raw)
    with pytest.raises(BackendError, match="not JSON"):
        _post(server.url, [], cap=1_000_000)


def _truncated(handler):
    """Promise 100 bytes, send 10, close: the read fails mid-body."""
    handler.send_header("Content-Length", "100")
    handler.end_headers()
    handler.wfile.write(b'{"a": 1, "')
    handler.close_connection = True


def test_a_reply_cut_mid_body_is_a_network_error(server):
    for _ in range(4):
        server.reply(200, _truncated)
    sleeps = []
    with pytest.raises(BackendError, match="gave up"):
        _post(server.url, sleeps)
    assert len(sleeps) == 3


def _drip(handler):
    """Send a 40-byte body one byte every 50 ms: each read is quick, the whole is slow."""
    handler.send_header("Content-Length", "40")
    handler.end_headers()
    try:
        for _ in range(40):
            handler.wfile.write(b" ")
            handler.wfile.flush()
            time.sleep(0.05)
    except OSError:
        pass


def test_the_timeout_bounds_the_whole_read(server, capsys):
    server.reply(200, _drip)
    start = time.monotonic()
    with pytest.raises(BackendError):
        _post(server.url, [], timeout=0.3)
    assert time.monotonic() - start < 1.5
    assert "attempt 1/4 failed: timed out after 0.3 s" in capsys.readouterr().err


def test_success_sends_secret_header(server):
    server.reply(200, {"ok": True})
    assert _post(server.url + "/x", []) == {"ok": True}
    assert server.seen[0][1]["x-api-key"] == "sk-SECRET"


def test_redirect_is_refused_and_target_never_contacted(server):
    other = Server()
    server.reply(302, b"", Location=other.url + "/steal")
    with pytest.raises(BackendUnavailable, match="redirect refused"):
        _post(server.url + "/x", [])
    assert other.seen == []
    other.httpd.shutdown()


def test_429_honours_retry_after_then_succeeds(server):
    server.reply(429, b"slow down", **{"Retry-After": "7"})
    server.reply(200, {"ok": 1})
    sleeps = []
    assert _post(server.url, sleeps) == {"ok": 1}
    assert sleeps == [7.0]


def test_each_failed_attempt_is_reported_before_the_retry_without_secrets(server, capsys):
    server.reply(503, b"busy sk-SECRET")
    server.reply(502, b"down")
    server.reply(200, {"ok": 1})
    assert _post(server.url, [], ) == {"ok": 1}
    err = capsys.readouterr().err
    assert err.splitlines() == [
        f"{server.url}: attempt 1/4 failed: HTTP 503 Service Unavailable; retrying in 1 s",
        f"{server.url}: attempt 2/4 failed: HTTP 502 Bad Gateway; retrying in 2 s",
    ]
    assert "sk-SECRET" not in err


def test_5xx_retries_three_times_then_fails(server):
    for _ in range(4):
        server.reply(503, b"busy")
    sleeps = []
    with pytest.raises(BackendError, match="gave up"):
        _post(server.url, sleeps)
    assert sleeps == [1.0, 2.0, 4.0] and len(server.seen) == 4


def test_retry_after_is_capped():
    assert retry_delay("3600", 0) == 60.0
    assert retry_delay("Wed, 21 Oct 2026 07:28:00 GMT", 2) == 4.0


def test_auth_failure_is_unavailable_and_redacted(server):
    server.reply(401, b"bad key sk-SECRET")
    with pytest.raises(BackendUnavailable) as err:
        _post(server.url, [])
    assert "sk-SECRET" not in str(err.value) and "[redacted]" in str(err.value)


def test_oversized_reply_is_rejected(server):
    server.reply(200, {"x": "y" * 500})
    with pytest.raises(BackendError, match="larger than"):
        _post(server.url, [], cap=100)


def test_connection_refused_retries_then_fails():
    sleeps = []
    with pytest.raises(BackendError):
        _post("http://127.0.0.1:9/x", sleeps)
    assert len(sleeps) == 3


def test_plain_http_to_a_remote_host_is_refused():
    with pytest.raises(ConfigError):
        _post("http://example.com/x", [])


TASK = Task("translate", "Translate.", {"entries": []}, {"type": "object"})


def test_openai_backend(server):
    server.reply(200, {"choices": [{"finish_reason": "stop", "message": {"content": '```json\n{"a": 1}\n```'}}]})
    backend = OpenAIBackend(HttpConfig(server.url + "/v1", "m", "K", True, 100), "sk-1", 5, 10_000, lambda s: None)
    assert backend.call(TASK) == {"a": 1}
    path, headers, body = server.seen[0]
    assert path == "/v1/chat/completions" and headers["authorization"] == "Bearer sk-1"
    assert body["response_format"]["json_schema"]["strict"] is True
    assert body["messages"][1]["content"] == '{"entries": []}'


def test_anthropic_backend(server):
    server.reply(200, {"stop_reason": "tool_use", "content": [
        {"type": "text", "text": "ignored"},
        {"type": "tool_use", "name": "submit_translate", "input": {"b": 2}}]})
    backend = AnthropicBackend(HttpConfig(server.url, "m", "K", True, 100), "sk-2", 5, 10_000, lambda s: None)
    assert backend.call(TASK) == {"b": 2}
    path, headers, body = server.seen[0]
    assert path == "/v1/messages" and headers["x-api-key"] == "sk-2"
    assert headers["anthropic-version"] == "2023-06-01"
    assert body["tool_choice"] == {"type": "tool", "name": "submit_translate"}
    assert body["tools"][0]["input_schema"] == {"type": "object"}


def test_anthropic_truncated_or_toolless_reply_fails(server):
    server.reply(200, {"stop_reason": "max_tokens", "content": []})
    server.reply(200, {"stop_reason": "end_turn", "content": [{"type": "text", "text": "hi"}]})
    backend = AnthropicBackend(HttpConfig(server.url, "m", "K", True, 100), "k", 5, 10_000, lambda s: None)
    with pytest.raises(BackendError, match="truncated"):
        backend.call(TASK)
    with pytest.raises(BackendError, match="no submit_translate"):
        backend.call(TASK)


def _openai_backend(server, reasoning_effort=None, review_reasoning_effort=None):
    """An OpenAIBackend on the scripted server."""
    config = HttpConfig(server.url + "/v1", "m", "K", True, 100, reasoning_effort, review_reasoning_effort)
    return OpenAIBackend(config, "sk-1", 5, 10_000, lambda s: None)


def test_openai_sends_reasoning_effort_only_when_configured(server):
    reply = {"choices": [{"finish_reason": "stop", "message": {"content": '{"a": 1}'}}]}
    server.reply(200, reply)
    server.reply(200, reply)
    _openai_backend(server, "none").call(TASK)
    _openai_backend(server).call(TASK)
    assert server.seen[0][2]["reasoning_effort"] == "none"
    assert "reasoning_effort" not in server.seen[1][2]


def test_openai_sends_the_review_effort_for_catalogue_reviews_only(server):
    reply = {"choices": [{"finish_reason": "stop", "message": {"content": '{"a": 1}'}}]}
    for _ in range(3):
        server.reply(200, reply)
    backend = _openai_backend(server, "none", "low")
    backend.call(Task("catalogue-review", "check", {"q": 1}, {"type": "object"}))
    backend.call(TASK)
    backend.call(Task("review", "check", {"q": 1}, {"type": "object"}))
    assert [seen[2]["reasoning_effort"] for seen in server.seen] == ["low", "none", "none"]


def test_openai_joins_the_text_chunks_of_a_chunked_reply(server):
    server.reply(200, {"choices": [{"finish_reason": "stop", "message": {"content": [
        {"type": "thinking", "thinking": [{"type": "text", "text": "{not json"}]},
        {"type": "text", "text": '{"a": '},
        {"type": "text", "text": "1}"}]}}]})
    assert _openai_backend(server).call(TASK) == {"a": 1}


THINK = {"type": "thinking", "thinking": [{"type": "text", "text": "SECRET-THOUGHT"}]}
SHAPE = "keys ['choices', 'id']; 1 choice; finish_reason {finish}; message keys {keys}; content {content}"


def _reply(content, finish="stop", **extra):
    """A chat-completions reply with one choice holding `content` (and `extra` message fields)."""
    message = {"role": "assistant", "content": content, **extra}
    return {"id": "r1", "choices": [{"index": 0, "finish_reason": finish, "message": message}]}


def _shape(content, finish="'stop'", keys="['content', 'role']"):
    """The reply summary an error ends with."""
    return SHAPE.format(finish=finish, keys=keys, content=content)


@pytest.mark.parametrize("reply, error", [
    (_reply([THINK]), "reply has only reasoning, no answer text (" + _shape("array ['thinking']") + ")"),
    (_reply([THINK], "length"), "reply truncated (" + _shape("array ['thinking']", "'length'") + ")"),
    (_reply(None, "length"), "reply truncated (" + _shape("null", "'length'") + ")"),
    (_reply(None, "model_length"), "reply truncated (" + _shape("null", "'model_length'") + ")"),
    (_reply(None), "reply has no content (" + _shape("null") + ")"),
    (_reply(None, refusal="SECRET-REFUSAL"),
     "model refused the request (" + _shape("null", keys="['content', 'refusal', 'role']") + ")"),
    (_reply([{"type": "text", "text": [{"type": "text", "text": "{}"}]}]),
     "a text chunk's text is not a string (" + _shape("array ['text' with array text]") + ")"),
    (_reply([]), "content has no text chunk (" + _shape("array []") + ")"),
    (_reply(["text"]), "content has no text chunk (" + _shape("array [string]") + ")"),
    (_reply(3), "content is neither a string nor an array (" + _shape("number") + ")"),
    ({"object": "error", "message": "SECRET-MESSAGE"},
     "unexpected chat-completions reply shape (keys ['message', 'object']; choices missing)"),
    ({"choices": []}, "unexpected chat-completions reply shape (keys ['choices']; 0 choices)"),
    ({"choices": [{"finish_reason": None}]},
     "unexpected chat-completions reply shape (keys ['choices']; 1 choice; finish_reason null; message missing)"),
], ids=["thinking-only", "thinking-then-length", "null-length", "null-model-length", "null-stop", "refusal",
        "nested-text", "empty", "bare-string-chunk", "number", "error-object", "no-choice", "no-message"])
def test_openai_unreadable_reply_says_what_was_wrong(server, reply, error):
    server.reply(200, reply)
    with pytest.raises(BackendError) as caught:
        _openai_backend(server).call(TASK)
    assert str(caught.value) == error


def test_openai_reply_errors_never_echo_reply_text_or_the_key(server):
    chunks = [THINK, {"type": "x" * 500}, *({"type": "image_url"} for _ in range(40))]
    reply = _reply(chunks, "f" * 300, refusal=None, **{"sk-1": "SECRET-VALUE", "y" * 300: 1})
    reply["sk-1"] = "SECRET-TOP"
    server.reply(200, reply)
    with pytest.raises(BackendError) as caught:
        _openai_backend(server).call(TASK)
    message = str(caught.value)
    assert "SECRET" not in message and "sk-1" not in message and "[redacted]" in message
    assert "xxx" not in message and "yyy" not in message and "fff" not in message
    assert len(message) < 600 and "+34 more" in message


def test_openai_reply_errors_never_show_part_of_a_long_key(server):
    key = "sk-" + "k" * 40
    server.reply(200, {"choices": [], key: 1})
    config = HttpConfig(server.url + "/v1", "m", "K", True, 100)
    with pytest.raises(BackendError) as caught:
        OpenAIBackend(config, key, 5, 10_000, lambda s: None).call(TASK)
    assert "kkk" not in str(caught.value)


def test_openai_no_break_spaces_cross_the_wire_intact(server):
    server.reply(200, _reply('{"a": "gardés\\u00a0;"}'))
    payload = {"entries": [{"msgstr": ["gardés ; le défaut"]}]}
    assert _openai_backend(server).call(Task("translate", "T.", payload, {"type": "object"})) == {"a": "gardés ;"}
    sent = json.loads(server.seen[0][2]["messages"][1]["content"])
    assert sent == payload and "\x00" not in server.seen[0][2]["messages"][1]["content"]


BARE_KEY = "fake-test-key-bare"


@pytest.mark.parametrize("status, error", [(400, BackendError), (401, BackendUnavailable), (503, BackendError)])
def test_openai_errors_never_echo_the_bare_key(server, status, error):
    for _ in range(4):
        server.reply(status, f"invalid api key {BARE_KEY} (Bearer {BARE_KEY})".encode())
    config = HttpConfig(server.url + "/v1", "m", "K", True, 100)
    with pytest.raises(error) as caught:
        OpenAIBackend(config, BARE_KEY, 5, 10_000, lambda s: None).call(TASK)
    assert BARE_KEY not in str(caught.value) and "[redacted]" in str(caught.value)


def test_post_json_redacts_the_explicit_secrets_besides_the_header_values(server):
    server.reply(400, b"echo raw-key and Bearer raw-key")
    with pytest.raises(BackendError) as caught:
        post_json(server.url, {}, {}, {"Authorization": "Bearer raw-key"}, 5, 1000, lambda s: None,
                  secrets=["raw-key"])
    assert "raw-key" not in str(caught.value)


def test_environment_proxies_are_never_used(server, monkeypatch):
    proxy = Server()
    try:
        for name in ("no_proxy", "NO_PROXY"):
            monkeypatch.delenv(name, raising=False)
        for name in ("http_proxy", "https_proxy", "all_proxy", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
            monkeypatch.setenv(name, proxy.url)
        server.reply(200, {"ok": 1})
        assert _post(server.url + "/x", []) == {"ok": 1}
        assert proxy.seen == [] and len(server.seen) == 1
    finally:
        proxy.httpd.shutdown()


@pytest.mark.parametrize("header", ["²", "٣", "７", "1234567", "-1", "1e3", "3.5", ""])
def test_retry_after_honours_only_ascii_seconds(header):
    assert retry_delay(header, 1) == 2.0


def test_retry_after_with_a_superscript_digit_still_retries(server):
    server.reply(429, b"", **{"Retry-After": "²"})
    server.reply(200, {"ok": 1})
    sleeps = []
    assert _post(server.url, sleeps) == {"ok": 1} and sleeps == [1.0]
