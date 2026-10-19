"""A local program as backend (e.g. `claude -p`): no shell, empty temp cwd,
stdout capped at `max_response_bytes`, killed at `timeout_s`."""

import os
import selectors
import shutil
import signal
import subprocess
import tempfile
import threading
import time

from ..prompt import DecodeError, decode_command_output, instructions, stdin_text
from . import BackendError, BackendUnavailable, Task

_STDERR_TAIL = 2000


class CommandBackend:
    """Runs the configured argv once per task; argv comes only from the config file."""

    def __init__(self, config, timeout: float, cap: int):
        """Holds the `[command]` section and the call limits."""
        self.config, self.timeout, self.cap = config, timeout, cap

    def call(self, task: Task) -> dict:
        """Run the program once with the task on stdin; raises BackendUnavailable if it is not on PATH."""
        program = shutil.which(self.config.argv[0])
        if program is None:
            raise BackendUnavailable(f"command not found: {self.config.argv[0]}")
        text = stdin_text(self.config.stdin, instructions(task.instructions, task.schema), task.payload)
        stdout = run_capped([program, *self.config.argv[1:]], text.encode(), self.timeout, self.cap)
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


def run_capped(argv: list[str], stdin: bytes, timeout: float, cap: int) -> bytes:
    """Run `argv` in a fresh empty directory (removed afterwards) and return its stdout.

    The whole process group is killed when stdout passes `cap` bytes or
    `timeout` seconds elapse; both raise BackendError, as does a non-zero exit.
    """
    with tempfile.TemporaryDirectory(prefix="tililix-i18n-cmd-") as cwd:
        process = subprocess.Popen(
            argv, cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True,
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
