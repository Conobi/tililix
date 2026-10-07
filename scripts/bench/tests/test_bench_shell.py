import os
import pathlib
import pty
import select
import signal
import time

RC = pathlib.Path(__file__).resolve().parents[1] / "bench.bashrc"
MARKER = b"TILILIX_BENCH_MARKER"


def spawn(*load):
    argv = ["bash", "--noprofile", "--rcfile", str(RC), "-i"]
    if load:
        argv += ["-s", "--", *load]
    pid, fd = pty.fork()
    if pid == 0:
        env = {
            "PATH": os.environ["PATH"],
            "HOME": os.environ.get("HOME", "/"),
            "TERM": "xterm-256color",
            "PROMPT_COMMAND": "printf leak",
        }
        os.execvpe("bash", argv, env)
    return pid, fd


def read_until(fd, needle, timeout=10.0):
    """Reads until `needle` shows up in the last 64 KiB of output, or fails after `timeout`."""
    buf = b""
    deadline = time.monotonic() + timeout
    while needle not in buf:
        left = deadline - time.monotonic()
        assert left > 0, f"{needle!r} not seen; output ends with {buf[-200:]!r}"
        ready, _, _ = select.select([fd], [], [], left)
        if ready:
            buf = (buf + os.read(fd, 65536))[-65536:]
    return buf


def stop(pid, fd):
    os.close(fd)
    try:
        os.killpg(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    os.waitpid(pid, 0)


def test_the_prompt_carries_the_marker_and_ignores_prompt_command():
    pid, fd = spawn()
    try:
        out = read_until(fd, MARKER)
        assert b"leak" not in out
    finally:
        stop(pid, fd)


def test_the_load_runs_before_the_first_prompt():
    pid, fd = spawn("echo", "ran-load")
    try:
        out = read_until(fd, MARKER)
        assert b"ran-load" in out
        assert out.index(b"ran-load") < out.index(MARKER)
    finally:
        stop(pid, fd)


def test_ctrl_c_stops_a_flood_and_returns_to_the_marker_prompt():
    pid, fd = spawn("yes")
    try:
        read_until(fd, b"y\r\ny\r\ny")
        os.write(fd, b"\x03")
        read_until(fd, MARKER)
    finally:
        stop(pid, fd)


def test_typed_letters_echo_without_bracketed_paste():
    pid, fd = spawn()
    try:
        out = read_until(fd, MARKER)
        os.write(fd, b"abc")
        out += read_until(fd, b"abc")
        assert b"\x1b[?2004h" not in out
    finally:
        stop(pid, fd)
