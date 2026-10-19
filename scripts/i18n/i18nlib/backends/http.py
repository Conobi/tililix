"""JSON-over-HTTPS POST with no redirects, unredirected auth, capped reads, retries."""

import json
import socket
import ssl
import urllib.error
import urllib.request
from collections.abc import Callable

from ..config import check_url
from . import BackendError, BackendUnavailable, redact

RETRIES = 3
MAX_DELAY = 60.0
_FATAL = (401, 403, 404)


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """Turns every 3xx into an error, so auth headers never reach another host."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        """Refuse every redirect instead of following it."""
        raise urllib.error.HTTPError(req.full_url, code, f"redirect refused ({code})", headers, fp)


def opener() -> urllib.request.OpenerDirector:
    """An opener with TLS verification on and redirects refused."""
    return urllib.request.build_opener(_NoRedirect, urllib.request.HTTPSHandler(context=ssl.create_default_context()))


def retry_delay(retry_after: str | None, attempt: int) -> float:
    """`Retry-After` seconds when given (capped at 60 s), else 1, 2, 4… s."""
    if retry_after and retry_after.strip().isdigit():
        return min(MAX_DELAY, float(retry_after.strip()))
    return min(MAX_DELAY, float(2**attempt))


def post_json(url: str, body: dict, headers: dict[str, str], secret_headers: dict[str, str],
              timeout: float, cap: int, sleep: Callable[[float], None]) -> dict:
    """POST `body`; return the decoded JSON object of a 2xx reply.

    Raises BackendUnavailable for 3xx, 401, 403 and 404, BackendError for other
    failures once 429/5xx/network retries (3, with backoff) are exhausted.
    """
    check_url(url)
    secrets = list(secret_headers.values())
    data = json.dumps(body).encode()
    last = "no attempt"
    for attempt in range(RETRIES + 1):
        request = urllib.request.Request(url, data=data, method="POST", headers=headers)
        for name, value in secret_headers.items():
            request.add_unredirected_header(name, value)
        delay = None
        try:
            with opener().open(request, timeout=timeout) as reply:
                raw = reply.read(cap + 1)
        except urllib.error.HTTPError as err:
            detail = redact(err.read(2000).decode("utf-8", "replace") if err.fp else "", secrets)
            last = f"HTTP {err.code} {err.reason}: {detail}"
            if 300 <= err.code < 400 or err.code in _FATAL:
                raise BackendUnavailable(f"{url}: {last}") from None
            if err.code != 429 and err.code < 500:
                raise BackendError(f"{url}: {last}") from None
            delay = retry_delay(err.headers.get("Retry-After") if err.headers else None, attempt)
        except (urllib.error.URLError, socket.timeout, ConnectionError) as err:
            last = redact(str(getattr(err, "reason", err)), secrets)
            delay = retry_delay(None, attempt)
        else:
            if len(raw) > cap:
                raise BackendError(f"{url}: reply larger than {cap} bytes")
            try:
                value = json.loads(raw)
            except json.JSONDecodeError:
                raise BackendError(f"{url}: reply is not JSON") from None
            if not isinstance(value, dict):
                raise BackendError(f"{url}: reply is not a JSON object")
            return value
        if attempt < RETRIES:
            sleep(delay)
    raise BackendError(f"{url}: gave up after {RETRIES} retries: {last}")
