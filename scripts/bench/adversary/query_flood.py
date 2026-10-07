"""Adversary for the bench: floods terminal queries and never reads the replies.

DA1, DA2 and XTVERSION are asked as fast as the terminal takes them. The TTY
is put in raw mode first, so the line discipline neither echoes the replies
back nor waits for a newline: they pile up in the PTY, then in whatever the
terminal queues for it, like a hung full-screen program. Runs until killed.
"""

import os
import sys
import tty

QUERIES = b"\x1b[c\x1b[>c\x1b[>0q"
CHUNK = 64 * 1024


def write_all(fd, data):
    """Writes every byte of `data`, so no query is ever cut in two."""
    view = memoryview(data)
    while view:
        view = view[os.write(fd, view):]


def main():
    """Raw mode, then queries forever."""
    tty.setraw(sys.stdin.fileno())
    data = QUERIES * (CHUNK // len(QUERIES))
    out = sys.stdout.fileno()
    while True:
        write_all(out, data)


if __name__ == "__main__":
    main()
