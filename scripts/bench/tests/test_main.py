import pytest

from tililix_bench.__main__ import main, parse_args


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
