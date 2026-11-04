"""JSON-over-HTTPS POST with no redirects, unredirected auth, capped reads, retries."""

import http.client
import json
import re
import ssl
import sys
import time
import urllib.error
import urllib.request
from collections.abc import Callable, Sequence

from ..config import check_url
from ..prompt import DecodeError, loads
from . import BackendError, BackendUnavailable, redact

RETRIES = 3
MAX_DELAY = 60.0
_FATAL = (401, 403, 404)
_SECONDS_RE = re.compile(r"[0-9]{1,6}")


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """Turns every 3xx into an error, so auth headers never reach another host."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        """Refuse every redirect instead of following it."""
        raise urllib.error.HTTPError(req.full_url, code, f"redirect refused ({code})", headers, fp)


def opener() -> urllib.request.OpenerDirector:
    """An opener with TLS verification on, redirects refused and no proxy.

    `build_opener` otherwise adds a ProxyHandler reading `*_proxy` from the
    environment, which would hand the API key to whatever proxy it names.
    """
    return urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect,
                                       urllib.request.HTTPSHandler(context=ssl.create_default_context()))


def retry_delay(retry_after: str | None, attempt: int) -> float:
    """`Retry-After` seconds when given as 1–6 ASCII digits (capped at 60 s),
    else 1, 2, 4… s; `str.isdigit` would accept "²", which `float` refuses."""
    if retry_after and _SECONDS_RE.fullmatch(retry_after.strip()):
        return min(MAX_DELAY, float(retry_after.strip()))
    return min(MAX_DELAY, float(2**attempt))


def _read_capped(reply, cap: int, deadline: float) -> bytes:
    """Up to `cap + 1` bytes of the body; a socket timeout once `deadline` passes.

    The socket timeout bounds each read, so a server dripping one byte at a
    time would otherwise hold the call open indefinitely.
    """
    raw = bytearray()
    while len(raw) <= cap:
        if time.monotonic() >= deadline:
            raise TimeoutError("reply not complete before the timeout")
        chunk = reply.read1(min(65536, cap + 1 - len(raw)))
        if not chunk:
            if reply.length:  # Content-Length promised more than arrived
                raise http.client.IncompleteRead(bytes(raw), reply.length)
            break
        raw.extend(chunk)
    return bytes(raw)


def _short_reason(err: BaseException, timeout: float, secrets: list[str]) -> str:
    """A one-line cause for a failed attempt: HTTP status, timeout, or the (redacted) network error."""
    if isinstance(err, urllib.error.HTTPError):
        return f"HTTP {err.code} {err.reason}"
    if isinstance(err, TimeoutError) or isinstance(getattr(err, "reason", None), TimeoutError):
        return f"timed out after {timeout:g} s"
    return redact(str(getattr(err, "reason", err)), secrets)[:200]


def post_json(url: str, body: dict, headers: dict[str, str], secret_headers: dict[str, str],
              timeout: float, cap: int, sleep: Callable[[float], None], label: str | None = None, *,
              secrets: Sequence[str | None]) -> dict:
    """POST `body`; return the decoded JSON object of a 2xx reply.

    Errors redact the `secret_headers` values and the raw `secrets`: a header
    such as `Bearer <key>` is not what a server echoes back, the bare key is.

    `timeout` bounds each attempt's whole body read, not only each socket
    operation. Raises BackendUnavailable for 3xx, 401, 403 and 404,
    BackendError for other failures (non-JSON body included) once 429/5xx/
    network retries (3, with backoff) are exhausted. Each attempt that will be
    retried is reported on stderr as `<label>: attempt n/N failed: <cause>`
    (`label` defaults to `url`); bodies and headers are never printed.
    """
    check_url(url)
    secrets = [*secret_headers.values(), *secrets]
    data = json.dumps(body).encode()
    last = "no attempt"
    for attempt in range(RETRIES + 1):
        request = urllib.request.Request(url, data=data, method="POST", headers=headers)
        for name, value in secret_headers.items():
            request.add_unredirected_header(name, value)
        delay, short = None, ""
        try:
            deadline = time.monotonic() + timeout
            with opener().open(request, timeout=timeout) as reply:
                raw = _read_capped(reply, cap, deadline)
        except urllib.error.HTTPError as err:
            detail = redact(err.read(2000).decode("utf-8", "replace") if err.fp else "", secrets)
            last = f"HTTP {err.code} {err.reason}: {detail}"
            if 300 <= err.code < 400 or err.code in _FATAL:
                raise BackendUnavailable(f"{url}: {last}") from None
            if err.code != 429 and err.code < 500:
                raise BackendError(f"{url}: {last}") from None
            delay = retry_delay(err.headers.get("Retry-After") if err.headers else None, attempt)
            short = _short_reason(err, timeout, secrets)
        except (OSError, http.client.HTTPException) as err:  # URLError, timeouts, TLS, cut-off bodies
            last = redact(str(getattr(err, "reason", err)), secrets)
            delay = retry_delay(None, attempt)
            short = _short_reason(err, timeout, secrets)
        else:
            if len(raw) > cap:
                raise BackendError(f"{url}: reply larger than {cap} bytes")
            try:
                value = loads(raw)
            except DecodeError:
                raise BackendError(f"{url}: reply is not JSON") from None
            if not isinstance(value, dict):
                raise BackendError(f"{url}: reply is not a JSON object")
            return value
        if attempt < RETRIES:
            print(f"{label or url}: attempt {attempt + 1}/{RETRIES + 1} failed: {short}; retrying in {delay:g} s",
                  file=sys.stderr)
            sleep(delay)
    raise BackendError(f"{url}: gave up after {RETRIES} retries: {last}")
