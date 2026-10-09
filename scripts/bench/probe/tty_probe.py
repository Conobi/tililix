#!/usr/bin/env python3
"""Child-side probe for the Tililix bench: a pane's program that timestamps
every byte the terminal writes to its PTY.

The terminal is put in raw mode, so Ctrl+C arrives as the byte 0x03 instead
of SIGINT. Each read() is logged with CLOCK_MONOTONIC µs, the injector's
clock, so `read t − injection t` is the key's trip to the child: an upper
bound of the terminal's key → PTY write, since it adds the kernel's tty hop
and this process's wake-up. Letters are echoed back, and Ctrl+C as "^C" and
a new line, so the terminal repaints as it does for a shell.

Usage: tty_probe.py LOG. LOG must not exist: it is created 0600 with
O_EXCL | O_NOFOLLOW, so nothing planted at that path is followed or reused.
Exit status 2 when LOG cannot be created.
"""

import os
import sys
import time
import tty

CTRL_C = 0x03


def now_us():
    """CLOCK_MONOTONIC in µs, the clock the injector stamps keys with."""
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1000


def open_log(path):
    """A new line-buffered log at `path`; OSError when anything is already there."""
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    return os.fdopen(fd, "w", buffering=1)


def echo_for(data):
    """What a shell would echo for `data`: letters as typed, Ctrl+C as ^C and a new line (raw mode: CR LF)."""
    out = bytearray()
    for byte in data:
        if byte == CTRL_C:
            out += b"^C\r\n"
        elif 0x61 <= byte <= 0x7A:
            out.append(byte)
    return bytes(out)


def main(argv):
    """Logs reads until the terminal hangs up."""
    if len(argv) != 2:
        print("usage: tty_probe.py LOG", file=sys.stderr)
        return 2
    try:
        log = open_log(argv[1])
    except OSError as e:
        print(f"tty_probe: {e}", file=sys.stderr)
        return 2
    stdin, stdout = sys.stdin.fileno(), sys.stdout.fileno()
    tty.setraw(stdin)
    log.write(f"probe v=1 pid={os.getpid()} clock=monotonic-us\n")
    log.write(f"ready t={now_us()}\n")
    while True:
        try:
            data = os.read(stdin, 4096)
        except OSError:
            return 0
        t = now_us()
        if not data:
            return 0
        log.write(f"read t={t} bytes={data.hex()}\n")
        os.write(stdout, echo_for(data))


if __name__ == "__main__":
    sys.exit(main(sys.argv))
