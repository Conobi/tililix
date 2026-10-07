"""The /proc figures the kit reports: run-queue delay, nice, peak RSS, pane processes."""

import os
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class SchedStat:
    """A /proc/<pid>/task/<tid>/schedstat sample: time on CPU, time runnable but waiting, timeslices."""

    run_ns: int
    wait_ns: int
    slices: int


@dataclass(frozen=True)
class RunQueue:
    """Run-queue delay of one thread over a window."""

    wait_ms: float
    slices: int
    mean_us: float


def parse_schedstat(text):
    """Parses a schedstat line (works on CFS, EEVDF and PDS)."""
    run_ns, wait_ns, slices = (int(field) for field in text.split())
    return SchedStat(run_ns, wait_ns, slices)


def read_schedstat(pid, tid=None):
    """Samples thread `tid` of `pid` (default: the main thread, tid == pid)."""
    return parse_schedstat(Path(f"/proc/{pid}/task/{tid or pid}/schedstat").read_text())


def run_queue(before, after):
    """Delay accumulated between two samples of the same thread."""
    wait_ns = after.wait_ns - before.wait_ns
    slices = after.slices - before.slices
    return RunQueue(wait_ns / 1e6, slices, wait_ns / 1e3 / slices if slices else 0.0)


def parse_stat(text):
    """(comm, nice) from /proc/<pid>/stat; comm may contain spaces and parentheses."""
    comm = text[text.index("(") + 1:text.rindex(")")]
    rest = text[text.rindex(")") + 2:].split()
    return comm, int(rest[16])


def parse_vm_hwm_kib(status):
    """Peak resident set size (VmHWM, KiB) from /proc/<pid>/status."""
    for line in status.splitlines():
        if line.startswith("VmHWM:"):
            return int(line.split()[1])
    raise ValueError("no VmHWM line")


def read_vm_hwm_kib(pid):
    """Peak resident set size of `pid` in KiB."""
    return parse_vm_hwm_kib(Path(f"/proc/{pid}/status").read_text())


def pane_of(environ):
    """The TILILIX_PANE number in a raw /proc/<pid>/environ block, or None."""
    for entry in environ.split(b"\0"):
        if entry.startswith(b"TILILIX_PANE="):
            return int(entry.split(b"=", 1)[1])
    return None


def children_of(pid):
    """Direct children of every thread of `pid`; empty once it has exited."""
    try:
        tids = os.listdir(f"/proc/{pid}/task")
    except FileNotFoundError:
        return []
    kids = []
    for tid in tids:
        try:
            kids.extend(int(c) for c in Path(f"/proc/{pid}/task/{tid}/children").read_text().split())
        except (FileNotFoundError, ProcessLookupError):
            continue
    return kids


def descendants(pid, children=children_of):
    """Every descendant of `pid`, breadth first."""
    found, todo = [], [pid]
    while todo:
        for child in children(todo.pop(0)):
            found.append(child)
            todo.append(child)
    return found
