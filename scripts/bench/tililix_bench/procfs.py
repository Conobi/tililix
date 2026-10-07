"""The /proc figures the kit reports: run-queue delay, nice, RSS and PSS, per-thread schedstat, pane processes."""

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


def parse_status_kib(status, field):
    """A `<field>: <n> kB` value (KiB) from /proc/<pid>/status."""
    for line in status.splitlines():
        if line.startswith(f"{field}:"):
            return int(line.split()[1])
    raise ValueError(f"no {field} line")


def parse_vm_hwm_kib(status):
    """Peak resident set size (VmHWM, KiB) from /proc/<pid>/status."""
    return parse_status_kib(status, "VmHWM")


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


def read_vm_rss_kib(pid):
    """Current resident set size of `pid` in KiB."""
    return parse_status_kib(Path(f"/proc/{pid}/status").read_text(), "VmRSS")


def parse_pss_kib(text):
    """Proportional set size (KiB) from /proc/<pid>/smaps_rollup: shared pages count once per sharer's share."""
    for line in text.splitlines():
        if line.startswith("Pss:"):
            return int(line.split()[1])
    raise ValueError("no Pss line")


def read_pss_kib(pid):
    """PSS of `pid` in KiB."""
    return parse_pss_kib(Path(f"/proc/{pid}/smaps_rollup").read_text())


def thread_samples(pid, proc=Path("/proc")):
    """{tid: (comm, SchedStat)} for every thread of `pid`; a thread that exits while being read is left out."""
    task = proc / str(pid) / "task"
    samples = {}
    for entry in os.listdir(task):
        try:
            comm = (task / entry / "comm").read_text().rstrip("\n")
            stat = parse_schedstat((task / entry / "schedstat").read_text())
        except (FileNotFoundError, ProcessLookupError):
            continue
        samples[int(entry)] = (comm, stat)
    return samples
