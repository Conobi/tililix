"""Scenarios 4–7: idle cost, memory, throughput and adversary programs.

They reuse the latency runner (`scenarios.Instance`, the bench shell, layouts
built through the CLI) but inject no keys. Each measurement starts a fresh
instance, builds its layout, then samples /proc or waits for a tool running
in pane 2 to finish (its prompt marker). Each block is a table of medians
across valid runs, written to summary.json for --baseline comparisons.
"""

import shlex
import sys
import time
from dataclasses import dataclass
from pathlib import Path

from . import events, matching, perf_sched, probe, procfs, report, scenarios, stats, throughput, tools
from .injector import NO_FOCUS, input_focus, unfocus

# Parse threads are named tililix-parse-<pane>, cut to 15 bytes by the kernel.
PARSE_PREFIX = "tililix-parse"


@dataclass(frozen=True)
class IdleFigures:
    """One idle window's (wakeups/s, CPU %) for the main thread, all parse threads
    together (None before parse threads exist) and each other thread name."""

    main: tuple
    parse: tuple | None
    others: dict


def thread_rates(before, after, seconds):
    """{tid: (comm, wakeups/s, CPU %)} for threads in both samples; wakeups are schedstat timeslices."""
    rates = {}
    for tid, (comm, now) in after.items():
        if tid not in before:
            continue
        then = before[tid][1]
        rates[tid] = (comm, (now.slices - then.slices) / seconds, (now.run_ns - then.run_ns) / seconds / 1e7)
    return rates


def idle_figures(rates, pid):
    """Groups `thread_rates` into the main thread (tid == pid), the parse threads and the other names."""
    main, parse, others = (0.0, 0.0), None, {}
    for tid, (comm, wakeups, cpu) in rates.items():
        if tid == pid:
            main = (wakeups, cpu)
        elif comm.startswith(PARSE_PREFIX):
            w, c = parse or (0.0, 0.0)
            parse = (w + wakeups, c + cpu)
        else:
            w, c = others.get(comm, (0.0, 0.0))
            others[comm] = (w + wakeups, c + cpu)
    return IdleFigures(main, parse, others)


def panes_label(n):
    """'1 pane', '16 panes'."""
    return "1 pane" if n == 1 else f"{n} panes"


def idle_metrics(panes, fig):
    """The report figures of one idle window with `panes` panes."""
    label = panes_label(panes)
    parse_wakeups = fig.parse[0] if fig.parse else None
    total = fig.main[0] + (parse_wakeups or 0.0) + sum(w for w, _ in fig.others.values())
    return {
        f"main wakeups/s, {label}": fig.main[0],
        f"main CPU %, {label}": fig.main[1],
        f"parse wakeups/s, {label}": parse_wakeups,
        f"all threads wakeups/s, {label}": total,
    }


def others_note(fig, top=6):
    """The busiest other thread names, by wakeups."""
    ranked = sorted(fig.others.items(), key=lambda item: (-item[1][0], item[0]))[:top]
    return "other threads: " + ", ".join(f"{comm} {w:.2f}/s {c:.1f} %" for comm, (w, c) in ranked)


def lock_notes(index, label, lockhists):
    """The run's lock-wait notes, tagged with the run and what it measured."""
    return [f"run {index}, {label}: {note}" for note in report.lock_wait_notes(lockhists)]


def trace_note(polls, samples, pid, seconds):
    """Main-thread and parse-thread poll calls per second from `perf trace -s`."""
    if not polls:
        return "perf trace: no thread summary found (see perf-trace.txt)"
    parse = sum(n for tid, n in polls.items() if samples.get(tid, ("",))[0].startswith(PARSE_PREFIX))
    return f"perf trace: main thread {polls.get(pid, 0) / seconds:.2f} polls/s, parse threads {parse / seconds:.2f} polls/s"


IDLE_S = 60.0
IDLE_SETTLE_S = 5.0
DIFF_LABEL = "main wakeups/s, 16 panes − 1 pane"


def finish(name, out_dir, profile, valid, runs, per_run, notes, higher_is_better=()):
    """Medians across valid runs → summary.json and the block's table."""
    medians = stats.medians(per_run)
    out_dir.mkdir(parents=True, exist_ok=True)
    report.write_summary(out_dir / "summary.json", medians, higher_is_better)
    return report.render_rows(name, profile, valid, runs, medians, notes)


def _idle_window(ctx, run_dir, tag, panes):
    """One instance with `panes` idle bench shells and no X focus, sampled over IDLE_S."""
    notes = []
    with scenarios.Instance(ctx, run_dir, tag) as inst:
        pid = inst.proc.pid
        scenarios.wait_for_instance(ctx, inst.app_id, inst.proc)
        for direction, target, new in scenarios.grid_splits(panes):
            scenarios.split_pane(ctx, inst.app_id, direction, target, new, scenarios.pane_argv(ctx.rc))
        if not unfocus():
            raise matching.InvalidRun("the X focus could not be cleared")
        time.sleep(IDLE_SETTLE_S)
        trace_path = run_dir / "perf-trace.txt"
        trace = perf_sched.start_trace(pid, trace_path) if ctx.perf_trace else None
        before = procfs.thread_samples(pid)
        time.sleep(IDLE_S)
        after = procfs.thread_samples(pid)
        if trace is not None:
            if perf_sched.stop_trace(trace) and trace_path.exists():
                notes.append(trace_note(perf_sched.trace_polls(trace_path.read_text()), after, pid, IDLE_S))
            else:
                notes.append("perf trace: the recorder did not stop or wrote nothing")
        if input_focus() != NO_FOCUS:
            raise matching.InvalidRun("a window took the X focus during the idle window")
    app = inst.app_log()
    return idle_figures(thread_rates(before, after, IDLE_S), pid), app.lockhists, notes


def run_idle(ctx, out_dir, runs, profile):
    """Scenario 4: idle panes (ctx.idle_panes), window unfocused, IDLE_S each; wakeups and CPU per thread group.
    The DIFF_LABEL row needs both 1 and 16 panes; without either it is n/a, with a note."""
    per_run, notes, valid = [], [], 0
    for index in range(1, runs + 1):
        figures, run_notes = {}, []
        try:
            for panes in ctx.idle_panes:
                label = panes_label(panes)
                fig, lockhists, window_notes = _idle_window(
                    ctx, out_dir / f"run{index}" / f"{panes}-panes", f"{index}i{panes}", panes
                )
                figures.update(idle_metrics(panes, fig))
                run_notes += [f"run {index}, {label}: {n}" for n in (others_note(fig), *window_notes)]
                run_notes += lock_notes(index, label, lockhists)
        except (matching.InvalidRun, events.LogError) as e:
            notes.append(f"run {index} invalid: {e}")
            continue
        many, one = figures.get("main wakeups/s, 16 panes"), figures.get("main wakeups/s, 1 pane")
        figures[DIFF_LABEL] = None if many is None or one is None else many - one
        per_run.append(figures)
        notes += run_notes
        valid += 1
    if not {1, 16} <= set(ctx.idle_panes):
        notes.append(f"{DIFF_LABEL}: n/a, it needs --idle-panes to include 1 and 16")
    notes.append("targets after the parse-thread and visibility changes: parse wakeups 0/s; 16 − 1 panes 0/s")
    return finish("idle", out_dir, profile, valid, runs, per_run, notes)



LOAD_PANE = 2
MEMORY_PANES = 16
MEMORY_SETTLE_S = 5.0
FLOOD_FILL_S = 10.0
FLOOD_SAMPLES = 60
SAMPLE_EVERY_S = 1.0
GROWTH_WINDOW = 10


def sample_series(read, count, every_s, sleep=time.sleep, stop=None):
    """Up to `count` readings `every_s` apart; ends after the first reading for which `stop` is true."""
    values = []
    for i in range(count):
        if i:
            sleep(every_s)
        values.append(read())
        if stop is not None and stop(values[-1]):
            break
    return values


def _reader(read, pid):
    """`read(pid)` as a no-argument sampler that turns a vanished instance into InvalidRun."""

    def sample():
        try:
            return read(pid)
        except (FileNotFoundError, ProcessLookupError):
            raise matching.InvalidRun("tililix exited while it was being sampled") from None

    return sample


def memory_metrics(one_kib, many_kib, flood_pss_kib, flood_hwm_kib, panes=MEMORY_PANES):
    """The memory block's figures (MiB, and growth in %)."""
    return {
        "PSS, 1 pane (MiB)": one_kib / 1024,
        f"PSS, {panes} panes (MiB)": many_kib / 1024,
        "PSS per extra pane (MiB)": (many_kib - one_kib) / (panes - 1) / 1024,
        "PSS growth during the flood (%)": stats.growth_pct(flood_pss_kib, GROWTH_WINDOW),
        "peak RSS, flood (MiB)": flood_hwm_kib / 1024,
    }


def flat_note(growth):
    """Whether the flood's PSS stayed flat: |growth| within the spec's 5 % noise."""
    limit = stats.NOISE * 100
    flat = "yes" if abs(growth) <= limit else "no"
    return f"flood PSS flat within noise: {flat} (growth {growth:+.1f} %, limit ±{limit:g} %)"


def _panes_pss(ctx, run_dir, tag):
    """PSS (KiB) of one instance with 1 idle pane, then with MEMORY_PANES."""
    with scenarios.Instance(ctx, run_dir, tag) as inst:
        pid = inst.proc.pid
        scenarios.wait_for_instance(ctx, inst.app_id, inst.proc)
        time.sleep(MEMORY_SETTLE_S)
        one = _reader(procfs.read_pss_kib, pid)()
        for direction, target, new in scenarios.grid_splits(MEMORY_PANES):
            scenarios.split_pane(ctx, inst.app_id, direction, target, new, scenarios.pane_argv(ctx.rc))
        time.sleep(MEMORY_SETTLE_S)
        many = _reader(procfs.read_pss_kib, pid)()
    return one, many, inst.app_log().lockhists


def _flood_pss(ctx, run_dir, tag):
    """PSS samples (KiB) while pane 2 runs `yes`, after FLOOD_FILL_S has filled the scrollback; then VmHWM."""
    with scenarios.Instance(ctx, run_dir, tag) as inst:
        pid = inst.proc.pid
        scenarios.wait_for_instance(ctx, inst.app_id, inst.proc)
        scenarios.split_pane(
            ctx, inst.app_id, "right", scenarios.FIRST_PANE, LOAD_PANE, scenarios.pane_argv(ctx.rc, "yes")
        )
        time.sleep(FLOOD_FILL_S)
        pss = sample_series(_reader(procfs.read_pss_kib, pid), FLOOD_SAMPLES, SAMPLE_EVERY_S)
        hwm = _reader(procfs.read_vm_hwm_kib, pid)()
        scenarios.kill_load(pid, LOAD_PANE, "yes")
    return pss, hwm, inst.app_log().lockhists


def run_memory(ctx, out_dir, runs, profile):
    """Scenario 5: PSS with 1 and 16 idle panes, and PSS over a 60 s `yes` flood once scrollback is full."""
    per_run, notes, valid = [], [], 0
    for index in range(1, runs + 1):
        run_dir = out_dir / f"run{index}"
        try:
            one, many, pane_locks = _panes_pss(ctx, run_dir / "panes", f"{index}m")
            pss, hwm, flood_locks = _flood_pss(ctx, run_dir / "flood", f"{index}f")
        except (matching.InvalidRun, events.LogError) as e:
            notes.append(f"run {index} invalid: {e}")
            continue
        figures = memory_metrics(one, many, pss, hwm)
        per_run.append(figures)
        notes.append(f"run {index}: {flat_note(figures['PSS growth during the flood (%)'])}")
        notes.append(f"run {index}: flood PSS first {pss[0] // 1024} MiB, last {pss[-1] // 1024} MiB")
        notes += lock_notes(index, "panes", pane_locks) + lock_notes(index, "flood", flood_locks)
        valid += 1
    notes.append(f"bench scrollback: {scenarios.SCROLLBACK} lines")
    return finish("memory", out_dir, profile, valid, runs, per_run, notes)



HYPERFINE_RUNS = 5
KITTEN_REPETITIONS = 20
VTEBENCH_MAX_SECS = 10
CAT_FILE_MIB = 100
TOOL_TIMEOUT_S = 900.0
CAT_LABEL = f"cat {CAT_FILE_MIB} MiB, hyperfine median (s)"


def hyperfine_argv(big_file, json_path):
    """hyperfine timing `cat` of `big_file`; --output=inherit sends cat's output to the terminal."""
    return [
        "hyperfine", "-N", "--warmup", "1", "--runs", str(HYPERFINE_RUNS), "--output=inherit", "--style", "basic",
        "--export-json", str(json_path), f"cat {shlex.quote(str(big_file))}",
    ]


def kitten_argv(out_path):
    """kitten's benchmark; its data goes through the controlling TTY, its summary to `out_path`."""
    return [
        "sh", "-c", 'exec kitten __benchmark__ --repetitions "$1" > "$2"', "sh", str(KITTEN_REPETITIONS),
        str(out_path),
    ]


def vtebench_argv(benchmarks, dat_path):
    """vtebench over `benchmarks` (a clone's benchmarks/ directory), samples written to `dat_path`."""
    return [
        "vtebench", "--silent", "--benchmarks", str(benchmarks), "--max-secs", str(VTEBENCH_MAX_SECS),
        "--dat", str(dat_path),
    ]


def _tool_in_pane(ctx, run_dir, tag, argv, timeout_s=TOOL_TIMEOUT_S):
    """Runs `argv` in pane 2 of a fresh instance until the prompt that follows it; returns the instance's log."""
    with scenarios.Instance(ctx, run_dir, tag) as inst:
        scenarios.wait_for_instance(ctx, inst.app_id, inst.proc)
        watch = scenarios.PromptWatch(inst.log_source, LOAD_PANE, timeout_s=timeout_s)
        scenarios.split_pane(
            ctx, inst.app_id, "right", scenarios.FIRST_PANE, LOAD_PANE, scenarios.command_argv(ctx.rc, argv)
        )
        if not watch.wait():
            raise matching.InvalidRun(f"{argv[0]} did not finish within {timeout_s:g} s")
    return inst.app_log()


def _throughput_run(ctx, run_dir, index, here, big):
    """One run of every available tool: (figures, notes, figures where higher is better)."""
    figures, notes, higher = {}, [], set()
    if "hyperfine" in here:
        json_path = run_dir / "hyperfine" / "hyperfine.json"
        app = _tool_in_pane(ctx, run_dir / "hyperfine", f"{index}h", hyperfine_argv(big, json_path))
        figures[CAT_LABEL] = throughput.hyperfine_median_s(json_path.read_text())
        notes += lock_notes(index, "hyperfine", app.lockhists)
    if "vtebench" in here:
        dat = run_dir / "vtebench" / "vtebench.dat"
        app = _tool_in_pane(ctx, run_dir / "vtebench", f"{index}v", vtebench_argv(ctx.vtebench, dat))
        for name, ms in throughput.vtebench_medians_ms(dat.read_text()).items():
            figures[f"vtebench {name} (ms)"] = ms
        notes += lock_notes(index, "vtebench", app.lockhists)
    if "kitten" in here:
        out = run_dir / "kitten" / "kitten.txt"
        app = _tool_in_pane(ctx, run_dir / "kitten", f"{index}k", kitten_argv(out))
        rates = throughput.kitten_rates(out.read_text())
        if not rates:
            notes.append(f"run {index}: kitten __benchmark__ printed no result rows (see {out})")
        for desc, rate in rates.items():
            label = f"kitten {desc} (MB/s)"
            figures[label] = rate
            higher.add(label)
        notes += lock_notes(index, "kitten", app.lockhists)
    return figures, notes, higher


def run_throughput(ctx, out_dir, runs, profile):
    """Scenario 6: `cat` of a 100 MiB file (hyperfine), vtebench and kitten __benchmark__, each in a fresh instance."""
    out_dir.mkdir(parents=True, exist_ok=True)
    skips = tools.throughput_skips(tools.detect(), ctx.vtebench)
    here = [tool for tool, reason in skips.items() if reason is None]
    notes = [reason for reason in skips.values() if reason]
    big = out_dir / f"cat-{CAT_FILE_MIB}MiB.txt"
    if "hyperfine" in here and (not big.exists() or big.stat().st_size != CAT_FILE_MIB << 20):
        throughput.write_text_file(big, CAT_FILE_MIB << 20)
    per_run, valid, higher = [], 0, set()
    for index in range(1, runs + 1):
        try:
            figures, run_notes, run_higher = _throughput_run(ctx, out_dir / f"run{index}", index, here, big)
        except (matching.InvalidRun, events.LogError, OSError, ValueError) as e:
            notes.append(f"run {index} invalid: {e}")
            continue
        per_run.append(figures)
        notes += run_notes
        higher |= run_higher
        valid += 1
    notes.append("kitten __benchmark__ is reported, not gated, until mode 2026 lands")
    return finish("throughput", out_dir, profile, valid, runs, per_run, notes, higher)



ADVERSARY_DIR = Path(__file__).resolve().parents[1] / "adversary"
ADVERSARIES = (("query flood", "query_flood.py"), ("OSC flood", "osc_flood.py"))
ADVERSARY_S = 30
RSS_LIMIT_KIB = 1 << 20
REPLY_CAP_KIB = 64


def _queue(queues, kind):
    """(hwm, dropped) of the load pane's `kind` queue, or None when the build logs none."""
    return queues.get((LOAD_PANE, kind))


def adversary_metrics(name, rss_kib, hwm_kib, queues):
    """One adversary's figures; queue figures are None when the build reports no queue stats."""
    reply, pending = _queue(queues, "reply"), _queue(queues, "events")
    return {
        f"{name}: peak RSS (MiB)": hwm_kib / 1024,
        f"{name}: RSS growth (MiB)": (rss_kib[-1] - rss_kib[0]) / 1024,
        f"{name}: reply queue hwm (KiB)": reply[0] / 1024 if reply else None,
        f"{name}: replies dropped": reply[1] if reply else None,
        f"{name}: event queue hwm (KiB)": pending[0] / 1024 if pending else None,
        f"{name}: notifications dropped": pending[1] if pending else None,
    }


def adversary_notes(name, rss_kib, queues):
    """Findings: an unbounded RSS, the reply cap check, missing queue stats."""
    notes = []
    if rss_kib[-1] > RSS_LIMIT_KIB:
        seconds = (len(rss_kib) - 1) * SAMPLE_EVERY_S
        notes.append(f"{name}: RSS passed {RSS_LIMIT_KIB >> 10} MiB after {seconds:g} s; flood stopped (unbounded)")
    reply = _queue(queues, "reply")
    if reply:
        notes.append(f"{name}: reply hwm ≤ {REPLY_CAP_KIB} KiB: {'yes' if reply[0] <= REPLY_CAP_KIB * 1024 else 'no'}")
    if not queues:
        notes.append(f"{name}: queue stats n/a (this build reports none)")
    return notes


def _adversary_once(ctx, run_dir, tag, program):
    """Runs `program` in pane 2 for ADVERSARY_S (less once RSS passes RSS_LIMIT_KIB).

    Returns (RSS samples, VmHWM, parsed log or None, why the log is unusable or
    None): an instance that cannot quit cleanly under the flood is a finding,
    not an invalid run, so its RSS figures are kept.
    """
    with scenarios.Instance(ctx, run_dir, tag) as inst:
        pid = inst.proc.pid
        scenarios.wait_for_instance(ctx, inst.app_id, inst.proc)
        argv = scenarios.command_argv(ctx.rc, [sys.executable, str(ADVERSARY_DIR / program)])
        scenarios.split_pane(ctx, inst.app_id, "right", scenarios.FIRST_PANE, LOAD_PANE, argv)
        rss = sample_series(
            _reader(procfs.read_vm_rss_kib, pid), int(ADVERSARY_S / SAMPLE_EVERY_S) + 1, SAMPLE_EVERY_S,
            stop=lambda kib: kib > RSS_LIMIT_KIB,
        )
        hwm = _reader(procfs.read_vm_hwm_kib, pid)()
        scenarios.kill_load(pid, LOAD_PANE)
    try:
        return rss, hwm, inst.app_log(), None
    except (matching.InvalidRun, events.LogError) as e:
        return rss, hwm, None, e


def run_adversary(ctx, out_dir, runs, profile):
    """Scenario 7: the query flood and the BEL/OSC flood; RSS and queue high-water marks."""
    per_run, notes, valid = [], [], 0
    for index in range(1, runs + 1):
        figures, run_notes = {}, []
        try:
            for k, (name, program) in enumerate(ADVERSARIES, start=1):
                rss, hwm, app, error = _adversary_once(
                    ctx, out_dir / f"run{index}" / program.removesuffix(".py"), f"{index}a{k}", program
                )
                queues = events.queue_maxima(app) if app is not None else {}
                figures.update(adversary_metrics(name, rss, hwm, queues))
                run_notes += [f"run {index}: {n}" for n in adversary_notes(name, rss, queues)]
                if error is not None:
                    run_notes.append(f"run {index}, {name}: queue stats unknown: {error}")
                else:
                    run_notes += lock_notes(index, name, app.lockhists)
        except (matching.InvalidRun, events.LogError) as e:
            notes.append(f"run {index} invalid: {e}")
            continue
        per_run.append(figures)
        notes += run_notes
        valid += 1
    return finish("adversary", out_dir, profile, valid, runs, per_run, notes)


RUNNERS = {
    "idle": run_idle,
    "memory": run_memory,
    "throughput": run_throughput,
    "adversary": run_adversary,
    "hog-probe": probe.run_hog_probe,
}
