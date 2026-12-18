//! The readers digest of the hostile print workloads, against the recorded reference.
//!
//! Record: `TILILIX_READERS_DIGEST_UPDATE=1 build.sh <id> cargo test -p tililix-engine --release --test readers_digest_hostile`.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use std::fmt::Write as _;
use std::path::PathBuf;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig};
use tililix_engine::storage::digest::{history, live_rows, Digest};
use tililix_engine::storage::Size;

#[path = "support/hostile.rs"]
mod hostile;

/// The workload of `mode`, then the cursor home and the same input again over the rows it left: the second
/// pass overwrites spacer heads and wide pairs. A `styled:` mode runs with a foreground set, so a head or a
/// pair takes the pen's style.
fn input(mode: &str) -> Vec<u8> {
    let (styled, base) = mode
        .strip_prefix("styled:")
        .map_or((false, mode), |m| (true, m));
    let mut bytes = Vec::new();
    if styled {
        bytes.extend_from_slice(b"\x1b[31m");
    }
    bytes.extend(hostile::workload(base, 300_000));
    bytes.extend_from_slice(b"\x1b[H");
    bytes.extend(hostile::workload(base, 100_000));
    bytes
}

fn digest_of(mode: &str, size: Size) -> (u64, u64) {
    let cfg = EngineConfig::new(size, std::num::NonZeroU64::MIN);
    let (mut e, mut fx) = (
        Engine::with_config(cfg).expect("engine"),
        Effects::new(DrainBudget::DEFAULT),
    );
    let (mut rows, mut hist) = (Digest::default(), Digest::default());
    for piece in input(mode).chunks(4093) {
        let mut rest = piece;
        while !rest.is_empty() {
            let fed = e.feed(rest, &mut fx);
            rest = &rest[fed.consumed..];
            if fed.consumed == 0 {
                break;
            }
        }
        live_rows(&e, &mut rows);
        history(&mut e, &mut hist);
    }
    (rows.value(), hist.value())
}

#[test]
fn hostile_workloads_leave_the_recorded_rows_and_history() {
    let mut out = String::new();
    let styled = ["styled:head", "styled:pair01", "styled:wide_ok"];
    for mode in hostile::MODES.into_iter().chain(styled) {
        for (rows, cols) in [(24, 80), (5, 7), (3, 1)] {
            let (c, h) = digest_of(mode, Size { rows, cols });
            let _ = writeln!(out, "{mode}:{rows}x{cols} {c:016x} {h:016x}");
        }
    }
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/readers-digest-hostile.txt");
    if std::env::var_os("TILILIX_READERS_DIGEST_UPDATE").is_some() {
        std::fs::write(&path, &out).expect("write");
        return;
    }
    let want =
        std::fs::read_to_string(&path).expect("record it with TILILIX_READERS_DIGEST_UPDATE=1");
    for (a, b) in out.lines().zip(want.lines()) {
        assert_eq!(a, b, "a hostile workload changed what the readers see");
    }
    assert_eq!(out.lines().count(), want.lines().count());
}
