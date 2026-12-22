"""The Flatpak manifest: permissions are exactly the approved set, pins agree with the repo."""

import json
import re
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[2]
FLATPAK = ROOT / "packaging" / "flatpak"
APP_ID = "bi.cono.tililix.Tililix"
MANIFEST = yaml.safe_load((FLATPAK / f"{APP_ID}.yml").read_text(encoding="utf-8"))


def module(name):
    return next(m for m in MANIFEST["modules"] if m["name"] == name)


GENERATED = ["tililix-src.json", "cargo-sources.json", "zig-packages-vt.json"]


def test_identity_and_runtime():
    assert MANIFEST["app-id"] == APP_ID
    assert MANIFEST["runtime"] == "org.gnome.Platform" and MANIFEST["sdk"] == "org.gnome.Sdk"
    assert str(MANIFEST["runtime-version"]) == "51"
    assert "sdk-extensions" not in MANIFEST
    assert MANIFEST["command"] == "tililix"


def test_finish_args_are_exactly_the_approved_permissions():
    assert MANIFEST["finish-args"] == [
        "--socket=wayland",
        "--socket=fallback-x11",
        "--share=ipc",
        "--device=dri",
        "--socket=pulseaudio",
        "--talk-name=org.freedesktop.Flatpak",
        "--filesystem=host",
    ]


def test_the_toolchains_come_from_generated_source_lists():
    assert module("zig")["sources"] == ["zig.json"]
    assert module("rust")["sources"] == ["rust.json"]


def test_the_toolchains_are_build_only_so_none_of_their_licences_or_files_ship():
    for name in ("zig", "rust"):
        assert module(name)["cleanup"] == ["*"]


def test_the_toolchains_are_left_as_installed():
    for name in ("zig", "rust"):
        assert module(name)["build-options"] == {"strip": False, "no-debuginfo": True}


def test_the_rust_module_installs_all_five_components_into_a_prefix_of_its_own():
    commands = " ".join(module("rust")["build-commands"])
    for part in ("rustc", "cargo", "rust-std-gnu", "rust-std-musl", "llvm-tools"):
        assert part in commands
    assert "install.sh" in commands and "--prefix=/app/rust" in commands


def test_polib_is_a_pinned_build_only_wheel():
    mod = module("python3-polib")
    assert mod["cleanup"] == ["*"]
    source = mod["sources"][0]
    assert source["url"].startswith("https://files.pythonhosted.org/packages/") and source["url"].endswith(".whl")
    assert re.fullmatch(r"[0-9a-f]{64}", source["sha256"])


def test_the_toolchains_precede_the_app():
    names = [m["name"] for m in MANIFEST["modules"]]
    assert names.index("zig") < names.index("tililix") and names.index("rust") < names.index("tililix")


def test_the_app_module_sources_and_env():
    app = module("tililix")
    assert app["sources"] == GENERATED
    env = app["build-options"]["env"]
    assert env["CARGO_NET_OFFLINE"] == "true"
    assert env["TILILIX_ZIG_SYSTEM_DIR"] == "/run/build/tililix/vendor/p"
    assert "/app/rust/bin" in app["build-options"]["append-path"]


def test_no_version_or_checksum_is_kept_by_hand_in_the_manifest():
    """Versions come from the tarball, zig.env, rust-toolchain.toml and Cargo.lock."""
    text = (FLATPAK / f"{APP_ID}.yml").read_text(encoding="utf-8")
    assert "TILILIX_VERSION" not in module("tililix")["build-options"]["env"] and "TILILIX_MUSL_STD" not in text
    assert "rust-stable" not in text and "rust-std" not in text.replace("rust-std-gnu", "").replace("rust-std-musl", "")
    pins = (ROOT / "packaging" / "zig.env").read_text(encoding="utf-8")
    for line in pins.splitlines():
        if line.startswith(("ZIG_SHA256_", "ZIG_URL_")):
            assert line.split("=", 1)[1] not in text
    assert "ziglang.org" not in text and "static.rust-lang.org" not in text
    assert not re.search(r"1\.9\d\.\d", text)


def test_stage_gets_its_release_number_from_the_tarball_version_file():
    stage = next(c for c in module("tililix")["build-commands"] if "stage.sh" in c)
    assert stage.startswith('TILILIX_VERSION="$(cat VERSION)" ')


def test_the_host_helper_gets_its_release_number_from_the_tarball_version_file():
    agent = next(c for c in module("tililix")["build-commands"] if "build-agent.sh" in c)
    assert 'TILILIX_VERSION="$(cat VERSION)" scripts/build-agent.sh' in agent


def test_the_committed_generated_files_are_gone():
    for name in ("cargo-sources.json", "zig-packages-vt.json", "rust.json", "zig.json", "tililix-src.json"):
        assert not (FLATPAK / name).exists(), name


def test_install_goes_through_a_scratch_dir_never_into_app_directly():
    commands = "\n".join(module("tililix")["build-commands"])
    assert "--dest /app" not in commands
    assert "--dest /run/build/tililix/_stage" in commands
    assert "/app/libexec/tililix-agent" in commands
    assert "--licdir share/licenses/bi.cono.tililix.Tililix" in commands
    assert "--share=network" not in json.dumps(MANIFEST)


def test_nothing_pins_the_old_freedesktop_branch():
    assert "25.08" not in (FLATPAK / f"{APP_ID}.yml").read_text(encoding="utf-8")


def test_libcanberra_downloads_over_https_with_mirrors():
    source = module("libcanberra")["sources"][0]
    assert source["url"].startswith("https://")
    assert source["mirror-urls"] and all(u.startswith("https://") for u in source["mirror-urls"])


def test_sound_modules_precede_the_app():
    names = [m["name"] for m in MANIFEST["modules"]]
    app = names.index("tililix")
    assert names.index("libcanberra") < app and names.index("sound-theme-freedesktop") < app
    for name in ("libcanberra", "sound-theme-freedesktop"):
        source = module(name)["sources"][0]
        assert source["type"] == "archive" and re.fullmatch(r"[0-9a-f]{64}", source["sha256"])
    opts = module("libcanberra")["config-opts"]
    assert "--enable-pulse" in opts and "--disable-gtk3" in opts


def test_libcanberra_ships_its_licence_text():
    commands = " ".join(module("libcanberra")["post-install"])
    assert "LGPL /app/share/licenses/bi.cono.tililix.Tililix/libcanberra.LGPL" in commands


def test_the_ci_builder_image_follows_the_manifest_runtime(tmp_path):
    """The workflow derives the `gnome-<n>` image tag from the manifest by running this step."""
    import subprocess

    workflow = yaml.safe_load((ROOT / ".github" / "workflows" / "flatpak.yml").read_text(encoding="utf-8"))
    step = next(s for s in workflow["jobs"]["checks"]["steps"] if s.get("id") == "runtime")
    output = tmp_path / "out"
    subprocess.run(["bash", "-c", step["run"]], cwd=ROOT, check=True, env={"GITHUB_OUTPUT": str(output), "PATH": "/usr/bin:/bin"})
    assert output.read_text() == f"version={MANIFEST['runtime-version']}\n"
    build = workflow["jobs"]["build"]
    assert build["container"]["image"] == "ghcr.io/flathub-infra/flatpak-github-actions:gnome-${{ needs.checks.outputs.runtime }}"
    assert MANIFEST["runtime"] == "org.gnome.Platform"


def test_the_app_is_built_profile_guided_or_not_at_all():
    app = module("tililix")
    assert app["build-options"]["env"]["TILILIX_PGO"] == "require"
    assert "scripts/pgo.sh build --offline --locked" in app["build-commands"]
