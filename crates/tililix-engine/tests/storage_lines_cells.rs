//! Cell-addressed reads (copy) and the characters around a position (word selection).

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    BlockCache, LineResume, Pos, ReadError, ReadLimits, DEFAULT_CACHE_BYTES,
};

fn lim() -> ReadLimits {
    ReadLimits {
        max_lines: usize::MAX,
        max_bytes: 1 << 20,
        max_blocks_decoded: 64,
    }
}

#[test]
fn read_cells_returns_the_text_between_two_positions_with_newlines_between_lines_only() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for l in ["alpha beta", "gamma delta", "epsilon"] {
        rig.line(l);
    }
    rig.lines(10, "z");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let f = snap.first_line();
    let (a, b) = (
        Pos { line: f, off: 6 },
        Pos {
            line: f.saturating_add(2),
            off: 3,
        },
    );
    let mut out = String::new();
    snap.read_cells(
        a,
        b,
        &lim(),
        LineResume::default(),
        &mut BlockCache::new(DEFAULT_CACHE_BYTES),
        &mut out,
    )
    .unwrap();
    assert_eq!(
        out, "beta\ngamma delta\nepsi",
        "the end position is inclusive: cell 3 of `epsilon` is the `i`"
    );
}

/// Catches: the trailing-space trim running on each piece of an over-long line, so the spaces
/// exactly at a cut (interior spaces of the line) are lost from copied text.
#[test]
fn read_cells_keeps_the_spaces_at_the_cut_of_an_over_long_line() {
    use tililix_engine::storage::FreezeLimits;
    let mut rig = Rig::new(4, 40).small_blocks(8);
    let limits = FreezeLimits {
        max_line_bytes: 520,
        ..*rig.s.frozen().limits()
    };
    rig.s.frozen_mut().set_limits(limits);
    rig.line(&format!("{}{}tail", "a".repeat(515), " ".repeat(10)));
    rig.lines(10, "z");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let f = snap.first_line();
    let last = Pos {
        line: f.saturating_add(1),
        off: 100,
    };
    let mut out = String::new();
    snap.read_cells(
        Pos { line: f, off: 0 },
        last,
        &lim(),
        LineResume::default(),
        &mut BlockCache::new(DEFAULT_CACHE_BYTES),
        &mut out,
    )
    .unwrap();
    assert_eq!(
        out,
        format!(
            "{}{}\n{}tail",
            "a".repeat(515),
            " ".repeat(5),
            " ".repeat(5)
        ),
        "five spaces end the first piece and five start the second"
    );
}

/// Catches: a copy that starts or ends inside a wide cluster and returns half of it.
#[test]
fn read_cells_widens_to_whole_clusters() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    rig.line("a\u{4e2d}b"); // cells: a 0, wide 1-2, b 3
    rig.lines(10, "z");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let f = snap.first_line();
    for off in [1, 2] {
        let p = Pos { line: f, off };
        let mut out = String::new();
        snap.read_cells(
            p,
            p,
            &lim(),
            LineResume::default(),
            &mut BlockCache::new(DEFAULT_CACHE_BYTES),
            &mut out,
        )
        .unwrap();
        assert_eq!(out, "\u{4e2d}", "off {off}");
    }
}

#[test]
fn read_cells_resumes_when_the_budget_is_small() {
    let mut rig = Rig::new(4, 30).small_blocks(2);
    rig.line(&"x".repeat(100));
    rig.lines(6, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let f = snap.first_line();
    let small = ReadLimits {
        max_lines: 10,
        max_bytes: 10,
        max_blocks_decoded: 8,
    };
    let last = Pos { line: f, off: 99 };
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (mut at, mut resume, mut out) = (
        Pos { line: f, off: 0 },
        LineResume::default(),
        String::new(),
    );
    for _ in 0..50 {
        let r = snap
            .read_cells(at, last, &small, resume, &mut cache, &mut out)
            .unwrap();
        if r.next_line > f {
            break;
        }
        at = Pos {
            line: r.next_line,
            off: 0,
        };
        resume = r.next;
    }
    assert_eq!(out, "x".repeat(100));
}

/// `line_chars` returns the clusters around `at`, a hard line break counting as one `"\n"`
/// cluster, and the index of `at`'s own cluster.
#[test]
fn line_chars_gives_the_clusters_around_a_position_across_line_breaks() {
    let mut rig = Rig::new(6, 10);
    for l in ["abc", "def", "ghi"] {
        rig.line(l);
    }
    let lines = rig.s.lines(&rig.t).unwrap();
    let mid = Pos {
        line: at(&rig.s, 1, 0).line,
        off: 1,
    }; // the `e`
    let mut out = Vec::new();
    let i = lines
        .line_chars(mid, 2, &mut BlockCache::new(DEFAULT_CACHE_BYTES), &mut out)
        .unwrap();
    assert_eq!(
        (i, out.as_slice()),
        (2, &["\n", "d", "e", "f", "\n"].map(String::from)[..])
    );
}

#[test]
fn line_chars_refuses_a_radius_over_4096() {
    let mut rig = Rig::new(4, 10);
    rig.line("abc");
    let lines = rig.s.lines(&rig.t).unwrap();
    let p = at(&rig.s, 0, 1);
    let (mut cache, mut out) = (BlockCache::new(DEFAULT_CACHE_BYTES), Vec::new());
    assert!(matches!(
        lines.line_chars(p, 4097, &mut cache, &mut out),
        Err(ReadError::BudgetTooLarge)
    ));
    assert!(out.is_empty());
    assert!(lines.line_chars(p, 4096, &mut cache, &mut out).is_ok());
}
