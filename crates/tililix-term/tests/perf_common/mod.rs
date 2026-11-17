//! Shared by the ignored measurement tests: payloads and `/proc` CPU readings.
//!
//! Everything is measured in CPU time and fault counts, never wall-clock time,
//! so results hold on a machine that is busy with other work.

#![allow(dead_code)]

use tililix_vt::{CompressionStep, Terminal};

/// A `/proc/self/status` field in kB (`VmSize`, `VmRSS`, `VmHWM`).
pub fn status_kib(key: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("/proc/self/status");
    status
        .lines()
        .find_map(|l| {
            l.strip_prefix(key)?
                .strip_prefix(':')?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse()
                .ok()
        })
        .unwrap_or(0)
}

/// KiB as MiB.
pub fn mib(kib: u64) -> f64 {
    kib as f64 / 1024.0
}

/// Runs compression steps until the pass is complete; fails after `limit`
/// steps, and returns how many it took.
pub fn drain_compression(term: &mut Terminal, limit: u32) -> u32 {
    for steps in 1..=limit {
        match term.compress_step() {
            CompressionStep::Pending => {}
            CompressionStep::Complete => return steps,
            CompressionStep::Unsupported => panic!("compression is unsupported on this target"),
        }
    }
    panic!("no COMPLETE within {limit} steps");
}

/// Feeds `lines` (each with its own line end) in chunks of about 1 MiB.
pub fn feed_chunked(term: &mut Terminal, lines: impl Iterator<Item = String>) {
    let mut chunk = String::with_capacity(1 << 20);
    for line in lines {
        chunk.push_str(&line);
        if chunk.len() > (1 << 20) - 128 {
            term.feed(chunk.as_bytes());
            chunk.clear();
        }
    }
    term.feed(chunk.as_bytes());
}

/// Bytes per workload: large enough that start-up costs vanish.
pub const PAYLOAD_BYTES: usize = 64 << 20;

/// Plain text, colour-heavy text and multi-byte text, each repeated to `PAYLOAD_BYTES`.
pub fn workloads() -> Vec<(&'static str, Vec<u8>)> {
    let repeat =
        |unit: &[u8]| -> Vec<u8> { unit.iter().copied().cycle().take(PAYLOAD_BYTES).collect() };
    vec![
        (
            "ascii",
            repeat(b"The quick brown fox jumps over the lazy dog 0123456789 ~!@#$%^&*()_+ abcdefghij\r\n"),
        ),
        (
            "sgr",
            repeat(b"\x1b[1;31mred\x1b[0m \x1b[32mgreen\x1b[0m \x1b[38;5;208morange\x1b[0m \x1b[48;2;10;20;30mrgb\x1b[0m plain\r\n"),
        ),
        ("unicode", repeat("héllo wörld — 日本語のテキスト ✓ αβγ 🙂\r\n".as_bytes())),
    ]
}

/// A thread's counters from its `stat` and `io` files under `/proc`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    /// User CPU seconds.
    pub user: f64,
    /// Kernel CPU seconds.
    pub sys: f64,
    pub minor_faults: u64,
    pub read_syscalls: u64,
    pub bytes_read: u64,
}

impl Usage {
    /// Reads `/proc/<dir>/stat` and `io`, where `dir` is e.g. `thread-self` or `self/task/<tid>`.
    /// `None` once the thread has exited.
    pub fn read(dir: &str) -> Option<Self> {
        let stat = std::fs::read_to_string(format!("/proc/{dir}/stat")).ok()?;
        let io = std::fs::read_to_string(format!("/proc/{dir}/io")).unwrap_or_default();
        // Fields after the parenthesised command name: minflt is the 8th, utime and stime the 12th and 13th.
        let fields: Vec<&str> = stat[stat.rfind(')')? + 2..].split(' ').collect();
        let io_field = |key: &str| {
            io.lines()
                .find_map(|l| l.strip_prefix(key)?.trim().parse().ok())
                .unwrap_or(0)
        };
        Some(Self {
            user: fields[11].parse::<f64>().ok()? / 100.0,
            sys: fields[12].parse::<f64>().ok()? / 100.0,
            minor_faults: fields[7].parse().ok()?,
            read_syscalls: io_field("syscr:"),
            bytes_read: io_field("rchar:"),
        })
    }

    /// The calling thread's counters.
    pub fn this_thread() -> Self {
        Self::read("thread-self").expect("/proc/thread-self is readable")
    }

    /// Counters accumulated since `earlier`.
    pub fn since(self, earlier: Self) -> Self {
        Self {
            user: self.user - earlier.user,
            sys: self.sys - earlier.sys,
            minor_faults: self.minor_faults - earlier.minor_faults,
            read_syscalls: self.read_syscalls - earlier.read_syscalls,
            bytes_read: self.bytes_read - earlier.bytes_read,
        }
    }

    pub fn add(&mut self, other: Self) {
        self.user += other.user;
        self.sys += other.sys;
        self.minor_faults += other.minor_faults;
        self.read_syscalls += other.read_syscalls;
        self.bytes_read += other.bytes_read;
    }
}

impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "user {:.2}s, sys {:.2}s, {} faults",
            self.user, self.sys, self.minor_faults
        )?;
        if self.read_syscalls > 0 {
            write!(
                f,
                ", {} reads of {:.0} B",
                self.read_syscalls,
                self.bytes_read as f64 / self.read_syscalls as f64
            )?;
        }
        Ok(())
    }
}
