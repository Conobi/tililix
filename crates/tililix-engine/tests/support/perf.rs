//! Runs this test binary as a child under `perf stat` and reads user-space instructions.

use std::process::Command;

/// Instructions retired in user space by one run of `test` with `GATE_MODE=mode`, or `None` without counters.
pub fn instructions(test: &str, mode: &str) -> Option<u64> {
    let exe = std::env::current_exe().ok()?;
    let out = Command::new("perf")
        .args(["stat", "-x,", "-e", "instructions:u", "--"])
        .arg(&exe)
        .args([
            "--ignored",
            "--exact",
            test,
            "--test-threads=1",
            "--nocapture",
        ])
        .env("GATE_MODE", mode)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stderr);
    text.lines()
        .find(|l| l.contains("instructions"))
        .and_then(|l| l.split(',').next())
        .and_then(|n| n.trim().parse::<u64>().ok())
}
