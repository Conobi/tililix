import pytest

from tililix_bench.stats import (
    Censored,
    Summary,
    across_runs,
    count_censored,
    growth_pct,
    hist_percentile,
    medians,
    percentile,
    summarize,
    verdict,
)


def test_nearest_rank_percentile():
    values = list(range(1, 101))
    assert percentile(values, 95) == 95
    assert percentile(values, 99) == 99
    assert percentile([4, 1, 3, 2], 50) == 2
    assert percentile([5], 99) == 5


def test_percentile_needs_samples_and_a_valid_rank():
    with pytest.raises(ValueError, match="no samples"):
        percentile([], 50)
    with pytest.raises(ValueError, match="outside"):
        percentile([1], 0)


def test_summary_of_one_run():
    assert summarize([10, 20, 30, 40]) == Summary(n=4, p50=20, p95=40, p99=40, max=40)


def test_runs_combine_by_median_of_their_figures():
    combined = across_runs([[1, 2, 3], [10, 20, 30], [4, 5, 6], []])
    assert combined.n == 9
    assert combined.p50 == 5
    assert combined.max == 6
    assert across_runs([[], []]) is None


def test_histogram_percentile_is_the_bucket_upper_bound():
    buckets = (0, 0, 3, 1)
    assert hist_percentile(buckets, 50) == 4
    assert hist_percentile(buckets, 99) == 8
    assert hist_percentile((2,), 99) == 1
    with pytest.raises(ValueError, match="no samples"):
        hist_percentile((0, 0), 50)


def test_a_censored_sample_counts_as_its_lower_bound():
    assert Censored(60) == 60
    assert percentile([1, Censored(60), 2], 100) == 60
    assert count_censored([[1, Censored(60)], [Censored(70)]]) == 2


def test_within_noise_is_five_percent_of_the_baseline_median():
    assert verdict(104, 100) == "within noise"
    assert verdict(105, 100) == "within noise"
    assert verdict(95, 100) == "within noise"
    assert verdict(106, 100) == "worse"
    assert verdict(94, 100) == "better"
    assert verdict(94, 100, lower_is_better=False) == "worse"
    with pytest.raises(ValueError):
        verdict(1, 0)


def test_medians_skip_missing_figures():
    runs = [{"a": 1.0, "b": None}, {"a": 3.0, "b": 4.0}, {"a": 2.0}]
    assert medians(runs) == {"a": 2.0, "b": 4.0}
    assert medians([{"c": None}]) == {"c": None}


def test_growth_compares_the_last_window_with_the_first():
    assert growth_pct([100] * 10 + [102] * 10, window=10) == 2.0
    assert growth_pct([100, 100, 99, 99], window=2) == -1.0
    with pytest.raises(ValueError):
        growth_pct([1, 2, 3], window=2)
