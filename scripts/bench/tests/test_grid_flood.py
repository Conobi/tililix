"""The grid flood bench: counters read from paint lines, the flood window, per-run figures, the verdict."""

import subprocess
import tomllib
from pathlib import Path

import pytest

from tililix_bench import events, grid_flood, matching

KIT = Path(__file__).resolve().parents[1]
HEADER = "bench v=1 pid=7\n"


def paint(t, ours_cpu, attempts, hold_ns, grid, renders=1, skips=0, holds=None, longest=None):
    """One `paint` line with cumulative lock attempts/skips, hold ns, hold count (default: the
    attempts not skipped), the longest hold since the previous line and grid bytes."""
    holds = attempts - skips if holds is None else holds
    longest = 0 if longest is None else longest
    return (f"paint t={t} wall=900 cpu=800 rq=0 draw_wall=700 draw_cpu=600 draw_rq=0 ours_wall=500 "
            f"ours_cpu={ours_cpu} ours_rq=0 calls=1 renders={renders} draw_waits=0 draw_wait_ns=0 "
            f"draw_attempts={attempts} draw_skips={skips} draw_hold_ns={hold_ns} draw_holds={holds} "
            f"draw_hold_max_ns={longest} grid_bytes={grid}\n")


def framestats(frames, cpu_us):
    """The pane's `framestats` line: `frames` frames, `cpu_us` CPU in all."""
    rest = " ".join(f"{k}=0" for k in events.FRAMESTATS_KEYS[2:])
    return f"framestats pane=1 frames={frames} cpu_us={cpu_us} {rest}\n"


FLOOD_END = 1001 + 40 * 16_667


def flood_log(frames=40, grid_per_frame=16_000, holds_ns=None):
    """A log with a paint before the flood, `frames` drawn frames inside it (one lock hold each,
    50 µs unless `holds_ns` lists them), the two markers and the pane's framestats."""
    holds_ns = [50_000] * frames if holds_ns is None else holds_ns
    lines = [paint(500, 0, 0, 0, 0), "marker t=1000 pane=1\n"]
    for i in range(frames):
        lines.append(paint(1001 + i * 16_667, 100 + i, i + 1, sum(holds_ns[: i + 1]), (i + 1) * grid_per_frame,
                           longest=holds_ns[i]))
    lines.append(f"marker t={1001 + frames * 16_667} pane=1\n")
    lines.append(framestats(50, 60_000))
    return HEADER + "".join(lines)


def figures_of(text):
    log = events.parse_app_log(text)
    return grid_flood.run_figures(log, grid_flood.paint_extras(text), grid_flood.flood_window(log))


def test_paint_extras_reads_the_counters():
    assert grid_flood.paint_extras(HEADER + paint(5, 1, 2, 300, 4096, longest=200)) == {
        5: {"draw_hold_ns": 300, "draw_holds": 2, "draw_hold_max_ns": 200, "grid_bytes": 4096}}


def test_a_paint_line_without_the_counters_is_refused():
    old = "paint t=5 wall=1 cpu=1 rq=0 draw_wall=0 draw_cpu=0 draw_rq=0 ours_wall=0 ours_cpu=0 ours_rq=0 calls=0 renders=0\n"
    with pytest.raises(events.LogError, match="draw_hold_ns"):
        grid_flood.paint_extras(HEADER + old)


def test_the_flood_window_is_pane_1s_first_two_markers():
    log = events.parse_app_log(flood_log())
    assert grid_flood.flood_window(log) == (1000, FLOOD_END)
    with pytest.raises(matching.InvalidRun, match="1 flood markers"):
        grid_flood.flood_window(events.parse_app_log(HEADER + "marker t=1 pane=1\n"))


def test_run_figures_over_the_flood():
    f = figures_of(flood_log())
    assert f["frames"] == 40
    assert f["frame_cpu_p95_us"] == 137  # nearest rank: the 38th of 100..139
    assert f["framestats_cpu_mean_us"] == pytest.approx(1200.0)
    assert f["hold_median_us"] == pytest.approx(50.0)
    assert f["hold_p95_us"] == pytest.approx(50.0)
    assert f["hold_max_us"] == pytest.approx(50.0)
    assert f["hold_mean_us"] == pytest.approx(50.0)
    # Bytes over the flood window (markers), not from the last paint line before it.
    assert f["grid_bytes_per_s"] == pytest.approx(40 * 16_000 / ((FLOOD_END - 1000) / 1e6))


def test_one_preempted_hold_moves_the_mean_but_not_the_median():
    holds = [50_000] * 39 + [2_000_000]
    f = figures_of(flood_log(holds_ns=holds))
    assert f["hold_median_us"] == pytest.approx(50.0)
    assert f["hold_p95_us"] == pytest.approx(50.0)
    assert f["hold_max_us"] == pytest.approx(2000.0)
    assert f["hold_mean_us"] == pytest.approx(sum(holds) / 40 / 1000)


def test_a_phase_with_two_holds_counts_their_mean():
    lines = [paint(500, 0, 0, 0, 0), "marker t=1000 pane=1\n"]
    for i in range(40):
        lines.append(paint(1001 + i * 16_667, 100, 2 * (i + 1), (i + 1) * 100_000, 0, longest=60_000))
    lines.append(f"marker t={FLOOD_END} pane=1\n")
    f = figures_of(HEADER + "".join(lines) + framestats(1, 1))
    assert f["hold_median_us"] == pytest.approx(50.0)
    assert f["hold_max_us"] == pytest.approx(60.0)


def test_too_few_frames_or_no_lock_hold_is_invalid():
    with pytest.raises(matching.InvalidRun, match="drawn frames"):
        figures_of(flood_log(frames=10))
    with pytest.raises(matching.InvalidRun, match="lock hold"):
        figures_of(flood_log(holds_ns=[0] * 40))


def figures(p95, hold, grid, mean_hold=None):
    """One run's figures: frame CPU p95, median lock hold, grid bytes/s."""
    return {"frames": 100, "frame_cpu_p95_us": p95, "frame_cpu_mean_us": p95 / 2, "framestats_cpu_mean_us": p95 / 2,
            "hold_median_us": hold, "hold_p95_us": 2 * hold, "hold_max_us": 10 * hold,
            "hold_mean_us": hold if mean_hold is None else mean_hold, "grid_bytes_per_s": grid, "flood_s": 2.0}


def test_the_verdict_gates_on_the_median_hold_at_ten_percent():
    base = [figures(1000, 50.0, 0)] * 3
    ok = grid_flood.verdict({"grid": [figures(1100, 55.0, 9e6, mean_hold=90.0)] * 3, "nogrid": base, "control": base})
    assert ok["pass"] and ok["ratios"]["frame_cpu_p95_us"] == pytest.approx(1.10)
    assert ok["ratios"]["hold_median_us"] == pytest.approx(1.10)
    assert ok["info"]["hold_mean_us"] == pytest.approx(1.8)  # reported, never gated
    bad = grid_flood.verdict({"grid": [figures(1000, 56.0, 9e6)] * 3, "nogrid": base, "control": base})
    assert not bad["pass"]


def test_the_control_pair_reports_run_to_run_noise():
    base = [figures(1000, 50.0, 0)] * 3
    noisy = [figures(1080, 46.0, 0, mean_hold=60.0)] * 3
    result = grid_flood.verdict({"grid": [figures(1000, 50.0, 9e6)] * 3, "nogrid": base, "control": noisy})
    assert result["noise"]["frame_cpu_p95_us"] == pytest.approx(1.08)
    assert result["noise"]["hold_median_us"] == pytest.approx(0.92)
    assert result["noise"]["hold_mean_us"] == pytest.approx(1.2)
    assert result["pass"]
    text = grid_flood.report(result)
    assert "control / nogrid" in text and "PASS" in text


def test_a_pair_that_does_not_isolate_the_grid_is_refused():
    base = [figures(1000, 50.0, 0)]
    with pytest.raises(matching.InvalidRun, match="grid"):
        grid_flood.verdict({"grid": [figures(1000, 50.0, 9e6)], "nogrid": [figures(1000, 50.0, 4096)], "control": base})
    with pytest.raises(matching.InvalidRun, match="grid"):
        grid_flood.verdict({"grid": [figures(1000, 50.0, 0)], "nogrid": base, "control": base})
    with pytest.raises(matching.InvalidRun, match="grid"):
        grid_flood.verdict({"grid": [figures(1000, 50.0, 9e6)], "nogrid": base, "control": [figures(1000, 50.0, 1)]})


def test_runs_alternate_grid_baseline_and_control():
    assert [name for name, _ in grid_flood.CONFIGS] == ["grid", "nogrid", "control"]
    assert dict(grid_flood.CONFIGS)["control"] == dict(grid_flood.CONFIGS)["nogrid"] == "flood_nogrid.glsl"


def test_the_config_runs_one_shader_with_animation_off():
    config = tomllib.loads(grid_flood.config_text(Path("/x/flood_grid.glsl")))
    assert config["default_profile"] == "flood"
    assert config["profiles"]["flood"] == {"custom_shaders": ["/x/flood_grid.glsl"], "custom_shader_animation": False}


def test_the_flood_marks_its_start_then_repeats_seq():
    script = grid_flood.flood_script(20)
    assert script.index("echo TILILIX_BENCH_MARKER") < script.index("seq 1000000")
    assert "$(seq 20)" in script


@pytest.mark.parametrize("args, message", [(["--runs", "9"], "--runs must be 1-5"), (["--repeat", "0"], "--repeat must be 1-50"),
                                           (["--bogus"], "unknown option --bogus")])
def test_the_script_refuses_bad_arguments_before_building(args, message):
    done = subprocess.run([str(KIT / "grid-flood.sh"), *args], capture_output=True, text=True, timeout=10)
    assert done.returncode == 2 and message in done.stderr
