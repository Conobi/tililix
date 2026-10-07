from tililix_bench.tools import detect, missing_required, skip_reason, table, xtst_available


def which_of(*present):
    return lambda name: f"/usr/bin/{name}" if name in present else None


BASE = ("Xvfb", "xdotool", "dbus-run-session")


def test_scenarios_needing_stress_ng_are_skipped_without_it():
    found = detect(which_of(*BASE))
    assert skip_reason("flood", found) is None
    assert skip_reason("smoke", found) is None
    assert skip_reason("hog", found) == "hog: skipped, stress-ng not found (install: sudo pacman -S stress-ng)"
    assert skip_reason("flood-hog", found).startswith("flood-hog: skipped, stress-ng not found")


def test_nothing_is_skipped_with_stress_ng():
    found = detect(which_of(*BASE, "stress-ng"))
    assert skip_reason("hog", found) is None
    assert skip_reason("flood-hog", found) is None


def test_required_tools_are_reported():
    assert missing_required(detect(which_of("xdotool"))) == ["Xvfb", "dbus-run-session"]
    assert missing_required(detect(which_of(*BASE))) == []


def test_the_table_lists_missing_tools_with_their_install_command():
    text = table(detect(which_of(*BASE)))
    assert "/usr/bin/xdotool" in text
    assert "missing (install: sudo pacman -S stress-ng)" in text
    assert "vtebench" in text and "hyperfine" in text and "kitty" in text


def test_xtst_needs_both_libraries():
    assert xtst_available(lambda name: f"lib{name}.so")
    assert not xtst_available(lambda name: None if name == "Xtst" else f"lib{name}.so")
