import pytest

from tililix_bench.injector import NO_FOCUS, Injector, input_focus, now_us, unfocus


def test_refuses_to_start_without_a_display(tmp_path, monkeypatch):
    monkeypatch.delenv("DISPLAY", raising=False)
    with pytest.raises(RuntimeError, match="cannot open the X display"):
        Injector(tmp_path / "inject.log")
    assert not (tmp_path / "inject.log").exists()


def test_the_clock_is_monotonic_microseconds():
    first = now_us()
    assert now_us() >= first
    assert first > 0


class FakeX:
    """libX11 stand-in: remembers the focus and every call."""

    def __init__(self, focus):
        self.focus, self.calls = focus, []

    def XOpenDisplay(self, name):
        self.calls.append("open")
        return 1234

    def XSetInputFocus(self, dpy, window, revert_to, time):
        self.calls.append(("set", window, revert_to, time))
        self.focus = window

    def XSync(self, dpy, discard):
        self.calls.append("sync")

    def XGetInputFocus(self, dpy, focus, revert_to):
        focus._obj.value = self.focus
        revert_to._obj.value = 0

    def XCloseDisplay(self, dpy):
        self.calls.append("close")


def test_input_focus_reports_the_focused_window():
    assert input_focus(FakeX(focus=0x400005)) == 0x400005


def test_unfocus_gives_the_focus_to_no_window():
    x = FakeX(focus=0x400005)
    assert unfocus(x)
    assert x.focus == NO_FOCUS
    assert ("set", 0, 0, 0) in x.calls and "sync" in x.calls
    assert x.calls.count("open") == x.calls.count("close")
