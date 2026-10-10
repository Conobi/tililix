import pytest

from tililix_bench.__main__ import build_line, main, parse_args


def test_default_arguments():
    args = parse_args([])
    assert args.scenario_names == ["flood", "hog", "flood-hog"]
    assert args.runs == 5
    assert args.profile == "normal"
    assert not args.smoke
    assert not args.private_display


def test_unknown_scenarios_are_refused():
    with pytest.raises(SystemExit):
        parse_args(["--scenarios", "flood,typo"])


def test_refuses_to_run_outside_bench_sh(capsys):
    assert main(["--smoke"]) == 2
    assert "run through scripts/bench/bench.sh" in capsys.readouterr().err


def test_resource_scenarios_are_accepted_by_name():
    assert parse_args(["--scenarios", "idle,memory,throughput,adversary"]).scenario_names == [
        "idle", "memory", "throughput", "adversary",
    ]


def test_smoke_is_still_not_a_scenario_name():
    with pytest.raises(SystemExit):
        parse_args(["--scenarios", "smoke"])


def test_vtebench_benchmarks_is_a_path_argument():
    args = parse_args(["--scenarios", "throughput", "--vtebench-benchmarks", "/v/b"])
    assert args.scenario_names == ["throughput"]
    assert str(args.vtebench_benchmarks) == "/v/b"


def test_baseline_is_a_directory_argument():
    assert parse_args([]).baseline is None
    assert str(parse_args(["--baseline", "/b"]).baseline) == "/b"


def test_shipped_runs_only_what_needs_no_bench_log():
    assert parse_args(["--shipped", "--scenarios", "hog-probe,idle,memory"]).shipped
    with pytest.raises(SystemExit):
        parse_args(["--shipped", "--scenarios", "flood-hog"])
    with pytest.raises(SystemExit):
        parse_args(["--shipped", "--smoke"])


def test_hog_probe_also_runs_on_a_bench_build():
    assert parse_args(["--scenarios", "hog-probe"]).scenario_names == ["hog-probe"]


def test_idle_panes_default_and_override():
    assert parse_args([]).idle_panes == (1, 4, 16)
    assert parse_args(["--idle-panes", "1,16"]).idle_panes == (1, 16)


@pytest.mark.parametrize("good,counts", [("16", (16,)), ("4,16", (4, 16)), ("1,4", (1, 4)), ("1", (1,))])
def test_idle_panes_need_not_include_1_or_16(good, counts):
    assert parse_args(["--idle-panes", good]).idle_panes == counts


@pytest.mark.parametrize("bad", ["1,3,16", "a,16", "0,1,16", "32", "1,32", "", "16,16"])
def test_idle_panes_are_distinct_powers_of_two_up_to_16(bad):
    with pytest.raises(SystemExit):
        parse_args(["--idle-panes", bad])


def test_the_report_names_the_build():
    assert build_line(True) == "build: shipped release, no bench feature\n"
    assert build_line(False) == "build: bench feature (instrumented)\n"
