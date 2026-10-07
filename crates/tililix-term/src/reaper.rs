//! One process-wide thread joins finished parse threads, so closing a pane never
//! waits on its thread and closes never spawn a thread each.

use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;
use std::thread::JoinHandle;

/// The reaper only joins; it needs little stack.
const REAPER_STACK_SIZE: usize = 64 * 1024;

/// `None` when the reaper could not be started (logged once).
static REAPER: OnceLock<Option<Sender<JoinHandle<()>>>> = OnceLock::new();

/// Queues `handle` for the single process-wide `tililix-reaper` thread (spawned lazily).
///
/// Never blocks. If the reaper is unavailable, the handle is dropped: the
/// thread still exits on its own, only its join is lost.
pub fn hand_off(handle: JoinHandle<()>) {
    if let Some(reaper) = REAPER.get_or_init(spawn_reaper) {
        // A send error returns the handle inside the error, which drops it here.
        let _ = reaper.send(handle);
    }
}

/// Starts the reaper thread, which joins handles in arrival order forever.
fn spawn_reaper() -> Option<Sender<JoinHandle<()>>> {
    let (tx, rx) = mpsc::channel::<JoinHandle<()>>();
    let spawned = std::thread::Builder::new()
        .name("tililix-reaper".into())
        .stack_size(REAPER_STACK_SIZE)
        .spawn(move || {
            for handle in rx {
                if handle.join().is_err() {
                    log::error!("a parse thread panicked");
                }
            }
        });
    match spawned {
        Ok(_) => Some(tx),
        Err(e) => {
            log::error!("cannot start the reaper thread; parse threads will be detached: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// Threads of this process named `tililix-reaper`.
    fn reaper_threads() -> usize {
        std::fs::read_dir("/proc/self/task")
            .expect("procfs")
            .filter_map(Result::ok)
            .filter(|task| {
                std::fs::read_to_string(task.path().join("comm"))
                    .is_ok_and(|comm| comm.trim_end() == "tililix-reaper")
            })
            .count()
    }

    /// The reaper names itself once it runs, which may be just after
    /// `hand_off` returns; yield until it shows, up to a generous deadline.
    fn reapers_once_named() -> usize {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let found = reaper_threads();
            if found > 0 || Instant::now() > deadline {
                return found;
            }
            std::thread::yield_now();
        }
    }

    #[test]
    fn hand_off_never_waits_and_one_reaper_serves_every_thread() {
        let (release, released) = std::sync::mpsc::channel::<()>();
        let released = Arc::new(Mutex::new(released));
        let start = Instant::now();
        for _ in 0..16 {
            let released = released.clone();
            hand_off(std::thread::spawn(move || {
                let _ = released.lock().expect("receiver").recv();
            }));
        }
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "hand_off waited for a thread"
        );
        assert_eq!(reapers_once_named(), 1);
        drop(release); // every recv returns Err; the threads exit and the reaper joins them
    }
}
