"""Ctrl+C timed at the child side of the PTY, for builds that write no bench log.

Pane 1 runs probe/tty_probe.py, which logs every byte it reads with the
injector's clock. Each injected Ctrl+C is matched, in order, with the
probe's n-th 0x03; the latency includes the kernel's tty hop and the
probe's wake-up, so it bounds the terminal's own key → PTY write from above.
"""

import sys
import time
from dataclasses import dataclass
from pathlib import Path

from . import events, procfs, report, scenarios, stats
from .events import LogError, open_owned
from .injector import Injector
from .matching import InvalidRun

PROBE = Path(__file__).resolve().parents[1] / "probe" / "tty_probe.py"
CTRL_C = 0x03
READY_TIMEOUT_S = 10.0
READY_POLL_S = 0.05


@dataclass(frozen=True)
class ProbeLog:
    """A parsed probe log: when raw mode was on (`ready`, µs, None before) and
    every byte read, in order, as (read time µs, byte)."""

    ready: int | None
    reads: list


def probe_argv(log_path):
    """Pane 1's program; `-I` keeps the kit's directory and PYTHON* variables out of its imports."""
    return [sys.executable, "-I", str(PROBE), str(log_path)]


def _fields(line, lineno):
    """(first word, {name: raw value}) of a `kind name=value …` line."""
    kind, *pairs = line.split(" ")
    try:
        return kind, dict(pair.split("=", 1) for pair in pairs)
    except ValueError:
        raise LogError(f"probe log line {lineno}: malformed {line!r}") from None


def _int(fields, name, lineno):
    """Integer field `name`; LogError when missing or not a number."""
    try:
        return int(fields[name])
    except (KeyError, ValueError):
        raise LogError(f"probe log line {lineno}: bad or missing {name}") from None


def parse_probe_log(text):
    """Parses complete lines of a probe log; LogError when it is not one."""
    lines = text.splitlines()
    if not lines:
        raise LogError("empty probe log")
    kind, head = _fields(lines[0], 1)
    if kind != "probe" or head.get("v") != "1" or head.get("clock") != "monotonic-us":
        raise LogError("missing 'probe v=1 … clock=monotonic-us' header")
    ready, reads = None, []
    for lineno, line in enumerate(lines[1:], start=2):
        kind, fields = _fields(line, lineno)
        if kind == "ready":
            ready = _int(fields, "t", lineno)
        elif kind == "read":
            t = _int(fields, "t", lineno)
            try:
                data = bytes.fromhex(fields.get("bytes", ""))
            except ValueError:
                raise LogError(f"probe log line {lineno}: bad bytes") from None
            reads += [(t, byte) for byte in data]
        else:
            raise LogError(f"probe log line {lineno}: unknown line {kind!r}")
    return ProbeLog(ready, reads)


def read_probe_log(path):
    """The log's complete lines, parsed; None while nothing complete is there.
    Refuses (LogError) a log that is not this user's regular file."""
    try:
        with open_owned(path) as f:
            text = f.read().decode("utf-8", errors="replace")
    except FileNotFoundError:
        return None
    complete = text[: text.rfind("\n") + 1]
    return parse_probe_log(complete) if complete else None


def wait_ready(path, timeout_s=READY_TIMEOUT_S, clock=time.monotonic, sleep=time.sleep):
    """The probe's log once it reports raw mode; InvalidRun after `timeout_s`."""
    deadline = clock() + timeout_s
    while True:
        log = read_probe_log(path)
        if log is not None and log.ready is not None:
            return log
        if clock() >= deadline:
            raise InvalidRun(f"the probe did not start within {timeout_s:g} s")
        sleep(READY_POLL_S)


def probe_latencies(injections, log):
    """µs from each injected Ctrl+C to the probe's read of its 0x03, matched in order.

    InvalidRun when a letter or a Ctrl+C never reached the probe (lost focus,
    wrong pane) or a read precedes its injection (the clocks differ).
    """
    letters = sum(1 for i in injections if i.kind == "key")
    read_letters = sum(1 for _, byte in log.reads if 0x61 <= byte <= 0x7A)
    if read_letters != letters:
        raise InvalidRun(f"the probe read {read_letters} letters, {letters} were injected")
    sent = [i for i in injections if i.kind == "ctrl-c"]
    got = [t for t, byte in log.reads if byte == CTRL_C]
    if len(got) != len(sent):
        raise InvalidRun(f"the probe read {len(got)} Ctrl+C, {len(sent)} were injected")
    latencies = []
    for injection, t in zip(sent, got):
        if t < injection.t:
            raise InvalidRun(
                f"probe read at {t} precedes injection seq {injection.seq} at {injection.t}: clocks differ"
            )
        latencies.append(t - injection.t)
    return latencies


LOAD_PANE = 2
PROBE_GROUPS = 120
PROBE_PER_GROUP = 4


def _probe_once(ctx, run_dir, tag):
    """One instance: the probe in pane 1, stress-ng on every CPU in pane 2.
    Returns (Ctrl+C → child read samples in µs, notes)."""
    log_path, inject_log = run_dir / "probe.log", run_dir / "inject.log"
    log_path.unlink(missing_ok=True)
    inject_log.unlink(missing_ok=True)
    with scenarios.Instance(ctx, run_dir, tag, first_argv=probe_argv(log_path)) as inst:
        pid = inst.proc.pid
        scenarios.wait_for_instance(ctx, inst.app_id, inst.proc)
        wait_ready(log_path)
        try:
            scenarios.split_pane(
                ctx, inst.app_id, "right", scenarios.FIRST_PANE, LOAD_PANE,
                scenarios.pane_argv(ctx.rc, "hog", ctx.cpus),
            )
            scenarios.focus_first_pane(ctx, inst.app_id, inst.proc)
            time.sleep(scenarios.WARMUP_S)
            with Injector(inject_log) as injector:
                scenarios.play(injector, scenarios.typing_actions(PROBE_GROUPS, PROBE_PER_GROUP))
            time.sleep(scenarios.SETTLE_S)
            log = read_probe_log(log_path)
            peak_mib = procfs.read_vm_hwm_kib(pid) // 1024
        finally:
            scenarios.kill_load(pid, LOAD_PANE)
    inst.app_log()
    if log is None:
        raise InvalidRun("the probe wrote no log")
    samples = probe_latencies(events.parse_injections(inject_log.read_text()), log)
    return samples, [f"peak RSS: {peak_mib} MiB"]


def run_hog_probe(ctx, out_dir, runs, profile):
    """Ctrl+C with a CPU hog, timed at the child side of the PTY; works on any build."""
    per_run, notes, valid = [], [], 0
    for index in range(1, runs + 1):
        try:
            samples, run_notes = _probe_once(ctx, out_dir / f"run{index}", f"{index}p")
        except (InvalidRun, LogError) as e:
            notes.append(f"run {index} invalid: {e}")
            continue
        per_run.append(samples)
        notes += [f"run {index}: {n}" for n in run_notes]
        valid += 1
    notes.append("Ctrl+C → child read: injector send → the probe's read of 0x03 (adds the tty hop and the probe's wake-up)")
    summaries = {"ctrl_c_to_child": stats.across_runs(per_run)}
    out_dir.mkdir(parents=True, exist_ok=True)
    report.write_summary(out_dir / "summary.json", report.latency_figures(summaries))
    return report.render("hog-probe", profile, valid, runs, summaries, notes)
