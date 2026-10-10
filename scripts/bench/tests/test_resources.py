from pathlib import Path

from tililix_bench.procfs import SchedStat
from tililix_bench.resources import (
    adversary_metrics,
    adversary_notes,
    flat_note,
    hyperfine_argv,
    idle_figures,
    idle_metrics,
    kitten_argv,
    lock_notes,
    memory_metrics,
    others_note,
    sample_series,
    thread_rates,
    trace_note,
    vtebench_argv,
)


def sample(comm, run_ns, slices):
    return (comm, SchedStat(run_ns, 0, slices))


def test_thread_rates_between_two_samples():
    before = {10: sample("tililix", 0, 100), 11: sample("gmain", 0, 5), 12: sample("gone", 0, 1)}
    after = {10: sample("tililix", 600_000_000, 160), 11: sample("gmain", 0, 65), 13: sample("new", 0, 9)}
    assert thread_rates(before, after, 60.0) == {10: ("tililix", 1.0, 1.0), 11: ("gmain", 1.0, 0.0)}


def test_idle_figures_group_main_parse_and_other_threads():
    rates = {
        10: ("tililix", 2.0, 0.5),
        11: ("tililix-parse-1", 0.0, 0.0),
        12: ("tililix-parse-1", 1.0, 0.1),
        13: ("gmain", 0.5, 0.0),
        14: ("pool-0", 0.25, 0.0),
        15: ("pool-0", 0.25, 0.0),
    }
    fig = idle_figures(rates, pid=10)
    assert fig.main == (2.0, 0.5)
    assert fig.parse == (1.0, 0.1)
    assert fig.others == {"gmain": (0.5, 0.0), "pool-0": (0.5, 0.0)}
    assert others_note(fig) == "other threads: gmain 0.50/s 0.0 %, pool-0 0.50/s 0.0 %"
    assert idle_metrics(16, fig) == {
        "main wakeups/s, 16 panes": 2.0,
        "main CPU %, 16 panes": 0.5,
        "parse wakeups/s, 16 panes": 1.0,
        "all threads wakeups/s, 16 panes": 4.0,
    }


def test_a_build_without_parse_threads_reads_none():
    fig = idle_figures({10: ("tililix", 1.0, 0.0)}, pid=10)
    assert fig.parse is None
    assert idle_metrics(1, fig)["parse wakeups/s, 1 pane"] is None
    assert idle_metrics(1, fig)["all threads wakeups/s, 1 pane"] == 1.0


def test_lock_notes_name_the_run_and_the_layout():
    assert lock_notes(2, "16 panes", {}) == ["run 2, 16 panes: lock wait: n/a (this build records no lock waits)"]


def test_trace_note_rates_the_main_and_parse_threads():
    samples = {10: sample("tililix", 0, 0), 11: sample("tililix-parse-1", 0, 0), 12: sample("gmain", 0, 0)}
    assert trace_note({10: 120, 11: 6, 12: 60}, samples, pid=10, seconds=60.0) == (
        "perf trace: main thread 2.00 polls/s, parse threads 0.10 polls/s"
    )
    assert trace_note({}, samples, pid=10, seconds=60.0) == "perf trace: no thread summary found (see perf-trace.txt)"


def test_series_samples_at_a_fixed_period_and_stops_early():
    values, slept = iter([1, 2, 3, 4]), []
    assert sample_series(lambda: next(values), 3, 1.0, sleep=slept.append) == [1, 2, 3]
    assert slept == [1.0, 1.0]
    values = iter([1, 5, 9])
    assert sample_series(lambda: next(values), 3, 1.0, sleep=lambda s: None, stop=lambda v: v > 4) == [1, 5]


def test_memory_figures():
    flood = [200_000] * 10 + [204_000] * 10
    assert memory_metrics(102_400, 256_000, flood, 409_600) == {
        "PSS, 1 pane (MiB)": 100.0,
        "PSS, 16 panes (MiB)": 250.0,
        "PSS per extra pane (MiB)": 10.0,
        "PSS growth during the flood (%)": 2.0,
        "peak RSS, flood (MiB)": 400.0,
    }


def test_flat_within_noise_is_five_percent_either_way():
    assert flat_note(2.0) == "flood PSS flat within noise: yes (growth +2.0 %, limit ±5 %)"
    assert flat_note(-6.0) == "flood PSS flat within noise: no (growth -6.0 %, limit ±5 %)"


def test_tool_commands():
    assert hyperfine_argv(Path("/r/cat 100.txt"), Path("/r/h.json")) == [
        "hyperfine", "-N", "--warmup", "1", "--runs", "5", "--output=inherit", "--style", "basic",
        "--export-json", "/r/h.json", "cat '/r/cat 100.txt'",
    ]
    assert kitten_argv(Path("/r/k.txt")) == [
        "sh", "-c", 'exec kitten __benchmark__ --repetitions "$1" > "$2"', "sh", "20", "/r/k.txt",
    ]
    assert vtebench_argv(Path("/v/benchmarks"), Path("/r/v.dat")) == [
        "vtebench", "--silent", "--benchmarks", "/v/benchmarks", "--max-secs", "10", "--dat", "/r/v.dat",
    ]


def test_adversary_figures_with_queue_stats():
    queues = {(2, "reply"): (65_536, 12), (2, "events"): (8192, 3), (1, "reply"): (99, 0)}
    assert adversary_metrics("query flood", [102_400, 112_640], 204_800, queues) == {
        "query flood: peak RSS (MiB)": 200.0,
        "query flood: RSS growth (MiB)": 10.0,
        "query flood: reply queue hwm (KiB)": 64.0,
        "query flood: replies dropped": 12,
        "query flood: event queue hwm (KiB)": 8.0,
        "query flood: notifications dropped": 3,
    }
    assert adversary_notes("query flood", [102_400, 112_640], queues) == ["query flood: reply hwm ≤ 64 KiB: yes"]


def test_adversary_figures_without_queue_stats_and_an_unbounded_flood():
    rss = [102_400, 600_000, 1_100_000]
    figures = adversary_metrics("OSC flood", rss, 1_100_000, {})
    assert figures["OSC flood: reply queue hwm (KiB)"] is None
    assert figures["OSC flood: notifications dropped"] is None
    assert adversary_notes("OSC flood", rss, {}) == [
        "OSC flood: RSS passed 1024 MiB after 2 s; flood stopped (unbounded)",
        "OSC flood: queue stats n/a (this build reports none)",
    ]


def test_idle_measures_only_the_requested_pane_counts(tmp_path, monkeypatch):
    from tililix_bench import resources
    from tililix_bench.scenarios import Context

    seen = []

    def fake_window(ctx, run_dir, tag, panes):
        seen.append(panes)
        return resources.IdleFigures((float(panes), 0.0), (0.0, 0.0), {}), {}, []

    monkeypatch.setattr(resources, "_idle_window", fake_window)
    ctx = Context(binary=Path("/b"), rc=Path("/rc"), cpus=2, perf=False, idle_panes=(1, 16))
    block = resources.run_idle(ctx, tmp_path, 1, "normal")
    assert seen == [1, 16]
    assert "main wakeups/s, 16 panes − 1 pane" in block
    assert "4 panes" not in block


def test_idle_without_1_and_16_panes_skips_the_difference_row_with_a_note(tmp_path, monkeypatch):
    from tililix_bench import resources
    from tililix_bench.scenarios import Context

    def fake_window(ctx, run_dir, tag, panes):
        return resources.IdleFigures((float(panes), 0.0), (0.0, 0.0), {}), {}, []

    monkeypatch.setattr(resources, "_idle_window", fake_window)
    ctx = Context(binary=Path("/b"), rc=Path("/rc"), cpus=2, perf=False, idle_panes=(16,))
    block = resources.run_idle(ctx, tmp_path, 1, "normal")
    rows = {line.rsplit(None, 1)[0].strip(): line.split()[-1] for line in block.splitlines() if line.startswith("main")}
    assert rows["main wakeups/s, 16 panes"] == "16.00"
    assert rows[resources.DIFF_LABEL] == "n/a"
    assert f"  {resources.DIFF_LABEL}: n/a, it needs --idle-panes to include 1 and 16" in block.splitlines()
    assert not (tmp_path / "summary.json").read_text().count(resources.DIFF_LABEL)
