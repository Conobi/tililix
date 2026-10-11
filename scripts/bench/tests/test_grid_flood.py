"""The grid flood bench: counters read from paint lines, the flood window, per-run figures, the verdict."""

import subprocess
import tomllib
from pathlib import Path

import pytest

from tililix_bench import events, grid_flood, matching

KIT = Path(__file__).resolve().parents[1]
HEADER = "bench v=1 pid=7\n"


def paint(t, ours_cpu, attempts, hold_ns, grid, renders=1, skips=0):
    """One `paint` line with cumulative lock attempts/skips, hold ns and grid bytes."""
    return (f"paint t={t} wall=900 cpu=800 rq=0 draw_wall=700 draw_cpu=600 draw_rq=0 ours_wall=500 "
            f"ours_cpu={ours_cpu} ours_rq=0 calls=1 renders={renders} draw_waits=0 draw_wait_ns=0 "
            f"draw_attempts={attempts} draw_skips={skips} draw_hold_ns={hold_ns} grid_bytes={grid}\n")


def flood_log(frames=40, grid_per_frame=16_000, hold_per_frame=50_000):
    """A log with a paint before the flood, `frames` drawn frames inside it, and the two markers."""
    lines = [paint(500, 0, 0, 0, 0), "marker t=1000 pane=1\n"]
    for i in range(frames):
        lines.append(paint(1001 + i * 16_667, 100 + i, i + 1, (i + 1) * hold_per_frame, (i + 1) * grid_per_frame))
    lines.append(f"marker t={1001 + frames * 16_667} pane=1\n")
    return HEADER + "".join(lines)


def test_paint_extras_reads_the_two_counters():
    assert grid_flood.paint_extras(HEADER + paint(5, 1, 2, 300, 4096)) == {5: {"draw_hold_ns": 300, "grid_bytes": 4096}}


def test_a_paint_line_without_the_counters_is_refused():
    old = "paint t=5 wall=1 cpu=1 rq=0 draw_wall=0 draw_cpu=0 draw_rq=0 ours_wall=0 ours_cpu=0 ours_rq=0 calls=0 renders=0\n"
    with pytest.raises(events.LogError, match="draw_hold_ns"):
        grid_flood.paint_extras(HEADER + old)


def test_the_flood_window_is_pane_1s_first_two_markers():
    log = events.parse_app_log(flood_log())
    assert grid_flood.flood_window(log) == (1000, 1001 + 40 * 16_667)
    with pytest.raises(matching.InvalidRun, match="1 flood markers"):
        grid_flood.flood_window(events.parse_app_log(HEADER + "marker t=1 pane=1\n"))


def test_run_figures_over_the_flood():
    text = flood_log()
    log = events.parse_app_log(text)
    f = grid_flood.run_figures(log, grid_flood.paint_extras(text), grid_flood.flood_window(log))
    span_s = (1001 + 39 * 16_667 - 500) / 1e6
    assert f["frames"] == 40
    assert f["frame_cpu_p95_us"] == 137  # nearest rank: the 38th of 100..139
    assert f["hold_mean_us"] == pytest.approx(50.0)
    assert f["grid_bytes_per_s"] == pytest.approx(40 * 16_000 / span_s)


def test_too_few_frames_or_no_lock_hold_is_invalid():
    text = flood_log(frames=10)
    log = events.parse_app_log(text)
    with pytest.raises(matching.InvalidRun, match="drawn frames"):
        grid_flood.run_figures(log, grid_flood.paint_extras(text), grid_flood.flood_window(log))
    no_hold = flood_log(hold_per_frame=0)
    log = events.parse_app_log(no_hold)
    with pytest.raises(matching.InvalidRun, match="lock hold"):
        grid_flood.run_figures(log, grid_flood.paint_extras(no_hold), grid_flood.flood_window(log))


def figures(p95, hold, grid):
    return {"frames": 100, "frame_cpu_p95_us": p95, "frame_cpu_mean_us": p95 / 2, "hold_mean_us": hold,
            "grid_bytes_per_s": grid, "flood_s": 2.0}


def test_the_verdict_passes_at_ten_percent_and_fails_above():
    base = [figures(1000, 50.0, 0)] * 3
    ok = grid_flood.verdict({"grid": [figures(1100, 55.0, 9e6)] * 3, "nogrid": base})
    assert ok["pass"] and ok["ratios"]["frame_cpu_p95_us"] == pytest.approx(1.10)
    bad = grid_flood.verdict({"grid": [figures(1000, 56.0, 9e6)] * 3, "nogrid": base})
    assert not bad["pass"]


def test_a_pair_that_does_not_isolate_the_grid_is_refused():
    with pytest.raises(matching.InvalidRun, match="grid"):
        grid_flood.verdict({"grid": [figures(1000, 50.0, 9e6)], "nogrid": [figures(1000, 50.0, 4096)]})
    with pytest.raises(matching.InvalidRun, match="grid"):
        grid_flood.verdict({"grid": [figures(1000, 50.0, 0)], "nogrid": [figures(1000, 50.0, 0)]})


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
