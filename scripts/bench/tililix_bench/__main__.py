"""Entry point, `python -m tililix_bench`; run only by scripts/bench/bench.sh."""

import argparse
import datetime
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from . import events, matching, perf_sched, report, resources, scenarios, tools

KIT = Path(__file__).resolve().parents[1]
ROOT = KIT.parents[1]
DEFAULT_SCENARIOS = "flood,hog,flood-hog"
SHIPPED_SCENARIOS = ("hog-probe", "idle", "memory")
# Largest idle pane count the kit measures: a 4 × 4 grid.
MAX_IDLE_PANES = 16


def idle_panes(text):
    """The idle scenario's pane counts; ValueError unless distinct powers of two up to MAX_IDLE_PANES.
    The 16 − 1 panes difference row needs both 1 and 16; without them it reads n/a."""
    try:
        counts = tuple(int(n) for n in text.split(","))
    except ValueError:
        raise ValueError(f"--idle-panes: not a list of integers: {text!r}") from None
    if any(n < 1 or n > MAX_IDLE_PANES or n & (n - 1) for n in counts) or len(set(counts)) != len(counts):
        raise ValueError(f"--idle-panes: distinct powers of two up to {MAX_IDLE_PANES}, got {text!r}")
    return counts


def build_line(shipped):
    """The report's first line: which build was measured."""
    return "build: shipped release, no bench feature\n" if shipped else "build: bench feature (instrumented)\n"


def parse_args(argv):
    """Command-line options; `scenario_names` is the validated list."""
    parser = argparse.ArgumentParser(prog="bench.sh", description="Tililix benchmarks")
    parser.add_argument("--profile", choices=("normal", "weak"), default="normal")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--scenarios", default=DEFAULT_SCENARIOS)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--smoke", action="store_true")
    parser.add_argument("--vtebench-benchmarks", type=Path,
                        help="benchmarks/ directory of a vtebench clone (vtebench is skipped without it)")
    parser.add_argument("--baseline", type=Path,
                        help="an earlier --out directory; each block is compared with its summary.json")
    # Set by bench.sh only: the bench binary it built, and proof it created the display.
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "bench" / "release" / "tililix",
                        help=argparse.SUPPRESS)
    parser.add_argument("--private-display", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--shipped", action="store_true",
                        help="drive target/release/tililix (no bench feature): only " + ", ".join(SHIPPED_SCENARIOS))
    parser.add_argument("--idle-panes", default=",".join(map(str, scenarios.IDLE_PANES)),
                        help="pane counts of the idle scenario: powers of two up to 16 (the 16 − 1 row needs 1 and 16)")
    args = parser.parse_args(argv)
    names = args.scenarios.split(",")
    unknown = [n for n in names if n == "smoke" or (n not in scenarios.SCENARIOS and n not in resources.RUNNERS)]
    if unknown:
        parser.error(f"unknown scenario(s): {', '.join(unknown)}")
    if args.runs < 1:
        parser.error("--runs must be at least 1")
    if args.shipped and args.smoke:
        parser.error("--smoke needs a bench build")
    if args.shipped and any(n not in SHIPPED_SCENARIOS for n in names):
        parser.error(f"a shipped build writes no bench log; it runs only {', '.join(SHIPPED_SCENARIOS)}")
    try:
        args.idle_panes = idle_panes(args.idle_panes)
    except ValueError as e:
        parser.error(str(e))
    args.scenario_names = names
    return args


def smoke(ctx, out):
    """One short run that checks every instrumentation hook end to end; exit status 0 when all work."""
    try:
        collected = scenarios.collect(scenarios.SCENARIOS["smoke"], ctx, out / "smoke", 1)
    except (matching.InvalidRun, events.LogError) as e:
        print(f"smoke: {e}")
        return 1
    problems = matching.smoke_problems(collected.injections, collected.app)
    for problem in problems:
        print(f"smoke: {problem}")
    if not problems:
        print("smoke: ok")
    return 1 if problems else 0


def _paranoid():
    """kernel.perf_event_paranoid, 4 (the strictest) when unreadable."""
    try:
        return int(Path("/proc/sys/kernel/perf_event_paranoid").read_text())
    except (OSError, ValueError):
        return 4


def perf_reason():
    """None when `perf sched record` works here, else why not."""
    reason = perf_sched.availability(shutil.which("perf"), _paranoid(), os.geteuid())
    if reason:
        return reason
    with tempfile.TemporaryDirectory() as tmp:
        probe = subprocess.run(
            ["perf", "sched", "record", "-o", f"{tmp}/probe.data", "--", "true"],
            capture_output=True, text=True, timeout=60,
        )
    if probe.returncode != 0:
        last = (probe.stderr.strip().splitlines() or ["no output"])[-1]
        return f"perf sched record failed: {last}"
    return None


def perf_trace_reason():
    """None when `perf trace -s` works here, else why not."""
    reason = perf_sched.availability(shutil.which("perf"), _paranoid(), os.geteuid())
    if reason:
        return reason
    with tempfile.TemporaryDirectory() as tmp:
        probe = subprocess.run(
            ["perf", "trace", "-s", "-o", f"{tmp}/probe.txt", "--", "true"],
            capture_output=True, text=True, timeout=60,
        )
    if probe.returncode != 0:
        last = (probe.stderr.strip().splitlines() or ["no output"])[-1]
        return f"perf trace failed: {last}"
    return None


def main(argv=None):
    """Runs the requested scenarios and writes report.txt; 2 when the environment is unusable."""
    args = parse_args(sys.argv[1:] if argv is None else argv)
    if not args.private_display:
        print("bench: run through scripts/bench/bench.sh, which creates the private display", file=sys.stderr)
        return 2
    found = tools.detect()
    missing = tools.missing_required(found)
    for name in missing:
        print(f"bench: {name} not found (install: {tools.INSTALL[name]})", file=sys.stderr)
    if missing:
        return 2
    if not tools.xtst_available():
        print("bench: libX11/libXtst not found (install: sudo pacman -S libxtst)", file=sys.stderr)
        return 2
    affinity = os.sched_getaffinity(0)
    if args.profile == "weak" and affinity != {0, 1}:
        print("bench: the weak-machine profile runs only under bench.sh --weak (CPUs 0,1)", file=sys.stderr)
        return 2
    out = args.out or ROOT / "bench-results" / f"{datetime.date.today().isoformat()}-{args.profile}"
    out.mkdir(parents=True, exist_ok=True)
    reason = perf_reason()
    trace_reason = perf_trace_reason()
    ctx = scenarios.Context(
        binary=args.binary, rc=KIT / "bench.bashrc", cpus=len(affinity), perf=reason is None,
        perf_trace=trace_reason is None, vtebench=args.vtebench_benchmarks,
        shipped=args.shipped, idle_panes=args.idle_panes,
    )
    if args.smoke:
        return smoke(ctx, out)
    blocks = [build_line(args.shipped), tools.table(found), f"perf sched: {reason or 'available'}\n", f"perf trace: {trace_reason or 'available'}\n"]
    for name in args.scenario_names:
        skip = tools.skip_reason(name, found, args.vtebench_benchmarks)
        if skip:
            print(skip)
            blocks.append(skip + "\n")
            continue
        if name in resources.RUNNERS:
            block = resources.RUNNERS[name](ctx, out / name, args.runs, args.profile)
        else:
            block = scenarios.run_scenario(scenarios.SCENARIOS[name], ctx, out / name, args.runs, args.profile)
        if args.baseline is not None:
            block += report.baseline_block(out / name / "summary.json", args.baseline / name / "summary.json")
        print(block)
        blocks.append(block)
    (out / "report.txt").write_text("\n".join(blocks))
    print(f"bench: report in {out / 'report.txt'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
