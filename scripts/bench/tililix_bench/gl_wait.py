"""GL wait bench: is the GTK main thread blocked in GL/GSK waits enough to justify a render thread?

Run only by scripts/bench/gl-wait.sh. Per GSK configuration, it starts a bench build of Tililix on
the current display with a copy of the user's Tililix config, floods four panes, loads every
CPU with stress-ng and, over a fixed window, samples the main thread from /proc while the
build logs one `paint` line per frame-clock paint phase.

Blocked time is wall minus thread CPU minus run-queue delay, i.e. time the main thread slept.
Each paint phase splits into our `Presenter::frame` calls ("ours"), the rest of the panes'
draws (snapshot refresh under the terminal lock, "lock") and everything else in the phase:
GTK's snapshot of the other widgets and `gsk_renderer_render` ("GSK").

It also reports the terminal-lock rows: exact draw-lock waits and skips over the measured
window, from two `paint` lines (each carries the cumulative figures); the p99 bucket and the
share of waits ≥ 1 ms from the cumulative `lockhist site=draw` line; blocking draws and the
longest run of skips from the `drawlock` lines; parse-thread boosts; and any `pacing`/`pacer`
lines as written.
"""

import argparse
import bisect
import collections
import datetime
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
from dataclasses import dataclass
from pathlib import Path

from . import events, procfs, scenarios, stats

KIT = Path(__file__).resolve().parents[1]
ROOT = KIT.parents[1]

GATE_P95_MS = 2.0
GATE_WALL_PCT = 10.0
# Terminal-lock targets under flood + hog. Bucket k of a lock histogram holds [2^(k-1), 2^k) µs.
GATE_LOCK_MS_PER_S = 10.0
GATE_LOCK_P99_US = 1024
GATE_SLOW_WAITS_PCT = 1.0
GATE_SKIPPED_PCT = 5.0
GATE_CONSECUTIVE_SKIPS = 1
FIRST_SLOW_BUCKET = 11  # every wait in it or above is ≥ 1024 µs
FIRST_MIXED_BUCKET = 10  # [512, 1024) µs straddles 1 ms
PANES = 4
WARMUP_S = 3.0
HOG_RAMP_S = 1.0
SAMPLE_PERIOD_S = 0.001
# Varied glyphs, wide enough to wrap on a half-screen pane.
FLOOD_LINE = "The quick brown fox jumps over the lazy dog 0123456789 ~!@#$%^&*()_+{}|:<>? " * 2
CONFIGS = (("default", None), ("ngl", "ngl"))
RENDERER_RE = re.compile(r"GSK renderer (\S+) on GTK (\S+): pane frames present through (\w+)")
SYSCALLS = {
    "0": "read", "1": "write", "7": "poll", "16": "ioctl", "23": "select", "24": "sched_yield",
    "202": "futex", "230": "clock_nanosleep", "232": "epoll_wait", "271": "ppoll", "281": "epoll_pwait",
    "441": "epoll_pwait2", "449": "futex_waitv", "running": "running",
}


def now_us():
    """CLOCK_MONOTONIC in µs, the clock of the app's `paint` stamps."""
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1000


class ProcFile:
    """A /proc file re-read with pread; None once it is gone or unreadable."""

    def __init__(self, path):
        try:
            self._fd = os.open(path, os.O_RDONLY | os.O_CLOEXEC)
        except OSError:
            self._fd = None

    def read(self):
        if self._fd is None:
            return None
        try:
            return os.pread(self._fd, 512, 0).decode(errors="replace")
        except OSError:
            return None

    def close(self):
        if self._fd is not None:
            os.close(self._fd)
            self._fd = None


class Sampler(threading.Thread):
    """Samples the main thread's state, wchan and current syscall every SAMPLE_PERIOD_S.

    /proc/<pid>/task/<tid>/syscall needs ptrace access, which Yama scope 1 grants to the
    parent; it reads "?" when refused.
    """

    def __init__(self, pid):
        super().__init__(daemon=True)
        base = f"/proc/{pid}/task/{pid}"
        self._stat, self._wchan, self._syscall = (ProcFile(f"{base}/{n}") for n in ("stat", "wchan", "syscall"))
        self._halt = threading.Event()
        self.samples = []

    def run(self):
        while not self._halt.is_set():
            t = now_us()
            stat = self._stat.read()
            if stat is None:
                break
            state = stat.rsplit(")", 1)[1].split()[0]
            wchan = (self._wchan.read() or "").strip() or "-"
            raw = (self._syscall.read() or "?").split()
            syscall = SYSCALLS.get(raw[0], raw[0]) if raw else "?"
            self.samples.append((t, state, wchan, syscall))
            self._halt.wait(SAMPLE_PERIOD_S)

    def finish(self):
        self._halt.set()
        self.join(timeout=5)
        for f in (self._stat, self._wchan, self._syscall):
            f.close()


def blocked_us(paint, prefix=""):
    """Sleep inside a span of a `paint` line: wall − CPU − run-queue delay, never negative."""
    return max(0, paint[prefix + "wall"] - paint[prefix + "cpu"] - paint[prefix + "rq"])


def split_paint(paint):
    """(whole phase, ours, lock, GSK) blocked µs of one paint phase."""
    phase, draw, ours = blocked_us(paint), blocked_us(paint, "draw_"), blocked_us(paint, "ours_")
    return phase, ours, max(0, draw - ours), max(0, phase - draw)


def analyse(paints, window_us):
    """Per-frame and whole-window figures of the paint phases in a window of `window_us` µs."""
    if not paints:
        return {"frames": 0}
    parts = [split_paint(p) for p in paints]
    phase, ours, lock, gsk = (list(col) for col in zip(*parts))
    pct = lambda values: 100.0 * sum(values) / window_us
    p95_ms = stats.percentile(phase, 95) / 1000
    wall_pct = pct(phase)
    return {
        "frames": len(paints),
        "frames_per_s": len(paints) / (window_us / 1e6),
        "pane_renders_per_s": sum(p["renders"] for p in paints) / (window_us / 1e6),
        "paint_wall_ms_p50": stats.percentile([p["wall"] for p in paints], 50) / 1000,
        "paint_wall_ms_p95": stats.percentile([p["wall"] for p in paints], 95) / 1000,
        "paint_cpu_s": sum(p["cpu"] for p in paints) / 1e6,
        "blocked_ms_p50": stats.percentile(phase, 50) / 1000,
        "blocked_ms_p95": p95_ms,
        "blocked_wall_pct": wall_pct,
        "ours_wall_pct": pct(ours),
        "lock_wall_pct": pct(lock),
        "gsk_wall_pct": pct(gsk),
        "ours_ms_p95": stats.percentile(ours, 95) / 1000,
        "gsk_ms_p95": stats.percentile(gsk, 95) / 1000,
        "ours_ms_mean": sum(ours) / len(ours) / 1000,
        "gsk_ms_mean": sum(gsk) / len(gsk) / 1000,
        "gate_tripped": p95_ms > GATE_P95_MS or wall_pct > GATE_WALL_PCT,
    }


def window_reads(paints, t0, t1):
    """The cumulative figures to subtract: the last paint line before `t0` (else the first one
    inside the window) and the last one before `t1`; None when no paint line falls inside."""
    ordered = sorted(paints, key=lambda p: p["t"])
    before = [p for p in ordered if p["t"] < t0]
    inside = [p for p in ordered if t0 <= p["t"] < t1]
    if not inside:
        return None
    return (before[-1] if before else inside[0]), inside[-1]


def lock_figures(log, t0, t1):
    """The terminal-lock rows of one run over the window [t0, t1) µs (exact, from two paint
    reads), plus the histogram and per-pane rows, which count since launch."""
    figures = {}
    reads = window_reads(log.paints, t0, t1)
    if reads and any(read[k] is None for read in reads for k in events.PAINT_LOCK_KEYS):
        # A build without the draw-lock counters: None marks the rows n/a rather than 0.
        figures.update(draw_waits=None, draw_wait_ms=None, draw_wait_ms_per_s=None, draw_attempts=None)
    elif reads:
        first, last = reads
        delta = {k: last[k] - first[k] for k in events.PAINT_LOCK_KEYS}
        span_s = max(last["t"] - first["t"], 1) / 1e6
        figures.update(
            draw_waits=delta["draw_waits"],
            draw_wait_ms=delta["draw_wait_ns"] / 1e6,
            draw_wait_ms_per_s=delta["draw_wait_ns"] / 1e6 / span_s,
            draw_attempts=delta["draw_attempts"],
        )
        if delta["draw_waits"]:
            figures["draw_wait_mean_us"] = delta["draw_wait_ns"] / delta["draw_waits"] / 1000
        if delta["draw_attempts"]:
            figures["draws_skipped_pct"] = 100.0 * delta["draw_skips"] / delta["draw_attempts"]
    hist = log.lockhists.get("draw")
    total = sum(hist.buckets) if hist else 0
    if total:
        figures.update(
            draw_wait_p99_us_max=stats.hist_percentile(hist.buckets, 99),
            draw_wait_max_us=hist.max_us,
            draw_waits_ge_1ms_pct_min=100.0 * sum(hist.buckets[FIRST_SLOW_BUCKET:]) / total,
            draw_waits_ge_1ms_pct_max=100.0 * sum(hist.buckets[FIRST_MIXED_BUCKET:]) / total,
        )
    panes = list(log.drawlocks.values())
    attempts = sum(d["attempts"] for d in panes)
    if attempts:
        figures.update(
            draws_blocked_pct=100.0 * sum(d["blocked"] for d in panes) / attempts,
            max_consecutive_skips=max(d["max_consecutive_skips"] for d in panes),
        )
    boosts = log.boosts or {"ok": 0, "refused": 0}
    figures.update(boosts_ok=boosts["ok"], boosts_refused=boosts["refused"])
    figures["lock_rows_over"] = lock_rows_over(figures)
    return figures


def lock_rows_over(figures):
    """Names of the lock rows over their target (the ≥ 1 ms share by its upper end); rows the
    run did not measure, or the build does not write (None), are left out."""
    limits = (
        ("draw_wait_ms_per_s", GATE_LOCK_MS_PER_S),
        ("draw_wait_p99_us_max", GATE_LOCK_P99_US),
        ("draw_waits_ge_1ms_pct_max", GATE_SLOW_WAITS_PCT),
        ("draws_skipped_pct", GATE_SKIPPED_PCT),
        ("max_consecutive_skips", GATE_CONSECUTIVE_SKIPS),
    )
    return [name for name, limit in limits if figures.get(name) is not None and figures[name] > limit]


def lock_lines(name, f):
    """The lock rows of one run, then its pacing lines as the build wrote them."""
    if "draw_waits" in f and f["draw_waits"] is None:
        head = f"{name}: draw lock wait n/a (this build writes no draw lock counters)"
    elif "draw_waits" in f:
        mean = f"mean {f['draw_wait_mean_us']:.0f} µs" if "draw_wait_mean_us" in f else "no wait"
        head = (f"{name}: draw lock wait {f['draw_wait_ms_per_s']:.1f} ms/s over the window "
                f"({f['draw_wait_ms']:.1f} ms in {f['draw_waits']} waits, {mean})")
    else:
        head = f"{name}: no paint line in the window, no windowed draw lock figures"
    if "draw_wait_p99_us_max" in f:
        head += (f"; since launch p99 ≤ {f['draw_wait_p99_us_max']} µs, waits ≥ 1 ms "
                 f"{f['draw_waits_ge_1ms_pct_min']:.2f}–{f['draw_waits_ge_1ms_pct_max']:.2f} %, "
                 f"max {f['draw_wait_max_us']} µs")
    out = [head]
    if "draw_attempts" in f and f["draw_attempts"] is None:
        out.append("  draws in the window: n/a")
    elif "draws_skipped_pct" in f:
        out.append(f"  draws in the window: {f['draw_attempts']} lock attempts, {f['draws_skipped_pct']:.1f} % skipped")
    if "max_consecutive_skips" in f:
        out.append(f"  since launch: {f['draws_blocked_pct']:.1f} % blocking, "
                   f"max consecutive skips {f['max_consecutive_skips']}")
    out.append(f"  parse-thread boosts: ok {f['boosts_ok']}, refused {f['boosts_refused']}")
    over = f.get("lock_rows_over") or []
    out.append("  lock rows over target: " + (", ".join(over) if over else "none"))
    for pane, p in sorted(f.get("pacing", {}).items()):
        out.append(f"  pacing pane={pane} " + " ".join(f"{k}={p[k]}" for k in events.PACING_KEYS))
    for p in f.get("pacers", []):
        out.append(f"  pacer window={p['window']} " + " ".join(f"{k}={p[k]}" for k in events.PACER_KEYS))
    return out


def sample_figures(samples, paints, window):
    """The sampler's view: rate, and where the main thread slept inside and outside paint phases."""
    t0, t1 = window
    starts = [p["t"] for p in paints]
    inside, outside = collections.Counter(), collections.Counter()
    n_in = n_out = 0
    for t, state, wchan, syscall in samples:
        if not t0 <= t < t1:
            continue
        i = bisect.bisect_right(starts, t) - 1
        hit = i >= 0 and t < starts[i] + paints[i]["wall"]
        if hit:
            n_in += 1
        else:
            n_out += 1
        if state in ("S", "D"):
            (inside if hit else outside)[f"{state} {wchan} [{syscall}]"] += 1
    n = n_in + n_out
    top = lambda c, total: [[k, round(100.0 * v / total, 2)] for k, v in c.most_common(6)] if total else []
    return {
        "samples": n,
        "rate_hz": n / ((t1 - t0) / 1e6),
        "in_paint_pct": 100.0 * n_in / n if n else 0.0,
        "sleep_in_paint_pct_of_all": 100.0 * sum(inside.values()) / n if n else 0.0,
        "sleep_in_paint_top_pct_of_all": top(inside, n),
        "sleep_outside_paint_top_pct_of_all": top(outside, n),
    }


def config_home(dest):
    """An XDG config home holding a copy of the user's Tililix config (fonts, profiles), plus
    links to their fontconfig and GTK 4 settings; the user's own files are never written."""
    real = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    (dest / "tililix").mkdir(parents=True, exist_ok=True)
    copied = False
    src = real / "tililix" / "config.toml"
    if src.is_file():
        shutil.copy2(src, dest / "tililix" / "config.toml")
        copied = True
    for name in ("fontconfig", "gtk-4.0"):
        if (real / name).exists() and not (dest / name).exists():
            (dest / name).symlink_to(real / name)
    return copied


def stop_group(proc, sig=signal.SIGKILL):
    """Signals `proc`'s process group (it leads one); quiet when it is already gone."""
    if proc is None or proc.poll() is not None:
        return
    try:
        os.killpg(proc.pid, sig)
    except ProcessLookupError:
        pass
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()


def stop_app(proc):
    """SIGTERM (a bench build quits cleanly and flushes its log), then SIGKILL for it and every
    pane process still alive. Returns the exit status, None when it had to be killed."""
    if proc is None:
        return None
    kids = procfs.descendants(proc.pid) if proc.poll() is None else []
    status = scenarios._stop(proc)
    for kid in kids:
        try:
            os.kill(kid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    return status


def write_pids(pidfile, *pids):
    """Records the process groups the shell wrapper kills if this process dies uncleanly."""
    if pidfile:
        Path(pidfile).write_text("".join(f"{p}\n" for p in pids if p))


def thread_cpu(before, after):
    """{comm: CPU s} summed per thread name over a window, largest first."""
    totals = collections.Counter()
    for tid, (comm, stat) in after.items():
        start = before.get(tid, (comm, procfs.SchedStat(0, 0, 0)))[1]
        totals[re.sub(r"\d+$", "N", comm)] += (stat.run_ns - start.run_ns) / 1e9
    return dict(sorted(((k, round(v, 2)) for k, v in totals.items()), key=lambda kv: -kv[1]))


@dataclass
class Run:
    """One configuration's outcome."""

    name: str
    figures: dict
    error: str | None = None


def run_config(name, gsk, args, out, ctx, pidfile):
    """Launches, loads, measures and stops one configuration; never leaves a process behind."""
    run_dir = out / name
    run_dir.mkdir(parents=True, exist_ok=True)
    cfg = run_dir / "config"
    copied = config_home(cfg)
    app_id = f"bi.cono.tililix.Tililix.GlWaitx{os.getpid()}x{name}"
    env = {k: v for k, v in os.environ.items() if k not in ("TILILIX_PANE", "GSK_RENDERER")}
    if gsk:
        env["GSK_RENDERER"] = gsk
    env.update(TILILIX_APP_ID=app_id, XDG_CONFIG_HOME=str(cfg), RUST_LOG="warn,tililix=info,ghostty=error")
    flood = scenarios.command_argv(ctx.rc, ["yes", FLOOD_LINE])
    figures = {"config": name, "GSK_RENDERER": gsk or "(unset)", "user_config_copied": copied,
               "duration_s": args.duration, "hog_threads": ctx.cpus}
    app = hog = None
    stderr = open(run_dir / "stderr.log", "w")
    try:
        app = subprocess.Popen([str(ctx.binary), "--", *flood], env=env, stdout=subprocess.DEVNULL,
                               stderr=stderr, start_new_session=True)
        write_pids(pidfile, app.pid)
        scenarios.wait_for_instance(ctx, app_id, app)
        for direction, target, expected in scenarios.grid_splits(PANES):
            scenarios.split_pane(ctx, app_id, direction, target, expected, flood)
        time.sleep(WARMUP_S)
        hog = subprocess.Popen(
            ["stress-ng", "--cpu", str(ctx.cpus), "--quiet", "--timeout", f"{int(args.duration + 60)}s"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True,
        )
        write_pids(pidfile, app.pid, hog.pid)
        time.sleep(HOG_RAMP_S)
        if app.poll() is not None:
            raise RuntimeError(f"tililix exited with {app.returncode} before the window")
        sampler = Sampler(app.pid)
        threads0, t0 = procfs.thread_samples(app.pid), now_us()
        sampler.start()
        time.sleep(args.duration)
        t1, threads1 = now_us(), procfs.thread_samples(app.pid)
        sampler.finish()
        stop_group(hog)
        status = stop_app(app)
        write_pids(pidfile)
        if status != 0:
            raise RuntimeError(f"tililix ended with status {status}, not by a clean quit: no bench log")
        text = scenarios.take_log(scenarios.bench_log_path(app.pid, env), run_dir / "app.log")
        if text is None:
            raise RuntimeError("no bench log (is the binary built with --features bench?)")
        log = events.parse_app_log(text, pid=app.pid)
        paints = sorted((p for p in log.paints if t0 <= p["t"] < t1), key=lambda p: p["t"])
        main0, main1 = threads0[app.pid][1], threads1[app.pid][1]
        window_us = t1 - t0
        figures.update(analyse(paints, window_us))
        figures.update(lock_figures(log, t0, t1))
        figures.update(pacing=log.pacing, pacers=log.pacers)
        figures.update(
            window_s=window_us / 1e6,
            main_cpu_s=(main1.run_ns - main0.run_ns) / 1e9,
            main_runqueue_s=(main1.wait_ns - main0.wait_ns) / 1e9,
            thread_cpu_s=thread_cpu(threads0, threads1),
        )
        figures["sampler"] = sample_figures(sampler.samples, paints, (t0, t1))
        with open(run_dir / "samples.tsv", "w") as f:
            f.write("t_us\tstate\twchan\tsyscall\n")
            f.writelines(f"{t}\t{s}\t{w}\t{c}\n" for t, s, w, c in sampler.samples)
        return Run(name, figures)
    except Exception as e:  # one configuration's failure must not stop the other
        return Run(name, figures, f"{type(e).__name__}: {e}")
    finally:
        stop_group(hog)
        stop_app(app)
        write_pids(pidfile)
        stderr.close()
        found = RENDERER_RE.findall((run_dir / "stderr.log").read_text(errors="replace"))
        figures["renderer"], figures["gtk"], figures["present_mode"] = found[-1] if found else ("?", "?", "?")
        (run_dir / "summary.json").write_text(json.dumps(figures, indent=2) + "\n")


def table(runs):
    """The verdict table, one row per configuration, then each run's split and sampler notes."""
    head = ("config", "GSK renderer", "mode", "frames/s", "pane renders/s", "main CPU s", "blocked ms/frame p50/p95",
            "blocked % wall", "split % wall ours/lock/GSK", "GATE TRIPPED")
    rows = []
    for run in runs:
        f = run.figures
        if run.error or not f.get("frames"):
            rows.append((run.name, f.get("renderer", "?"), f.get("present_mode", "?"), "-", "-", "-", "-", "-", "-",
                         "n/a: " + (run.error or "no paint phase in the window")))
            continue
        rows.append((
            run.name, f["renderer"], f["present_mode"], f"{f['frames_per_s']:.1f}", f"{f['pane_renders_per_s']:.1f}",
            f"{f['main_cpu_s']:.2f} / {f['window_s']:.0f}", f"{f['blocked_ms_p50']:.2f} / {f['blocked_ms_p95']:.2f}",
            f"{f['blocked_wall_pct']:.1f}",
            f"{f['ours_wall_pct']:.1f} / {f['lock_wall_pct']:.1f} / {f['gsk_wall_pct']:.1f}",
            "YES" if f["gate_tripped"] else "no",
        ))
    widths = [max(len(str(r[i])) for r in [head, *rows]) for i in range(len(head))]
    line = lambda r: "| " + " | ".join(str(c).ljust(w) for c, w in zip(r, widths)) + " |"
    out = [line(head), "|" + "|".join("-" * (w + 2) for w in widths) + "|", *map(line, rows), ""]
    for run in runs:
        f = run.figures
        if not f.get("frames"):
            continue
        s = f["sampler"]
        out.append(f"{run.name}: per frame, ours p95 {f['ours_ms_p95']:.2f} ms (mean {f['ours_ms_mean']:.2f}), "
                   f"GSK p95 {f['gsk_ms_p95']:.2f} ms (mean {f['gsk_ms_mean']:.2f}); paint wall p50/p95 "
                   f"{f['paint_wall_ms_p50']:.2f}/{f['paint_wall_ms_p95']:.2f} ms; main run-queue delay "
                   f"{f['main_runqueue_s']:.2f} s")
        out.append(f"  sampler {s['samples']} samples ({s['rate_hz']:.0f} Hz): in paint {s['in_paint_pct']:.1f} %, "
                   f"asleep in paint {s['sleep_in_paint_pct_of_all']:.1f} % of samples")
        for label, key in (("asleep in paint", "sleep_in_paint_top_pct_of_all"),
                           ("asleep outside paint", "sleep_outside_paint_top_pct_of_all")):
            if s[key]:
                out.append(f"  {label}: " + "; ".join(f"{k} {v} %" for k, v in s[key]))
        top = list(f["thread_cpu_s"].items())[:5]
        out.append("  thread CPU s: " + ", ".join(f"{k} {v}" for k, v in top))
        out.extend(lock_lines(run.name, f))
    out.append(f"Lock targets: wait ≤ {GATE_LOCK_MS_PER_S} ms/s, p99 ≤ {GATE_LOCK_P99_US} µs, waits ≥ 1 ms ≤ "
               f"{GATE_SLOW_WAITS_PCT} %, skipped ≤ {GATE_SKIPPED_PCT} %, consecutive skips ≤ {GATE_CONSECUTIVE_SKIPS}.")
    out.append(f"Gate: blocked p95 > {GATE_P95_MS} ms per frame or > {GATE_WALL_PCT} % of the main thread's wall.")
    return "\n".join(out) + "\n"


def main(argv=None):
    """Runs every configuration and prints the verdict; exit 0 when every one measured."""
    parser = argparse.ArgumentParser(prog="gl-wait.sh")
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--duration", type=float, default=30.0)
    parser.add_argument("--out", type=Path, default=ROOT / "bench-results" / "gl-wait")
    parser.add_argument("--configs", default=",".join(n for n, _ in CONFIGS))
    parser.add_argument("--pidfile")
    args = parser.parse_args(argv)
    if not 5 <= args.duration <= 60:
        parser.error("--duration must be between 5 and 60 s")
    chosen = [c for c in CONFIGS if c[0] in args.configs.split(",")]
    out = args.out / datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    out.mkdir(parents=True, exist_ok=True)
    ctx = scenarios.Context(binary=args.binary, rc=KIT / "bench.bashrc", cpus=len(os.sched_getaffinity(0)),
                            perf=False)
    # A Ctrl+C or SIGTERM unwinds through run_config's cleanup.
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    if os.environ.get("GSK_RENDERER"):
        print(f"gl-wait: note: your environment sets GSK_RENDERER={os.environ['GSK_RENDERER']}; "
              "the 'default' configuration unsets it to see GTK's own choice", flush=True)
    runs = []
    try:
        for name, gsk in chosen:
            print(f"gl-wait: {name} (GSK_RENDERER={gsk or 'unset'}): {args.duration:.0f} s window ...", flush=True)
            runs.append(run_config(name, gsk, args, out, ctx, args.pidfile))
    except KeyboardInterrupt:
        print("gl-wait: interrupted; the app and stress-ng were stopped", file=sys.stderr)
        return 130
    text = table(runs)
    (out / "verdict.txt").write_text(text)
    print(text + f"raw data: {out}")
    return 0 if all(r.error is None and r.figures.get("frames") for r in runs) else 1


if __name__ == "__main__":
    sys.exit(main())
