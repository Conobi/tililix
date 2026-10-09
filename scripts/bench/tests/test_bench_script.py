"""bench.sh's build and binary choice, with stub tools that record their arguments."""

import shutil
import subprocess
from pathlib import Path

KIT = Path(__file__).resolve().parents[1]


def fake_repo(tmp_path):
    """A copy of bench.sh in a fake repository, stub cargo/Xvfb/dbus-run-session/zig, both binaries present."""
    root = tmp_path / "repo"
    kit = root / "scripts" / "bench"
    kit.mkdir(parents=True)
    shutil.copy(KIT / "bench.sh", kit / "bench.sh")
    bindir, calls = tmp_path / "bin", tmp_path / "calls"
    bindir.mkdir()
    stubs = {
        "cargo": f'echo "cargo $*" >> "{calls}"\n',
        "Xvfb": "echo 99 >&3\nexec sleep 30\n",
        "dbus-run-session": f'echo "run $*" >> "{calls}"\n',
        "zig": "",
    }
    for name, body in stubs.items():
        (bindir / name).write_text("#!/bin/sh\n" + body)
        (bindir / name).chmod(0o755)
    for build in ("release", "bench/release"):
        binary = root / "target" / build / "tililix"
        binary.parent.mkdir(parents=True)
        binary.write_text("#!/bin/sh\n")
        binary.chmod(0o755)
    env = {"PATH": f"{bindir}:/usr/bin:/bin", "HOME": str(tmp_path), "ZIG_DIR": str(bindir)}
    return kit / "bench.sh", calls, env, root


def run(script, env, *args):
    return subprocess.run(["bash", str(script), *args], env=env, capture_output=True, text=True, timeout=30)


def test_shipped_builds_and_drives_the_release_binary_without_the_bench_feature(tmp_path):
    script, calls, env, root = fake_repo(tmp_path)
    done = run(script, env, "--shipped", "--scenarios", "hog-probe")
    assert done.returncode == 0, done.stderr
    cargo, runner = calls.read_text().splitlines()
    assert cargo == "cargo build --release --quiet -p tililix-gtk"
    assert f"--binary {root}/target/release/tililix " in runner
    assert runner.endswith("--profile normal --shipped --scenarios hog-probe")


def test_by_default_it_builds_and_drives_the_bench_binary(tmp_path):
    script, calls, env, root = fake_repo(tmp_path)
    done = run(script, env, "--scenarios", "hog")
    assert done.returncode == 0, done.stderr
    cargo, runner = calls.read_text().splitlines()
    assert cargo == f"cargo build --release --quiet -p tililix-gtk --features bench --target-dir {root}/target/bench"
    assert f"--binary {root}/target/bench/release/tililix " in runner
