from tililix_bench.events import LockHist
from tililix_bench.report import lock_wait_notes, render
from tililix_bench.stats import Summary


def test_render_one_scenario():
    summaries = {
        "key_to_write": Summary(n=10, p50=1500, p95=2500, p99=3000, max=4000),
        "key_to_paint": None,
    }
    lines = render("hog", "weak", 4, 5, summaries, ["run 1 invalid: x"]).splitlines()
    assert lines[0] == "== hog · weak · 4/5 runs valid"
    assert lines[1].split() == ["metric", "n", "p50", "p95", "p99", "max", "(ms)"]
    assert lines[2].split() == ["key", "→", "PTY", "write", "10", "1.50", "2.50", "3.00", "4.00"]
    assert lines[3] == "  run 1 invalid: x"
    assert len(lines) == 4


def test_lock_wait_notes_without_histograms():
    assert lock_wait_notes({}) == ["lock wait: n/a (this build records no lock waits)"]


def test_lock_wait_notes_per_site():
    buckets = (1, 1, 1) + (0,) * 7 + (1,) + (0,) * 13
    notes = lock_wait_notes({"key": LockHist("key", 1000, buckets), "draw": LockHist("draw", 0, (0,) * 24)})
    assert notes == [
        "lock wait (draw): no samples",
        "lock wait (key): n=4, p99 ≤ 1024 µs, max 1000 µs",
    ]


def test_timed_out_cycles_are_counted_in_their_row():
    summaries = {"ctrl_c_to_marker": Summary(n=8, p50=900, p95=60_000_000, p99=60_000_000, max=60_000_000)}
    lines = render("flood", "normal", 1, 1, summaries, [], censored={"ctrl_c_to_marker": 2}, deadline_s=60)
    assert lines.splitlines()[2].endswith("  (2 timed out, counted as ≥ 60 s)")
