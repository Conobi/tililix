"""Adversary for the bench: floods BEL, OSC 2 titles and OSC 9 notifications.

Every frame rings, sets a new title and sends a notification; every
BIG_EVERY-th notification has a BIG_BODY-byte body (libghostty's OSC parser
accepts up to 8 MiB when given an allocator, so only the terminal's own caps
bound what it keeps).
Bodies are printable ASCII and never start with a digit (no ConEmu progress
report). Runs until killed.
"""

import os
import sys

BIG_BODY = 4 * 1024 * 1024
BIG_EVERY = 64
SMALL_BODY = 64


def frame(i):
    """Frame `i`: BEL, OSC 2 title, OSC 9 notification, each ended by BEL."""
    size = BIG_BODY if i % BIG_EVERY == 0 else SMALL_BODY
    body = (b"note %d " % i).ljust(size, b"x")[:size]
    return b"\x07" + b"\x1b]2;title %d\x07" % i + b"\x1b]9;" + body + b"\x07"


def write_all(fd, data):
    """Writes every byte of `data`, so no sequence is ever cut in two."""
    view = memoryview(data)
    while view:
        view = view[os.write(fd, view):]


def main():
    """Frames forever."""
    out = sys.stdout.fileno()
    i = 0
    while True:
        write_all(out, frame(i))
        i += 1


if __name__ == "__main__":
    main()
