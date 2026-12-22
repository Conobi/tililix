//! The host side of Kitty requests: the mediums gate, deadlines, pools and
//! the wake-up of a suspended feed.

mod gate {
    use tililix_engine::graphics::request::FileMediums::{Off, On};
    use tililix_term::medium_gate::{GateInputs, MediumGate, PaneKind};

    fn inputs() -> GateInputs {
        GateInputs {
            setting: true,
            pane: PaneKind::Local,
            sandboxed: false,
        }
    }

    #[test]
    fn a_local_pane_with_the_setting_on_is_on() {
        assert_eq!(MediumGate::decide(&inputs()), On);
    }

    #[test]
    fn the_setting_off_is_off() {
        let i = GateInputs {
            setting: false,
            ..inputs()
        };
        assert_eq!(MediumGate::decide(&i), Off);
    }

    #[test]
    fn a_sandbox_is_off() {
        let i = GateInputs {
            sandboxed: true,
            ..inputs()
        };
        assert_eq!(MediumGate::decide(&i), Off);
    }

    #[test]
    fn an_agent_pane_is_off() {
        let i = GateInputs {
            pane: PaneKind::Agent,
            ..inputs()
        };
        assert_eq!(MediumGate::decide(&i), Off);
    }

    #[test]
    fn nothing_but_the_setting_the_pane_and_the_sandbox_is_read() {
        // The whole input is three plain fields: no process, no foreground, no scan.
        let i = inputs();
        let GateInputs {
            setting,
            pane,
            sandboxed,
        } = i;
        assert!(setting && pane == PaneKind::Local && !sandboxed);
    }
}

mod supervisor {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use tililix_engine::effects::RequestId;
    use tililix_term::medium_file::Progress;
    use tililix_term::supervisor::{Expired, Pollable, Supervisor, Watchdog};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn watched_file() -> (Supervisor, Instant, Arc<AtomicBool>, Arc<Progress>) {
        let t0 = Instant::now();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Progress::new());
        let mut s = Supervisor::new();
        s.watch_file(RequestId(1), t0, Arc::clone(&cancel), Arc::clone(&progress));
        (s, t0, cancel, progress)
    }

    #[test]
    fn a_stalled_filesystem_read_is_answered_failed_after_the_deadline() {
        let (mut s, t0, cancel, _) = watched_file();
        assert!(s.poll(t0 + ms(1900)).is_empty());
        assert!(!cancel.load(Ordering::Relaxed));
        let expired = s.poll(t0 + ms(2001));
        assert_eq!(expired, vec![(RequestId(1), Expired::File)]);
        assert!(cancel.load(Ordering::Relaxed));
        assert!(s.is_empty(), "an expired request is forgotten");
    }

    #[test]
    fn progress_extends_the_idle_deadline_but_not_the_overall_one() {
        let (mut s, t0, _, progress) = watched_file();
        progress.add(10);
        assert!(s.poll(t0 + ms(1500)).is_empty());
        assert!(
            s.poll(t0 + ms(3000)).is_empty(),
            "alive: 1.5 s since progress"
        );
        // Keep it busy until the overall limit, polling every 250 ms.
        let (mut s, t0, cancel, progress) = watched_file();
        let mut t = 0;
        while t < 20_000 {
            t += 250;
            progress.add(1);
            assert!(s.poll(t0 + ms(t)).is_empty(), "alive at {t} ms");
        }
        progress.add(1);
        let fired = s.poll(t0 + ms(20_001));
        assert_eq!(fired, vec![(RequestId(1), Expired::File)]);
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn a_read_that_stops_progressing_expires_two_seconds_later() {
        let (mut s, t0, _, progress) = watched_file();
        progress.add(5);
        assert!(s.poll(t0 + ms(1500)).is_empty());
        assert!(s.poll(t0 + ms(3400)).is_empty());
        assert_eq!(s.poll(t0 + ms(3600)).len(), 1);
    }

    #[test]
    fn a_decode_expires_at_30_seconds_and_queue_time_counts() {
        let t0 = Instant::now();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut s = Supervisor::new();
        s.watch_decode(RequestId(9), t0, Arc::clone(&cancel));
        assert!(s.poll(t0 + ms(29_900)).is_empty());
        assert_eq!(
            s.poll(t0 + ms(30_001)),
            vec![(RequestId(9), Expired::Decode)]
        );
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn a_finished_request_is_forgotten() {
        let (mut s, t0, cancel, _) = watched_file();
        s.unwatch(RequestId(1));
        assert!(s.poll(t0 + Duration::from_secs(60)).is_empty());
        assert!(!cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn a_clock_that_runs_backwards_expires_nothing() {
        let (mut s, t0, _, _) = watched_file();
        let earlier = t0.checked_sub(Duration::from_secs(5)).unwrap_or(t0);
        assert!(s.poll(earlier).is_empty());
    }

    struct Host {
        polls: AtomicUsize,
        outstanding: AtomicUsize,
        seen: Mutex<Vec<Instant>>,
    }

    impl Pollable for Host {
        fn poll(&self, now: Instant) {
            self.polls.fetch_add(1, Ordering::Relaxed);
            self.seen.lock().unwrap().push(now);
        }

        fn outstanding(&self) -> usize {
            self.outstanding.load(Ordering::Relaxed)
        }
    }

    #[test]
    fn the_watchdog_polls_live_hosts_with_the_given_clock_and_drops_dead_ones() {
        let wd = Watchdog::manual();
        let live = Arc::new(Host {
            polls: AtomicUsize::new(0),
            outstanding: AtomicUsize::new(2),
            seen: Mutex::new(Vec::new()),
        });
        let dead = Arc::new(Host {
            polls: AtomicUsize::new(0),
            outstanding: AtomicUsize::new(5),
            seen: Mutex::new(Vec::new()),
        });
        let live_dyn: Arc<dyn Pollable> = live.clone();
        let dead_dyn: Arc<dyn Pollable> = dead.clone();
        wd.register(Arc::downgrade(&live_dyn));
        wd.register(Arc::downgrade(&dead_dyn));
        assert_eq!(wd.outstanding(), 7);
        drop(dead_dyn);
        drop(dead);
        let now = Instant::now();
        wd.poll_all(now);
        assert_eq!(live.polls.load(Ordering::Relaxed), 1);
        assert_eq!(live.seen.lock().unwrap().as_slice(), &[now]);
        assert_eq!(wd.outstanding(), 2, "a dropped host is not counted");
    }

    #[test]
    fn an_idle_watchdog_thread_does_not_poll() {
        let wd = Watchdog::new();
        let host = Arc::new(Host {
            polls: AtomicUsize::new(0),
            outstanding: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
        });
        let dyn_host: Arc<dyn Pollable> = host.clone();
        wd.register(Arc::downgrade(&dyn_host));
        // Registration wakes the thread once; with nothing outstanding it
        // polls at most that once and then sleeps.
        std::thread::sleep(Duration::from_millis(700));
        assert!(host.polls.load(Ordering::Relaxed) <= 2);
    }

    /// A host that reports each poll over a channel.
    struct Reporting {
        outstanding: AtomicUsize,
        polled: Mutex<std::sync::mpsc::Sender<Instant>>,
    }

    impl Pollable for Reporting {
        fn poll(&self, now: Instant) {
            let _ = self.polled.lock().unwrap().send(now);
        }

        fn outstanding(&self) -> usize {
            self.outstanding.load(Ordering::Relaxed)
        }
    }

    fn reporting(
        n: usize,
    ) -> (
        Arc<dyn Pollable>,
        Arc<Reporting>,
        std::sync::mpsc::Receiver<Instant>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let host = Arc::new(Reporting {
            outstanding: AtomicUsize::new(n),
            polled: Mutex::new(tx),
        });
        let dyn_host: Arc<dyn Pollable> = host.clone();
        (dyn_host, host, rx)
    }

    #[test]
    fn a_wake_racing_the_wait_still_times_the_request_out_on_schedule() {
        let wd = Watchdog::new();
        let (dyn_host, host, rx) = reporting(0);
        // The thread pauses after it saw nothing outstanding and before it
        // waits; the host takes on a request and wakes it in that window.
        let (reached_tx, reached_rx) = std::sync::mpsc::channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (reached_tx, go_rx) = (Mutex::new(reached_tx), Mutex::new(go_rx));
        let first = AtomicBool::new(true);
        let weak = Arc::downgrade(&wd);
        wd.pause_between_check_and_wait(Arc::new(move || {
            if first.swap(false, Ordering::SeqCst) {
                if let Some(wd) = weak.upgrade() {
                    wd.clear_pending();
                }
                reached_tx.lock().unwrap().send(()).unwrap();
                go_rx.lock().unwrap().recv().unwrap();
            }
        }));
        wd.register(Arc::downgrade(&dyn_host));
        reached_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the thread reached the window");
        host.outstanding.store(1, Ordering::Relaxed);
        wd.wake();
        go_tx.send(()).unwrap();
        // A lost wake-up would leave it asleep for an hour; the poll period
        // is a quarter of a second.
        rx.recv_timeout(Duration::from_secs(3))
            .expect("the request was polled on schedule");
        assert!(wd.is_running());
    }

    #[test]
    fn the_first_registration_starts_the_global_thread_and_a_request_times_out() {
        let wd = Watchdog::global();
        let (dyn_host, _host, rx) = reporting(1);
        assert!(wd.register(Arc::downgrade(&dyn_host)));
        assert!(wd.is_running());
        rx.recv_timeout(Duration::from_secs(3))
            .expect("the global watchdog polled the host");
    }

    #[test]
    fn a_failed_spawn_is_retried_by_the_next_registration() {
        let wd = Watchdog::new();
        wd.fail_next_spawns(1);
        let (dyn_host, _host, rx) = reporting(1);
        assert!(
            !wd.register(Arc::downgrade(&dyn_host)),
            "refused: no thread"
        );
        assert!(!wd.is_running());
        assert!(wd.register(Arc::downgrade(&dyn_host)), "retried");
        assert!(wd.is_running());
        rx.recv_timeout(Duration::from_secs(3)).expect("polled");
    }
}

mod asker_guard {
    use tililix_engine::effects::RequestId;
    use tililix_pty::{ForegroundJob, ForegroundState};
    use tililix_term::asker_guard::{AskerGuard, Identity};

    fn job(pgid: i32, name: &str) -> Option<Identity> {
        Identity::of(&ForegroundState::Job(ForegroundJob {
            pgid,
            name: Some(name.to_owned()),
        }))
    }

    #[test]
    fn a_read_is_cancelled_when_the_asker_leaves_the_foreground() {
        let mut g = AskerGuard::default();
        g.ask(RequestId(1), job(10, "vim"));
        let now = Identity::of(&ForegroundState::Shell);
        assert_eq!(g.foreground_changed(now.as_ref()), vec![RequestId(1)]);
        assert!(g.is_empty(), "a cancelled read is forgotten");
    }

    #[test]
    fn the_same_foreground_keeps_the_read() {
        let mut g = AskerGuard::default();
        g.ask(RequestId(1), job(10, "vim"));
        assert!(g.foreground_changed(job(10, "vim").as_ref()).is_empty());
        // Same name, another process group: another program.
        assert_eq!(
            g.foreground_changed(job(11, "vim").as_ref()),
            vec![RequestId(1)]
        );
    }

    #[test]
    fn no_pending_reads_means_nothing_to_cancel() {
        let mut g = AskerGuard::default();
        assert!(g.foreground_changed(None).is_empty());
    }

    #[test]
    fn answering_a_read_forgets_it() {
        let mut g = AskerGuard::default();
        g.ask(RequestId(1), job(10, "vim"));
        g.resolved(RequestId(1));
        assert!(g
            .foreground_changed(Identity::of(&ForegroundState::Shell).as_ref())
            .is_empty());
    }

    #[test]
    fn an_unreadable_foreground_counts_as_a_change() {
        let mut g = AskerGuard::default();
        g.ask(RequestId(1), job(10, "vim"));
        let now = Identity::of(&ForegroundState::Unreadable);
        assert_eq!(g.foreground_changed(now.as_ref()), vec![RequestId(1)]);
    }

    #[test]
    fn an_unidentified_asker_is_cancelled_by_any_change() {
        let mut g = AskerGuard::default();
        g.ask(RequestId(2), Identity::of(&ForegroundState::Unreadable));
        assert_eq!(
            g.foreground_changed(job(10, "vim").as_ref()),
            vec![RequestId(2)]
        );
    }

    #[test]
    fn only_the_reads_of_departed_askers_are_cancelled() {
        let mut g = AskerGuard::default();
        g.ask(RequestId(1), job(10, "vim"));
        g.ask(RequestId(2), job(20, "less"));
        assert_eq!(
            g.foreground_changed(job(20, "less").as_ref()),
            vec![RequestId(1)]
        );
        assert!(!g.is_empty());
    }
}
