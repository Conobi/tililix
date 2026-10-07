"""Plain-text result tables."""

from . import stats

METRICS = (
    ("key_to_write", "key → PTY write"),
    ("key_to_paint", "key → echo painted"),
    ("ctrl_c_to_write", "Ctrl+C → PTY write"),
    ("ctrl_c_to_marker", "Ctrl+C → prompt marker"),
)


def _ms(us):
    """Microseconds as milliseconds with two decimals."""
    return f"{us / 1000:.2f}"


def render(scenario, profile, valid, total, summaries, notes, censored=None, deadline_s=None):
    """One scenario's table: a row per metric with samples (ms; median across valid runs), then notes.

    `censored` counts, per metric, the samples the runner stopped waiting for
    after `deadline_s`; they enter the percentiles at that lower bound, and
    their row says so.
    """
    lines = [
        f"== {scenario} · {profile} · {valid}/{total} runs valid",
        f"{'metric':<24}{'n':>6}{'p50':>9}{'p95':>9}{'p99':>9}{'max':>9}  (ms)",
    ]
    for key, label in METRICS:
        s = summaries.get(key)
        if s is None:
            continue
        row = f"{label:<24}{s.n:>6}{_ms(s.p50):>9}{_ms(s.p95):>9}{_ms(s.p99):>9}{_ms(s.max):>9}"
        timed_out = (censored or {}).get(key, 0)
        if timed_out:
            row += f"  ({timed_out} timed out, counted as ≥ {deadline_s:g} s)"
        lines.append(row)
    lines.extend(f"  {note}" for note in notes)
    return "\n".join(lines) + "\n"


def lock_wait_notes(lockhists):
    """A note per lock site (sorted), or why there is none."""
    if not lockhists:
        return ["lock wait: n/a (this build records no lock waits)"]
    notes = []
    for site, hist in sorted(lockhists.items()):
        total = sum(hist.buckets)
        if total == 0:
            notes.append(f"lock wait ({site}): no samples")
            continue
        p99 = stats.hist_percentile(hist.buckets, 99)
        notes.append(f"lock wait ({site}): n={total}, p99 ≤ {p99} µs, max {hist.max_us} µs")
    return notes
