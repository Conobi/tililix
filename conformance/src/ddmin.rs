//! Delta debugging over whole sequences, bounded in time.

use std::time::{Duration, Instant};

use crate::scanner::units;

/// The minimised bytes, and whether the budget ran out before a local minimum.
#[derive(Debug, PartialEq, Eq)]
pub struct Minimised {
    pub bytes: Vec<u8>,
    pub timed_out: bool,
}

/// Shrinks `input` while `fails` stays true, removing whole sequences, whole UTF-8 characters or
/// single bytes (never part of one). `fails(input)` is assumed true; a false answer returns the
/// input unchanged. Stops after `budget` and returns the smallest failing input found so far.
pub fn ddmin(input: &[u8], budget: Duration, fails: &mut dyn FnMut(&[u8]) -> bool) -> Minimised {
    ddmin_capped(input, budget, MAX_RUNS, fails)
}

/// The most times one minimisation calls `fails`.
pub const MAX_RUNS: usize = 2_000;

/// [`ddmin`] with an explicit cap on the calls to `fails`; reaching it counts as a timeout.
pub fn ddmin_capped(
    input: &[u8],
    budget: Duration,
    max_runs: usize,
    fails: &mut dyn FnMut(&[u8]) -> bool,
) -> Minimised {
    let start = Instant::now();
    let runs = std::cell::Cell::new(0usize);
    let mut fails = |b: &[u8]| {
        runs.set(runs.get().saturating_add(1));
        fails(b)
    };
    let parts = units(input);
    let build = |idx: &[usize]| -> Vec<u8> {
        idx.iter()
            .flat_map(|&i| input[parts[i].clone()].iter().copied())
            .collect()
    };
    let expired = || start.elapsed() >= budget || runs.get() >= max_runs;
    let mut keep: Vec<usize> = (0..parts.len()).collect();
    if expired() {
        return Minimised {
            bytes: input.to_vec(),
            timed_out: true,
        };
    }
    if !fails(input) {
        return Minimised {
            bytes: input.to_vec(),
            timed_out: false,
        };
    }
    let mut n = 2usize;
    while keep.len() >= 2 {
        let chunk = keep.len().div_ceil(n);
        let mut reduced = false;
        for from in (0..keep.len()).step_by(chunk) {
            if expired() {
                return Minimised {
                    bytes: build(&keep),
                    timed_out: true,
                };
            }
            let subset = &keep[from..(from + chunk).min(keep.len())];
            if fails(&build(subset)) {
                keep = subset.to_vec();
                n = 2;
                reduced = true;
                break;
            }
        }
        if !reduced {
            for from in (0..keep.len()).step_by(chunk) {
                if expired() {
                    return Minimised {
                        bytes: build(&keep),
                        timed_out: true,
                    };
                }
                let to = (from + chunk).min(keep.len());
                let rest: Vec<usize> = keep[..from].iter().chain(&keep[to..]).copied().collect();
                if !rest.is_empty() && fails(&build(&rest)) {
                    keep = rest;
                    n = n.saturating_sub(1).max(2);
                    reduced = true;
                    break;
                }
            }
        }
        if !reduced {
            if n >= keep.len() {
                break;
            }
            n = (n * 2).min(keep.len());
        }
    }
    Minimised {
        bytes: build(&keep),
        timed_out: false,
    }
}
