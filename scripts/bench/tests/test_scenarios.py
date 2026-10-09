import signal
import subprocess
from pathlib import Path

import pytest

from tililix_bench.events import Injection, LogError, parse_app_log
from tililix_bench.matching import InvalidRun
from tililix_bench.stats import Censored
from tililix_bench.scenarios import (
    FLOOD_S,
    PROMPT_SETTLE_S,
    SCENARIOS,
    Collected,
    Context,
    Instance,
    PromptWatch,
    actions_for,
    app_env,
    bench_log_path,
    cli_env,
    command_argv,
    config_toml,
    flood_actions,
    grid_splits,
    measure,
    pane_argv,
    play,
    take_log,
    typing_actions,
)

HEADER = "bench v=1 pid=1 clock=monotonic-us\n"


def test_typing_cycles_letters_and_ends_each_group_with_ctrl_c():
    assert typing_actions(groups=2, per_group=3) == [
        ("key", "a"), ("key", "b"), ("key", "c"), ("ctrl-c",),
        ("key", "d"), ("key", "e"), ("key", "f"), ("ctrl-c",),
    ]


def test_typing_wraps_after_z():
    letters = [a[1] for a in typing_actions(groups=1, per_group=28)[:-1]]
    assert letters[25:] == ["z", "a", "b"]


def test_a_flood_cycle_starts_yes_then_interrupts_it():
    assert flood_actions(1) == [
        ("setup", "yes"), ("return",), ("pause", FLOOD_S), ("ctrl-c",), ("prompt",), ("pause", PROMPT_SETTLE_S),
    ]


def test_each_scenario_has_its_script():
    assert actions_for(SCENARIOS["smoke"]) == [("key", "a"), ("key", "b"), ("key", "c"), ("ctrl-c",)]
    assert actions_for(SCENARIOS["flood"])[0] == ("setup", "yes")
    assert actions_for(SCENARIOS["hog"])[0] == ("key", "a")


def test_the_topology_of_each_scenario():
    assert SCENARIOS["flood"].loads == () and not SCENARIOS["flood"].typing
    assert SCENARIOS["hog"].loads == ("hog",) and SCENARIOS["hog"].typing
    assert SCENARIOS["flood-hog"].loads == ("yes", "hog") and SCENARIOS["flood-hog"].typing


def test_pane_commands():
    assert pane_argv("/k/rc") == ["bash", "--noprofile", "--rcfile", "/k/rc", "-i"]
    assert pane_argv("/k/rc", "yes")[-3:] == ["-s", "--", "yes"]
    assert pane_argv("/k/rc", "hog", 2)[-6:] == ["-s", "--", "stress-ng", "--cpu", "2", "--quiet"]


def test_the_config_fixes_the_scrollback():
    text = config_toml()
    assert 'default_profile = "bench"' in text
    assert "[profiles.bench]" in text
    assert "scrollback_lines = 10000" in text


def test_instance_and_client_environments():
    base = {"PATH": "/usr/bin", "TILILIX_PANE": "4"}
    env = app_env(base, "id.X", "/cfg")
    assert env == {"PATH": "/usr/bin", "TILILIX_APP_ID": "id.X", "XDG_CONFIG_HOME": "/cfg", "GDK_BACKEND": "x11"}
    assert cli_env(base, "id.X") == {"PATH": "/usr/bin", "TILILIX_APP_ID": "id.X"}


def test_the_log_is_found_where_the_app_writes_it():
    assert bench_log_path(42, {"XDG_RUNTIME_DIR": "/run/user/1000"}) == Path("/run/user/1000/tililix-bench-42.log")
    assert bench_log_path(42, {"TMPDIR": "/var/tmp"}) == Path("/var/tmp/tililix-bench-42.log")
    assert bench_log_path(42, {"XDG_RUNTIME_DIR": ""}) == Path("/tmp/tililix-bench-42.log")


def test_measure_a_typing_run():
    injections = [Injection(1000, 1, "key", "a"), Injection(2000, 2, "ctrl-c", "")]
    app = parse_app_log(
        HEADER
        + "key t=1010 pane=1 keyval=97\n"
        + "ptyw t=1100 pane=1 len=1 b0=61\n"
        + "echo t=1200 pane=1 idx=1 byte=a\n"
        + "frame t=1300 pane=1 counter=1 echo=1\n"
        + "key t=2010 pane=1 keyval=99\n"
        + "ptyw t=2050 pane=1 len=1 b0=03\n"
        + "marker t=2500 pane=1\n"
    )
    assert measure(SCENARIOS["hog"], Collected(app, injections, [])) == {
        "ctrl_c_to_write": [50],
        "key_to_write": [100],
        "key_to_paint": [300],
    }


def test_measure_a_flood_run():
    injections = [Injection(0, 1, "setup", "y"), Injection(10, 2, "setup", ""), Injection(1000, 3, "ctrl-c", "")]
    app = parse_app_log(
        HEADER
        + "key t=2 pane=1 keyval=121\n"
        + "ptyw t=5 pane=1 len=1 b0=79\n"
        + "ptyw t=15 pane=1 len=1 b0=0d\n"
        + "ptyw t=1040 pane=1 len=1 b0=03\n"
        + "marker t=1900 pane=1\n"
    )
    assert measure(SCENARIOS["flood"], Collected(app, injections, [])) == {
        "ctrl_c_to_write": [40],
        "ctrl_c_to_marker": [900],
    }


class FakeInjector:
    def __init__(self):
        self.calls = []

    def ctrl_c(self):
        self.calls.append("ctrl-c")

    def timeout(self):
        self.calls.append("timeout")


class FakePrompt:
    def __init__(self, arrives):
        self.arrives = arrives
        self.calls = []

    def mark(self):
        self.calls.append("mark")

    def wait(self):
        self.calls.append("wait")
        return self.arrives

    def recover(self, injector):
        self.calls.append("recover")
        self.injector = injector


def test_the_flood_waits_for_the_prompt_after_ctrl_c():
    injector, prompt = FakeInjector(), FakePrompt(arrives=True)
    play(injector, [("ctrl-c",), ("prompt",)], prompt, sleep=lambda s: None)
    assert injector.calls == ["ctrl-c"]
    assert prompt.calls == ["mark", "wait"]


def test_a_prompt_past_the_deadline_is_logged_then_the_flood_is_stopped():
    injector, prompt = FakeInjector(), FakePrompt(arrives=False)
    play(injector, [("ctrl-c",), ("prompt",)], prompt, sleep=lambda s: None)
    assert injector.calls == ["ctrl-c", "timeout"]
    assert prompt.calls == ["mark", "wait", "recover"]
    assert prompt.injector is injector


class MarkerInjector:
    """Sends Return into a fake shell: each Return appends `pane`'s prompt marker to `log` when `answers`."""

    def __init__(self, log, answers=True):
        self.log, self.answers, self.calls = log, answers, []

    def setup(self, char):
        self.calls.append(("setup", char))
        if self.answers:
            with self.log.open("a") as f:
                f.write("marker t=9 pane=1\n")


def _timed_out_watch(tmp_path, answers):
    """A watch whose cycle timed out and whose flood kill brings one prompt back."""
    log = tmp_path / "app.log"
    log.write_text(HEADER)
    clock = FakeClock()
    order = []

    def kill():
        order.append("kill")
        with log.open("a") as f:
            f.write("marker t=5 pane=1\n")

    watch = PromptWatch(log, pane=1, timeout_s=60, stop_flood=kill, clock=clock, sleep=clock.sleep)
    watch.mark()
    return watch, MarkerInjector(log, answers), order, clock


def test_after_a_timeout_enter_must_bring_a_fresh_prompt(tmp_path):
    watch, injector, order, clock = _timed_out_watch(tmp_path, answers=True)
    watch.recover(injector)
    assert order == ["kill"]
    assert injector.calls == [("setup", "\r")]
    assert clock.now < 60


def test_after_a_timeout_a_prompt_from_before_enter_is_not_enough(tmp_path):
    watch, injector, order, clock = _timed_out_watch(tmp_path, answers=False)
    with pytest.raises(InvalidRun, match="no prompt after Enter"):
        watch.recover(injector)
    assert injector.calls == [("setup", "\r")]
    assert clock.now >= 60


class FakeClock:
    def __init__(self):
        self.now = 0.0

    def __call__(self):
        return self.now

    def sleep(self, s):
        self.now += s


def test_the_prompt_watch_counts_its_pane_s_flushed_markers(tmp_path):
    log = tmp_path / "app.log"
    clock = FakeClock()
    watch = PromptWatch(log, pane=1, timeout_s=60, clock=clock, sleep=clock.sleep)
    watch.mark()
    assert not watch.wait()
    assert clock.now >= 60
    log.write_text(HEADER + "marker t=1 pane=2\nmarker t=2 pane=1\nmarker t=3 pa")
    assert watch.wait()
    watch.mark()
    with log.open("a") as f:
        f.write("ne=1\n")
    assert watch.wait()


def test_the_app_log_is_moved_into_the_run(tmp_path):
    source, dest = tmp_path / "tililix-bench-1.log", tmp_path / "run" / "app.log"
    dest.parent.mkdir()
    source.write_text(HEADER)
    assert take_log(source, dest) == HEADER
    assert dest.read_text() == HEADER
    assert not source.exists()


def test_a_missing_app_log_is_none(tmp_path):
    assert take_log(tmp_path / "absent.log", tmp_path / "app.log") is None


def test_a_planted_symlink_is_refused_and_left_alone(tmp_path):
    target = tmp_path / "victim"
    target.write_text(HEADER)
    source, dest = tmp_path / "tililix-bench-1.log", tmp_path / "app.log"
    source.symlink_to(target)
    with pytest.raises(LogError, match="symlink"):
        take_log(source, dest)
    assert source.is_symlink() and target.read_text() == HEADER
    assert not dest.exists()


def test_the_prompt_watch_refuses_a_symlinked_log(tmp_path):
    target = tmp_path / "victim"
    target.write_text(HEADER + "marker t=1 pane=1\n")
    log = tmp_path / "app.log"
    log.symlink_to(target)
    clock = FakeClock()
    watch = PromptWatch(log, pane=1, timeout_s=1, clock=clock, sleep=clock.sleep)
    with pytest.raises(LogError, match="symlink"):
        watch.mark()


def test_measure_a_flood_cycle_that_timed_out():
    injections = [
        Injection(0, 1, "setup", "y"),
        Injection(1000, 2, "ctrl-c", ""),
        Injection(61_000_000, 3, "timeout", ""),
    ]
    app = parse_app_log(HEADER + "key t=2 pane=1 keyval=121\nmarker t=61500000 pane=1\n")
    metrics = measure(SCENARIOS["flood"], Collected(app, injections, []))
    assert metrics == {"ctrl_c_to_write": [60_999_000], "ctrl_c_to_marker": [60_999_000]}
    assert all(isinstance(m[0], Censored) for m in metrics.values())


def test_a_ctrl_c_written_after_the_resync_enter_stays_censored():
    injections = [
        Injection(0, 1, "setup", "y"),
        Injection(1000, 2, "ctrl-c", ""),
        Injection(61_000_000, 3, "timeout", ""),
        Injection(61_100_000, 4, "setup", ""),
    ]
    app = parse_app_log(
        HEADER + "key t=2 pane=1 keyval=121\nptyw t=61200000 pane=1 len=1 b0=03\nmarker t=61300000 pane=1\n"
    )
    metrics = measure(SCENARIOS["flood"], Collected(app, injections, []))
    assert metrics == {"ctrl_c_to_write": [60_999_000], "ctrl_c_to_marker": [60_999_000]}
    assert all(isinstance(m[0], Censored) for m in metrics.values())


def test_stop_reports_how_the_instance_exited():
    import subprocess

    from tililix_bench.scenarios import _stop

    quitter = "import signal, sys, time; signal.signal(signal.SIGTERM, lambda *a: sys.exit(0)); print(flush=True); time.sleep(30)"
    quits = subprocess.Popen(["python3", "-c", quitter], stdout=subprocess.PIPE)
    quits.stdout.readline()  # the handler is installed
    assert _stop(quits) == 0
    dies = subprocess.Popen(["sleep", "30"])
    assert _stop(dies) == -15


class FakeProc:
    """A launched instance: on SIGTERM it writes `log_text` to `log` (if any) and exits
    with `status`, unless `ignores_sigterm`."""

    def __init__(self, pid, log, log_text, ignores_sigterm=False, status=0):
        self.pid, self.returncode, self.signals = pid, None, []
        self._log, self._text, self._ignores, self._status = log, log_text, ignores_sigterm, status

    def poll(self):
        return self.returncode

    def send_signal(self, sig):
        self.signals.append(sig)
        if self._ignores:
            return
        if self._text is not None:
            self._log.write_text(self._text)
        self.returncode = self._status

    def wait(self, timeout=None):
        if self.returncode is None:
            raise subprocess.TimeoutExpired("tililix", timeout)
        return self.returncode

    def kill(self):
        self.returncode = -9


def _instance(tmp_path, log_text, ignores_sigterm=False, status=0, shipped=False, first_argv=None):
    runtime = tmp_path / "rt"
    runtime.mkdir()
    started = []

    def popen(argv, env, stdout, stderr):
        started.append((argv, env))
        return FakeProc(4242, runtime / "tililix-bench-4242.log", log_text, ignores_sigterm, status)

    ctx = Context(binary=Path("/b/tililix"), rc=Path("/k/rc"), cpus=2, perf=False, shipped=shipped)
    inst = Instance(
        ctx, tmp_path / "run", "3x", popen=popen, environ={"XDG_RUNTIME_DIR": str(runtime)}, first_argv=first_argv
    )
    return inst, started, runtime


def test_an_instance_stops_with_sigterm_and_hands_its_log_over(tmp_path):
    inst, started, runtime = _instance(tmp_path, "bench v=1 pid=4242 clock=monotonic-us\n")
    with inst:
        assert inst.proc.pid == 4242
        assert inst.log_source == runtime / "tililix-bench-4242.log"
    argv, env = started[0]
    assert argv == ["/b/tililix", "--", *pane_argv("/k/rc")]
    assert env["TILILIX_APP_ID"] == inst.app_id and inst.app_id.endswith("r3x")
    assert inst.proc.signals == [signal.SIGTERM]
    assert inst.app_log().pid == 4242
    assert (tmp_path / "run" / "app.log").exists()
    assert not (runtime / "tililix-bench-4242.log").exists()
    assert "scrollback_lines = 10000" in (tmp_path / "run" / "config" / "tililix" / "config.toml").read_text()


def test_an_instance_without_a_log_is_a_log_error(tmp_path):
    inst, _, _ = _instance(tmp_path, None)
    with inst:
        pass
    with pytest.raises(LogError, match="bench log not written"):
        inst.app_log()


def test_an_instance_that_ignores_sigterm_is_invalid(tmp_path):
    inst, _, _ = _instance(tmp_path, "bench v=1 pid=4242 clock=monotonic-us\n", ignores_sigterm=True)
    with inst:
        pass
    assert inst.proc.returncode == -9
    with pytest.raises(InvalidRun, match="did not exit within .* of SIGTERM"):
        inst.app_log()


def test_an_instance_that_exits_with_an_error_is_invalid(tmp_path):
    inst, _, _ = _instance(tmp_path, "bench v=1 pid=4242 clock=monotonic-us\n", status=1)
    with inst:
        pass
    with pytest.raises(InvalidRun, match="exited with status 1 instead of quitting"):
        inst.app_log()


def test_grid_splits_tile_powers_of_two():
    assert grid_splits(1) == []
    assert grid_splits(4) == [("right", 1, 2), ("down", 1, 3), ("down", 2, 4)]
    splits = grid_splits(16)
    assert [new for _, _, new in splits] == list(range(2, 17))
    assert {direction for direction, _, _ in splits[7:]} == {"down"}
    with pytest.raises(ValueError):
        grid_splits(3)


def test_command_argv_runs_any_command_from_the_bench_shell():
    assert command_argv("/k/rc", ["vtebench", "--silent"]) == [
        "bash", "--noprofile", "--rcfile", "/k/rc", "-i", "-s", "--", "vtebench", "--silent",
    ]
    assert pane_argv("/k/rc", "yes") == command_argv("/k/rc", ["yes"])


def test_an_instance_can_run_another_program_in_its_first_pane(tmp_path):
    inst, started, _ = _instance(tmp_path, "bench v=1 pid=4242 clock=monotonic-us\n", first_argv=["probe", "x"])
    with inst:
        pass
    assert started[0][0] == ["/b/tililix", "--", "probe", "x"]


def test_a_shipped_instance_ended_by_sigterm_has_an_empty_log(tmp_path):
    inst, _, _ = _instance(tmp_path, None, status=-signal.SIGTERM, shipped=True)
    with inst:
        pass
    app = inst.app_log()
    assert (app.pid, app.events, app.lockhists) == (4242, [], {})


def test_a_shipped_instance_that_crashed_is_invalid(tmp_path):
    inst, _, _ = _instance(tmp_path, None, status=-signal.SIGSEGV, shipped=True)
    with inst:
        pass
    with pytest.raises(InvalidRun, match="ended with status -11, not by SIGTERM"):
        inst.app_log()


def test_a_shipped_instance_that_ignores_sigterm_is_invalid(tmp_path):
    inst, _, _ = _instance(tmp_path, None, ignores_sigterm=True, shipped=True)
    with inst:
        pass
    with pytest.raises(InvalidRun, match="did not exit within"):
        inst.app_log()
