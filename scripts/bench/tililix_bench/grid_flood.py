"""Grid flood bench: what does reading the cell grid cost a pane flooded by `seq`?

Run only by scripts/bench/grid-flood.sh. Each run starts a bench build of Tililix with one
pane whose profile runs one shader, floods it with `seq 1000000` repeated, and reads the
build's `paint` lines between the marker echoed before the flood and the prompt after it.
The two shaders are identical except that one reads the cell grid and the other uses a
constant, so the difference is the grid's cost and nothing else. Runs alternate between the
grid shader, the baseline and a control: the baseline again, whose ratio to the baseline shows
the run-to-run noise the verdict sits in.

Per shader, the median over its runs of: frame CPU p95 and mean (`ours_cpu` of the paint
phases that rendered), the whole run's mean frame CPU from `framestats`, the terminal-lock
hold per paint phase (median, p95, max and mean, from `draw_hold_ns` / `draw_holds` deltas and
`draw_hold_max_ns`), grid bytes uploaded per second of flood (`grid_bytes`). The lock is held
for a few µs, so one preempted hold moves the mean by more than the grid ever could: the gate
uses the median. Pass: frame CPU p95 and median hold with the grid at most GATE_RATIO ×
without.
"""

import argparse
import datetime
import json
import os
import signal
import subprocess
import sys
from pathlib import Path
from statistics import median

from . import events, gl_wait, matching, scenarios, stats

KIT = Path(__file__).resolve().parents[1]
ROOT = KIT.parents[1]
SHADERS = ROOT / "crates" / "tililix-render" / "tests" / "shaders" / "tililix"
CONFIGS = (("grid", "flood_grid.glsl"), ("nogrid", "flood_nogrid.glsl"), ("control", "flood_nogrid.glsl"))
GATE_RATIO = 1.10
GATED = ("frame_cpu_p95_us", "hold_median_us")
# Reported beside the gated ratios, never gated.
INFO = ("frame_cpu_mean_us", "framestats_cpu_mean_us", "hold_p95_us", "hold_max_us", "hold_mean_us")
FIGURE_KEYS = ("frames", "frame_cpu_p95_us", "frame_cpu_mean_us", "framestats_cpu_mean_us", "hold_median_us",
               "hold_p95_us", "hold_max_us", "hold_mean_us", "grid_bytes_per_s", "flood_s")
EXTRA_KEYS = ("draw_hold_ns", "draw_holds", "draw_hold_max_ns", "grid_bytes")
SEQ_LINES = 1_000_000
START_DELAY_S = 3
FLOOD_TIMEOUT_S = 90.0
MIN_FRAMES = 30


def flood_script(repeat):
    """The pane's command: give the runner time to attach, mark the flood's start, flood.
    The bench shell's prompt then marks its end."""
    return (f"sleep {START_DELAY_S}; echo TILILIX_BENCH_MARKER; "
            f"for i in $(seq {repeat}); do seq {SEQ_LINES}; done")


def config_text(shader):
    """One profile running `shader` (absolute path) with animation off: frames follow output only."""
    return ('default_profile = "flood"\n\n[profiles.flood]\n'
            f"custom_shaders = [{json.dumps(str(shader))}]\ncustom_shader_animation = false\n")


def paint_extras(text):
    """{t: {draw_hold_ns, draw_holds, draw_hold_max_ns, grid_bytes}} of the log's `paint` lines;
    LogError for a line without them (a build older than these counters)."""
    extras = {}
    for lineno, line in enumerate(text.splitlines(), 1):
        if not line.startswith("paint "):
            continue
        fields = dict(pair.split("=", 1) for pair in line.split()[1:])
        missing = [k for k in ("t", *EXTRA_KEYS) if k not in fields]
        if missing:
            raise events.LogError(f"line {lineno}: paint line without {', '.join(missing)}; rebuild the bench build")
        extras[int(fields["t"])] = {k: int(fields[k]) for k in EXTRA_KEYS}
    return extras


def flood_window(log):
    """(start, end) µs: the flooded pane's first two markers (the echo before, the prompt after)."""
    marks = [e.t for e in log.of("marker", scenarios.FIRST_PANE)]
    if len(marks) < 2:
        raise matching.InvalidRun(f"{len(marks)} flood markers in the log, expected 2")
    return marks[0], marks[1]


def phase_holds(extras, first_t, last_t):
    """(per-phase mean hold µs, longest hold µs) of the paint phases after `first_t` up to
    `last_t`; a phase without a hold is left out. One pane draws once per phase, so a phase's
    mean is its single hold."""
    times = sorted(t for t in extras if first_t <= t <= last_t)
    holds, longest = [], 0.0
    for before, t in zip(times, times[1:]):
        count = extras[t]["draw_holds"] - extras[before]["draw_holds"]
        held = extras[t]["draw_hold_ns"] - extras[before]["draw_hold_ns"]
        if count > 0 and held > 0:
            holds.append(held / count / 1000)
            longest = max(longest, extras[t]["draw_hold_max_ns"] / 1000)
    return holds, longest


def run_figures(log, extras, window):
    """One run's figures over the flood window; InvalidRun when it drew fewer than MIN_FRAMES
    frames or recorded no lock hold (the counter is missing from the draw path)."""
    t0, t1 = window
    drawn = [p["ours_cpu"] for p in log.paints if t0 <= p["t"] < t1 and p["renders"] > 0]
    if len(drawn) < MIN_FRAMES:
        raise matching.InvalidRun(f"only {len(drawn)} drawn frames in the flood, {MIN_FRAMES} needed")
    first, last = gl_wait.window_reads(log.paints, t0, t1)
    holds, longest = phase_holds(extras, first["t"], last["t"])
    hold_ns = extras[last["t"]]["draw_hold_ns"] - extras[first["t"]]["draw_hold_ns"]
    hold_count = extras[last["t"]]["draw_holds"] - extras[first["t"]]["draw_holds"]
    if not holds or hold_count <= 0 or hold_ns <= 0:
        raise matching.InvalidRun("no terminal-lock hold recorded during the flood")
    grid = extras[last["t"]]["grid_bytes"] - extras[first["t"]]["grid_bytes"]
    totals = [sums for sums in log.framestats.values() if sums["frames"] > 0]
    if not totals:
        raise matching.InvalidRun("no framestats line: the app did not stop cleanly")
    return {
        "frames": len(drawn),
        "frame_cpu_p95_us": stats.percentile(drawn, 95),
        "frame_cpu_mean_us": sum(drawn) / len(drawn),
        "framestats_cpu_mean_us": sum(s["cpu_us"] for s in totals) / sum(s["frames"] for s in totals),
        "hold_median_us": median(holds),
        "hold_p95_us": stats.percentile(holds, 95),
        "hold_max_us": longest,
        "hold_mean_us": hold_ns / hold_count / 1000,
        "grid_bytes_per_s": grid / (max(t1 - t0, 1) / 1e6),
        "flood_s": (t1 - t0) / 1e6,
    }


def verdict(runs):
    """Medians per shader over `runs` ({"grid": […], "nogrid": […], "control": […]}), the
    grid/nogrid ratios of the gated figures (`ratios`) and of the others (`info`), the
    control/nogrid ratios (`noise`: what two identical configs differ by) and the pass rule.
    InvalidRun when the configs do not isolate the grid: a baseline or control run uploaded grid
    bytes, or a grid run uploaded none."""
    no_grid = runs["nogrid"] + runs["control"]
    if any(r["grid_bytes_per_s"] != 0 for r in no_grid) or any(r["grid_bytes_per_s"] <= 0 for r in runs["grid"]):
        raise matching.InvalidRun("the shader pair does not isolate the grid (grid bytes where none or none where some)")
    medians = {name: {k: median(r[k] for r in rs) for k in FIGURE_KEYS} for name, rs in runs.items()}
    ratio = lambda name, k: medians[name][k] / medians["nogrid"][k]
    ratios = {k: ratio("grid", k) for k in GATED}
    return {"runs": {name: len(rs) for name, rs in runs.items()}, "medians": medians, "ratios": ratios,
            "info": {k: ratio("grid", k) for k in INFO},
            "noise": {k: ratio("control", k) for k in (*GATED, *INFO)},
            "pass": all(r <= GATE_RATIO for r in ratios.values())}


def report(result):
    """The verdict as text: one row per shader, the gated ratios, the others, the control's
    noise, PASS or FAIL."""
    lines = ["| shader | runs | drawn frames | frame CPU p95 µs | frame CPU mean µs | framestats mean µs "
             "| hold median µs | hold p95 µs | hold max µs | hold mean µs | grid KB/s |",
             "|---|---|---|---|---|---|---|---|---|---|---|"]
    for name, _ in CONFIGS:
        m = result["medians"][name]
        lines.append(f"| {name} | {result['runs'][name]} | {m['frames']:.0f} | {m['frame_cpu_p95_us']:.0f} | "
                     f"{m['frame_cpu_mean_us']:.0f} | {m['framestats_cpu_mean_us']:.0f} | {m['hold_median_us']:.1f} | "
                     f"{m['hold_p95_us']:.1f} | {m['hold_max_us']:.1f} | {m['hold_mean_us']:.1f} | "
                     f"{m['grid_bytes_per_s'] / 1000:.0f} |")
    r, i, n = result["ratios"], result["info"], result["noise"]
    lines.append(f"grid / nogrid: frame CPU p95 {r['frame_cpu_p95_us']:.3f}, hold median {r['hold_median_us']:.3f} "
                 f"(pass at ≤ {GATE_RATIO:.2f}); not gated: frame CPU mean {i['frame_cpu_mean_us']:.3f}, "
                 f"framestats mean {i['framestats_cpu_mean_us']:.3f}, hold p95 {i['hold_p95_us']:.3f}, "
                 f"hold mean {i['hold_mean_us']:.3f}")
    lines.append(f"control / nogrid (noise, same shader): frame CPU p95 {n['frame_cpu_p95_us']:.3f}, "
                 f"hold median {n['hold_median_us']:.3f}, hold p95 {n['hold_p95_us']:.3f}, "
                 f"hold mean {n['hold_mean_us']:.3f}")
    lines.append("PASS" if result["pass"] else "FAIL")
    return "\n".join(lines) + "\n"


def run_one(shader, args, run_dir, ctx):
    """Launches one instance on `shader`, floods its pane, stops it and returns the run's figures;
    never leaves a process behind."""
    cfg = run_dir / "config"
    (cfg / "tililix").mkdir(parents=True, exist_ok=True)
    (cfg / "tililix" / "config.toml").write_text(config_text(shader))
    real = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    for linked in ("fontconfig", "gtk-4.0"):
        if (real / linked).exists() and not (cfg / linked).exists():
            (cfg / linked).symlink_to(real / linked)
    app_id = f"bi.cono.tililix.Tililix.GridFloodx{os.getpid()}x{run_dir.name.replace('-', 'x')}"
    env = {k: v for k, v in os.environ.items() if k != "TILILIX_PANE"}
    env.update(TILILIX_APP_ID=app_id, XDG_CONFIG_HOME=str(cfg), RUST_LOG="warn,tililix=info,ghostty=error")
    argv = scenarios.command_argv(ctx.rc, ["bash", "-c", flood_script(args.repeat)])
    app = None
    with open(run_dir / "stderr.log", "w") as stderr:
        try:
            app = subprocess.Popen([str(ctx.binary), "--", *argv], env=env, stdout=subprocess.DEVNULL,
                                   stderr=stderr, start_new_session=True)
            gl_wait.write_pids(args.pidfile, app.pid)
            scenarios.wait_for_instance(ctx, app_id, app)
            if args.private_display:
                scenarios.focus_first_pane(ctx, app_id, app)
            watch = scenarios.PromptWatch(scenarios.bench_log_path(app.pid, env), scenarios.FIRST_PANE,
                                          timeout_s=FLOOD_TIMEOUT_S)
            for edge in ("start", "end"):
                if not watch.wait():
                    raise matching.InvalidRun(f"no marker at the flood's {edge} within {FLOOD_TIMEOUT_S:.0f} s")
                watch.mark()
        finally:
            status = gl_wait.stop_app(app)
            gl_wait.write_pids(args.pidfile)
    if status != 0:
        raise matching.InvalidRun(f"tililix ended with status {status}, not by a clean quit: no bench log")
    text = scenarios.take_log(scenarios.bench_log_path(app.pid, env), run_dir / "app.log")
    if text is None:
        raise events.LogError("no bench log (is the binary built with --features bench?)")
    log = events.parse_app_log(text, pid=app.pid)
    return run_figures(log, paint_extras(text), flood_window(log))


def main(argv=None):
    """Alternates the two shaders `--runs` times; exit 0 on PASS, 1 on FAIL, 2 when a run is invalid."""
    parser = argparse.ArgumentParser(prog="grid-flood.sh")
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--repeat", type=int, default=20)
    parser.add_argument("--private-display", action="store_true")
    parser.add_argument("--out", type=Path, default=ROOT / "bench-results" / "grid-flood")
    parser.add_argument("--pidfile")
    args = parser.parse_args(argv)
    if not 1 <= args.runs <= 5:
        parser.error("--runs must be 1-5")
    if not 1 <= args.repeat <= 50:
        parser.error("--repeat must be 1-50")
    out = args.out / datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    ctx = scenarios.Context(binary=args.binary, rc=KIT / "bench.bashrc", cpus=1, perf=False)
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    runs, errors = {name: [] for name, _ in CONFIGS}, []
    try:
        for i in range(1, args.runs + 1):
            for name, file in CONFIGS:
                run_dir = out / f"{name}-{i}"
                run_dir.mkdir(parents=True, exist_ok=True)
                print(f"grid-flood: run {i}/{args.runs}, {name} ...", flush=True)
                try:
                    figures = run_one(SHADERS / file, args, run_dir, ctx)
                except (matching.InvalidRun, events.LogError) as e:
                    errors.append(f"{name} run {i}: {e}")
                    continue
                runs[name].append(figures)
                (run_dir / "summary.json").write_text(json.dumps(figures, indent=2) + "\n")
    except KeyboardInterrupt:
        print("grid-flood: interrupted; the app was stopped", file=sys.stderr)
        return 130
    try:
        result = None if errors else verdict(runs)
    except matching.InvalidRun as e:
        errors.append(str(e))
    if errors:
        text = "INVALID\n" + "\n".join(errors) + "\n"
    else:
        text = report(result)
        (out / "verdict.json").write_text(json.dumps(result, indent=2) + "\n")
    (out / "verdict.txt").write_text(text)
    print(text + f"raw data: {out}")
    if errors:
        return 2
    return 0 if result["pass"] else 1


if __name__ == "__main__":
    sys.exit(main())
