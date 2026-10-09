import os
import pty
import select
import subprocess
import sys
import time
from pathlib import Path

import pytest

from tililix_bench.events import Injection, LogError
from tililix_bench.matching import InvalidRun
from tililix_bench.probe import (
    PROBE,
    parse_probe_log,
    probe_argv,
    probe_latencies,
    read_probe_log,
    wait_ready,
)

HEAD = "probe v=1 pid=7 clock=monotonic-us\n"


def now_us():
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1000


def read_until(fd, needle, timeout=10.0):
    """Reads `fd` until `needle` shows up, or fails after `timeout`."""
    buf = b""
    deadline = time.monotonic() + timeout
    while needle not in buf:
        left = deadline - time.monotonic()
        assert left > 0, f"{needle!r} not seen; got {buf[-200:]!r}"
        ready, _, _ = select.select([fd], [], [], left)
        if ready:
            buf += os.read(fd, 4096)
    return buf


def test_probe_argv_runs_the_probe_isolated():
    assert PROBE.is_file()
    assert probe_argv(Path("/r/probe.log")) == [sys.executable, "-I", str(PROBE), "/r/probe.log"]


def test_the_probe_logs_each_byte_and_echoes_like_a_shell(tmp_path):
    log = tmp_path / "probe.log"
    before = now_us()
    master, slave = pty.openpty()
    proc = subprocess.Popen(probe_argv(log), stdin=slave, stdout=slave, stderr=subprocess.PIPE, start_new_session=True)
    os.close(slave)
    try:
        ready = wait_ready(log)
        os.write(master, b"ab\x03")
        assert b"ab^C\r\n" in read_until(master, b"^C\r\n")
        assert proc.poll() is None  # Ctrl+C arrived as a byte, not as SIGINT
        parsed = read_probe_log(log)
        assert [byte for _, byte in parsed.reads] == [0x61, 0x62, 0x03]
        assert all(t >= ready.ready >= before for t, _ in parsed.reads)
    finally:
        proc.kill()
        proc.wait(timeout=10)
        os.close(master)


@pytest.mark.parametrize("planted", ["file", "symlink"])
def test_the_probe_refuses_a_log_path_that_exists(tmp_path, planted):
    log, target = tmp_path / "probe.log", tmp_path / "target"
    if planted == "file":
        log.write_text("theirs\n")
    else:
        log.symlink_to(target)
    done = subprocess.run(probe_argv(log), stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=10)
    assert done.returncode == 2
    assert "tty_probe:" in done.stderr
    assert not target.exists()
    if planted == "file":
        assert log.read_text() == "theirs\n"


def test_a_probe_log_lists_every_byte_with_its_read_time():
    log = parse_probe_log(HEAD + "ready t=5\nread t=10 bytes=6103\nread t=12 bytes=03\n")
    assert log.ready == 5
    assert log.reads == [(10, 0x61), (10, 0x03), (12, 0x03)]


@pytest.mark.parametrize("text, message", [
    ("", "empty probe log"),
    ("bench v=1 pid=7 clock=monotonic-us\n", "header"),
    (HEAD + "read t=x bytes=03\n", "line 2"),
    (HEAD + "read t=1 bytes=zz\n", "line 2"),
    (HEAD + "oops\n", "unknown line"),
])
def test_a_malformed_probe_log_is_refused(text, message):
    with pytest.raises(LogError, match=message):
        parse_probe_log(text)


def test_reading_ignores_a_partial_last_line(tmp_path):
    path = tmp_path / "probe.log"
    path.write_text(HEAD + "ready t=5\nread t=9 by")
    assert read_probe_log(path).reads == []
    path.write_text("probe v=1 pi")
    assert read_probe_log(path) is None


def test_reading_a_missing_log_is_none(tmp_path):
    assert read_probe_log(tmp_path / "none.log") is None


def test_reading_refuses_a_symlinked_log(tmp_path):
    (tmp_path / "real").write_text(HEAD)
    (tmp_path / "probe.log").symlink_to(tmp_path / "real")
    with pytest.raises(LogError, match="symlink"):
        read_probe_log(tmp_path / "probe.log")


def test_waiting_for_a_probe_that_never_starts_is_bounded(tmp_path):
    now = [0.0]

    def sleep(s):
        now[0] += s

    with pytest.raises(InvalidRun, match="did not start within 10 s"):
        wait_ready(tmp_path / "probe.log", clock=lambda: now[0], sleep=sleep)


def inj(t, seq, kind, char=""):
    return Injection(t, seq, kind, char)


def test_each_ctrl_c_is_matched_in_order_with_the_probe_s_0x03():
    log = parse_probe_log(HEAD + "ready t=1\nread t=110 bytes=61\nread t=250 bytes=03\nread t=420 bytes=03\n")
    sent = [inj(100, 1, "key", "a"), inj(200, 2, "ctrl-c"), inj(400, 3, "ctrl-c")]
    assert probe_latencies(sent, log) == [50, 20]


def test_a_lost_ctrl_c_invalidates_the_run():
    log = parse_probe_log(HEAD + "ready t=1\nread t=250 bytes=03\n")
    with pytest.raises(InvalidRun, match=r"read 1 Ctrl\+C, 2 were injected"):
        probe_latencies([inj(200, 1, "ctrl-c"), inj(400, 2, "ctrl-c")], log)


def test_a_lost_letter_invalidates_the_run():
    log = parse_probe_log(HEAD + "ready t=1\nread t=250 bytes=03\n")
    with pytest.raises(InvalidRun, match="read 0 letters, 1 were injected"):
        probe_latencies([inj(100, 1, "key", "a"), inj(200, 2, "ctrl-c")], log)


def test_a_read_before_its_injection_means_the_clocks_differ():
    log = parse_probe_log(HEAD + "ready t=1\nread t=150 bytes=03\n")
    with pytest.raises(InvalidRun, match="clocks differ"):
        probe_latencies([inj(200, 1, "ctrl-c")], log)


def test_hog_probe_is_a_runner():
    from tililix_bench import probe, resources

    assert resources.RUNNERS["hog-probe"] is probe.run_hog_probe
