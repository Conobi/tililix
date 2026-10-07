import pytest

from tililix_bench.events import Injection, parse_app_log
from tililix_bench.stats import Censored
from tililix_bench.matching import InvalidRun, ctrl_c_latencies, echo_latencies, injected_pane, smoke_problems

HEADER = "bench v=1 pid=1 clock=monotonic-us\n"


def app(*lines):
    return parse_app_log(HEADER + "".join(line + "\n" for line in lines))


def test_each_key_is_timed_to_its_write_and_its_painted_frame():
    keys = [Injection(1000, 1, "key", "a"), Injection(2000, 2, "key", "b")]
    log = app(
        "key t=1100 pane=1 keyval=97",
        "ptyw t=1200 pane=1 len=1 b0=61",
        "echo t=1300 pane=1 idx=1 byte=a",
        "frame t=1500 pane=1 counter=1 echo=1",
        "ptyw t=2300 pane=1 len=1 b0=62",
        "echo t=2400 pane=1 idx=2 byte=b",
        "frame t=2600 pane=1 counter=2 echo=2",
        "present t=2700 pane=1 counter=2",
    )
    assert echo_latencies(keys, log, 1) == ([200, 300], [500, 700])


def test_a_frame_painted_before_the_echo_does_not_count():
    keys = [Injection(1000, 1, "key", "a")]
    log = app(
        "ptyw t=1100 pane=1 len=1 b0=61",
        "frame t=1150 pane=1 counter=1 echo=0",
        "echo t=1200 pane=1 idx=1 byte=a",
        "frame t=1400 pane=1 counter=2 echo=1",
    )
    assert echo_latencies(keys, log, 1) == ([100], [400])


def test_other_panes_and_non_letter_writes_are_ignored():
    keys = [Injection(1000, 1, "key", "a")]
    log = app(
        "echo t=1050 pane=2 idx=1 byte=y",
        "frame t=1060 pane=2 counter=1 echo=1",
        "ptyw t=1060 pane=1 len=1 b0=03",
        "ptyw t=1100 pane=1 len=1 b0=61",
        "echo t=1200 pane=1 idx=1 byte=a",
        "frame t=1300 pane=1 counter=1 echo=1",
    )
    assert echo_latencies(keys, log, 1) == ([100], [300])


def test_a_wrong_echo_invalidates_the_run():
    keys = [Injection(1000, 1, "key", "a")]
    log = app(
        "ptyw t=1100 pane=1 len=1 b0=61",
        "echo t=1200 pane=1 idx=1 byte=q",
        "frame t=1300 pane=1 counter=1 echo=1",
    )
    with pytest.raises(InvalidRun, match="echo 1 is 'q', key seq 1 typed 'a'"):
        echo_latencies(keys, log, 1)


def test_a_missing_echo_invalidates_the_run():
    keys = [Injection(1000, 1, "key", "a"), Injection(2000, 2, "key", "b")]
    log = app("ptyw t=1100 pane=1 len=1 b0=61", "echo t=1200 pane=1 idx=1 byte=a")
    with pytest.raises(InvalidRun, match="2 keys injected, 1 echoed in pane 1"):
        echo_latencies(keys, log, 1)


def test_an_unpainted_echo_invalidates_the_run():
    keys = [Injection(1000, 1, "key", "a")]
    log = app("ptyw t=1100 pane=1 len=1 b0=61", "echo t=1200 pane=1 idx=1 byte=a")
    with pytest.raises(InvalidRun, match=r"echo 1 \(key seq 1\) was never painted"):
        echo_latencies(keys, log, 1)


def test_an_event_before_its_injection_means_the_clocks_differ():
    keys = [Injection(1000, 1, "key", "a")]
    log = app(
        "ptyw t=900 pane=1 len=1 b0=61",
        "echo t=1200 pane=1 idx=1 byte=a",
        "frame t=1300 pane=1 counter=1 echo=1",
    )
    with pytest.raises(InvalidRun, match="clocks differ"):
        echo_latencies(keys, log, 1)


def test_the_typing_pane_is_the_one_the_keys_reached():
    log = app("key t=1 pane=3 keyval=97", "key t=2 pane=3 keyval=98", "echo t=3 pane=1 idx=1 byte=y")
    assert injected_pane(log) == 3


def test_keys_in_two_panes_invalidate_the_run():
    with pytest.raises(InvalidRun, match=r"keys reached panes \[1, 2\], expected exactly one"):
        injected_pane(app("key t=1 pane=1 keyval=97", "key t=2 pane=2 keyval=98"))


def test_no_keys_invalidate_the_run():
    with pytest.raises(InvalidRun, match=r"keys reached panes \[\]"):
        injected_pane(app())


def flood_injections():
    return [
        Injection(0, 1, "setup", "y"),
        Injection(10, 2, "setup", ""),
        Injection(1000, 3, "ctrl-c", ""),
        Injection(5000, 4, "setup", "y"),
        Injection(6000, 5, "ctrl-c", ""),
    ]


def test_ctrl_c_is_timed_to_its_write_and_the_next_marker():
    log = app(
        "ptyw t=5 pane=1 len=1 b0=79",
        "marker t=900 pane=1",
        "ptyw t=1050 pane=1 len=1 b0=03",
        "marker t=1400 pane=1",
        "ptyw t=6100 pane=1 len=1 b0=03",
        "marker t=6900 pane=1",
    )
    assert ctrl_c_latencies(flood_injections(), log, 1, with_marker=True) == ([50, 100], [400, 900])


def test_without_markers_only_writes_are_timed():
    log = app("ptyw t=1050 pane=1 len=1 b0=03", "ptyw t=6100 pane=1 len=1 b0=03")
    assert ctrl_c_latencies(flood_injections(), log, 1, with_marker=False) == ([50, 100], [])


def test_a_marker_after_the_next_cycle_began_invalidates_the_run():
    log = app(
        "ptyw t=1050 pane=1 len=1 b0=03",
        "marker t=5500 pane=1",
        "ptyw t=6100 pane=1 len=1 b0=03",
    )
    with pytest.raises(InvalidRun, match=r"no prompt marker after Ctrl\+C seq 3"):
        ctrl_c_latencies(flood_injections(), log, 1, with_marker=True)


def timed_out_injections():
    return [
        Injection(0, 1, "setup", "y"),
        Injection(1000, 2, "ctrl-c", ""),
        Injection(61000, 3, "timeout", ""),
        Injection(70000, 4, "setup", "y"),
        Injection(75000, 5, "ctrl-c", ""),
    ]


def test_a_timed_out_cycle_is_censored_at_the_moment_the_runner_gave_up():
    log = app(
        "ptyw t=30000 pane=1 len=1 b0=03",
        "marker t=65000 pane=1",
        "ptyw t=75100 pane=1 len=1 b0=03",
        "marker t=75900 pane=1",
    )
    to_write, to_marker = ctrl_c_latencies(timed_out_injections(), log, 1, with_marker=True)
    assert (to_write, to_marker) == ([29000, 100], [60000, 900])
    assert [type(t) for t in to_marker] == [Censored, int]
    assert [type(t) for t in to_write] == [int, int]


def test_a_timed_out_ctrl_c_never_written_is_censored_too():
    log = app("marker t=65000 pane=1", "ptyw t=75100 pane=1 len=1 b0=03", "marker t=75900 pane=1")
    to_write, _ = ctrl_c_latencies(timed_out_injections(), log, 1, with_marker=True)
    assert to_write == [60000, 100]
    assert isinstance(to_write[0], Censored)


def test_a_lost_ctrl_c_invalidates_the_run():
    with pytest.raises(InvalidRun, match=r"Ctrl\+C seq 3 never reached pane 1's PTY"):
        ctrl_c_latencies(flood_injections(), app(), 1, with_marker=False)


def test_smoke_lists_every_missing_event_kind():
    assert smoke_problems([], app()) == [
        "no key events",
        "no ptyw events",
        "no echo events",
        "no frame events",
        "no marker events",
    ]


def smoke_log(echo_byte):
    return app(
        "key t=1010 pane=1 keyval=97",
        "ptyw t=1100 pane=1 len=1 b0=61",
        f"echo t=1200 pane=1 idx=1 byte={echo_byte}",
        "frame t=1300 pane=1 counter=1 echo=1",
        "key t=2010 pane=1 keyval=99",
        "ptyw t=2100 pane=1 len=1 b0=03",
        "marker t=2400 pane=1",
    )


def test_smoke_passes_on_a_complete_run():
    injections = [Injection(1000, 1, "key", "a"), Injection(2000, 2, "ctrl-c", "")]
    assert smoke_problems(injections, smoke_log("a")) == []


def test_smoke_reports_a_matching_failure():
    injections = [Injection(1000, 1, "key", "a"), Injection(2000, 2, "ctrl-c", "")]
    assert smoke_problems(injections, smoke_log("q")) == ["echo 1 is 'q', key seq 1 typed 'a'"]
