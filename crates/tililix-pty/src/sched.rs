//! Parse threads run at nice 0 whatever their creator's priority, so a flooding
//! child never competes with a boosted GTK main thread.

/// Sets the calling thread's nice to 0 (does not rely on SCHED_RESET_ON_FORK).
///
/// From a negative nice this always works. From a positive one it fails with
/// `PermissionDenied` unless the process may lower its nice; callers log and carry on.
pub fn reset_thread_nice() -> std::io::Result<()> {
    crate::ffi::set_thread_nice(0)
}

#[cfg(test)]
mod tests {
    use super::*;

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
