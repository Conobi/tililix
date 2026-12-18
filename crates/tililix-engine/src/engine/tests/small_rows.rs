//! Outcomes over the reachable states of two-row screens 1 to 4 columns wide, against the recorded reference.
//!
//! Record: `TILILIX_SMALL_ROWS_UPDATE=1 build.sh <id> cargo test -p tililix-engine --release --lib engine::tests::small_rows`.
//!
//! For each width, a breadth-first search over sequences of up to `DEPTH` prefix operations keeps one
//! representative per distinct reachable state (cells, host row flags, extents, cursor, pending wrap and the
//! sticky operations used); every probing operation is then applied to every state and the grid hashed.

use crate::engine::rig::Rig;
use crate::storage::digest::Digest;
use crate::storage::Cell;
use crate::storage::ScreenKey;
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Operations in a state's history (the probing operation is one more).
const DEPTH: usize = 4;
const CHUNK: usize = 256;
const ROWS: u16 = 2;

struct Op {
    bytes: Vec<u8>,
    sticky: bool,
}

fn op(s: &str, sticky: bool) -> Op {
    Op {
        bytes: s.as_bytes().to_vec(),
        sticky,
    }
}

/// The operations a state is built from.
fn prefix(cols: u16) -> Vec<Op> {
    let last = cols;
    vec![
        op("\x1b[1;1Ha", false),
        op("\x1b[1;1Hab", false),
        op(&format!("\x1b[1;{last}H\u{4e16}"), false),
        op("\x1b[2;1H\u{4e16}", false),
        op("\x1b[2;1Hx", false),
        op("\x1b[1;1H\u{4e16}a", false),
        op("\x1b[31m", true),
        op("\x1b[1\"q", true),
        op("\x1b[?7l", true),
        op("\x1b[4h", true),
        op(&format!("\x1b[1;{last}Hab"), false),
        op("\x1b[1;1He\u{301}", false),
        op(&format!("\x1b[2;{last}H\u{4e16}"), false),
        op("\x1b[?69h\x1b[2;2s", true),
    ]
}

/// The probing operations: every span kind and edit at every position.
fn probes(cols: u16) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    for r in 1..=ROWS {
        for x in 1..=cols {
            let at = format!("\x1b[{r};{x}H");
            for tail in [
                "a",
                "\u{4e16}",
                "ab",
                "a\u{4e16}",
                "\x1b[2X",
                "\x1b[P",
                "\x1b[2P",
                "\x1b[@",
                "\x1b[K",
                "\x1b[1K",
                "\x1b[?K",
                "\x1b[3b",
            ] {
                v.push(format!("{at}{tail}").into_bytes());
            }
        }
    }
    for g in [
        "\x1b[J", "\x1b[1J", "\x1b[2J", "\x1b[?2J", "\x1b[L", "\x1b[M", "\x1b[S", "\x1b[T",
        "\x1bM", "\x1bD",
    ] {
        v.push(g.as_bytes().to_vec());
    }
    v
}

fn replay(cols: u16, ops: &[&[u8]]) -> Rig {
    let mut rig = Rig::new(ROWS, cols);
    for o in ops {
        rig.feed(o);
    }
    rig
}

/// A cell as separate words, so no field overlaps another.
fn cell_words(c: &Cell) -> [u64; 3] {
    [
        u64::from(c.content().bits()),
        u64::from(c.style().get()),
        u64::from(c.flags().bits()),
    ]
}

/// Cells, host flags, extents, cursor and pending wrap, as words.
fn state_words(rig: &Rig) -> Vec<u64> {
    let set = rig.screens();
    let grid = set.get(ScreenKey::Primary).grid();
    let mut w = Vec::new();
    for r in 0..grid.rows() {
        w.extend(grid.row_cells(r).iter().flat_map(cell_words));
        w.push(u64::from(grid.row_flags(r).bits()));
        w.push(u64::from(grid.row_extent(r)));
    }
    let (row, col, pending) = rig.cursor();
    w.push(u64::from(row).wrapping_shl(32) | u64::from(col).wrapping_shl(8) | u64::from(pending));
    w
}

fn hash(words: &[u64]) -> u64 {
    let mut d = Digest::default();
    words.iter().for_each(|w| d.word(*w));
    d.value()
}

fn bytes_of<'a>(prefix: &'a [Op], seq: &[usize]) -> Vec<&'a [u8]> {
    seq.iter()
        .filter_map(|&k| prefix.get(k))
        .map(|o| o.bytes.as_slice())
        .collect()
}

/// What the engine keeps beyond the host-visible state: each row's hint flags and text style.
fn hint_words(rig: &Rig) -> Vec<u64> {
    let set = rig.screens();
    let grid = set.get(ScreenKey::Primary).grid();
    (0..grid.rows())
        .flat_map(|r| {
            [
                u64::from(grid.hint_flags(r).bits()),
                u64::from(grid.hint_text_style(r).get()),
            ]
        })
        .collect()
}

/// One representative operation sequence per distinct reachable state; with `hints` the engine's own hints are
/// part of the state, so two states that differ only there are both kept.
fn reachable(cols: u16, prefix: &[Op], hints: bool) -> Vec<Vec<usize>> {
    let key = |rig: &Rig| {
        let mut w = state_words(rig);
        if hints {
            w.extend(hint_words(rig));
        }
        w
    };
    let mut seen: BTreeSet<(Vec<u64>, Vec<usize>)> = BTreeSet::new();
    let mut states: Vec<Vec<usize>> = vec![Vec::new()];
    seen.insert((key(&Rig::new(ROWS, cols)), Vec::new()));
    let mut frontier = states.clone();
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        for seq in &frontier {
            for i in 0..prefix.len() {
                let mut s = seq.clone();
                s.push(i);
                let rig = replay(cols, &bytes_of(prefix, &s));
                let mut sticky: Vec<usize> = s
                    .iter()
                    .copied()
                    .filter(|&k| prefix.get(k).is_some_and(|o| o.sticky))
                    .collect();
                sticky.sort_unstable();
                sticky.dedup();
                if seen.insert((key(&rig), sticky)) {
                    next.push(s);
                }
            }
        }
        states.extend(next.iter().cloned());
        frontier = next;
    }
    states
}

fn explore(cols: u16) -> String {
    let (prefix, probes) = (prefix(cols), probes(cols));
    let states = reachable(cols, &prefix, false);
    let mut out = String::new();
    let _ = writeln!(out, "c{cols} states {}", states.len());
    for (n, chunk) in states.chunks(CHUNK).enumerate() {
        let mut d = Digest::default();
        for seq in chunk {
            let base = bytes_of(&prefix, seq);
            for p in &probes {
                let mut ops = base.clone();
                ops.push(p);
                d.word(hash(&state_words(&replay(cols, &ops))));
            }
        }
        let _ = writeln!(out, "c{cols} chunk{n} {:016x}", d.value());
    }
    out
}

fn check(cols: u16) {
    let got = explore(cols);
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(format!("small-rows-reference-c{cols}.txt"));
    if std::env::var_os("TILILIX_SMALL_ROWS_UPDATE").is_some() {
        std::fs::write(&path, &got).expect("write");
        return;
    }
    let want = std::fs::read_to_string(&path).expect("record it with TILILIX_SMALL_ROWS_UPDATE=1");
    let bad: Vec<_> = got
        .lines()
        .zip(want.lines())
        .filter(|(a, b)| a != b)
        .map(|(a, _)| a)
        .collect();
    assert!(
        bad.is_empty(),
        "small-row outcomes changed; first {:?}",
        bad.first()
    );
    assert_eq!(got.lines().count(), want.lines().count());
}

#[test]
fn one_column() {
    check(1);
}

#[test]
fn two_columns() {
    check(2);
}

#[test]
fn three_columns() {
    check(3);
}

#[test]
fn four_columns() {
    check(4);
}

/// Every row hint and the extent stay compatible with the cells (`Rig::invariants` runs the grid checker, which
/// compares them against what the cells support) after every probe on every reachable state, states that differ
/// only in their hints included. Hints are checked by compatibility, never against a recording.
fn hints_stay_compatible(cols: u16) {
    let (prefix, probes) = (prefix(cols), probes(cols));
    for seq in reachable(cols, &prefix, true) {
        let base = bytes_of(&prefix, &seq);
        for p in &probes {
            let mut ops = base.clone();
            ops.push(p);
            let rig = replay(cols, &ops);
            assert_eq!(rig.invariants(), Ok(()), "c{cols} {seq:?} then {p:?}");
        }
    }
}

#[test]
fn hints_stay_compatible_one_column() {
    hints_stay_compatible(1);
}

#[test]
fn hints_stay_compatible_two_columns() {
    hints_stay_compatible(2);
}

#[test]
fn hints_stay_compatible_three_columns() {
    hints_stay_compatible(3);
}

#[test]
fn hints_stay_compatible_four_columns() {
    hints_stay_compatible(4);
}
