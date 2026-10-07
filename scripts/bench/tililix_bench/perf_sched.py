"""Optional scheduler figures from perf: `perf sched` delays and `perf trace -s` poll counts; both need tracepoint access."""

import re
import signal
import subprocess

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


# A thread's header in `perf trace -s`: "comm (tid), N events, P%".
_TRACE_THREAD = re.compile(r"^\s*(.+?) \((\d+)\), \d+ events, [\d.]+%\s*$")
# A syscall row: name, then calls.
_TRACE_ROW = re.compile(r"^\s+([a-z_0-9]+)\s+(\d+)\s+\d+\s")
# Each call is one return to the main loop (GLib) or the parse loop.
POLLS = {"poll", "ppoll", "epoll_wait", "epoll_pwait", "epoll_pwait2"}


def trace_polls(summary):
    """Poll-family calls per thread id in a `perf trace -s` summary."""
    polls, tid = {}, None
    for line in summary.splitlines():
        head = _TRACE_THREAD.match(line)
        if head:
            tid = int(head.group(2))
            polls.setdefault(tid, 0)
            continue
        row = _TRACE_ROW.match(line)
        if row and tid is not None and row.group(1) in POLLS:
            polls[tid] += int(row.group(2))
    return polls


def start_trace(pid, out_path):
    """Starts `perf trace -s` on every thread of `pid`; the summary goes to `out_path` when it stops."""
    return subprocess.Popen(
        ["perf", "trace", "-s", "-p", str(pid), "-o", str(out_path)],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )


def stop_trace(proc):
    """SIGINT, on which perf writes its summary; False when it did not stop within 30 s."""
    proc.send_signal(signal.SIGINT)
    try:
        proc.wait(timeout=30)
        return True
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()
        return False
