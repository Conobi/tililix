import pytest

from tililix_bench.injector import Injector, now_us


def test_refuses_to_start_without_a_display(tmp_path, monkeypatch):
    monkeypatch.delenv("DISPLAY", raising=False)
    with pytest.raises(RuntimeError, match="cannot open the X display"):
        Injector(tmp_path / "inject.log")
    assert not (tmp_path / "inject.log").exists()


def test_the_clock_is_monotonic_microseconds():
    first = now_us()
    assert now_us() >= first
    assert first > 0
