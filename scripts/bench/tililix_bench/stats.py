"""Percentiles over latency samples (microseconds)."""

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
