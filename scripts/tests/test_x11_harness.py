"""x11-wm.sh: option validation, package-naming errors, GL classification, WM lifecycle."""

import os
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
LIB = ROOT / "scripts" / "lib" / "x11-wm.sh"


def sh(snippet, path=None):
    """Runs `snippet` in /bin/sh with the library sourced (the shell ui-test.sh's inner script uses)."""
    env = dict(os.environ)
    if path is not None:
        env["PATH"] = path
    return subprocess.run(
        ["/bin/sh", "-c", f". {LIB}; {snippet}"], capture_output=True, text=True, env=env, timeout=60
    )


@pytest.mark.parametrize("args", ["openbox '' ''", "openbox picom ''", "'' '' glx", "openbox '' egl"])
def test_valid_options_pass(args):
    assert sh(f"x11_opts_validate {args}").returncode == 0


@pytest.mark.parametrize(
    "args,flag", [("i3 '' ''", "--wm"), ("openbox compton ''", "--compositor"), ("'' '' vulkan", "--gl")]
)
def test_unknown_values_are_refused_with_the_flag_named(args, flag):
    r = sh(f"x11_opts_validate {args}")
    assert r.returncode == 2
    assert flag in r.stderr


def test_missing_openbox_names_the_package(tmp_path):
    r = sh("x11_wm_check openbox ''", path=str(tmp_path))
    assert r.returncode == 2
    assert "openbox not found (install openbox)" in r.stderr


def test_missing_picom_names_the_package(tmp_path):
    for tool in ("openbox", "xdotool"):
        stub = tmp_path / tool
        stub.write_text("#!/bin/sh\n")
        stub.chmod(0o755)
    r = sh("x11_wm_check openbox picom", path=str(tmp_path))
    assert r.returncode == 2
    assert "picom not found (install picom)" in r.stderr


def test_nothing_requested_needs_nothing(tmp_path):
    assert sh("x11_wm_check '' ''", path=str(tmp_path)).returncode == 0


@pytest.mark.parametrize(
    "rc,text,clean",
    [
        (101, "Tililix needs OpenGL 3.3 or OpenGL ES 3.0; this display offers no OpenGL context", True),
        (101, "assertion failed: left == right", False),
        (139, "Tililix needs OpenGL 3.3 or OpenGL ES 3.0", False),
        (124, "Tililix needs OpenGL 3.3 or OpenGL ES 3.0", False),
        (0, "", False),
    ],
)
def test_gl_refusal_is_clean_only_for_a_panic_with_the_alert_text(tmp_path, rc, text, clean):
    log = tmp_path / "gl.log"
    log.write_text(text)
    assert (sh(f"x11_gl_refused_cleanly {rc} {log}").returncode == 0) is clean


@pytest.fixture
def xvfb():
    """A private Xvfb; yields its DISPLAY. Xvfb writes the number to stdout once it listens."""
    proc = subprocess.Popen(
        ["Xvfb", "-displayfd", "1", "-screen", "0", "800x600x24", "-nolisten", "tcp"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    try:
        yield ":" + proc.stdout.readline().strip()
    finally:
        proc.terminate()
        proc.wait(timeout=10)


needs_openbox = pytest.mark.skipif(
    not all(shutil.which(t) for t in ("Xvfb", "openbox", "xprop")), reason="needs Xvfb, openbox and xprop"
)
needs_picom = pytest.mark.skipif(not shutil.which("picom"), reason="needs picom")


@needs_openbox
def test_openbox_becomes_the_window_manager_and_is_gone_after_stop(xvfb):
    r = sh(
        f'DISPLAY={xvfb}; export DISPLAY; x11_wm_start openbox "" || exit 3; '
        "xprop -root _NET_SUPPORTING_WM_CHECK; pid=$X11_WM_PID; x11_wm_stop; "
        'kill -0 "$pid" 2>/dev/null && exit 4; exit 0'
    )
    assert r.returncode == 0, r.stderr
    assert "window id # 0x" in r.stdout


@needs_openbox
@needs_picom
def test_picom_runs_on_xvfb_with_the_xrender_backend_and_is_gone_after_stop(xvfb):
    r = sh(
        f'DISPLAY={xvfb}; export DISPLAY; x11_wm_start openbox picom || exit 3; '
        'cm=$X11_PICOM_PID; kill -0 "$cm" || exit 5; x11_wm_stop; '
        'kill -0 "$cm" 2>/dev/null && exit 4; exit 0'
    )
    assert r.returncode == 0, r.stderr


@needs_openbox
def test_openbox_starts_when_the_scratch_directory_has_a_space(xvfb, tmp_path):
    spaced = tmp_path / "a b"
    spaced.mkdir()
    r = sh(
        f'DISPLAY={xvfb}; export DISPLAY; TMPDIR="{spaced}"; export TMPDIR; '
        "x11_wm_start openbox '' || exit 3; x11_wm_stop; exit 0"
    )
    assert r.returncode == 0, r.stderr


@pytest.mark.parametrize("gl,disabled", [("glx", "egl"), ("egl", "glx"), ("", "")])
def test_gl_pin_disables_the_other_backend(gl, disabled):
    r = sh(f'unset GDK_DISABLE; x11_gl_pin "{gl}"; printf %s "${{GDK_DISABLE:-}}"')
    assert r.returncode == 0
    assert r.stdout == disabled
