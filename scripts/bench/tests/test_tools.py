from tililix_bench.tools import detect, missing_required, skip_reason, table, throughput_skips, xtst_available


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


def test_resource_scenarios_need_no_extra_tool():
    found = detect(which_of(*BASE))
    for name in ("idle", "memory", "adversary"):
        assert skip_reason(name, found) is None


def test_throughput_skips_each_missing_tool_and_the_scenario_when_none_is_left():
    found = detect(which_of(*BASE))
    skips = throughput_skips(found, None)
    assert skips["hyperfine"] == "throughput: hyperfine skipped, not found (install: sudo pacman -S hyperfine)"
    assert skips["kitten"] == "throughput: kitten __benchmark__ skipped, kitten not found (install: sudo pacman -S kitty)"
    assert skips["vtebench"].startswith("throughput: vtebench skipped, not found (install: cargo install")
    assert skip_reason("throughput", found) == "throughput: skipped, none of hyperfine, kitten, vtebench can run here"


def test_vtebench_needs_its_benchmark_directory(tmp_path):
    found = detect(which_of(*BASE, "vtebench", "hyperfine", "kitten"))
    assert throughput_skips(found, None)["vtebench"] == (
        "throughput: vtebench skipped, no benchmark directory "
        "(clone https://github.com/alacritty/vtebench and pass --vtebench-benchmarks <clone>/benchmarks)"
    )
    assert throughput_skips(found, tmp_path / "absent")["vtebench"] == (
        f"throughput: vtebench skipped, {tmp_path / 'absent'} is not a directory"
    )
    assert throughput_skips(found, tmp_path) == {"hyperfine": None, "kitten": None, "vtebench": None}
    assert skip_reason("throughput", found) is None


def test_the_probe_scenario_needs_stress_ng():
    assert skip_reason("hog-probe", detect(which_of(*BASE))) == (
        "hog-probe: skipped, stress-ng not found (install: sudo pacman -S stress-ng)"
    )
    assert skip_reason("hog-probe", detect(which_of(*BASE, "stress-ng"))) is None
