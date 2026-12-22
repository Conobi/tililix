//! Search never sees erased history: an ED3 or a reset between a read and an answer, a full
//! notice queue, and what the log may hold.

use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tililix_term::maintainer::{wait_until, Config, Event, Maintainer, Permits};
use tililix_term::shared::TerminalShared;
use tililix_term::term::{Term, TermConfig};

struct Pane {
    shared: Arc<TerminalShared>,
    m: Maintainer,
    rx: Receiver<Event>,
}

fn shared(rows: u16, cols: u16, scrollback: usize) -> Arc<TerminalShared> {
    let config = TermConfig {
        scrollback_lines: scrollback,
        ..TermConfig::test(rows, cols)
    };
    TerminalShared::new(Term::new(config).expect("term"))
}

fn config() -> Config {
    Config {
        post_period: Duration::ZERO,
        marks_stable: Duration::ZERO,
        marks_interval: Duration::ZERO,
        hidden_period: Duration::ZERO,
        permits: Permits::new(2),
        ..Config::default()
    }
}

impl Pane {
    fn new(shared: Arc<TerminalShared>) -> Pane {
        Pane::with(shared, config())
    }

    fn with(shared: Arc<TerminalShared>, config: Config) -> Pane {
        let (tx, rx) = mpsc::channel();
        let m = Maintainer::spawn_with(
            shared.clone(),
            Box::new(move |e| {
                let _ = tx.send(e);
            }),
            config,
        )
        .expect("maintainer");
        Pane { shared, m, rx }
    }

    fn settle(&self) {
        self.m.poke();
        wait_until("the maintainer settles", Duration::from_secs(30), || {
            self.m.settled()
        });
    }

    /// Sets `needle`, settles, and returns the matches of the newest answer to it (all
    /// answers are drained: none may hold an erased line).
    fn search(&self, needle: &str) -> Vec<usize> {
        let generation = self.m.set_needle(needle.as_bytes().to_vec());
        wait_until("the maintainer settles", Duration::from_secs(30), || {
            self.m.settled()
        });
        self.rx
            .try_iter()
            .filter_map(|e| match e {
                Event::Matches(u) if u.generation == generation => Some(u.matches.len()),
                _ => None,
            })
            .collect()
    }
}

fn feed(shared: &TerminalShared, text: &str) {
    let mut guard = shared.lock().expect("lock");
    guard.feed(text.as_bytes());
    guard.note_fed(text.len());
    guard.release();
}

fn filler(range: std::ops::Range<usize>) -> String {
    range.map(|n| format!("filler line {n}\r\n")).collect()
}

#[test]
fn ed3_with_a_full_notice_queue_still_answers_nothing() {
    let pane = Pane::new(shared(24, 80, 1_000));
    pane.settle();
    // Far more history churn than the notice queue holds, with nothing drained meanwhile.
    for from in (0..100_000).step_by(10_000) {
        feed(&pane.shared, &filler(from..from + 10_000));
    }
    feed(&pane.shared, "secret one\r\nsecret two\r\n");
    feed(&pane.shared, &filler(0..200));
    feed(&pane.shared, "\x1b[2J\x1b[3J");
    let answers = pane.search("secret");
    assert!(
        answers.iter().all(|&n| n == 0),
        "erased history answered: {answers:?}"
    );
}

#[test]
fn ris_clears_history_and_search_together() {
    let pane = Pane::new(shared(24, 80, 10_000));
    feed(&pane.shared, "secret one\r\nsecret two\r\n");
    feed(&pane.shared, &filler(0..300));
    pane.settle();
    assert_eq!(pane.search("secret").last(), Some(&2));
    feed(&pane.shared, "\x1bc");
    let answers = pane.search("secret");
    assert!(answers.iter().all(|&n| n == 0), "after RIS: {answers:?}");
}

#[test]
fn a_scrollback_erase_during_a_scan_never_returns_the_erased_line() {
    let pane = Pane::new(shared(24, 80, 100_000));
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    for round in 0..200 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let before = 50 + (seed >> 40) as usize % 400;
        feed(&pane.shared, &format!("secret round {round}\r\n"));
        feed(&pane.shared, &filler(0..before));
        let generation = pane.m.set_needle(b"secret".to_vec());
        if seed & 1 == 0 {
            pane.m.poke();
        }
        feed(&pane.shared, "\x1b[2J\x1b[3J");
        pane.m.poke(); // the parse thread pokes after every feed
        wait_until("the maintainer settles", Duration::from_secs(30), || {
            pane.m.settled()
        });
        // Whatever it answered while the erase raced, the settled answer holds nothing.
        let last = pane
            .rx
            .try_iter()
            .filter_map(|e| match e {
                Event::Matches(u) if u.generation == generation => Some(u.matches.len()),
                _ => None,
            })
            .last();
        assert!(last.is_none_or(|n| n == 0), "round {round}: {last:?}");
    }
}

/// Every log record this process wrote, at trace.
fn captured() -> &'static Mutex<Vec<String>> {
    static LOG: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    static LOGGER: Capture = Capture;
    struct Capture;
    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            if let Some(lines) = LOG.get() {
                lines
                    .lock()
                    .expect("log")
                    .push(format!("{}", record.args()));
            }
        }
        fn flush(&self) {}
    }
    let lines = LOG.get_or_init(|| {
        let _ = log::set_logger(&LOGGER);
        log::set_max_level(log::LevelFilter::Trace);
        Mutex::new(Vec::new())
    });
    lines
}

#[test]
fn search_text_and_needles_never_reach_the_log() {
    let log = captured();
    let pane = Pane::new(shared(24, 80, 10_000));
    feed(&pane.shared, "line with hunter2-secret inside\r\n");
    feed(&pane.shared, &filler(0..500));
    pane.settle();
    let answers = pane.search("hunter2-needle");
    assert!(answers.iter().all(|&n| n == 0));
    let answers = pane.search("hunter2-secret");
    assert_eq!(answers.last(), Some(&1));
    let lines = log.lock().expect("log");
    for line in lines.iter() {
        assert!(
            !line.contains("hunter2"),
            "search text reached the log: {line}"
        );
    }
}

#[test]
fn a_needle_of_1024_repeated_bytes_over_a_5mb_line_stays_within_the_turn_budget() {
    let pane = Pane::new(shared(24, 80, 100_000));
    let line = "ab".repeat(5 * 1024 * 1024 / 2);
    for piece in line.as_bytes().chunks(256 * 1024) {
        feed(&pane.shared, std::str::from_utf8(piece).expect("ascii"));
    }
    feed(&pane.shared, "\r\n");
    feed(&pane.shared, &filler(0..100));
    pane.settle();
    let _ = pane.search(&"ab".repeat(512));
    // The search over periodic text must stay linear: settling at all (a quadratic needle
    // search would time out above) and the thread's CPU time under the lock, which is what
    // the budget bounds; wall time on a loaded machine also counts preemptions.
    let stats = pane.m.stats();
    let budget = tililix_core::search::schedule::WORKER_TURN_BUDGET.as_micros() as u64;
    assert!(
        stats.longest_turn_cpu_us <= budget * 4,
        "a turn used {} us of CPU under the lock, budget {budget}",
        stats.longest_turn_cpu_us
    );
}
