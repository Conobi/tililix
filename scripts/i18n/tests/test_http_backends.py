import http.server
import json
import threading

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
        raw = body if isinstance(body, bytes) else json.dumps(body or {}).encode()
        self.script.append((status, headers, raw))


@pytest.fixture
def server():
    s = Server()
    yield s
    s.httpd.shutdown()


def _post(url, sleeps, cap=10_000, secret="sk-SECRET"):
    return post_json(url, {"q": 1}, {"Content-Type": "application/json"}, {"x-api-key": secret}, 5, cap, sleeps.append)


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
