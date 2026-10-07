"""Percentiles, medians across runs and the spec's within-noise rule."""

import math
import statistics
from dataclasses import dataclass


class Censored(int):
    """A sample known only to be at least this many µs: the runner stopped waiting.

    It sorts and compares as its lower bound, so percentiles that reach it read
    as "at least"; the report says how many samples of a row are censored.
    """


def count_censored(per_run):
    """How many samples across runs are censored."""
    return sum(isinstance(v, Censored) for run in per_run for v in run)


def percentile(values, p):
    """Nearest-rank percentile: the smallest sample with at least p % of the samples at or below it."""
    if not values:
        raise ValueError("percentile of no samples")
    if not 0 < p <= 100:
        raise ValueError(f"p={p} outside (0, 100]")
    ordered = sorted(values)
    return ordered[math.ceil(p / 100 * len(ordered)) - 1]


@dataclass(frozen=True)
class Summary:
    """A metric's figures. Across runs, each figure is the median of the runs' figures and n is the total."""

    n: int
    p50: float
    p95: float
    p99: float
    max: float


def summarize(values):
    """Figures of one run's samples."""
    return Summary(
        n=len(values),
        p50=percentile(values, 50),
        p95=percentile(values, 95),
        p99=percentile(values, 99),
        max=max(values),
    )


def across_runs(per_run):
    """Combines runs (runs without samples are ignored); None when no run has samples."""
    runs = [summarize(v) for v in per_run if v]
    if not runs:
        return None
    return Summary(
        n=sum(r.n for r in runs),
        p50=statistics.median(r.p50 for r in runs),
        p95=statistics.median(r.p95 for r in runs),
        p99=statistics.median(r.p99 for r in runs),
        max=statistics.median(r.max for r in runs),
    )


def hist_percentile(buckets, p):
    """Upper bound (µs) of the power-of-two bucket that holds the nearest-rank percentile."""
    total = sum(buckets)
    if total == 0:
        raise ValueError("histogram with no samples")
    rank = math.ceil(p / 100 * total)
    seen = 0
    for k, count in enumerate(buckets):
        seen += count
        if seen >= rank:
            return 1 << k
    raise AssertionError("unreachable: rank never exceeds the total")


# Within noise: the median of the runs is within 5 % of the baseline median.
NOISE = 0.05


def verdict(current, baseline, lower_is_better=True, tolerance=NOISE):
    """'within noise', 'better' or 'worse' for a median against the baseline median (which must not be 0)."""
    if baseline == 0:
        raise ValueError("a baseline of 0 has no relative noise band")
    change = (current - baseline) / baseline
    if abs(change) <= tolerance:
        return "within noise"
    return "better" if (change < 0) == lower_is_better else "worse"


def medians(per_run):
    """Median of each figure across runs, ignoring runs where it is None; None when no run has it."""
    names = dict.fromkeys(name for run in per_run for name in run)
    result = {}
    for name in names:
        values = [run[name] for run in per_run if run.get(name) is not None]
        result[name] = statistics.median(values) if values else None
    return result


def growth_pct(samples, window):
    """Change (%) from the median of the first `window` samples to the median of the last `window`."""
    if len(samples) < 2 * window:
        raise ValueError(f"{len(samples)} samples, need at least {2 * window}")
    first = statistics.median(samples[:window])
    last = statistics.median(samples[-window:])
    return (last - first) / first * 100
