//! Per-thread CPU time for measurement tests and the bench sink; never wall-clock.

/// CPU time consumed by the calling thread (CLOCK_THREAD_CPUTIME_ID, ns resolution).
/// The unsafe call lives in `ffi.rs`. Never wall-clock.
pub fn thread_cpu_time() -> std::time::Duration {
    crate::ffi::thread_cpu_time()
}
