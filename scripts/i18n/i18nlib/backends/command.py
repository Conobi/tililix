"""A local program as backend (e.g. `claude -p`): no shell, empty temp cwd,
allowlisted environment, stdout capped at `max_response_bytes`, killed at `timeout_s`."""

import os
import re
import selectors
import shutil
import signal
import subprocess
import tempfile
import threading
import time
from collections.abc import Mapping

from ..prompt import DecodeError, decode_command_output, instructions, stdin_text
from . import BackendError, BackendUnavailable, Task

_STDERR_TAIL = 2000
# What `claude -p` needs to run on the user's subscription: HOME finds
# ~/.claude/.credentials.json (CLAUDE_CONFIG_DIR moves it), and the rest is
# locale, terminal, temp and session plumbing; certificate paths for TLS on
# systems with a custom store. CLAUDE_CODE_* settings pass deliberately
# (e.g. CLAUDE_CODE_DISABLE_AUTO_MEMORY=1).
_ENV_NAMES = frozenset({"PATH", "HOME", "USER", "LOGNAME", "LANG", "TERM", "TMPDIR", "DBUS_SESSION_BUS_ADDRESS",
                        "CLAUDE_CONFIG_DIR", "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS"})
_ENV_PREFIXES = ("LC_", "XDG_", "CLAUDE_CODE_")
# Never passed, allowlisted or not: an ANTHROPIC_API_KEY would silently move
# claude from the subscription to API billing, and no other key is its business.
_SECRET_NAME_RE = re.compile(r".*(?:_API_KEY|_TOKEN)|.*SECRET.*", re.IGNORECASE)


def child_env(env: Mapping[str, str]) -> dict[str, str]:
    """The part of `env` a backend program may see: allowlisted names and
    prefixes, minus any name that looks like a key, token or secret."""
    return {name: value for name, value in env.items()
            if (name in _ENV_NAMES or name.startswith(_ENV_PREFIXES)) and not _SECRET_NAME_RE.fullmatch(name)}


class CommandBackend:
    """Runs the configured argv once per task; argv comes only from the config file."""

    def __init__(self, config, timeout: float, cap: int, env: Mapping[str, str] | None = None):
        """Holds the `[command]` section, the call limits and the environment
        to filter for the program (the process's own when None)."""
        self.config, self.timeout, self.cap, self.env = config, timeout, cap, env

    def call(self, task: Task) -> dict:
        """Run the program once with the task on stdin; raises BackendUnavailable if it is not on PATH."""
        program = shutil.which(self.config.argv[0])
        if program is None:
            raise BackendUnavailable(f"command not found: {self.config.argv[0]}")
        text = stdin_text(self.config.stdin, instructions(task.instructions, task.schema), task.payload)
        stdout = run_capped([program, *self.config.argv[1:]], text.encode(), self.timeout, self.cap, self.env)
        try:
            return decode_command_output(stdout.decode("utf-8", "replace"), self.config.result_pointer)
        except DecodeError as err:
            raise BackendError(f"{self.config.argv[0]}: {err}") from None


def _kill(process: subprocess.Popen) -> None:
    """SIGKILL the whole process group (start_new_session made it one), then reap."""
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    process.wait()


def _pump(process, out: bytearray, err: bytearray, deadline: float, cap: int, name: str, timeout: float) -> None:
    """Read stdout/stderr until both close; raise on cap or deadline (caller kills)."""
    with selectors.DefaultSelector() as selector:
        selector.register(process.stdout, selectors.EVENT_READ, out)
        selector.register(process.stderr, selectors.EVENT_READ, err)
        while selector.get_map():
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise BackendError(f"{name}: timed out after {timeout:g} s")
            for key, _ in selector.select(remaining):
                chunk = os.read(key.fileobj.fileno(), 65536)
                if not chunk:
                    selector.unregister(key.fileobj)
                    continue
                key.data.extend(chunk)
                if len(out) > cap:
                    raise BackendError(f"{name}: output larger than {cap} bytes")
                del err[:-_STDERR_TAIL]


def run_capped(argv: list[str], stdin: bytes, timeout: float, cap: int,
               env: Mapping[str, str] | None = None) -> bytes:
    """Run `argv` in a fresh empty directory (removed afterwards), with
    `child_env` of `env` (default: this process's), and return its stdout.

    The whole process group is killed when stdout passes `cap` bytes or
    `timeout` seconds elapse; both raise BackendError, as does a non-zero exit.
    """
    with tempfile.TemporaryDirectory(prefix="tililix-i18n-cmd-") as cwd:
        process = subprocess.Popen(
            argv, cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True, env=child_env(os.environ if env is None else env),
        )

        def feed():
            """Write stdin from a thread so a child that answers before reading cannot deadlock."""
            try:
                process.stdin.write(stdin)
                process.stdin.close()
            except (BrokenPipeError, ValueError):
                pass

        writer = threading.Thread(target=feed, daemon=True)
        writer.start()
        out, err = bytearray(), bytearray()
        deadline = time.monotonic() + timeout
        try:
            _pump(process, out, err, deadline, cap, argv[0], timeout)
            try:
                process.wait(max(0.0, deadline - time.monotonic()))
            except subprocess.TimeoutExpired:
                raise BackendError(f"{argv[0]}: timed out after {timeout:g} s") from None
        finally:
            if process.returncode is None:
                _kill(process)
            writer.join()
            process.stdout.close()
            process.stderr.close()
        if process.returncode != 0:
            tail = err.decode("utf-8", "replace").strip()
            raise BackendError(f"{argv[0]} exited with {process.returncode}: {tail}")
        return bytes(out)
