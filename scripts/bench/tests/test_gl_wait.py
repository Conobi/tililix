"""The GL wait analysis: paint-line parsing, the ours/lock/GSK split and the gate."""

import pytest

from tililix_bench import events, gl_wait

HEADER = "bench v=1 pid=7\n"


def paint(t, wall, cpu, rq=0, draw=(0, 0, 0), ours=(0, 0, 0), renders=1, lock=(0, 0, 0, 0)):
    """A parsed `paint` line; `lock` = cumulative (draw waits, their ns, draw attempts, skips)."""
    return {"t": t, "wall": wall, "cpu": cpu, "rq": rq, "draw_wall": draw[0], "draw_cpu": draw[1],
            "draw_rq": draw[2], "ours_wall": ours[0], "ours_cpu": ours[1], "ours_rq": ours[2], "calls": 4,
            "renders": renders, "draw_waits": lock[0], "draw_wait_ns": lock[1], "draw_attempts": lock[2],
            "draw_skips": lock[3]}


def test_paint_lines_are_parsed_and_kept_apart_from_events():
    text = HEADER + (
        "paint t=100 wall=5000 cpu=1000 rq=500 draw_wall=3000 draw_cpu=800 draw_rq=0 "
        "ours_wall=2500 ours_cpu=500 ours_rq=0 calls=4 renders=2 draw_waits=7 draw_wait_ns=9000 draw_attempts=8 draw_skips=1\n"
    )
    log = events.parse_app_log(text, pid=7)
    assert log.events == []
    assert log.paints == [paint(100, 5000, 1000, 500, (3000, 800, 0), (2500, 500, 0), renders=2, lock=(7, 9000, 8, 1))]


def test_split_attributes_sleep_to_ours_lock_and_gsk():
    # Phase sleeps 3500; draw sleeps 2200 of it, ours 2000 of that.
    assert gl_wait.split_paint(paint(0, 5000, 1000, 500, (3000, 800, 0), (2500, 500, 0))) == (3500, 2000, 200, 1300)


def test_cpu_and_runqueue_never_count_as_blocked():
    assert gl_wait.split_paint(paint(0, 1000, 700, 400)) == (0, 0, 0, 0)


def test_gate_trips_on_the_p95_alone():
    paints = [paint(i * 10_000, 3000, 0) for i in range(100)]  # 3 ms asleep per frame
    quiet = gl_wait.analyse(paints, window_us=10_000_000)  # 3 % of 10 s
    assert quiet["blocked_ms_p95"] == 3.0 and quiet["blocked_wall_pct"] < 10
    assert quiet["gate_tripped"]


def test_gate_trips_on_the_wall_share_alone():
    paints = [paint(i * 1000, 1500, 0) for i in range(1000)]  # 1.5 ms asleep per frame
    figures = gl_wait.analyse(paints, window_us=10_000_000)  # 15 % of 10 s
    assert figures["blocked_ms_p95"] < gl_wait.GATE_P95_MS and figures["blocked_wall_pct"] > gl_wait.GATE_WALL_PCT
    assert figures["gate_tripped"]


def test_gate_holds_under_both_bounds():
    paints = [paint(i * 10_000, 1500, 0) for i in range(100)]
    assert not gl_wait.analyse(paints, window_us=10_000_000)["gate_tripped"]


def test_samples_are_placed_inside_or_outside_paint_phases():
    paints = [paint(1000, 500, 0), paint(3000, 500, 0)]
    samples = [(1200, "S", "__futex_wait", "futex"), (2000, "S", "do_sys_poll", "poll"), (3100, "R", "-", "running")]
    figures = gl_wait.sample_figures(samples, paints, (0, 10_000))
    assert figures["samples"] == 3
    assert round(figures["in_paint_pct"], 1) == 66.7
    assert figures["sleep_in_paint_top_pct_of_all"] == [["S __futex_wait [futex]", 33.33]]
    assert figures["sleep_outside_paint_top_pct_of_all"] == [["S do_sys_poll [poll]", 33.33]]


def draw_hist(counts):
    """A `draw` lock histogram with {bucket: count}."""
    buckets = [0] * 24
    for k, n in counts.items():
        buckets[k] = n
    return events.LockHist("draw", 0, tuple(buckets), sum(counts.values()), 0)


def test_lock_and_pacing_lines_are_parsed():
    text = HEADER + (
        "lockhist site=draw max=9 buckets=" + ",".join(["0"] * 23 + ["1"]) + " count=1 sum_ns=9000\n"
        "drawlock pane=1 attempts=10 skipped=1 blocked=2 max_consecutive_skips=1\n"
        "boosts ok=3 refused=1\n"
        "pacing pane=2 now=5 deferred=40 fired=30 animate=0\n"
        "pacer window=1 ticks=120 fires=60\n"
        "pacer window=2 ticks=10 fires=5\n"
    )
    log = events.parse_app_log(text, pid=7)
    assert (log.lockhists["draw"].count, log.lockhists["draw"].sum_ns) == (1, 9000)
    assert log.drawlocks == {1: {"attempts": 10, "skipped": 1, "blocked": 2, "max_consecutive_skips": 1}}
    assert log.boosts == {"ok": 3, "refused": 1}
    assert log.pacing == {2: {"now": 5, "deferred": 40, "fired": 30, "animate": 0}}
    assert log.pacers == [{"window": 1, "ticks": 120, "fires": 60}, {"window": 2, "ticks": 10, "fires": 5}]


def test_a_pacer_line_without_a_window_is_refused():
    with pytest.raises(events.LogError, match="missing window"):
        events.parse_app_log(HEADER + "pacer ticks=1 fires=1\n", pid=7)


def test_window_figures_come_from_two_paint_reads():
    log = events.parse_app_log(HEADER, pid=7)
    log.paints = [
        paint(500, 0, 0, lock=(10, 1_000_000, 10, 0)),        # last read before the window
        paint(1_500, 0, 0, lock=(12, 1_200_000, 14, 0)),
        paint(1_000_500, 0, 0, lock=(110, 6_000_000, 210, 4)),  # last read inside it
        paint(2_000_000, 0, 0, lock=(999, 9_000_000, 999, 99)),  # after it
    ]
    f = gl_wait.lock_figures(log, 1_000, 1_001_000)
    assert f["draw_waits"] == 100
    assert f["draw_wait_ms"] == pytest.approx(5.0)
    assert f["draw_wait_ms_per_s"] == pytest.approx(5.0)  # 5 ms over the 1 s between the reads
    assert f["draw_wait_mean_us"] == pytest.approx(50.0)
    assert (f["draw_attempts"], f["draws_skipped_pct"]) == (200, 2.0)
    assert f["lock_rows_over"] == []


def test_histogram_rows_and_per_pane_counts_name_the_rows_over_target():
    log = events.parse_app_log(HEADER + (
        "drawlock pane=1 attempts=60 skipped=2 blocked=3 max_consecutive_skips=1\n"
        "drawlock pane=2 attempts=40 skipped=4 blocked=5 max_consecutive_skips=2\n"
    ), pid=7)
    log.lockhists["draw"] = draw_hist({9: 98, 10: 1, 12: 1})  # <512 µs, <1024 µs, <4096 µs
    f = gl_wait.lock_figures(log, 0, 1_000_000)
    assert f["draw_wait_p99_us_max"] == 1024
    assert (f["draw_waits_ge_1ms_pct_min"], f["draw_waits_ge_1ms_pct_max"]) == (1.0, 2.0)
    assert (f["draws_blocked_pct"], f["max_consecutive_skips"]) == (8.0, 2)
    assert (f["boosts_ok"], f["boosts_refused"]) == (0, 0)
    assert "draw_waits" not in f, "no paint line: no window figures"
    assert f["lock_rows_over"] == ["draw_waits_ge_1ms_pct_max", "max_consecutive_skips"]


def test_lock_lines_print_the_rows_and_the_pacing_lines():
    log = events.parse_app_log(HEADER + (
        "drawlock pane=1 attempts=10 skipped=0 blocked=1 max_consecutive_skips=0\n"
        "boosts ok=4 refused=0\n"
        "pacing pane=3 now=1 deferred=2 fired=3 animate=0\n"
        "pacer window=1 ticks=9 fires=4\n"
    ), pid=7)
    log.lockhists["draw"] = draw_hist({8: 10})
    log.paints = [paint(0, 0, 0), paint(1_000_000, 0, 0, lock=(10, 2_500_000, 10, 0))]
    f = gl_wait.lock_figures(log, 0, 1_000_001)
    f.update(pacing=log.pacing, pacers=log.pacers)
    lines = gl_wait.lock_lines("default", f)
    assert lines[0] == ("default: draw lock wait 2.5 ms/s over the window (2.5 ms in 10 waits, mean 250 µs); "
                        "since launch p99 ≤ 256 µs, waits ≥ 1 ms 0.00–0.00 %, max 0 µs")
    assert "  draws in the window: 10 lock attempts, 0.0 % skipped" in lines
    assert "  since launch: 10.0 % blocking, max consecutive skips 0" in lines
    assert "  parse-thread boosts: ok 4, refused 0" in lines
    assert "  lock rows over target: none" in lines
    assert "  pacing pane=3 now=1 deferred=2 fired=3 animate=0" in lines
    assert "  pacer window=1 ticks=9 fires=4" in lines


OLD_PAINT = ("paint t={t} wall=5000 cpu=1000 rq=500 draw_wall=3000 draw_cpu=800 draw_rq=0 "
             "ours_wall=2500 ours_cpu=500 ours_rq=0 calls=4 renders=2\n")


def test_a_paint_line_without_the_draw_lock_counters_parses_them_as_none():
    log = events.parse_app_log(HEADER + OLD_PAINT.format(t=100), pid=7)
    expected = paint(100, 5000, 1000, 500, (3000, 800, 0), (2500, 500, 0), renders=2)
    expected.update(draw_waits=None, draw_wait_ns=None, draw_attempts=None, draw_skips=None)
    assert log.paints == [expected]


def test_a_paint_line_with_some_draw_lock_counters_is_still_refused():
    with pytest.raises(events.LogError, match="missing draw_skips"):
        events.parse_app_log(HEADER + OLD_PAINT.format(t=1).replace("\n", " draw_waits=1 draw_wait_ns=2 draw_attempts=3\n"),
                             pid=7)


def test_a_build_without_the_draw_lock_counters_reports_them_as_n_a():
    log = events.parse_app_log(HEADER + OLD_PAINT.format(t=0) + OLD_PAINT.format(t=1_000_000), pid=7)
    f = gl_wait.lock_figures(log, 0, 1_000_001)
    assert f["draw_waits"] is None and f["draw_attempts"] is None
    assert "draw_wait_mean_us" not in f and "draws_skipped_pct" not in f
    assert f["lock_rows_over"] == []
    lines = gl_wait.lock_lines("default", f)
    assert lines[0] == "default: draw lock wait n/a (this build writes no draw lock counters)"
    assert "  draws in the window: n/a" in lines
    assert not any(" 0 waits" in line or "0.0 ms/s" in line for line in lines)
