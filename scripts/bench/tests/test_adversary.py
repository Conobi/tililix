import array
import fcntl
import os
import pathlib
import pty
import select
import subprocess
import sys
import termios
import time

ADVERSARY = pathlib.Path(__file__).resolve().parents[1] / "adversary"


def read_at_least(fd, n, timeout=10.0):
    """Reads until `n` bytes have arrived, or fails after `timeout`."""
    buf = b""
    deadline = time.monotonic() + timeout
    while len(buf) < n:
        left = deadline - time.monotonic()
        assert left > 0, f"only {len(buf)} of {n} bytes arrived"
        ready, _, _ = select.select([fd], [], [], left)
        if ready:
            buf += os.read(fd, 65536)
    return buf


def start(program):
    """Runs an adversary on a fresh PTY; returns (process, master, slave)."""
    master, slave = pty.openpty()
    proc = subprocess.Popen(
        [sys.executable, str(ADVERSARY / program)],
        stdin=slave, stdout=slave, stderr=subprocess.DEVNULL, start_new_session=True,
    )
    return proc, master, slave


def stop(proc, master, slave):
    proc.kill()
    proc.wait(timeout=10)
    os.close(master)
    os.close(slave)


def unread_input(slave):
    """Bytes waiting in the slave's input queue."""
    count = array.array("i", [0])
    fcntl.ioctl(slave, termios.TIOCINQ, count)
    return count[0]


def test_the_query_flood_asks_without_reading_and_without_echo():
    proc, master, slave = start("query_flood.py")
    try:
        first = read_at_least(master, 4096)
        assert b"\x1b[c" in first and b"\x1b[>c" in first and b"\x1b[>0q" in first
        lflag = termios.tcgetattr(master)[3]
        assert not lflag & termios.ECHO and not lflag & termios.ICANON
        os.write(master, b"\x1b[?62;22c" * 10)
        read_at_least(master, 256 * 1024)
        assert unread_input(slave) == 90
    finally:
        stop(proc, master, slave)


sys.path.insert(0, str(ADVERSARY))
import osc_flood  # noqa: E402


def test_every_frame_rings_titles_and_notifies():
    small = osc_flood.frame(1)
    assert small.startswith(b"\x07\x1b]2;title 1\x07\x1b]9;")
    assert small.endswith(b"\x07") and small.count(b"\x07") == 3
    assert len(small) < 200


def test_every_64th_frame_carries_a_multi_mib_notification_body():
    big = osc_flood.frame(64)
    body = big[big.index(b"\x1b]9;") + 4:-1]
    assert len(body) == 4 * 1024 * 1024
    assert b"\x1b" not in body and b"\x07" not in body
    assert len(osc_flood.frame(0)) > 4 * 1024 * 1024


def test_the_osc_flood_runs_on_a_pty():
    proc, master, slave = start("osc_flood.py")
    try:
        assert b"\x1b]2;title 1\x07" in read_at_least(master, 4 * 1024 * 1024 + 4096)
    finally:
        stop(proc, master, slave)
