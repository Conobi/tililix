import json

import pytest

from tililix_bench.throughput import hyperfine_median_s, kitten_rates, vtebench_medians_ms, write_text_file


def test_hyperfine_median_of_the_single_command():
    text = json.dumps({"results": [{"command": "cat f", "mean": 1.1, "median": 1.0, "times": [1.0, 1.2]}]})
    assert hyperfine_median_s(text) == 1.0
    with pytest.raises(ValueError, match="one hyperfine result"):
        hyperfine_median_s(json.dumps({"results": []}))


def test_vtebench_medians_per_benchmark():
    assert vtebench_medians_ms("one two \n1 3 \n2 2 \n3 _ \n") == {"one": 2.0, "two": 2.5}
    with pytest.raises(ValueError):
        vtebench_medians_ms("")


def test_kitten_rates_from_its_summary():
    text = (
        "Results:\n"
        "  Only ASCII chars          : 1.234s     @ \x1b[32m81.0   \x1b[m MB/s\n"
        "  CSI codes with few chars  : 812.5ms    @ \x1b[32m123.4  \x1b[m MB/s\n"
    )
    assert kitten_rates(text) == {"Only ASCII chars": 81.0, "CSI codes with few chars": 123.4}


def test_the_cat_file_is_text_of_the_exact_size(tmp_path):
    path = tmp_path / "cat.txt"
    write_text_file(path, 10_000)
    data = path.read_bytes()
    assert len(data) == 10_000
    assert b"\x1b[31m" in data
    assert all(32 <= b < 127 or b in (0x0A, 0x1B) for b in data)
    assert max(len(line.replace(b"\x1b[31m", b"").replace(b"\x1b[0m", b"")) for line in data.split(b"\n")) <= 79
