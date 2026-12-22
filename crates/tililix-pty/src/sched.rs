//! Parse threads reset themselves to nice 0 at start, whatever their creator's priority; the
//! UI then asks rtkit to raise each to −5, below the boosted main thread and above nice-0 work.
//! Shell children still start at nice 0.

/// The calling thread's kernel id (gettid), the form rtkit's MakeThreadHighPriority takes.
pub fn current_tid() -> u64 {
    u64::from(crate::ffi::gettid().unsigned_abs())
}

/// Sets the calling thread's nice to 0 (does not rely on SCHED_RESET_ON_FORK).
///
/// From a negative nice this always works. From a positive one it fails with
/// `PermissionDenied` unless the process may lower its nice; callers log and carry on.
pub fn reset_thread_nice() -> std::io::Result<()> {
    crate::ffi::set_thread_nice(0)
}

/// Lowers the calling thread's priority to nice 10, for background decodes.
///
/// Raising the nice value never needs a privilege; the thread cannot take it
/// back, which is the point.
pub fn lower_thread_priority() -> std::io::Result<()> {
    crate::ffi::set_thread_nice(10)
}

/// CPU time the calling thread has used (a vDSO clock, cheap to read): what
/// the search maintainer records per lock turn.
pub fn thread_cpu_time() -> std::time::Duration {
    crate::ffi::thread_cpu_time()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_cpu_time_grows_with_work_on_this_thread_only() {
        let before = thread_cpu_time();
        let mut x = 0u64;
        for i in 0..20_000_000u64 {
            x = x.wrapping_mul(31).wrapping_add(i);
        }
        std::hint::black_box(x);
        let spent = thread_cpu_time() - before;
        assert!(spent > std::time::Duration::ZERO);
        let other = std::thread::spawn(thread_cpu_time).join().expect("thread");
        assert!(other < spent, "a fresh thread has used less CPU");
    }

    /// The calling thread's nice: field 19 of /proc/thread-self/stat.
    fn own_nice() -> i32 {
        let stat = std::fs::read_to_string("/proc/thread-self/stat").expect("stat");
        let after_comm = stat.rsplit_once(") ").expect("comm field").1;
        after_comm
            .split_whitespace()
            .nth(16)
            .expect("nice field")
            .parse()
            .expect("number")
    }

    /// rtkit takes the kernel tid; procfs names it under /proc/thread-self.
    #[test]
    fn current_tid_matches_proc_thread_self() {
        let (tid, link) = std::thread::spawn(|| {
            (
                current_tid(),
                std::fs::read_link("/proc/thread-self").expect("procfs"),
            )
        })
        .join()
        .expect("thread");
        let from_proc: u64 = link
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.parse().ok())
            .expect("…/task/<tid>");
        assert_eq!(tid, from_proc);
        assert_ne!(
            tid,
            u64::from(std::process::id()),
            "a spawned thread has its own id"
        );
    }

    #[test]
    fn nice_is_set_per_thread_not_per_process() {
        let before = own_nice();
        let changed = std::thread::spawn(|| {
            let target = (own_nice() + 3).min(19);
            crate::ffi::set_thread_nice(target).expect("raising nice needs no privilege");
            own_nice() == target
        })
        .join()
        .expect("thread");
        assert!(changed);
        assert_eq!(own_nice(), before, "the other thread's change leaked");
    }

    #[test]
    fn a_reset_reaches_0_or_says_why_not() {
        std::thread::spawn(|| {
            let start = own_nice();
            match reset_thread_nice() {
                Ok(()) => assert_eq!(own_nice(), 0),
                Err(e) => {
                    // Lowering a positive nice needs CAP_SYS_NICE or RLIMIT_NICE.
                    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
                    assert!(start > 0);
                    assert_eq!(own_nice(), start);
                }
            }
        })
        .join()
        .expect("thread");
    }
}
