//! Decode fairness: the pure queue, simulated in virtual time.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::time::Duration;

use tililix_term::fair_queue::{is_large, FairQueue, Picked, LARGE_JOB_BYTES};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn a_pane_has_at_most_one_queued_job() {
    let mut q = FairQueue::new(2);
    assert!(q.push(1, false).is_ok());
    assert!(q.push(1, false).is_err());
    assert!(q.push(2, true).is_ok());
    assert_eq!(q.queued(), 2);
    // Once started, the pane may queue again.
    let first = q.pick().expect("a job");
    assert!(q.push(first.pane, false).is_ok());
}

#[test]
fn the_pane_with_the_least_consumed_cpu_goes_first() {
    let mut q = FairQueue::new(1);
    for pane in [1, 2] {
        q.push(pane, false).unwrap();
        let p = q.pick().unwrap();
        q.finished(p.pane, if pane == 1 { ms(100) } else { ms(0) }, false);
    }
    // A used 100 ms, B nothing; A queued first.
    q.push(1, false).unwrap();
    q.push(2, false).unwrap();
    assert_eq!(q.pick().map(|p| p.pane), Some(2));
}

#[test]
fn ties_go_to_the_pane_that_queued_first() {
    let mut q = FairQueue::new(1);
    q.push(7, false).unwrap();
    q.push(3, false).unwrap();
    assert_eq!(q.pick().map(|p| p.pane), Some(7));
}

#[test]
fn an_idle_pane_does_not_bank_time() {
    let mut q = FairQueue::new(1);
    // Pane 1 works for an hour in 1 s jobs while pane 2 is away.
    for _ in 0..3600 {
        q.push(1, false).unwrap();
        let p = q.pick().unwrap();
        q.finished(p.pane, ms(1000), false);
    }
    // Pane 2 returns: it must not run an hour of jobs before pane 1 again.
    let mut order = Vec::new();
    for _ in 0..6 {
        for pane in [1, 2] {
            let _ = q.push(pane, false);
        }
        let p = q.pick().unwrap();
        order.push(p.pane);
        q.finished(p.pane, ms(1000), false);
    }
    let twos = order.iter().filter(|&&p| p == 2).count();
    assert!(
        (2..=4).contains(&twos),
        "pane 2 should alternate with pane 1, got {order:?}"
    );
}

#[test]
fn the_large_lane_leaves_one_worker_for_small_jobs() {
    let mut q = FairQueue::new(4);
    for pane in 0..10 {
        q.push(pane, true).unwrap();
    }
    let started: Vec<Picked> = std::iter::from_fn(|| q.pick()).collect();
    assert_eq!(started.len(), 3, "at most 3 large jobs at once");
    q.push(100, false).unwrap();
    let small = q.pick().expect("the small job starts at once");
    assert_eq!(small.pane, 100);
    assert!(!small.large);
    assert!(q.pick().is_none(), "all four workers are busy");
}

#[test]
fn a_single_worker_is_work_conserving() {
    let mut q = FairQueue::new(1);
    q.push(1, true).unwrap();
    q.push(2, true).unwrap();
    let a = q.pick().expect("a large job may take the only worker");
    assert!(q.pick().is_none());
    q.finished(a.pane, ms(10), a.large);
    assert!(q.pick().is_some());
}

#[test]
fn finishing_a_large_job_frees_its_lane() {
    let mut q = FairQueue::new(2);
    q.push(1, true).unwrap();
    q.push(2, true).unwrap();
    let a = q.pick().unwrap();
    assert!(q.pick().is_none(), "one large lane on two workers");
    q.finished(a.pane, ms(5), true);
    assert!(q.pick().is_some());
}

#[test]
fn a_forgotten_pane_leaves_no_state() {
    let mut q = FairQueue::new(1);
    q.push(5, false).unwrap();
    q.forget(5);
    assert_eq!(q.queued(), 0);
    assert!(q.pick().is_none());
    // A job that ends after its pane was forgotten does not bring it back.
    q.finished(5, ms(1), false);
    assert!(q.push(5, false).is_ok());
}

#[test]
fn the_size_threshold_is_four_mebibytes() {
    assert!(!is_large(LARGE_JOB_BYTES));
    assert!(is_large(LARGE_JOB_BYTES + 1));
}

/// Event-driven run: `hostile` panes each re-queue a `job` ms large job the
/// moment one finishes; a victim queues one 10 ms job at `victim_at`.
/// Returns (victim start, victim end, CPU per hostile pane) in ms.
fn simulate(
    workers: usize,
    hostile: u64,
    job: u64,
    victim_at: u64,
    until: u64,
) -> (u64, u64, Vec<u64>) {
    const VICTIM: u64 = 10_000;
    let mut q = FairQueue::new(workers);
    let mut now = 0u64;
    let mut done: BinaryHeap<Reverse<(u64, u64, bool, u64)>> = BinaryHeap::new(); // (end, pane, large, cpu)
    let mut cpu: HashMap<u64, u64> = HashMap::new();
    let mut victim = (u64::MAX, u64::MAX);
    let mut victim_queued = false;
    for p in 0..hostile {
        q.push(p, true).unwrap();
    }
    loop {
        if !victim_queued && now >= victim_at {
            q.push(VICTIM, false).unwrap();
            victim_queued = true;
        }
        while let Some(p) = q.pick() {
            let len = if p.pane == VICTIM { 10 } else { job };
            if p.pane == VICTIM {
                victim.0 = now;
            }
            done.push(Reverse((now + len, p.pane, p.large, len)));
        }
        let Some(Reverse((end, pane, large, len))) = done.pop() else {
            break;
        };
        // Jump to the next event, but never past the victim's arrival.
        if !victim_queued && victim_at < end {
            done.push(Reverse((end, pane, large, len)));
            now = victim_at;
            continue;
        }
        now = end;
        if now > until {
            break;
        }
        q.finished(pane, ms(len), large);
        if pane == VICTIM {
            victim.1 = now;
        } else {
            *cpu.entry(pane).or_default() += len;
            q.push(pane, true).unwrap();
        }
    }
    let mut shares: Vec<u64> = (0..hostile)
        .map(|p| cpu.get(&p).copied().unwrap_or(0))
        .collect();
    shares.sort_unstable();
    (victim.0, victim.1, shares)
}

#[test]
fn twenty_hostile_panes_do_not_starve_a_victim() {
    let (start, end, shares) = simulate(4, 20, 1000, 5_000, 60_000);
    assert!(start < 5_000 + 1_000, "victim started at {start} ms");
    assert!(end - start <= 1_100, "victim took {} ms", end - start);
    let avg = shares.iter().sum::<u64>() as f64 / shares.len() as f64;
    let (lo, hi) = (shares[0] as f64, shares[shares.len() - 1] as f64);
    assert!(
        hi <= avg * 1.5 && lo >= avg / 1.5,
        "unfair shares: {shares:?}"
    );
}

#[test]
fn a_victim_waits_for_no_large_job_when_one_lane_is_free() {
    // With a single worker the victim may have to wait for one large job,
    // never for twenty.
    let (start, _, _) = simulate(1, 20, 1000, 5_000, 60_000);
    assert!(start < 5_000 + 1_000 + 1, "victim started at {start} ms");
}
