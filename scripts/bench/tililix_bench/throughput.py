"""Outputs of the throughput tools, and the file the `cat` benchmark prints.

hyperfine and vtebench write their figures to files the runner names;
`kitten __benchmark__` sends its data through the controlling TTY and its
summary to stdout, which the runner redirects to a file.
"""

import json
import re
import statistics

# "  <description> : <duration> @ ESC[32m<rate> ESC[m MB/s", kitty's own format (colour is unconditional).
_KITTEN_ROW = re.compile(r"^\s+(?P<desc>\S.*?)\s*:\s*\S+\s*@\s*\x1b\[32m(?P<rate>[\d.]+)\s*\x1b\[m\s*MB/s\s*$")
LINE_WIDTH = 79


def hyperfine_median_s(text):
    """Median wall time (s) of the single command in a `hyperfine --export-json` file."""
    results = json.loads(text)["results"]
    if len(results) != 1:
        raise ValueError(f"expected one hyperfine result, found {len(results)}")
    return float(results[0]["median"])


def vtebench_medians_ms(text):
    """Median sample (ms) per benchmark of a `vtebench --dat` file: a header of names,
    then one row per sample, `_` where a benchmark has fewer samples."""
    lines = text.splitlines()
    if not lines:
        raise ValueError("empty vtebench dat file")
    names = lines[0].split()
    samples = {name: [] for name in names}
    for line in lines[1:]:
        for name, cell in zip(names, line.split()):
            if cell != "_":
                samples[name].append(float(cell))
    return {name: statistics.median(values) for name, values in samples.items() if values}


def kitten_rates(text):
    """MB/s per benchmark from `kitten __benchmark__`'s summary."""
    return {m["desc"]: float(m["rate"]) for m in map(_KITTEN_ROW.match, text.splitlines()) if m}


def write_text_file(path, size):
    """Writes exactly `size` bytes of 79-column text with every fourth line in colour (SGR),
    so `cat` exercises plain and styled cells."""
    words = b"the quick brown fox jumps over the lazy dog 0123456789 "
    plain = (words * 2)[:LINE_WIDTH] + b"\n"
    colour = b"\x1b[31m" + plain[:-1] + b"\x1b[0m\n"
    block = (plain * 3 + colour) * 1024
    with open(path, "wb") as f:
        left = size
        while left:
            chunk = block[:left]
            f.write(chunk)
            left -= len(chunk)
