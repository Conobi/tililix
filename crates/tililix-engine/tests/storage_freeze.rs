//! The synchronous freeze path: rows that left the grid become stored lines.

use tililix_engine::storage::block::LineFlags;
use tililix_engine::storage::{
    CellAttrs, Fill, LineId, Region, RowFlags, Screen, ScreenKey, Size, StyleId, TableBudgets,
    Tables,
};

const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;

fn world(rows: u16, cols: u16) -> (Screen, Tables) {
    (
        Screen::new(ScreenKey::Primary, Size { rows, cols }).expect("screen"),
        Tables::new(TableBudgets::default(), 7),
    )
}

fn put(s: &mut Screen, row: u16, text: &str) {
    let n = s.grid_mut().put_ascii(row, 0, text.as_bytes(), D, NONE);
    assert_eq!(usize::from(n), text.len());
}

fn wrap(s: &mut Screen, row: u16, cont: bool) {
    let f = RowFlags::EMPTY.with_wrap(true).with_wrap_continuation(cont);
    s.grid_mut().set_row_flags(row, f);
}

fn cont(s: &mut Screen, row: u16) {
    s.grid_mut()
        .set_row_flags(row, RowFlags::EMPTY.with_wrap_continuation(true));
}

/// Scrolls `n` rows off the top (the scroll freezes inline when due) and settles the rest.
fn push_off(s: &mut Screen, t: &Tables, n: u16) {
    let full = Region::full(s.size());
    s.scroll_up(t, full, n, Fill::BLANK);
    s.settle(t);
}

/// Every stored line as `(text, cells)`.
fn stored(s: &Screen) -> Vec<(String, u32)> {
    let f = s.frozen();
    (f.first_line().get()..f.frozen_end().get())
        .map(|raw| {
            let id = LineId::ORIGIN.saturating_add(raw - LineId::ORIGIN.get());
            let l = f.line(id).expect("in range").expect("decodes");
            (l.text, l.cells)
        })
        .collect()
}

#[test]
fn a_scrolled_row_freezes_into_one_line_with_ascii_flags() {
    let (mut s, t) = world(3, 10);
    put(&mut s, 0, "alpha");
    push_off(&mut s, &t, 1);
    assert_eq!(stored(&s), vec![("alpha".to_owned(), 5)]);
    let l = s.frozen().line(s.frozen().first_line()).unwrap().unwrap();
    assert!(l.flags.has(LineFlags::ASCII) && l.flags.has(LineFlags::SIMPLE_WIDTH));
    assert_eq!(s.frozen().frozen_end(), s.first_live_line());
}

/// Catches: dropping the hard-line trim (trailing blanks must not be stored).
#[test]
fn trailing_blanks_of_a_hard_line_are_trimmed() {
    let (mut s, t) = world(3, 10);
    put(&mut s, 0, "ab   ");
    push_off(&mut s, &t, 1);
    assert_eq!(stored(&s), vec![("ab".to_owned(), 2)]);
}

#[test]
fn an_empty_row_freezes_to_an_empty_line() {
    let (mut s, t) = world(3, 10);
    push_off(&mut s, &t, 2);
    assert_eq!(stored(&s), vec![(String::new(), 0), (String::new(), 0)]);
}

/// Catches: starting a new line at a continuation row, or losing the wrap row's trailing blanks.
#[test]
fn wrapped_rows_join_into_one_line_and_keep_interior_blanks() {
    let (mut s, t) = world(4, 5);
    put(&mut s, 0, "ab   ");
    wrap(&mut s, 0, false);
    put(&mut s, 1, "cd");
    cont(&mut s, 1);
    push_off(&mut s, &t, 2);
    assert_eq!(stored(&s), vec![("ab   cd".to_owned(), 7)]);
}

/// Catches: closing an orphaned wrap row without re-trimming its trailing blanks.
#[test]
fn an_orphaned_wrap_row_is_trimmed_like_a_hard_line() {
    let (mut s, t) = world(4, 5);
    put(&mut s, 0, "ab   ");
    wrap(&mut s, 0, false);
    put(&mut s, 1, "x");
    push_off(&mut s, &t, 2);
    assert_eq!(stored(&s), vec![("ab".to_owned(), 2), ("x".to_owned(), 1)]);
    assert_eq!(s.frozen().frozen_end(), s.first_live_line());
}

#[test]
fn a_wide_cell_counts_two_cells_and_its_tail_adds_no_text() {
    let (mut s, t) = world(3, 6);
    let _ = s.grid_mut().put(0, 0, 'a', 1, D, NONE);
    let _ = s.grid_mut().put(0, 1, '世', 2, D, NONE);
    let _ = s.grid_mut().put(0, 3, 'b', 1, D, NONE);
    push_off(&mut s, &t, 1);
    assert_eq!(stored(&s), vec![("a世b".to_owned(), 4)]);
    let l = s.frozen().line(s.frozen().first_line()).unwrap().unwrap();
    assert!(!l.flags.has(LineFlags::SIMPLE_WIDTH) && !l.flags.has(LineFlags::ASCII));
}

/// Catches: storing a control character (the frozen text must never carry one).
#[test]
fn control_scalars_freeze_as_spaces() {
    let (mut s, t) = world(3, 6);
    let _ = s.grid_mut().put(0, 0, 'a', 1, D, NONE);
    let _ = s.grid_mut().put(0, 1, '\u{1b}', 1, D, NONE);
    let _ = s.grid_mut().put(0, 2, 'b', 1, D, NONE);
    push_off(&mut s, &t, 1);
    assert_eq!(stored(&s), vec![("a b".to_owned(), 3)]);
}

/// Catches: the soft cap acting as a drop point. Rows are 8 columns wide (64
/// bytes), the soft cap holds 4 rows, and 5,000 single-row scrolls must freeze, never drop.
#[test]
fn pending_dropped_stays_zero() {
    let (mut s, t) = world(4, 8);
    s.set_max_pending_bytes(4 * 64);
    let full = Region::full(s.size());
    for i in 0..5_000_u32 {
        put(&mut s, 0, &format!("{i:07}"));
        s.scroll_up(&t, full, 1, Fill::BLANK);
        assert!(
            s.pending_bytes() <= 4 * 64 + 64,
            "the ring stays near the soft cap"
        );
    }
    s.settle(&t);
    assert_eq!(s.stats().pending_dropped, 0);
    assert_eq!(stored(&s).len(), 5_000);
    assert_eq!(stored(&s)[4_999].0, "0004999");
}

/// Catches: `scroll_up` that pushes rows and never freezes. A flood of scrolls
/// with no `freeze_pending`, no `settle` and the default knobs must leave the ring below one
/// batch plus the grid, with the rest already stored.
#[test]
fn scroll_up_freezes_inline_when_due_and_leaves_a_small_scroll_pending() {
    let (mut s, t) = world(4, 8);
    let full = Region::full(s.size());
    for i in 0..10_u32 {
        put(&mut s, 0, &format!("{i:07}"));
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    assert_eq!(
        s.pending_len(),
        10,
        "a small scroll leaves its rows pending"
    );
    assert_eq!(s.frozen().counters().rows, 0);
    for i in 10..200_u32 {
        put(&mut s, 0, &format!("{i:07}"));
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    assert!(
        s.pending_len() < 64,
        "a full batch froze on the way: {}",
        s.pending_len()
    );
    assert_eq!(s.frozen().counters().rows + s.pending_len(), 200);
    assert_eq!(s.stats().pending_dropped, 0);
    s.settle(&t);
    assert_eq!(stored(&s).len(), 200);
}

/// Catches: `clear_screen_into_history` that bypasses the inline freeze, and a report whose
/// `live_epoch_bumped` was computed before the freeze cut a piece.
#[test]
fn clearing_into_history_freezes_a_full_grid_when_due() {
    let (mut s, t) = world(100, 4);
    for r in 0..100 {
        put(&mut s, r, "ab");
    }
    let rep = s.clear_screen_into_history(&t);
    assert_eq!(rep.into_history, 100);
    assert!(s.pending_len() < 64);
    assert_eq!(s.frozen().counters().rows + s.pending_len(), 100);
    s.settle(&t);
    assert_eq!(stored(&s).len(), 100);
}
use tililix_engine::storage::{Color, Semantic, Style};

fn red(tables: &mut Tables) -> StyleId {
    tables.intern_style(Style {
        fg: Color::Palette(1),
        ..Style::default()
    })
}

fn line(s: &Screen, n: u64) -> tililix_engine::storage::FrozenLine {
    let id = s.frozen().first_line().saturating_add(n);
    s.frozen().line(id).expect("in range").expect("decodes")
}

/// Catches: dropping the run for a style change, or storing a run for the default style.
#[test]
fn a_styled_span_becomes_a_run_and_a_return_to_default_is_an_explicit_run() {
    let (mut s, mut t) = world(3, 10);
    let r = red(&mut t);
    put(&mut s, 0, "ab");
    s.grid_mut().put_ascii(0, 2, b"cd", r, NONE);
    s.grid_mut().put_ascii(0, 4, b"ef", D, NONE);
    push_off(&mut s, &t, 1);
    let l = line(&s, 0);
    assert_eq!(l.text, "abcdef");
    let starts: Vec<(u32, Color)> = l.runs.iter().map(|r| (r.start, r.style.fg)).collect();
    assert_eq!(starts, vec![(2, Color::Palette(1)), (4, Color::Default)]);
}

/// Catches: reading a style id through a cache that outlives a batch. The table
/// is reset between the two freezes, so the new style reuses the id the cache still holds; a
/// stale cache then stores the old colour for the new text.
#[test]
fn the_style_cache_does_not_survive_a_batch() {
    let (mut s, mut t) = world(3, 10);
    let r = red(&mut t);
    s.grid_mut().put_ascii(0, 0, b"aa", r, NONE);
    push_off(&mut s, &t, 1);
    t.reset();
    let blue = t.intern_style(Style {
        fg: Color::Palette(4),
        ..Style::default()
    });
    assert_eq!(
        blue, r,
        "precondition: the slab hands the freed id out again"
    );
    s.grid_mut().put_ascii(0, 0, b"bb", blue, NONE);
    push_off(&mut s, &t, 1);
    assert_eq!(line(&s, 1).runs[0].style.fg, Color::Palette(4));
}

/// Catches: marks lost when a row is not SIMPLE (OSC 133 marks live in cell flags).
#[test]
fn a_semantic_mark_is_a_run_with_the_mark() {
    let (mut s, t) = world(3, 10);
    let prompt = CellAttrs {
        protected: false,
        semantic: Semantic::Prompt,
    };
    let _ = s.grid_mut().put(0, 0, '$', 1, D, prompt);
    let _ = s.grid_mut().put(0, 1, ' ', 1, D, NONE);
    let _ = s.grid_mut().put(0, 2, 'l', 1, D, NONE);
    push_off(&mut s, &t, 1);
    let l = line(&s, 0);
    assert_eq!(l.runs[0].semantic, Semantic::Prompt);
    assert_eq!(l.runs[1].semantic, Semantic::None);
}

/// Catches: a trailing styled blank trimmed away (a styled blank is a coloured cell).
#[test]
fn a_styled_trailing_blank_is_kept() {
    let (mut s, mut t) = world(3, 6);
    let r = red(&mut t);
    s.grid_mut().put_ascii(0, 0, b"ab", D, NONE);
    s.grid_mut().put_ascii(0, 2, b"  ", r, NONE);
    push_off(&mut s, &t, 1);
    let l = line(&s, 0);
    assert_eq!((l.text.as_str(), l.cells), ("ab  ", 4));
}

/// Catches: links not resolved, or the same link stored twice in one block.
#[test]
fn links_are_interned_per_block_and_resolved_on_read() {
    let (mut s, mut t) = world(4, 8);
    let link = t
        .intern_link(Some("k"), "https://example.org/")
        .expect("link");
    let styled = t.intern_style(Style {
        link,
        ..Style::default()
    });
    s.grid_mut().put_ascii(0, 0, b"hi", styled, NONE);
    s.grid_mut().put_ascii(1, 0, b"yo", styled, NONE);
    push_off(&mut s, &t, 2);
    for n in 0..2 {
        let l = line(&s, n);
        let link = l.runs[0].link.as_ref().expect("link");
        assert_eq!(link.uri, "https://example.org/");
        assert_eq!(link.id.as_deref(), Some("k"));
        assert!(l.flags.has(LineFlags::HAS_LINK));
    }
}

use tililix_engine::storage::{BlockCodec, CodecError, FreezeLimits, Lz4Safe};
use tililix_engine::sync::Arc as StdArc;

fn frozen_text(s: &Screen) -> Vec<String> {
    stored(s).into_iter().map(|(t, _)| t).collect()
}

/// Freezes `n` lines `line-<i><pad>` (each one row) with the given limits.
fn freeze_n(limits: FreezeLimits, n: u32) -> Screen {
    freeze_padded(limits, n, "")
}

fn freeze_padded(limits: FreezeLimits, n: u32, pad: &str) -> Screen {
    let (mut s, t) = world(3, 48);
    s.frozen_mut().set_limits(limits);
    let full = Region::full(s.size());
    for i in 0..n {
        put(&mut s, 0, &format!("line-{i}{pad}"));
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    s.settle(&t);
    s
}

/// Catches: a block start computed from the wrong base (a line would read from its neighbour
/// block), and an off-by-one at the seal boundary.
#[test]
fn the_tail_seals_at_the_line_cap_and_every_id_reads_back() {
    let limits = FreezeLimits {
        seal_lines: 8,
        compress_at_seal: false,
        ..FreezeLimits::default()
    };
    let s = freeze_n(limits, 100);
    let blocks: Vec<usize> = s.frozen().blocks().map(|b| b.line_count()).collect();
    assert_eq!(
        blocks,
        vec![8; 12],
        "twelve full blocks, four lines still in the tail"
    );
    let expect: Vec<String> = (0..100).map(|i| format!("line-{i}")).collect();
    assert_eq!(frozen_text(&s), expect);
}

/// Catches: compress-at-seal ignoring its switch, or counting blocks that did not shrink.
#[test]
fn blocks_pack_at_seal_when_asked_and_read_back_the_same() {
    let on = FreezeLimits {
        seal_lines: 64,
        compress_at_seal: true,
        ..FreezeLimits::default()
    };
    let off = FreezeLimits {
        compress_at_seal: false,
        ..on
    };
    let pad = "-abababababababababababababab";
    let (a, b) = (freeze_padded(on, 200, pad), freeze_padded(off, 200, pad));
    assert!(a.frozen().blocks().all(|x| x.is_packed()));
    assert!(b.frozen().blocks().all(|x| !x.is_packed()));
    assert_eq!(frozen_text(&a), frozen_text(&b));
    assert_eq!(a.stats().blocks_compressed, 3);
    assert!(a.frozen().stored_bytes() < b.frozen().stored_bytes());
}

#[test]
fn seal_now_refuses_while_a_line_is_open_and_seals_closed_lines_otherwise() {
    let (mut s, t) = world(4, 5);
    put(&mut s, 0, "abcde");
    wrap(&mut s, 0, false);
    let full = Region::full(s.size());
    s.scroll_up(&t, full, 1, Fill::BLANK);
    s.freeze_batch(1, &t);
    assert!(s.frozen().has_open_line());
    assert!(!s.frozen_mut().seal_now(), "an open line blocks the seal");
    s.settle(&t);
    assert!(s.frozen_mut().seal_now());
    assert!(!s.frozen_mut().seal_now(), "nothing left to seal");
    assert_eq!(frozen_text(&s), vec!["abcde".to_owned()]);
}

/// Catches: a decode error that panics, or one that hides the lines that are still readable.
#[test]
fn a_block_that_fails_to_decode_is_an_error_and_the_tail_still_reads() {
    struct Broken;
    impl BlockCodec for Broken {
        fn compress(&self, raw: &[u8], out: &mut Vec<u8>) {
            Lz4Safe.compress(raw, out);
        }
        fn decompress(&self, _: &[u8], _: usize, _: &mut Vec<u8>) -> Result<(), CodecError> {
            Err(CodecError::Corrupt)
        }
    }
    let limits = FreezeLimits {
        seal_lines: 64,
        compress_at_seal: true,
        ..FreezeLimits::default()
    };
    let mut s = freeze_n(limits, 70);
    s.frozen_mut().set_codec(StdArc::new(Broken));
    let first = s.frozen().first_line();
    assert_eq!(s.frozen().line(first), Some(Err(CodecError::Corrupt)));
    let last = s.frozen().frozen_end().get() - 1;
    let last_id = first.saturating_add(last - first.get());
    assert!(s.frozen().line(last_id).expect("in range").is_ok());
}

/// Writes `rows` rows of `cols` copies of `ch`, each wrapped into the next, then one hard row
/// `tail`; scrolls them all off and settles. Returns the total of cuts since creation, read from
/// `Frozen::counters` because the inline freezes inside `scroll_up` return no report.
fn long_line(cols: u16, rows: u32, ch: u8, tail: &str, limits: FreezeLimits) -> (Screen, u64) {
    let (mut s, t) = world(2, cols);
    s.frozen_mut().set_limits(limits);
    let full = Region::full(s.size());
    let text = vec![ch; usize::from(cols)];
    for i in 0..rows {
        s.grid_mut().put_ascii(0, 0, &text, D, NONE);
        wrap(&mut s, 0, i > 0);
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    put(&mut s, 0, tail);
    cont(&mut s, 0);
    s.settle(&t);
    let full = Region::full(s.size());
    s.scroll_up(&t, full, 1, Fill::BLANK);
    s.settle(&t);
    let cuts = s.frozen().counters().pieces_cut;
    (s, cuts)
}

/// Catches: a cut that loses or duplicates cells, a missing CONTINUES flag, a piece over the
/// byte limit (`>` turned into `>=` or the check removed).
#[test]
fn a_long_line_is_cut_into_pieces_at_the_byte_limit() {
    let limits = FreezeLimits::default().with_max_line_bytes(520);
    let (s, cuts) = long_line(100, 30, b'x', "end", limits);
    let lines: Vec<_> = {
        let f = s.frozen();
        let mut v = Vec::new();
        let mut id = f.first_line();
        while id < f.frozen_end() {
            v.push(f.line(id).unwrap().unwrap());
            id = id.saturating_add(1);
        }
        v
    };
    assert_eq!(cuts as usize, lines.len() - 1);
    assert!(lines.iter().all(|l| l.text.len() <= 520));
    let (last, rest) = lines.split_last().expect("lines");
    assert!(rest.iter().all(|l| l.flags.has(LineFlags::CONTINUES)));
    assert!(!last.flags.has(LineFlags::CONTINUES));
    let joined: String = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(joined, format!("{}end", "x".repeat(3_000)));
    assert_eq!(lines.iter().map(|l| u64::from(l.cells)).sum::<u64>(), 3_003);
    assert_eq!(s.frozen().frozen_end(), s.first_live_line());
}

/// Catches: cutting between the bytes of a scalar, or between a wide cell's halves.
#[test]
fn a_cut_never_splits_a_wide_cluster() {
    let limits = FreezeLimits::default().with_max_line_bytes(520);
    let (mut s, t) = world(2, 100);
    s.frozen_mut().set_limits(limits);
    let full = Region::full(s.size());
    for i in 0..20 {
        for col in (0..100).step_by(2) {
            let _ = s.grid_mut().put(0, col, '世', 2, D, NONE);
        }
        wrap(&mut s, 0, i > 0);
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    s.settle(&t);
    let f = s.frozen();
    let mut id = f.first_line();
    while id < f.frozen_end() {
        let l = f.line(id).unwrap().unwrap();
        assert_eq!(u32::try_from(l.text.chars().count()).unwrap() * 2, l.cells);
        id = id.saturating_add(1);
    }
}

/// Catches: removing the piece check, so a 10 MiB line becomes one stored line past the
/// block limits, and a decoder-visible payload above `MAX_BLOCK_PAYLOAD_BYTES`.
#[test]
fn ten_megabyte_line_is_cut_into_pieces() {
    use tililix_engine::storage::block::{MAX_BLOCK_PAYLOAD_BYTES, MAX_LINE_BYTES};
    let (s, cuts) = long_line(1_000, 10_500, b'z', "", FreezeLimits::default());
    assert!(
        cuts >= 10,
        "a 10 MiB line needs at least ten pieces, got {cuts}"
    );
    for b in s.frozen().blocks() {
        assert!(b.raw_len() <= MAX_BLOCK_PAYLOAD_BYTES);
    }
    let f = s.frozen();
    let mut total = 0_u64;
    let mut id = f.first_line();
    while id < f.frozen_end() {
        let l = f.line(id).unwrap().unwrap();
        assert!(l.text.len() <= MAX_LINE_BYTES);
        total += u64::from(l.cells);
        id = id.saturating_add(1);
    }
    assert_eq!(total, 10_500_000);
    assert_eq!(s.stats().pending_dropped, 0);
}

/// Catches: the cut limit being clamped below the cluster size (a cut must always progress).
#[test]
fn the_line_limit_is_clamped_to_two_maximal_clusters() {
    assert_eq!(
        FreezeLimits::default()
            .with_max_line_bytes(1)
            .max_line_bytes,
        520
    );
    assert_eq!(
        FreezeLimits::default()
            .with_max_line_bytes(usize::MAX)
            .max_line_bytes,
        1 << 20
    );
}

use tililix_engine::storage::Pos;

/// Catches: forgetting `first += cuts`, forgetting the `live_epoch` bump, and a stale
/// `prefix_cells` after a cut (the live top row's offset must be relative to the open piece).
#[test]
fn cuts_move_the_live_line_numbering_and_the_prefix() {
    let limits = FreezeLimits::default().with_max_line_bytes(520);
    let (mut s, t) = world(2, 100);
    s.frozen_mut().set_limits(limits);
    let full = Region::full(s.size());
    let epoch = s.live_epoch();
    for i in 0..30 {
        s.grid_mut().put_ascii(0, 0, &[b'x'; 100], D, NONE);
        wrap(&mut s, 0, i > 0);
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    cont(&mut s, 0);
    put(&mut s, 0, "tail");
    s.settle(&t);
    assert!(
        s.frozen().has_open_line(),
        "the live top row continues the line"
    );
    assert_eq!(s.first_live_line(), s.frozen().frozen_end());
    assert!(s.live_epoch() > epoch);
    let pos = s.pos_of_cell(0, 0).expect("cell");
    assert_eq!(
        pos,
        Pos {
            line: s.frozen().frozen_end(),
            off: s.frozen().open_cells()
        }
    );
}

/// Catches: leaving an orphaned open line in the store when the live top row does not
/// continue it.
#[test]
fn settle_closes_an_orphan_the_live_top_row_does_not_continue() {
    let (mut s, t) = world(3, 5);
    put(&mut s, 0, "abcde");
    wrap(&mut s, 0, false);
    put(&mut s, 1, "next");
    push_off(&mut s, &t, 1);
    assert!(!s.frozen().has_open_line());
    assert_eq!(stored(&s), vec![("abcde".to_owned(), 5)]);
    assert_eq!(s.frozen().frozen_end(), s.first_live_line());
    assert_eq!(s.pos_of_cell(0, 0).unwrap().line, s.first_live_line());
}

/// Catches: `settle` applying the line-id bookkeeping of one freeze twice: the
/// batch applies its own cuts, and the orphan close must not re-apply them from a merged report.
#[test]
fn settle_applies_each_cut_once() {
    let limits = FreezeLimits::default().with_max_line_bytes(520);
    let (mut s, t) = world(2, 100);
    s.frozen_mut().set_limits(limits);
    let full = Region::full(s.size());
    for i in 0..30 {
        s.grid_mut().put_ascii(0, 0, &[b'x'; 100], D, NONE);
        wrap(&mut s, 0, i > 0);
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    // The live top row is blank and no continuation: the open line is an orphan at settle.
    s.settle(&t);
    assert!(s.frozen().counters().pieces_cut > 0, "the line was cut");
    assert!(!s.frozen().has_open_line());
    assert_eq!(s.first_live_line(), s.frozen().frozen_end());
}

/// `frozen-text-has-no-controls`. Axes varied: every C0 control, DEL, every C1 control, written
/// as single scalars and inside clusters, in rows of mixed content, over both path kinds.
/// Axes fixed: width 1 for the written scalars (the printer's own decision, not the freezer's).
/// Catches: removing the control-to-space rule in `push_scalar`.
#[test]
fn frozen_text_has_no_controls() {
    let controls: Vec<char> = (0_u32..0x20)
        .chain(0x7F..=0x9F)
        .filter_map(char::from_u32)
        .collect();
    let (mut s, mut t) = world(3, 200);
    let full = Region::full(s.size());
    for chunk in controls.chunks(60) {
        for (col, &c) in chunk.iter().enumerate() {
            let col = u16::try_from(col).unwrap();
            let _ = s.grid_mut().put(0, col * 3, c, 1, D, NONE);
            let _ = s.grid_mut().put(0, col * 3 + 1, 'a', 1, D, NONE);
        }
        let cluster = format!("e{}", '\u{301}');
        let _ = s
            .grid_mut()
            .put_cluster(&mut t, 0, 199 - 1, &cluster, 1, D, NONE);
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    s.settle(&t);
    for (text, _) in stored(&s) {
        assert!(!text.chars().any(char::is_control), "control in {text:?}");
    }
}

/// Catches: a piece that overflows the byte limit when each cluster is near the cluster cap.
#[test]
fn maximal_clusters_never_overflow_a_piece() {
    let big = format!("e{}", "\u{0E31}".repeat(64)); // 1 + 64 * 3 = 193 bytes, 65 scalars
    let limits = FreezeLimits::default().with_max_line_bytes(520);
    let (mut s, mut t) = world(2, 4);
    s.frozen_mut().set_limits(limits);
    let full = Region::full(s.size());
    for i in 0..300 {
        for col in 0..4 {
            let _ = s.grid_mut().put_cluster(&mut t, 0, col, &big, 1, D, NONE);
        }
        wrap(&mut s, 0, i > 0);
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    s.settle(&t);
    let f = s.frozen();
    let mut id = f.first_line();
    while id < f.frozen_end() {
        assert!(f.line(id).unwrap().unwrap().text.len() <= 520);
        id = id.saturating_add(1);
    }
    assert_eq!(s.stats().pending_dropped, 0);
}

/// Catches: a default-style row of a wrapped line that adopts the previous row's colour
/// because the fast path never notes a return to the default style.
#[test]
fn a_default_row_after_a_styled_wrap_row_returns_to_default() {
    let (mut s, mut t) = world(4, 4);
    let r = red(&mut t);
    s.grid_mut().put_ascii(0, 0, b"abcd", r, NONE);
    let f = s.grid().row_flags(0).with_wrap(true);
    s.grid_mut().set_row_flags(0, f);
    s.grid_mut().put_ascii(1, 0, b"ef", D, NONE);
    let f = s.grid().row_flags(1).with_wrap_continuation(true);
    s.grid_mut().set_row_flags(1, f);
    push_off(&mut s, &t, 2);
    let l = line(&s, 0);
    assert_eq!(l.text, "abcdef");
    let runs: Vec<(u32, Color)> = l.runs.iter().map(|r| (r.start, r.style.fg)).collect();
    assert_eq!(runs, vec![(0, Color::Palette(1)), (4, Color::Default)]);
}

/// Catches: the fast path appending the blank cells past a wrapped row's extent in the row's
/// text style (they hold the default style). The blanks are interior once a continuation row
/// follows, so a lost return to the default style shows.
#[test]
fn blanks_past_a_wrapped_fast_path_row_keep_the_default_style() {
    let (mut s, mut t) = world(3, 4);
    let r = red(&mut t);
    s.grid_mut().put_ascii(0, 0, b"ab", r, NONE);
    let f = s.grid().row_flags(0).with_wrap(true);
    s.grid_mut().set_row_flags(0, f);
    put(&mut s, 1, "x");
    let f = s.grid().row_flags(1).with_wrap_continuation(true);
    s.grid_mut().set_row_flags(1, f);
    push_off(&mut s, &t, 2);
    let l = line(&s, 0);
    assert_eq!((l.text.as_str(), l.cells), ("ab  x", 5));
    let runs: Vec<(u32, Color)> = l.runs.iter().map(|r| (r.start, r.style.fg)).collect();
    assert_eq!(runs, vec![(0, Color::Palette(1)), (2, Color::Default)]);
}

/// Catches: an empty cell between two scalars storing nothing (the cell count would then
/// disagree with the text).
#[test]
fn an_empty_cell_inside_a_row_freezes_as_a_space() {
    let (mut s, t) = world(3, 6);
    let _ = s.grid_mut().put(0, 0, 'a', 1, D, NONE);
    let _ = s.grid_mut().put(0, 2, 'b', 1, D, NONE);
    push_off(&mut s, &t, 1);
    assert_eq!(stored(&s), vec![("a b".to_owned(), 3)]);
}

/// Catches: a style cache that survives the sweep between two batches of one open line: the
/// second batch reuses the id the cache still holds and stores the old colour.
#[test]
fn the_style_cache_does_not_survive_a_batch_inside_one_line() {
    let (mut s, mut t) = world(3, 4);
    let r = red(&mut t);
    s.grid_mut().put_ascii(0, 0, b"aaaa", r, NONE);
    let f = s.grid().row_flags(0).with_wrap(true);
    s.grid_mut().set_row_flags(0, f);
    let f = s.grid().row_flags(1).with_wrap_continuation(true);
    s.grid_mut().set_row_flags(1, f);
    push_off(&mut s, &t, 1);
    assert!(
        s.frozen().has_open_line(),
        "the line stays open across the batch"
    );
    t.reset();
    let blue = t.intern_style(Style {
        fg: Color::Palette(4),
        ..Style::default()
    });
    assert_eq!(
        blue, r,
        "precondition: the slab hands the freed id out again"
    );
    s.grid_mut().put_ascii(0, 0, b"bb", blue, NONE);
    push_off(&mut s, &t, 1);
    let l = line(&s, 0);
    assert_eq!(l.text, "aaaabb");
    let runs: Vec<(u32, Color)> = l.runs.iter().map(|r| (r.start, r.style.fg)).collect();
    assert_eq!(runs, vec![(0, Color::Palette(1)), (4, Color::Palette(4))]);
}

/// Catches: sealing while a line is open when closed lines exist too (the open line's bytes
/// would go into the sealed block).
#[test]
fn seal_now_refuses_with_closed_lines_and_an_open_line() {
    let (mut s, t) = world(4, 5);
    put(&mut s, 0, "xy");
    put(&mut s, 1, "abcde");
    wrap(&mut s, 1, false);
    let full = Region::full(s.size());
    s.scroll_up(&t, full, 2, Fill::BLANK);
    s.freeze_batch(2, &t);
    assert!(s.frozen().has_open_line());
    assert!(!s.frozen_mut().seal_now(), "an open line blocks the seal");
    s.settle(&t);
    assert!(s.frozen_mut().seal_now());
    assert_eq!(frozen_text(&s), vec!["xy".to_owned(), "abcde".to_owned()]);
}

/// Catches: forgetting the `live_epoch` bump after a freeze cut pieces (the rows are frozen in
/// one call, so nothing else moves the epoch between the two reads).
#[test]
fn a_freeze_that_cuts_pieces_bumps_the_live_epoch() {
    let limits = FreezeLimits {
        batch_rows: 1_000,
        ..FreezeLimits::default().with_max_line_bytes(520)
    };
    let (mut s, t) = world(2, 100);
    s.frozen_mut().set_limits(limits);
    let full = Region::full(s.size());
    for i in 0..30 {
        s.grid_mut().put_ascii(0, 0, &[b'x'; 100], D, NONE);
        wrap(&mut s, 0, i > 0);
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    assert_eq!(s.pending_len(), 30, "nothing froze inline");
    let before = s.live_epoch();
    let report = s.freeze_batch(usize::MAX, &t);
    assert!(report.pieces_cut > 0);
    assert!(s.live_epoch() > before);
}

/// Catches: seal limits above what the block format can decode (more lines than the format
/// allows in one block, or a payload past the cap) being honoured: every line would then read
/// back as corrupt.
#[test]
fn seal_limits_above_the_format_are_clamped_to_it() {
    let limits = FreezeLimits {
        seal_lines: usize::MAX,
        seal_payload: usize::MAX,
        ..FreezeLimits::default()
    };
    let mut s = freeze_padded(limits, 5_000, " ");
    assert!(s.frozen_mut().seal_now() || s.frozen().blocks().count() > 0);
    let f = s.frozen();
    let mut id = f.first_line();
    while id < f.frozen_end() {
        assert!(f.line(id).expect("in range").is_ok(), "line {id:?} reads");
        id = id.saturating_add(1);
    }
    assert!(f.blocks().all(|b| b.line_count() <= 4_096));
}

/// Catches: the numbering and the freezer disagreeing about a continuation flag that reaches the
/// live top row after the rows above it left (`frozen_end` and `first_live_line` then differ by
/// one). The flag decides while the line is open; once the freezer closed the line it never
/// rejoins it.
#[test]
fn a_continuation_flag_on_the_top_row_keeps_the_numbering_in_step() {
    for batch_rows in [3, 64] {
        let (mut s, t) = world(3, 3);
        s.frozen_mut().set_limits(FreezeLimits {
            batch_rows,
            ..FreezeLimits::default()
        });
        let f = s.grid().row_flags(2).with_wrap(true);
        s.grid_mut().set_row_flags(2, f);
        let full = Region::full(s.size());
        s.scroll_up(&t, full, 3, Fill::BLANK);
        let f = s.grid().row_flags(0).with_wrap_continuation(true);
        s.grid_mut().set_row_flags(0, f);
        s.settle(&t);
        assert_eq!(
            s.frozen().frozen_end(),
            s.first_live_line(),
            "batch {batch_rows}"
        );
        assert!(
            s.frozen().has_open_line(),
            "the flag joins the wrapped row to the top row"
        );
    }
    let (mut s, t) = world(3, 3);
    let f = s.grid().row_flags(2).with_wrap(true);
    s.grid_mut().set_row_flags(2, f);
    let full = Region::full(s.size());
    s.scroll_up(&t, full, 3, Fill::BLANK);
    s.settle(&t);
    assert!(!s.frozen().has_open_line(), "no flag: the line closed");
    let f = s.grid().row_flags(0).with_wrap_continuation(true);
    s.grid_mut().set_row_flags(0, f);
    assert_eq!(s.frozen().frozen_end(), s.first_live_line());
}
