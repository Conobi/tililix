//! REP outcomes over a fixed matrix, against the recorded reference.
//!
//! Record: `TILILIX_REP_GOLDEN_UPDATE=1 build.sh <id> cargo test -p tililix-engine --lib engine::tests::rep_golden`.

use crate::engine::print::{repeat, RepBudget};
use crate::engine::rig::Rig;
use crate::storage::digest::Digest;
use crate::storage::ScreenKey;

const SCALARS: [(&str, &str); 8] = [
    ("ascii", "x"),
    ("latin1", "\u{e9}"),
    ("box", "\u{2500}"),
    ("cjk", "\u{4e16}"),
    ("zwj-emoji", "\u{1F468}\u{200D}\u{1F469}"),
    ("mark", "e\u{301}"),
    ("regional", "\u{1F1EB}"),
    ("charset", "\x1b(0q"),
];
const ROWS: u16 = 4;

/// One REP case: screen width, scalar, modes, setup prefix, count and budget.
struct Case {
    cols: u16,
    scalar: &'static str,
    insert: bool,
    margins: bool,
    pending: bool,
    protect: bool,
    extra: &'static str,
    count: u64,
    budget: u64,
}

fn counts(cols: u16) -> [u64; 10] {
    let screen = u64::from(ROWS) * u64::from(cols);
    let c = u64::from(cols);
    [
        0,
        1,
        2,
        3,
        c.saturating_sub(1),
        c,
        c + 1,
        screen,
        screen + c + 1,
        65_535,
    ]
}

/// A screen set up by escape sequences: margins, insert, protection, pending wrap, the scalar printed.
fn setup(case: &Case) -> Rig {
    let cols = case.cols;
    let mut rig = Rig::new(ROWS, cols);
    let mut s = String::from(case.extra);
    if case.margins {
        let right = cols.saturating_sub(1).max(2);
        s.push_str(&format!("\x1b[?69h\x1b[2;{right}s"));
    }
    if case.insert {
        s.push_str("\x1b[4h");
    }
    if case.protect {
        s.push_str("\x1b[1\"q");
    }
    s.push_str(&if case.pending {
        format!("\x1b[1;{cols}H")
    } else {
        "\x1b[1;1H".to_owned()
    });
    s.push_str(case.scalar);
    rig.feed(s.as_bytes());
    rig
}

/// Runs the REP of `case` and folds cells, host flags, extents, cursor and the budget left.
fn outcome(case: &Case) -> u64 {
    let mut rig = setup(case);
    let mut b = RepBudget::new(case.budget);
    let want = u16::try_from(case.count).unwrap_or(u16::MAX);
    rig.with_ctx(|cx| repeat(cx, &mut b, want));
    let mut d = Digest::default();
    let set = rig.screens();
    let grid = set.get(ScreenKey::Primary).grid();
    for r in 0..grid.rows() {
        grid.row_cells(r).iter().for_each(|c| d.cell(c));
        d.word(u64::from(grid.row_flags(r).bits()));
        d.word(u64::from(grid.row_extent(r)));
    }
    let (row, col, pending) = rig.cursor();
    d.word(u64::from(row).wrapping_shl(32) | u64::from(col).wrapping_shl(8) | u64::from(pending));
    d.word(b.remaining());
    d.value()
}

fn group_line(name: &str, cases: &[Case]) -> String {
    let mut g = Digest::default();
    cases.iter().for_each(|c| g.word(outcome(c)));
    format!("{name} {:016x}\n", g.value())
}

fn all_groups() -> String {
    let mut out = String::new();
    let big = u64::MAX / 4;
    let case = |cols, scalar, insert, count, budget| Case {
        cols,
        scalar,
        insert,
        margins: false,
        pending: false,
        protect: false,
        extra: "",
        count,
        budget,
    };
    for (sname, scalar) in SCALARS {
        for cols in [1_u16, 2, 80] {
            for insert in [false, true] {
                let mut cases = Vec::new();
                for count in counts(cols) {
                    for margins in [false, true] {
                        for pending in [false, true] {
                            for protect in [false, true] {
                                cases.push(Case {
                                    margins,
                                    pending,
                                    protect,
                                    ..case(cols, scalar, insert, count, big)
                                });
                            }
                        }
                    }
                }
                let mode = if insert { "irm" } else { "plain" };
                out.push_str(&group_line(&format!("{sname}:{cols}:{mode}"), &cases));
            }
        }
    }
    for (name, extra) in [
        ("link", "\x1b]8;;http://example.test\x07"),
        ("semantic", "\x1b]133;A\x07"),
    ] {
        for (sname, scalar) in SCALARS {
            let cases: Vec<Case> = counts(80)
                .iter()
                .map(|&c| Case {
                    extra,
                    ..case(80, scalar, false, c, big)
                })
                .collect();
            out.push_str(&group_line(&format!("{name}:{sname}"), &cases));
        }
    }
    for (sname, scalar) in SCALARS {
        let mut cases = Vec::new();
        for cols in [2_u16, 80] {
            for budget in [0, 1, u64::from(cols) / 2, u64::from(cols) + 1] {
                for insert in [false, true] {
                    let count = u64::from(cols) * 2 + 3;
                    cases.push(case(cols, scalar, insert, count, budget));
                }
            }
        }
        out.push_str(&group_line(&format!("budget:{sname}"), &cases));
    }
    out
}

#[test]
fn rep_matches_the_recorded_outcomes() {
    let got = all_groups();
    let path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/rep-golden.txt");
    if std::env::var_os("TILILIX_REP_GOLDEN_UPDATE").is_some() {
        std::fs::write(&path, &got).expect("write");
        return;
    }
    let want = std::fs::read_to_string(&path).expect("record it with TILILIX_REP_GOLDEN_UPDATE=1");
    let bad: Vec<_> = got
        .lines()
        .zip(want.lines())
        .filter(|(a, b)| a != b)
        .map(|(a, _)| a.split(' ').next().unwrap_or(""))
        .collect();
    assert!(bad.is_empty(), "REP outcomes changed in groups {bad:?}");
    assert_eq!(got.lines().count(), want.lines().count());
}
