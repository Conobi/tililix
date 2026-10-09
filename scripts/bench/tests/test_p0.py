"""The P0 analysis: paint-line parsing, the ours/lock/GSK split and the gate."""

from tililix_bench import events, p0

HEADER = "bench v=1 pid=7\n"


def paint(t, wall, cpu, rq=0, draw=(0, 0, 0), ours=(0, 0, 0), renders=1):
    """A parsed `paint` line."""
    return {"t": t, "wall": wall, "cpu": cpu, "rq": rq, "draw_wall": draw[0], "draw_cpu": draw[1],
            "draw_rq": draw[2], "ours_wall": ours[0], "ours_cpu": ours[1], "ours_rq": ours[2], "calls": 4,
            "renders": renders}


def test_paint_lines_are_parsed_and_kept_apart_from_events():
    text = HEADER + (
        "paint t=100 wall=5000 cpu=1000 rq=500 draw_wall=3000 draw_cpu=800 draw_rq=0 "
        "ours_wall=2500 ours_cpu=500 ours_rq=0 calls=4 renders=2\n"
    )
    log = events.parse_app_log(text, pid=7)
    assert log.events == []
    assert log.paints == [paint(100, 5000, 1000, 500, (3000, 800, 0), (2500, 500, 0), renders=2)]


def test_split_attributes_sleep_to_ours_lock_and_gsk():
    # Phase sleeps 3500; draw sleeps 2200 of it, ours 2000 of that.
    assert p0.split_paint(paint(0, 5000, 1000, 500, (3000, 800, 0), (2500, 500, 0))) == (3500, 2000, 200, 1300)


def test_cpu_and_runqueue_never_count_as_blocked():
    assert p0.split_paint(paint(0, 1000, 700, 400)) == (0, 0, 0, 0)


def test_gate_trips_on_the_p95_alone():
    paints = [paint(i * 10_000, 3000, 0) for i in range(100)]  # 3 ms asleep per frame
    quiet = p0.analyse(paints, window_us=10_000_000)  # 3 % of 10 s
    assert quiet["blocked_ms_p95"] == 3.0 and quiet["blocked_wall_pct"] < 10
    assert quiet["gate_tripped"]


def test_gate_trips_on_the_wall_share_alone():
    paints = [paint(i * 1000, 1500, 0) for i in range(1000)]  # 1.5 ms asleep per frame
    figures = p0.analyse(paints, window_us=10_000_000)  # 15 % of 10 s
    assert figures["blocked_ms_p95"] < p0.GATE_P95_MS and figures["blocked_wall_pct"] > p0.GATE_WALL_PCT
    assert figures["gate_tripped"]


def test_gate_holds_under_both_bounds():
    paints = [paint(i * 10_000, 1500, 0) for i in range(100)]
    assert not p0.analyse(paints, window_us=10_000_000)["gate_tripped"]


def test_samples_are_placed_inside_or_outside_paint_phases():
    paints = [paint(1000, 500, 0), paint(3000, 500, 0)]
    samples = [(1200, "S", "__futex_wait", "futex"), (2000, "S", "do_sys_poll", "poll"), (3100, "R", "-", "running")]
    figures = p0.sample_figures(samples, paints, (0, 10_000))
    assert figures["samples"] == 3
    assert round(figures["in_paint_pct"], 1) == 66.7
    assert figures["sleep_in_paint_top_pct_of_all"] == [["S __futex_wait [futex]", 33.33]]
    assert figures["sleep_outside_paint_top_pct_of_all"] == [["S do_sys_poll [poll]", 33.33]]
