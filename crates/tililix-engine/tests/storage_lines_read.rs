//! read_lines: text, newlines, limits, resume, refusals.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    BlockCache, CellAttrs, HistorySnapshot, LineResume, Pos, ReadError, ReadLimits,
    DEFAULT_CACHE_BYTES, MAX_READ_BYTES,
};

fn limits(lines: usize, bytes: usize) -> ReadLimits {
    ReadLimits {
        max_lines: lines,
        max_bytes: bytes,
        max_blocks_decoded: 8,
    }
}

/// Reads from `first` to the end of the sealed lines, resuming after every call.
fn read_all(snap: &HistorySnapshot, first: Pos, lim: ReadLimits) -> (String, usize) {
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (mut out, mut resume, mut at, mut calls) = (String::new(), LineResume::default(), first, 0);
    loop {
        let r = snap
            .read_lines(at, &lim, resume, &mut cache, &mut out)
            .unwrap();
        calls += 1;
        if r.next_line >= snap.sealed_end() {
            break;
        }
        at = Pos {
            line: r.next_line,
            off: 0,
        };
        resume = r.next;
        assert!(calls < 100_000);
    }
    (out, calls)
}

#[test]
fn read_lines_round_trips_text_and_newlines() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for i in 0..60 {
        rig.line(&format!("line {i:03} the quick brown fox"));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let first = Pos {
        line: snap.first_line(),
        off: 0,
    };
    let (out, _) = read_all(&snap, first, limits(1000, 1 << 20));
    let want: String = (snap.first_line().get()..snap.sealed_end().get())
        .map(|raw| {
            snap.line(id_at(raw))
                .unwrap()
                .unwrap()
                .text
                .trim_end()
                .to_owned()
                + "\n"
        })
        .collect();
    assert_eq!(out, want);
}

/// Catches: a resume that restarts the line (duplicated text) or skips the cut cluster, with a
/// wide-cluster line cut at every possible byte budget.
#[test]
fn a_long_line_read_in_tiny_pieces_equals_the_line() {
    let mut rig = Rig::new(4, 30).small_blocks(2);
    let long: String = (0..400)
        .map(|i| ["a", "\u{4e2d}", "e\u{301}", "\u{1f600}"][i % 4])
        .collect();
    rig.line(&long);
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let first = Pos {
        line: snap.first_line(),
        off: 0,
    };
    let (whole, _) = read_all(&snap, first, limits(1000, 1 << 20));
    assert!(whole.starts_with(&format!("{long}\n")));
    // a cluster is at most 4 bytes here, so 4 is the smallest budget that makes progress
    for piece in [4usize, 5, 7, 64, 513] {
        let (out, calls) = read_all(&snap, first, limits(1000, piece));
        assert_eq!(out, whole, "piece {piece}");
        assert!(calls > 1);
    }
}

#[test]
fn a_resume_token_inside_a_cluster_is_refused() {
    let mut rig = Rig::new(4, 30).small_blocks(2);
    rig.line("e\u{301}e\u{301}e\u{301}");
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut out = String::new();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let r = snap.read_lines(
        Pos {
            line: snap.first_line(),
            off: 0,
        },
        &limits(10, 1 << 20),
        LineResume { byte: 2 },
        &mut cache,
        &mut out,
    );
    assert!(matches!(r, Err(ReadError::BadResume)));
    assert!(out.is_empty(), "out is untouched on error");
}

#[test]
fn read_lines_refuses_64_mib_plus_one() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    rig.lines(40, "x");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = String::from("keep");
    let r = snap.read_lines(
        Pos {
            line: snap.first_line(),
            off: 0,
        },
        &limits(1, MAX_READ_BYTES + 1),
        LineResume::default(),
        &mut cache,
        &mut out,
    );
    assert!(matches!(r, Err(ReadError::BudgetTooLarge)));
    assert_eq!(out, "keep");
    // and exactly the limit is accepted without allocating the limit
    assert!(snap
        .read_lines(
            Pos {
                line: snap.first_line(),
                off: 0
            },
            &limits(1, MAX_READ_BYTES),
            LineResume::default(),
            &mut cache,
            &mut out
        )
        .is_ok());
}

/// Catches: allocating `max_bytes` up front: a read with the 64 MiB limit over 10 short lines
/// must reserve about what it reads (checked with a capacity bound).
#[test]
fn a_huge_limit_does_not_reserve_the_limit() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    rig.lines(40, "x");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = String::new();
    snap.read_lines(
        Pos {
            line: snap.first_line(),
            off: 0,
        },
        &limits(1000, MAX_READ_BYTES),
        LineResume::default(),
        &mut cache,
        &mut out,
    )
    .unwrap();
    assert!(out.capacity() < 1 << 20);
}

#[test]
fn a_decode_cap_stops_the_read_and_says_so() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    rig.lines(80, "d");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = String::new();
    let lim = ReadLimits {
        max_lines: 1000,
        max_bytes: 1 << 20,
        max_blocks_decoded: 1,
    };
    let r = snap
        .read_lines(
            Pos {
                line: snap.first_line(),
                off: 0,
            },
            &lim,
            LineResume::default(),
            &mut cache,
            &mut out,
        )
        .unwrap();
    assert!(r.decode_pending);
    assert_eq!(cache.decodes(), 1);
}

/// Catches: a Kitty placeholder cluster read as its scalars (the host would draw them) or
/// trailing blanks read back.
#[test]
fn placeholders_read_as_one_blank_and_trailing_blanks_are_trimmed() {
    let mut rig = Rig::new(4, 30).small_blocks(2);
    rig.line("seed"); // row 0, overwritten below with a placeholder cell and "x" plus blanks
    let _ = rig.s.grid_mut().put_cluster(
        &mut rig.t,
        0,
        0,
        "\u{10EEEE}\u{305}\u{305}",
        1,
        D,
        CellAttrs::NONE,
    );
    let _ = rig
        .s
        .grid_mut()
        .put_ascii(0, 1, b"x   ", D, CellAttrs::NONE);
    rig.lines(6, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = String::new();
    snap.read_lines(
        Pos {
            line: snap.first_line(),
            off: 0,
        },
        &limits(1, 1 << 20),
        LineResume::default(),
        &mut cache,
        &mut out,
    )
    .unwrap();
    assert_eq!(out, " x\n");
}

/// Catches: every resume inside a long non-ASCII line rescanning the line from its start to
/// check the cut, which made chunked reads of one 100 KB line quadratic in the chunk count.
#[test]
fn resuming_inside_a_long_line_does_not_rescan_it() {
    let mut rig = Rig::new(4, 80).small_blocks(8);
    rig.line(&"é".repeat(50_000));
    rig.lines(10, "z");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let first = Pos {
        line: snap.first_line(),
        off: 0,
    };
    let lim = limits(1, 64);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (mut out, mut resume, mut calls) = (String::new(), LineResume::default(), 0);
    loop {
        let r = snap
            .read_lines(first, &lim, resume, &mut cache, &mut out)
            .unwrap();
        calls += 1;
        if r.next_line > snap.first_line() {
            break;
        }
        resume = r.next;
        assert!(calls < 10_000);
    }
    assert!(calls > 1_500, "{calls} chunks of at most 64 bytes");
    assert_eq!(out, format!("{}\n", "é".repeat(50_000)));
    assert_eq!(
        cache.resume_scans(),
        0,
        "every resume was a cut the cache made"
    );
    // A resume the cache did not make is still checked, and refused mid-cluster.
    let mut other = BlockCache::new(DEFAULT_CACHE_BYTES);
    let r = snap.read_lines(
        first,
        &lim,
        LineResume { byte: 1 },
        &mut other,
        &mut String::new(),
    );
    assert!(matches!(r, Err(ReadError::BadResume)));
    assert_eq!(other.resume_scans(), 1);
}
