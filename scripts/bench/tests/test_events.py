import os

import pytest

from tililix_bench.events import (
    Injection,
    LogError,
    format_injection,
    open_owned,
    parse_app_log,
    parse_injections,
    queue_maxima,
)

LOG = (
    "bench v=1 pid=4242 clock=monotonic-us\n"
    "key t=10 pane=1 keyval=97\n"
    "ptyw t=11 pane=1 len=1 b0=03\n"
    "echo t=12 pane=1 idx=3 byte=c\n"
    "marker t=13 pane=2\n"
    "frame t=14 pane=1 counter=7 echo=3\n"
    "present t=15 pane=1 counter=7\n"
    "lockhist site=key max=1000 buckets=1,1,1,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0\n"
)


def test_parses_every_line_the_app_writes():
    log = parse_app_log(LOG)
    assert log.pid == 4242
    assert [e.kind for e in log.events] == ["key", "ptyw", "echo", "marker", "frame", "present"]
    assert log.of("key")[0].values == {"keyval": 97}
    assert log.of("ptyw")[0].values == {"len": 1, "b0": 3}
    assert log.of("echo")[0].values == {"idx": 3, "byte": "c"}
    assert log.of("marker", pane=2)[0].t == 13
    assert log.of("marker", pane=1) == []
    assert log.of("frame")[0].values == {"counter": 7, "echo": 3}
    assert log.lockhists["key"].max_us == 1000
    assert log.lockhists["key"].buckets[10] == 1


def test_framestats_lines_are_per_pane_sums():
    line = (
        "framestats pane=2 frames=2 cpu_us=2200 draws=10 rows=80 rebuilt=4 up_atlas=0 up_inst=64 "
        "up_img=0 tex_alloc=1 growths=0 resets=0 raster=3 hits=5 misses=3\n"
    )
    log = parse_app_log(LOG + line)
    assert log.framestats[2]["cpu_us"] == 2200
    assert log.framestats[2]["misses"] == 3
    assert [e.kind for e in log.events] == ["key", "ptyw", "echo", "marker", "frame", "present"]


def test_a_framestats_line_missing_a_sum_is_refused():
    with pytest.raises(LogError, match="missing misses"):
        parse_app_log(LOG + "framestats pane=1 frames=1 cpu_us=1 draws=0 rows=0 rebuilt=0 up_atlas=0 "
                      "up_inst=0 up_img=0 tex_alloc=0 growths=0 resets=0 raster=0 hits=0\n")


def test_the_header_is_required():
    with pytest.raises(LogError, match="missing 'bench v=1' header"):
        parse_app_log("key t=1 pane=1 keyval=97\n")


def test_an_incomplete_last_line_is_rejected():
    with pytest.raises(LogError, match="incomplete"):
        parse_app_log(LOG + "echo t=20 pane=1")


def test_unknown_events_are_rejected():
    with pytest.raises(LogError, match="unknown event 'mouse'"):
        parse_app_log(LOG + "mouse t=1 pane=1\n")


def test_missing_fields_are_rejected():
    with pytest.raises(LogError, match="line 2: missing keyval"):
        parse_app_log("bench v=1 pid=1 clock=monotonic-us\nkey t=1 pane=1\n")


def test_a_log_from_another_process_is_refused():
    assert parse_app_log(LOG, pid=4242).pid == 4242
    with pytest.raises(LogError, match="pid=4242.*launched process is 7"):
        parse_app_log(LOG, pid=7)


def test_an_own_regular_file_opens(tmp_path):
    log = tmp_path / "app.log"
    log.write_text(LOG)
    with open_owned(log) as f:
        assert f.read() == LOG.encode()


def test_a_missing_log_is_not_found(tmp_path):
    with pytest.raises(FileNotFoundError):
        open_owned(tmp_path / "absent.log")


def test_a_symlinked_log_is_refused(tmp_path):
    target = tmp_path / "secret"
    target.write_text(LOG)
    link = tmp_path / "app.log"
    link.symlink_to(target)
    with pytest.raises(LogError, match="symlink"):
        open_owned(link)


def test_a_log_owned_by_another_user_is_refused(tmp_path):
    log = tmp_path / "app.log"
    log.write_text(LOG)
    with pytest.raises(LogError, match=f"owned by uid {os.getuid()}"):
        open_owned(log, uid=os.getuid() + 1)


def test_a_fifo_is_refused_without_blocking(tmp_path):
    fifo = tmp_path / "app.log"
    os.mkfifo(fifo)
    with pytest.raises(LogError, match="not a regular file"):
        open_owned(fifo)


def test_injection_lines_round_trip():
    injections = [
        Injection(100, 1, "key", "a"),
        Injection(150, 2, "ctrl-c", ""),
        Injection(200, 3, "setup", ""),
        Injection(300, 4, "timeout", ""),
    ]
    text = "".join(format_injection(i) for i in injections)
    assert text == (
        "inject t=100 seq=1 kind=key char=a\n"
        "inject t=150 seq=2 kind=ctrl-c char=-\n"
        "inject t=200 seq=3 kind=setup char=-\n"
        "inject t=300 seq=4 kind=timeout char=-\n"
    )
    assert parse_injections(text) == injections


def test_unknown_injection_kinds_are_rejected():
    with pytest.raises(LogError, match="unknown injection kind 'mouse'"):
        parse_injections("inject t=1 seq=1 kind=mouse char=-\n")


HEADER = "bench v=1 pid=4242 clock=monotonic-us\n"


def test_queue_lines_carry_their_kind():
    log = parse_app_log(HEADER + "queue t=5 pane=2 kind=reply hwm=65536 dropped=3\n")
    (event,) = log.of("queue")
    assert (event.t, event.pane, event.values) == (5, 2, {"hwm": 65536, "dropped": 3, "queue": "reply"})


def test_an_unknown_queue_kind_is_refused():
    with pytest.raises(LogError, match="queue kind"):
        parse_app_log(HEADER + "queue t=5 pane=2 kind=input hwm=1 dropped=0\n")


def test_queue_maxima_per_pane_and_kind():
    log = parse_app_log(
        HEADER
        + "queue t=1 pane=2 kind=reply hwm=100 dropped=0\n"
        + "queue t=2 pane=2 kind=reply hwm=4000 dropped=2\n"
        + "queue t=3 pane=2 kind=events hwm=50 dropped=1\n"
        + "queue t=4 pane=3 kind=reply hwm=7 dropped=0\n"
    )
    assert queue_maxima(log) == {(2, "reply"): (4000, 2), (2, "events"): (50, 1), (3, "reply"): (7, 0)}


def test_lock_histograms_are_cumulative_so_the_last_line_per_site_wins():
    buckets = ",".join(["0"] * 24)
    later = ",".join(["2"] + ["0"] * 23)
    log = parse_app_log(
        HEADER + f"lockhist site=key max=1 buckets={buckets}\n" + f"lockhist site=key max=9 buckets={later}\n"
    )
    assert log.lockhists["key"].max_us == 9
    assert log.lockhists["key"].buckets[0] == 2
