"""Optional scheduling delay from `perf sched`, which needs access to sched tracepoints."""

import re

# time, [cpu], task name ending in [tid] or [tid/pid], wait time, sch delay, run time (ms).
_ROW = re.compile(
    r"^\s*\d+\.\d+\s+\[\d+\]\s+.*?\[(\d+)(?:/\d+)?\]\s+(\d+\.\d+)\s+(\d+\.\d+)\s+(\d+\.\d+)\s*$"
)


def availability(perf_path, paranoid, euid):
    """None when `perf sched record` may run, else why it cannot."""
    if perf_path is None:
        return "perf not found (install: sudo pacman -S perf)"
    if euid != 0 and paranoid > -1:
        return (
            f"kernel.perf_event_paranoid={paranoid} "
            "(needs -1 or root: sudo sysctl kernel.perf_event_paranoid=-1)"
        )
    return None


def sch_delays_ms(timehist, tid):
    """The `sch delay` column (ms) of every `perf sched timehist` row of thread `tid`."""
    delays = []
    for line in timehist.splitlines():
        row = _ROW.match(line)
        if row and int(row.group(1)) == tid:
            delays.append(float(row.group(3)))
    return delays
