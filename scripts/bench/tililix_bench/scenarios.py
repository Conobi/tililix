"""Latency scenarios: pane layouts, injection scripts, and the runs that drive them.

Keys always go to the first pane. In the typing scenarios, that pane is an
idle shell, and the loads (`yes`, `stress-ng`) run in other panes of the
same window. In the flood scenario, the first pane is the flood itself:
typed commands start `yes`, and Ctrl+C stops it. The analysis finds the
typing pane from the app's own key events.
"""

import json
import os
import signal
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path

from . import events, matching, perf_sched, procfs, report, stats
from .injector import Injector

FIRST_PANE = 1
START_TIMEOUT_S = 20.0
EXIT_TIMEOUT_S = 15.0
WARMUP_S = 3.0
SETTLE_S = 2.0
KEY_INTERVAL_S = 0.033
GROUPS = 12
PER_GROUP = 16
FLOOD_CYCLES = 8
FLOOD_S = 2.0
PROMPT_TIMEOUT_S = 60.0
PROMPT_SETTLE_S = 1.0
PROMPT_POLL_S = 0.05
SCROLLBACK = 10_000
IDLE_PANES = (1, 4, 16)


@dataclass(frozen=True)
class Scenario:
    """A layout (the first pane, then one pane per load) and whether the first pane is an idle typing pane."""

    name: str
    loads: tuple
    typing: bool


SCENARIOS = {
    "smoke": Scenario("smoke", (), True),
    "flood": Scenario("flood", (), False),
    "hog": Scenario("hog", ("hog",), True),
    "flood-hog": Scenario("flood-hog", ("yes", "hog"), True),
}


def typing_actions(groups=GROUPS, per_group=PER_GROUP):
    """Letters cycling a–z, `per_group` at a time; Ctrl+C ends each group and clears the line before it wraps."""
    actions = []
    for g in range(groups):
        for i in range(per_group):
            actions.append(("key", chr(ord("a") + (g * per_group + i) % 26)))
        actions.append(("ctrl-c",))
    return actions


def flood_actions(cycles=FLOOD_CYCLES):
    """Per cycle: start `yes`, let it flood FLOOD_S, Ctrl+C, wait for the prompt, settle PROMPT_SETTLE_S."""
    actions = []
    for _ in range(cycles):
        actions += [
            ("setup", "yes"), ("return",), ("pause", FLOOD_S), ("ctrl-c",), ("prompt",), ("pause", PROMPT_SETTLE_S),
        ]
    return actions


def actions_for(scenario):
    """The injection script of `scenario`."""
    if scenario.name == "smoke":
        return [("key", "a"), ("key", "b"), ("key", "c"), ("ctrl-c",)]
    if not scenario.typing:
        return flood_actions()
    return typing_actions()


def load_argv(load, cpus):
    """The command a load pane runs; the hog uses every CPU this process may use."""
    if load == "yes":
        return ["yes"]
    if load == "hog":
        return ["stress-ng", "--cpu", str(cpus), "--quiet"]
    raise ValueError(f"unknown load {load!r}")


def command_argv(rc, argv):
    """A bench shell that runs `argv` from its rc file, then prints its marker prompt (the end of `argv`)."""
    return ["bash", "--noprofile", "--rcfile", str(rc), "-i", "-s", "--", *argv]


def pane_argv(rc, load=None, cpus=1):
    """A bench shell, running `load` before its first prompt when given."""
    if load is None:
        return ["bash", "--noprofile", "--rcfile", str(rc), "-i"]
    return command_argv(rc, load_argv(load, cpus))


def config_toml():
    """The bench instance's config: one profile with the fixed scrollback."""
    return f'default_profile = "bench"\n\n[profiles.bench]\nscrollback_lines = {SCROLLBACK}\n'


def _without_pane(base):
    """`base` minus TILILIX_PANE, which would aim the CLI at the caller's own pane."""
    return {k: v for k, v in base.items() if k != "TILILIX_PANE"}


def app_env(base, app_id, config_home):
    """The instance's environment: its own D-Bus app id and config directory, X11."""
    env = _without_pane(base)
    env.update(TILILIX_APP_ID=app_id, XDG_CONFIG_HOME=str(config_home), GDK_BACKEND="x11")
    return env


def cli_env(base, app_id):
    """A CLI client's environment, aimed at the instance."""
    env = _without_pane(base)
    env["TILILIX_APP_ID"] = app_id
    return env


def bench_log_path(pid, environ):
    """Where the bench build with process id `pid` writes its log. This mirrors
    the app: XDG_RUNTIME_DIR, else Rust's temp_dir() (TMPDIR, else /tmp)."""
    base = environ.get("XDG_RUNTIME_DIR") or environ.get("TMPDIR") or "/tmp"
    return Path(base) / f"tililix-bench-{pid}.log"


@dataclass(frozen=True)
class Context:
    """What every run shares: the binary, the bench shell, CPUs for the hog, which perf tools work,
    vtebench's benchmark directory, whether the binary is a shipped build (it writes no bench log),
    and the idle scenario's pane counts."""

    binary: Path
    rc: Path
    cpus: int
    perf: bool
    perf_trace: bool = False
    vtebench: Path | None = None
    shipped: bool = False
    idle_panes: tuple = IDLE_PANES


@dataclass
class Collected:
    """One run's raw material."""

    app: events.AppLog
    injections: list
    notes: list


class Instance:
    """A fresh bench instance for one measurement, used as a context manager.

    Entering writes the bench config, launches the binary with `first_argv`
    in pane 1 (default: a bench shell) under its own D-Bus app id, and records
    where its log will be (named after its PID). Leaving stops it with SIGTERM,
    which a bench build turns into a clean quit, then moves the log into
    `run_dir` (`take_log`). `app_log()` parses it afterwards. A shipped build
    writes no log and dies of SIGTERM; `app_log()` is then empty. `tag`
    becomes part of the app id: letters and digits only, unique among
    instances that may overlap.
    """

    def __init__(self, ctx, run_dir, tag, popen=subprocess.Popen, environ=None, first_argv=None):
        self.ctx, self.run_dir = ctx, run_dir
        self.first_argv = first_argv or pane_argv(ctx.rc)
        self.app_id = f"bi.cono.tililix.Tililix.Bench{os.getpid()}r{tag}"
        self._popen = popen
        self._environ = os.environ if environ is None else environ
        self.proc = self.log_source = self.status = self.text = None

    def __enter__(self):
        config_home = self.run_dir / "config"
        (config_home / "tililix").mkdir(parents=True, exist_ok=True)
        (config_home / "tililix" / "config.toml").write_text(config_toml())
        (self.run_dir / "app.log").unlink(missing_ok=True)
        env = app_env(self._environ, self.app_id, config_home)
        self._stderr = open(self.run_dir / "stderr.log", "w")
        try:
            self.proc = self._popen(
                [str(self.ctx.binary), "--", *self.first_argv],
                env=env, stdout=subprocess.DEVNULL, stderr=self._stderr,
            )
        except BaseException:
            self._stderr.close()
            raise
        self.log_source = bench_log_path(self.proc.pid, env)
        return self

    def __exit__(self, *exc):
        try:
            self.status = _stop(self.proc)
            self.text = take_log(self.log_source, self.run_dir / "app.log")
        finally:
            self._stderr.close()
        return False

    def app_log(self):
        """The parsed log (empty for a shipped build); InvalidRun when the instance did not end as its build
        should, LogError when a bench build wrote none."""
        if self.status is None:
            raise matching.InvalidRun(
                f"tililix did not exit within {EXIT_TIMEOUT_S:.0f} s of SIGTERM; its bench log is incomplete"
            )
        if self.ctx.shipped:
            if self.status not in (0, -signal.SIGTERM):
                raise matching.InvalidRun(f"tililix ended with status {self.status}, not by SIGTERM")
            return events.AppLog(pid=self.proc.pid, events=[], lockhists={})
        if self.status != 0:
            raise matching.InvalidRun(
                f"tililix exited with status {self.status} instead of quitting; its bench log is incomplete"
            )
        if self.text is None:
            raise events.LogError(
                f"bench log not written: {self.log_source} (is the binary built with --features bench?)"
            )
        return events.parse_app_log(self.text, pid=self.proc.pid)


def _cli(ctx, app_id, *args):
    """Runs the bench binary as a CLI client of instance `app_id`, capturing its output.

    A non-zero exit is the caller's to judge; a client stuck for 10 s raises TimeoutExpired.
    """
    return subprocess.run(
        [str(ctx.binary), *args], env=cli_env(os.environ, app_id), capture_output=True, text=True, timeout=10
    )


def _panes(listing):
    """Every pane id in a `list --json` listing, across windows and tabs, in listing order."""
    return [p["pane"] for w in listing["windows"] for t in w["tabs"] for p in t["panes"]]


def grid_splits(n):
    """(direction, target, new pane) splits that tile `n` panes (a power of two) evenly.

    Every pane is split in each round, right then down alternately, so 16
    panes make a 4 × 4 grid. New pane ids follow creation order.
    """
    if n < 1 or n & (n - 1):
        raise ValueError(f"{n} is not a power of two")
    splits, count, direction = [], 1, "right"
    while count < n:
        splits += [(direction, target, count + target) for target in range(FIRST_PANE, count + 1)]
        count *= 2
        direction = "down" if direction == "right" else "right"
    return splits


def split_pane(ctx, app_id, direction, target, expected, argv):
    """Splits pane `target`, running `argv` in the new pane; InvalidRun unless the new pane is `expected`."""
    made = _cli(ctx, app_id, "split", direction, "--pane", str(target), "--", *argv)
    if made.returncode != 0 or made.stdout.strip() != str(expected):
        got = made.stdout.strip() or made.stderr.strip()
        raise matching.InvalidRun(f"split of pane {target} gave {got!r}, expected pane {expected}")


def wait_for_instance(ctx, app_id, proc):
    """Polls `list --json` (deadline START_TIMEOUT_S) until the instance answers."""
    deadline = time.monotonic() + START_TIMEOUT_S
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise matching.InvalidRun(f"tililix exited with {proc.returncode} during start-up")
        listed = _cli(ctx, app_id, "list", "--json")
        if listed.returncode == 0:
            return json.loads(listed.stdout)
        time.sleep(0.2)
    raise matching.InvalidRun("tililix did not answer `list --json` in time")


def focus_first_pane(ctx, app_id, proc):
    """Gives the instance's largest window the X focus (no window manager does), then focuses the first pane."""
    wids = subprocess.run(
        ["xdotool", "search", "--onlyvisible", "--pid", str(proc.pid)],
        capture_output=True, text=True, timeout=5,
    ).stdout.split()
    if not wids:
        raise matching.InvalidRun("tililix mapped no window")

    def area(wid):
        shell = subprocess.run(
            ["xdotool", "getwindowgeometry", "--shell", wid], capture_output=True, text=True, timeout=5
        ).stdout
        values = dict(line.split("=", 1) for line in shell.split() if "=" in line)
        return int(values.get("WIDTH", 0)) * int(values.get("HEIGHT", 0))

    subprocess.run(["xdotool", "windowfocus", "--sync", max(wids, key=area)], check=True, timeout=5)
    focused = _cli(ctx, app_id, "focus", "--pane", str(FIRST_PANE))
    if focused.returncode != 0:
        raise matching.InvalidRun(f"focus --pane {FIRST_PANE} failed: {focused.stderr.strip()}")


def _children_notes(pid):
    """Each pane process's nice, read from /proc."""
    parts = []
    for child in procfs.descendants(pid):
        try:
            environ = Path(f"/proc/{child}/environ").read_bytes()
            comm, nice = procfs.parse_stat(Path(f"/proc/{child}/stat").read_text())
        except (FileNotFoundError, ProcessLookupError):
            continue
        pane = procfs.pane_of(environ)
        if pane is not None:
            parts.append(f"pane {pane} {comm} {nice}")
    return [f"children nice: {'; '.join(parts)}"]


class PromptWatch:
    """Follows the app log, which a bench build flushes at every prompt marker,
    and counts `pane`'s markers. Every wait is bounded by `timeout_s`."""

    def __init__(self, path, pane, timeout_s=PROMPT_TIMEOUT_S, stop_flood=None, clock=time.monotonic, sleep=time.sleep):
        self._path, self._pane, self._timeout_s = Path(path), pane, timeout_s
        self._stop_flood, self._clock, self._sleep = stop_flood, clock, sleep
        self._offset, self._partial, self._count, self._base = 0, b"", 0, 0

    def _read(self):
        """Counts the markers in what was appended since the last read; a partial last line waits."""
        try:
            with events.open_owned(self._path) as f:
                f.seek(self._offset)
                data = f.read()
        except FileNotFoundError:
            return
        self._offset += len(data)
        *lines, self._partial = (self._partial + data).split(b"\n")
        tag = f"pane={self._pane}".encode()
        self._count += sum(1 for line in lines if line.startswith(b"marker ") and tag in line.split())

    def mark(self):
        """Remembers the markers so far; call right before the Ctrl+C."""
        self._read()
        self._base = self._count

    def wait(self):
        """True once a marker follows the last `mark`, False after `timeout_s`."""
        deadline = self._clock() + self._timeout_s
        while True:
            self._read()
            if self._count > self._base:
                return True
            if self._clock() >= deadline:
                return False
            self._sleep(PROMPT_POLL_S)

    def recover(self, injector):
        """Kills the flood the Ctrl+C did not stop and waits for the prompt, then
        sends Enter and waits for the prompt it brings.

        The late Ctrl+C may still be on its way to the PTY, where it would cancel
        the next cycle's `yes`. Enter follows it in the input stream, so a prompt
        marker after Enter shows the Ctrl+C has landed. A shell that gives no
        prompt is a harness fault, not a measurement.
        """
        self._stop_flood()
        if not self.wait():
            raise matching.InvalidRun(f"pane {self._pane} gave no prompt even after its flood was killed")
        self.mark()
        injector.setup("\r")
        if not self.wait():
            raise matching.InvalidRun(f"pane {self._pane} gave no prompt after Enter, following its killed flood")


def play(injector, actions, prompt=None, sleep=time.sleep):
    """Performs an injection script; keys are KEY_INTERVAL_S apart, like key repeat.

    `("prompt",)` waits for the prompt after the last Ctrl+C. If it does not
    come in time, the injector logs a timeout (the cycle is measured as
    censored) and `prompt.recover()` stops the flood and resynchronises the
    shell before the script goes on.
    """
    for action in actions:
        kind = action[0]
        if kind == "key":
            injector.key(action[1])
            sleep(KEY_INTERVAL_S)
        elif kind == "ctrl-c":
            if prompt is not None:
                prompt.mark()
            injector.ctrl_c()
            sleep(KEY_INTERVAL_S)
        elif kind == "prompt":
            if not prompt.wait():
                injector.timeout()
                prompt.recover(injector)
        elif kind == "setup":
            for char in action[1]:
                injector.setup(char)
                sleep(KEY_INTERVAL_S)
        elif kind == "return":
            injector.setup("\r")
            sleep(KEY_INTERVAL_S)
        elif kind == "pause":
            sleep(action[1])
        else:
            raise ValueError(f"unknown action {action!r}")


def kill_load(pid, pane, comm=None):
    """SIGKILLs the processes of `pane` in instance `pid`: those named `comm`, or all of them (shell included)."""
    for child in procfs.descendants(pid):
        try:
            environ = Path(f"/proc/{child}/environ").read_bytes()
            name, _ = procfs.parse_stat(Path(f"/proc/{child}/stat").read_text())
            if procfs.pane_of(environ) == pane and comm in (None, name):
                os.kill(child, signal.SIGKILL)
        except (FileNotFoundError, ProcessLookupError):
            continue


def _drive(scenario, ctx, app_id, proc, inject_log, app_log):
    """Builds the layout, injects the script and returns the run's notes."""
    panes = _panes(wait_for_instance(ctx, app_id, proc))
    if panes != [FIRST_PANE]:
        raise matching.InvalidRun(f"expected pane {FIRST_PANE} alone, found {panes}")
    target = FIRST_PANE
    for expected, load in enumerate(scenario.loads, start=2):
        direction = "right" if expected == 2 else "down"
        split_pane(ctx, app_id, direction, target, expected, pane_argv(ctx.rc, load, ctx.cpus))
        target = expected
    focus_first_pane(ctx, app_id, proc)
    time.sleep(WARMUP_S)
    notes = _children_notes(proc.pid)
    perf = _start_perf(inject_log.parent) if ctx.perf and "hog" in scenario.loads else None
    before = procfs.read_schedstat(proc.pid)
    with Injector(inject_log) as injector:
        prompt = PromptWatch(app_log, FIRST_PANE, stop_flood=lambda: kill_load(proc.pid, FIRST_PANE, "yes"))
        play(injector, actions_for(scenario), prompt)
    after = procfs.read_schedstat(proc.pid)
    if perf is not None:
        notes += _finish_perf(perf, inject_log.parent, proc.pid)
    time.sleep(SETTLE_S)
    rq = procfs.run_queue(before, after)
    notes.append(
        f"GTK thread run-queue delay: {rq.wait_ms:.1f} ms over {rq.slices} slices ({rq.mean_us:.0f} µs mean)"
    )
    notes.append(f"peak RSS: {procfs.read_vm_hwm_kib(proc.pid) // 1024} MiB")
    return notes


def _stop(proc):
    """SIGTERM, which a bench build turns into a clean quit that flushes its log.

    Returns the exit status (negative: the signal that killed it; 0 is the only
    clean quit), or None when the instance ignored SIGTERM for EXIT_TIMEOUT_S
    and was killed.
    """
    if proc.poll() is not None:
        return proc.returncode
    proc.send_signal(signal.SIGTERM)
    try:
        return proc.wait(timeout=EXIT_TIMEOUT_S)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()
        return None


def take_log(source, dest):
    """Copies the app's log to `dest` and removes it, so no log is left for a later
    process with the same PID. Returns its text, or None when the app wrote none.

    A log `events.open_owned` refuses raises LogError and stays where it is: it
    was planted by someone else, and is no measurement.
    """
    try:
        with events.open_owned(source) as f:
            data = f.read()
    except FileNotFoundError:
        return None
    dest.write_bytes(data)
    source.unlink()
    return data.decode("utf-8", errors="replace")


def collect(scenario, ctx, run_dir, index):
    """Runs `scenario` once in a fresh instance; raises InvalidRun or LogError when the run cannot be used.

    The app's log (named after its PID) is moved into `run_dir` by `take_log`. A
    log that is not this user's own regular file, or whose header names another
    PID, is refused as a LogError.
    """
    inject_log = run_dir / "inject.log"
    inject_log.unlink(missing_ok=True)
    with Instance(ctx, run_dir, index) as inst:
        notes = _drive(scenario, ctx, inst.app_id, inst.proc, inject_log, inst.log_source)
    return Collected(
        app=inst.app_log(),
        injections=events.parse_injections(inject_log.read_text()),
        notes=notes,
    )


def _start_perf(run_dir):
    """Starts a system-wide `perf sched record` for the typing window."""
    return subprocess.Popen(
        ["perf", "sched", "record", "-o", str(run_dir / "perf.data")],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def _finish_perf(perf, run_dir, pid):
    """Stops the recorder and summarises the GTK thread's `sch delay` (its tid is the process id)."""
    perf.send_signal(signal.SIGINT)
    try:
        perf.wait(timeout=30)
    except subprocess.TimeoutExpired:
        perf.kill()
        perf.wait()
        return ["perf sched: the recorder did not stop"]
    hist = subprocess.run(
        ["perf", "sched", "timehist", "-i", str(run_dir / "perf.data")],
        capture_output=True, text=True, timeout=300,
    )
    delays = [round(ms * 1000) for ms in perf_sched.sch_delays_ms(hist.stdout, pid)]
    if not delays:
        return ["perf sched: no samples for the GTK thread"]
    return [
        f"perf sched delay (GTK thread): p50 {stats.percentile(delays, 50) / 1000:.2f} ms, "
        f"p99 {stats.percentile(delays, 99) / 1000:.2f} ms, max {max(delays) / 1000:.2f} ms "
        f"over {len(delays)} switch-ins"
    ]


def measure(scenario, collected):
    """Latency samples (µs) per metric for one run, from the pane the keys reached; InvalidRun if the logs do not line up."""
    injections, app = collected.injections, collected.app
    pane = matching.injected_pane(app)
    to_write, to_marker = matching.ctrl_c_latencies(injections, app, pane, with_marker=not scenario.typing)
    metrics = {"ctrl_c_to_write": to_write}
    if scenario.typing:
        metrics["key_to_write"], metrics["key_to_paint"] = matching.echo_latencies(injections, app, pane)
    else:
        metrics["ctrl_c_to_marker"] = to_marker
    return metrics


def run_scenario(scenario, ctx, out_dir, runs, profile):
    """Runs `scenario` `runs` times and returns its report block; invalid runs are listed, never measured."""
    per_metric, notes, valid = {}, [], 0
    for index in range(1, runs + 1):
        run_dir = out_dir / f"run{index}"
        try:
            collected = collect(scenario, ctx, run_dir, index)
            metrics = measure(scenario, collected)
        except (matching.InvalidRun, events.LogError) as e:
            notes.append(f"run {index} invalid: {e}")
            continue
        valid += 1
        for name, samples in metrics.items():
            per_metric.setdefault(name, []).append(samples)
        notes += [f"run {index}: {n}" for n in collected.notes + report.lock_wait_notes(collected.app.lockhists)]
    summaries = {name: stats.across_runs(samples) for name, samples in per_metric.items()}
    censored = {name: stats.count_censored(samples) for name, samples in per_metric.items()}
    out_dir.mkdir(parents=True, exist_ok=True)
    report.write_summary(out_dir / "summary.json", report.latency_figures(summaries))
    return report.render(scenario.name, profile, valid, runs, summaries, notes, censored, PROMPT_TIMEOUT_S)
