"""The harness's own guarantees, which other scenarios rely on."""

import os

from helpers.actions import KEYBINDS
from helpers.app import PANE_SHELL


def _pane_shells(pid):
    """Pids of `pid`'s live children that lead a session: the panes' shells.

    Each pane's child calls `setsid` before `execve`; nothing else the app
    forks does. The shell of a pane closed a moment ago may still be
    exiting (gone, or a zombie whose `exe` no longer reads), so it is skipped.
    """
    children = []
    for task in os.listdir(f"/proc/{pid}/task"):
        with open(f"/proc/{pid}/task/{task}/children") as f:
            children += [int(c) for c in f.read().split()]
    shells = []
    for child in children:
        try:
            with open(f"/proc/{child}/stat") as f:
                # Fields after the parenthesised command name: state, ppid, pgrp, session.
                fields = f.read().rsplit(")", 1)[1].split()
        except FileNotFoundError:
            continue
        if fields[0] != "Z" and int(fields[3]) == child:
            shells.append(child)
    return shells


def _environ(pid):
    """The environment `pid` started with, as a dict."""
    with open(f"/proc/{pid}/environ", "rb") as f:
        entries = f.read().split(b"\0")
    return dict(e.decode(errors="replace").split("=", 1) for e in entries if b"=" in e)


def test_panes_run_a_shell_without_startup_files(app, atspi):
    app.send_keys(KEYBINDS["pane.split-right"])
    atspi.wait_for(lambda: len(_pane_shells(app.process.pid)) >= 2, msg="two pane shells")

    checked = 0
    for shell in _pane_shells(app.process.pid):
        try:
            exe = os.readlink(f"/proc/{shell}/exe")
            environ = _environ(shell)
        except FileNotFoundError:
            continue  # a closed pane's shell, exiting since it was listed
        assert os.path.realpath(exe) == os.path.realpath(PANE_SHELL)
        assert environ.get("SHELL") == PANE_SHELL
        assert "ENV" not in environ, "an interactive sh would source $ENV"
        checked += 1
    assert checked >= 2, "both panes of the split were checked"
