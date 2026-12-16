//! Hostile and extreme inputs to anchors and readers.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::*;

/// Catches: a stale handle that resolves to a stranger after its slot was reused many times.
#[test]
fn stale_anchor_never_resolves_to_another() {
    let mut rig = Rig::new(4, 20);
    let p0 = at(&rig.s, 0, 0);
    let mut old = Vec::new();
    for i in 0..20_000u16 {
        let a = rig
            .s
            .track(at(&rig.s, i % 4, i % 20), AnchorPolicy::DropOnChange)
            .unwrap();
        old.push(a);
        rig.s.untrack(a);
    }
    let live = rig.s.track(p0, AnchorPolicy::DropOnChange).unwrap();
    for a in old {
        assert_ne!(a, live);
        assert_eq!(rig.s.anchor_pos(a), AnchorState::Dropped(DropReason::Stale));
    }
    assert_eq!(rig.s.anchor_pos(live), AnchorState::At(p0));
}

/// Catches: a registry that grows without a cap, or a refusal that leaks a slot.
#[test]
fn anchor_flood_is_refused_at_the_cap() {
    let mut rig = Rig::new(4, 20);
    let p = at(&rig.s, 0, 0);
    let mut n = 0;
    while rig.s.track(p, AnchorPolicy::DropOnChange).is_ok() {
        n += 1;
        assert!(n <= MAX_ANCHORS);
    }
    assert_eq!(n, MAX_ANCHORS - HOST_ANCHORS);
    assert_eq!(
        rig.s.track(p, AnchorPolicy::DropOnChange),
        Err(AnchorError::Full)
    );
    assert_eq!(
        rig.s.anchor_count(),
        MAX_ANCHORS - HOST_ANCHORS,
        "a refusal takes no slot"
    );
}

/// Catches: an event queue with one entry per change instead of one per anchor.
#[test]
fn anchor_events_never_overflow() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    let p = at(&rig.s, 0, 0);
    let all: Vec<_> = (0..MAX_ANCHORS - HOST_ANCHORS)
        .map(|_| rig.s.track(p, AnchorPolicy::DropOnChange).unwrap())
        .collect();
    for _ in 0..3 {
        rig.s.scroll_up(
            &rig.t,
            Region::full(Size::checked(4, 20).unwrap()),
            4,
            Fill::BLANK,
        );
    } // drops (history on: moves to pending)
    rig.s.erase_scrollback();
    rig.s.reset();
    let (mut notices, mut events) = (Vec::new(), Vec::new());
    rig.s.take_history_events(&mut notices, &mut events);
    assert_eq!(events.len(), all.len(), "exactly one event per anchor");
    let unique: std::collections::BTreeSet<_> = events.iter().map(|e| e.anchor).collect();
    assert_eq!(unique.len(), events.len());
}

fn read_limits() -> ReadLimits {
    ReadLimits {
        max_lines: 1000,
        max_bytes: 1 << 20,
        max_blocks_decoded: 64,
    }
}

/// Catches: a resume offset that indexes the text unchecked (a slice panic on a char boundary or
/// past the end) or a read that appends before it fails.
#[test]
fn a_hostile_resume_token_never_panics_and_never_reads_out_of_range() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for i in 0..60 {
        rig.line(&format!("\u{e9}{i} \u{4e16}\u{754c} line"));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let (first, end) = (snap.first_line(), snap.sealed_end());
    for line in [first, id_at(end.get() - 1), end, id_at(u64::MAX)] {
        for byte in [0usize, 1, 2, 3, usize::MAX, usize::MAX - 1] {
            let mut out = String::from("keep");
            let r = snap.read_lines(
                Pos { line, off: 0 },
                &read_limits(),
                LineResume { byte },
                &mut BlockCache::new(DEFAULT_CACHE_BYTES),
                &mut out,
            );
            match r {
                Ok(_) => assert!(out.starts_with("keep"), "{line:?} {byte}"),
                Err(_) => assert_eq!(out, "keep", "out is untouched on an error"),
            }
        }
    }
    for off in [0u32, 1, u32::MAX] {
        let mut out = String::new();
        let _ = snap.read_lines(
            Pos { line: first, off },
            &read_limits(),
            LineResume::default(),
            &mut BlockCache::new(DEFAULT_CACHE_BYTES),
            &mut out,
        );
    }
}

#[test]
fn a_corrupt_block_reads_as_an_error_not_a_panic_and_the_rest_still_reads() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for i in 0..60 {
        rig.line(&format!("row {i:03}"));
    }
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line().get();
    corrupt_and_republish(&mut rig, 1); // lines first+8 .. first+16
    let snap = rig.s.history();
    let mut c = BlockCache::new(DEFAULT_CACHE_BYTES);
    assert!(matches!(
        snap.line(id_at(first + 9)),
        Err(ReadError::Corrupt { .. })
    ));
    // a read across the bad block fails whole, with `out` untouched
    let mut out = String::from("keep");
    let r = snap.read_lines(
        Pos {
            line: id_at(first),
            off: 0,
        },
        &read_limits(),
        LineResume::default(),
        &mut c,
        &mut out,
    );
    assert!(matches!(r, Err(ReadError::Corrupt { .. })));
    assert_eq!(out, "keep");
    // the blocks around it still read
    let (mut before, mut after) = (String::new(), String::new());
    let lim = ReadLimits {
        max_lines: 8,
        ..read_limits()
    };
    snap.read_lines(
        Pos {
            line: id_at(first),
            off: 0,
        },
        &lim,
        LineResume::default(),
        &mut c,
        &mut before,
    )
    .unwrap();
    snap.read_lines(
        Pos {
            line: id_at(first + 16),
            off: 0,
        },
        &lim,
        LineResume::default(),
        &mut c,
        &mut after,
    )
    .unwrap();
    assert!(before.starts_with("row 000\n") && after.starts_with("row 016\n"));
}

#[test]
fn read_cells_and_locate_refuse_inverted_and_out_of_range_input() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for i in 0..40 {
        rig.line(&format!("row {i:03}"));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    converge(&snap, 30, 1 << 20);
    let (first, end) = (snap.first_line(), snap.sealed_end());
    let mut c = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (a, b) = (
        Pos {
            line: id_at(first.get() + 3),
            off: 2,
        },
        Pos {
            line: id_at(first.get() + 1),
            off: 0,
        },
    );
    let mut out = String::from("keep");
    let r = snap
        .read_cells(
            a,
            b,
            &read_limits(),
            LineResume::default(),
            &mut c,
            &mut out,
        )
        .unwrap();
    assert_eq!(
        (r.lines, out.as_str()),
        (0, "keep"),
        "an inverted range is an empty read"
    );
    let beyond = Pos { line: end, off: 0 };
    assert!(matches!(
        snap.read_cells(
            beyond,
            beyond,
            &read_limits(),
            LineResume::default(),
            &mut c,
            &mut out
        ),
        Err(ReadError::NotSealed { .. })
    ));
    let huge = Pos {
        line: first,
        off: u32::MAX,
    };
    assert!(
        snap.read_cells(
            huge,
            huge,
            &read_limits(),
            LineResume::default(),
            &mut c,
            &mut out
        )
        .is_ok(),
        "an offset past the line is clamped"
    );
    let l = LocateLimits {
        max_scan_bytes: 1 << 20,
    };
    let mut cells = Vec::new();
    assert!(matches!(
        snap.locate(30, first, &[4, 1], &l, &mut c, &mut cells),
        Err(ReadError::BadResume)
    ));
    assert!(matches!(
        snap.locate(30, end, &[0], &l, &mut c, &mut cells),
        Err(ReadError::NotSealed { .. })
    ));
    assert!(cells.is_empty());
    let got = snap
        .locate(30, first, &[0, 1_000_000], &l, &mut c, &mut cells)
        .unwrap();
    assert_eq!(
        got.located, 2,
        "an offset past the text is answered, not refused"
    );
}

#[test]
fn line_chars_never_allocates_more_than_its_radius() {
    let mut rig = Rig::new(4, 10);
    for l in ["abc", "def", "ghi"] {
        rig.line(l);
    }
    let lines = rig.s.lines(&rig.t).unwrap();
    let p = at(&rig.s, 1, 1);
    let mut out = Vec::new();
    let i = lines
        .line_chars(p, 4096, &mut BlockCache::new(DEFAULT_CACHE_BYTES), &mut out)
        .unwrap();
    assert!(
        i < out.len() && out.len() <= 16,
        "only what exists is returned: {}",
        out.len()
    );
    assert!(
        out.capacity() < 4096,
        "the radius is a bound, not a reservation: {}",
        out.capacity()
    );
}

#[test]
fn anchors_in_rows_and_retarget_work_the_way_kitty_uses_them() {
    let mut rig = Rig::new(24, 80).small_blocks(16);
    rig.lines(30, "w");
    let mut tracked = Vec::new();
    for i in 0..2000 {
        rig.line(&format!("p{i}"));
        let p = at(&rig.s, 22, 0); // the line just printed
        tracked.push((rig.s.track(p, AnchorPolicy::DropOnChange).unwrap(), p));
    }
    let mut live = Vec::new();
    rig.s.anchors_in_rows(0..24, &mut live);
    assert!(
        live.len() >= 20,
        "the newest placements are on live rows: {}",
        live.len()
    );
    assert!(live.iter().all(|e| tracked.contains(e)));
    rig.lines(100, "x");
    rig.s.settle(&rig.t);
    for (a, p) in &tracked {
        assert_eq!(rig.s.anchor_pos(*a), AnchorState::At(*p));
    }
    let to = at(&rig.s, 5, 0);
    for (i, (a, _)) in tracked.iter().enumerate() {
        if i % 2 == 1 {
            rig.s.retarget(*a, to).unwrap();
        } else {
            assert!(rig.s.untrack(*a));
        }
    }
    assert_eq!(rig.s.anchor_count(), 1000);
    let (mut notices, mut events) = (Vec::new(), Vec::new());
    rig.s.take_history_events(&mut notices, &mut events);
    events.clear();
    rig.s.take_history_events(&mut notices, &mut events);
    assert!(events.is_empty(), "no event repeats");
}
