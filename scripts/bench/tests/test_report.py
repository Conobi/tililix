from tililix_bench.events import LockHist
from tililix_bench.report import (
    baseline_block,
    compare_notes,
    latency_figures,
    lock_wait_notes,
    read_summary,
    render,
    render_rows,
    write_summary,
)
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


def test_render_rows_prints_medians_and_n_a():
    figures = {"main wakeups/s, 1 pane": 3.25, "parse wakeups/s, 1 pane": None}
    lines = render_rows("idle", "weak", 5, 5, figures, ["run 1: x"]).splitlines()
    assert lines[0] == "== idle · weak · 5/5 runs valid"
    assert lines[1].split() == ["figure", "median"]
    assert lines[2].startswith("main wakeups/s, 1 pane") and lines[2].split()[-1] == "3.25"
    assert lines[3].split()[-1] == "n/a"
    assert lines[4] == "  run 1: x"


def test_summaries_round_trip_and_drop_missing_figures(tmp_path):
    path = tmp_path / "summary.json"
    write_summary(path, {"a (ms)": 1.5, "b (MB/s)": 9.0, "c": None}, higher_is_better={"b (MB/s)"})
    assert read_summary(path) == {
        "a (ms)": {"value": 1.5, "lower_is_better": True},
        "b (MB/s)": {"value": 9.0, "lower_is_better": False},
    }


def test_compare_notes_apply_the_within_noise_rule():
    current = {
        "a (ms)": {"value": 104.0, "lower_is_better": True},
        "b (MB/s)": {"value": 50.0, "lower_is_better": False},
        "new": {"value": 1.0, "lower_is_better": True},
        "zero": {"value": 1.0, "lower_is_better": True},
    }
    baseline = {
        "a (ms)": {"value": 100.0, "lower_is_better": True},
        "b (MB/s)": {"value": 100.0, "lower_is_better": False},
        "zero": {"value": 0.0, "lower_is_better": True},
    }
    assert compare_notes(current, baseline) == [
        "vs baseline, a (ms): 104.00 vs 100.00 (+4.0 %), within noise",
        "vs baseline, b (MB/s): 50.00 vs 100.00 (-50.0 %), worse",
        "vs baseline, zero: 1.00 vs 0.00 (baseline 0)",
    ]


def test_a_missing_baseline_summary_is_said_not_raised(tmp_path):
    write_summary(tmp_path / "now.json", {"a": 1.0})
    assert baseline_block(tmp_path / "now.json", tmp_path / "absent.json") == (
        f"  vs baseline: no summary at {tmp_path / 'absent.json'}\n"
    )


def test_latency_figures_are_milliseconds():
    figures = latency_figures({"key_to_write": Summary(n=4, p50=1000, p95=2000, p99=3000, max=4000), "x": None})
    assert figures == {
        "key → PTY write p50 (ms)": 1.0,
        "key → PTY write p95 (ms)": 2.0,
        "key → PTY write p99 (ms)": 3.0,
    }


def test_the_child_side_ctrl_c_row():
    from tililix_bench.report import latency_figures, render
    from tililix_bench.stats import Summary

    s = {"ctrl_c_to_child": Summary(n=120, p50=1000, p95=2000, p99=3000, max=4000)}
    out = render("hog-probe", "normal", 1, 1, s, [])
    row = next(line for line in out.splitlines() if line.startswith("Ctrl+C → child read"))
    assert row.split()[-5:] == ["120", "1.00", "2.00", "3.00", "4.00"]
    assert latency_figures(s)["Ctrl+C → child read p99 (ms)"] == 3.0
