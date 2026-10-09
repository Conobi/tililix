"""Plain-text result tables."""

import json

from . import stats

METRICS = (
    ("key_to_write", "key → PTY write"),
    ("key_to_paint", "key → echo painted"),
    ("ctrl_c_to_write", "Ctrl+C → PTY write"),
    ("ctrl_c_to_marker", "Ctrl+C → prompt marker"),
    ("ctrl_c_to_child", "Ctrl+C → child read"),
)


def _ms(us):
    """Microseconds as milliseconds with two decimals."""
    return f"{us / 1000:.2f}"


def heading(scenario, profile, valid, total):
    """A block's first line."""
    return f"== {scenario} · {profile} · {valid}/{total} runs valid"


def render(scenario, profile, valid, total, summaries, notes, censored=None, deadline_s=None):
    """One scenario's table: a row per metric with samples (ms; median across valid runs), then notes.

    `censored` counts, per metric, the samples the runner stopped waiting for
    after `deadline_s`; they enter the percentiles at that lower bound, and
    their row says so.
    """
    lines = [
        heading(scenario, profile, valid, total),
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


def _figure(value):
    """A median with two decimals, or n/a when no valid run produced it."""
    return "n/a" if value is None else f"{value:.2f}"


def render_rows(scenario, profile, valid, total, figures, notes):
    """A block of named figures (each the median across valid runs; the unit is in the name), then notes."""
    width = max([len(name) for name in figures] + [len("figure")]) + 2
    lines = [heading(scenario, profile, valid, total), f"{'figure':<{width}}{'median':>12}"]
    lines += [f"{name:<{width}}{_figure(value):>12}" for name, value in figures.items()]
    lines.extend(f"  {note}" for note in notes)
    return "\n".join(lines) + "\n"


def write_summary(path, figures, higher_is_better=()):
    """Saves a block's medians and each one's direction for a later --baseline run; missing figures are left out."""
    data = {
        name: {"value": value, "lower_is_better": name not in higher_is_better}
        for name, value in figures.items()
        if value is not None
    }
    path.write_text(json.dumps(data, indent=1, ensure_ascii=False) + "\n")


def read_summary(path):
    """A summary written by `write_summary`."""
    return json.loads(path.read_text())


def compare_notes(current, baseline):
    """One note per figure both summaries have: the change and its within-noise verdict."""
    notes = []
    for name, now in current.items():
        then = baseline.get(name)
        if then is None:
            continue
        head = f"vs baseline, {name}: {now['value']:.2f} vs {then['value']:.2f}"
        if then["value"] == 0:
            notes.append(f"{head} (baseline 0)")
            continue
        change = (now["value"] - then["value"]) / then["value"] * 100
        notes.append(f"{head} ({change:+.1f} %), {stats.verdict(now['value'], then['value'], now['lower_is_better'])}")
    return notes


def baseline_block(current_path, baseline_path):
    """Indented comparison lines for a block, or one line saying which summary is missing."""
    try:
        current, baseline = read_summary(current_path), read_summary(baseline_path)
    except FileNotFoundError as e:
        return f"  vs baseline: no summary at {e.filename}\n"
    return "".join(f"  {note}\n" for note in compare_notes(current, baseline))


def latency_figures(summaries):
    """A latency block's p50/p95/p99 (ms) as summary figures."""
    figures = {}
    for key, label in METRICS:
        s = summaries.get(key)
        if s is None:
            continue
        for name, us in (("p50", s.p50), ("p95", s.p95), ("p99", s.p99)):
            figures[f"{label} {name} (ms)"] = us / 1000
    return figures
