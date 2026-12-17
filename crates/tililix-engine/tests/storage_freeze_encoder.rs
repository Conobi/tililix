//! The run encoder freezes rows to the bytes the per-cell reference does.
#![allow(unused_must_use)] // writes are checked through the frozen bytes, not the outcomes

use proptest::prelude::*;
use tililix_engine::storage::{
    CellAttrs, Color, Fill, FreezeLimits, FrozenLine, LineId, Region, RowFlags, Screen, ScreenKey,
    Semantic, Size, Style, StyleId, TableBudgets, Tables,
};

const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;
const KINDS: usize = 28;

/// A world per encoder: the same tables, the same style ids.
struct World {
    s: Screen,
    t: Tables,
    sa: StyleId,
    sb: StyleId,
    sl: StyleId,
}

fn limits(row_encoder: bool) -> FreezeLimits {
    FreezeLimits {
        use_row_encoder: row_encoder,
        compress_at_seal: false,
        ..FreezeLimits::default()
    }
}

fn world(row_encoder: bool, rows: u16, cols: u16, refused: bool) -> World {
    let mut s = Screen::new(ScreenKey::Primary, Size { rows, cols }).expect("screen");
    let mut t = Tables::new(TableBudgets::default(), 9);
    if refused {
        // A cluster past the byte limit is refused, which lets a wide cell hold a narrow scalar.
        assert!(t.intern_cluster(&"\u{301}".repeat(200)).is_none());
    }
    let sa = t.intern_style(Style {
        fg: Color::Palette(1),
        ..Style::default()
    });
    let sb = t.intern_style(Style {
        bg: Color::Rgb(1, 2, 3),
        ..Style::default()
    });
    let link = t
        .intern_link(Some("k"), "https://e.example/")
        .expect("link");
    let sl = t.intern_style(Style {
        link,
        ..Style::default()
    });
    s.frozen_mut().set_limits(limits(row_encoder));
    World { s, t, sa, sb, sl }
}

/// Writes one cell of `kind` at `col` of `row`; returns the columns it took.
fn place(w: &mut World, kind: usize, row: u16, col: u16) -> u16 {
    let (sa, sb, sl) = (w.sa, w.sb, w.sl);
    let g = w.s.grid_mut();
    let one = |g: &mut tililix_engine::storage::Grid, ch: char, st: StyleId, at: CellAttrs| {
        g.put(row, col, ch, 1, st, at);
        1
    };
    match kind {
        0 => one(g, 'a', D, NONE),
        1 => one(g, ' ', D, NONE),
        2 => {
            g.erase_cells(row, col..col + 1, Fill::BLANK);
            1
        }
        3 => one(g, '\u{A0}', D, NONE),
        4 => one(g, 'é', D, NONE),
        5 => one(g, '\u{85}', D, NONE),
        6 => one(g, 'ก', D, NONE),
        7 => one(g, '\u{10348}', D, NONE),
        8 => {
            g.put(row, col, '中', 2, D, NONE);
            2
        }
        9 => {
            g.put(row, col, '😀', 2, D, NONE);
            2
        }
        10 => {
            let cluster = if col.is_multiple_of(2) {
                "e\u{301}"
            } else {
                "ก\u{e34}"
            };
            g.put_cluster(&mut w.t, row, col, cluster, 1, D, NONE);
            1
        }
        11 => one(g, 'a', sa, NONE),
        12 => one(g, 'ก', sb, NONE),
        13 => one(g, 'x', sl, NONE),
        16 => one(g, '\u{7}', D, NONE),
        17 => one(g, '\u{7F}', D, NONE),
        18 => one(g, '\u{7FF}', D, NONE),
        19 => one(g, '\u{800}', D, NONE),
        20 => one(g, '\u{FFFF}', D, NONE),
        21 => one(g, '\u{10FFFF}', D, NONE),
        22 => one(g, 'i', D, marked(Semantic::Input)),
        23 => one(g, 'o', sl, marked(Semantic::Output)),
        24 => one(
            g,
            'q',
            D,
            CellAttrs {
                protected: true,
                semantic: Semantic::None,
            },
        ),
        25 => one(g, 'a', sa, marked(Semantic::Output)),
        26 => {
            g.put(row, col, '中', 2, sl, marked(Semantic::Input));
            2
        }
        // A wide cell with no content: only the host API can write one, the printer never does.
        27 => {
            g.put(row, col, '\0', 2, D, NONE);
            2
        }
        14 => one(
            g,
            'p',
            D,
            CellAttrs {
                protected: false,
                semantic: Semantic::Prompt,
            },
        ),
        _ => {
            g.put(row, col, '中', 2, sa, NONE);
            2
        }
    }
}

fn marked(semantic: Semantic) -> CellAttrs {
    CellAttrs {
        protected: false,
        semantic,
    }
}

fn fill_row(w: &mut World, row: u16, kinds: &[usize]) {
    let mut col = 0;
    for &k in kinds {
        col += place(w, k, row, col);
    }
}

fn scroll_all(w: &mut World) {
    let full = Region::full(w.s.size());
    let rows = w.s.size().rows;
    w.s.scroll_up(&w.t, full, rows, Fill::BLANK);
    w.s.settle(&w.t);
}

fn lines(s: &Screen) -> Vec<FrozenLine> {
    let f = s.frozen();
    (f.first_line().get()..f.frozen_end().get())
        .map(|raw| {
            let id = LineId::ORIGIN.saturating_add(raw - LineId::ORIGIN.get());
            f.line(id).expect("in range").expect("decodes")
        })
        .collect()
}

/// The lines and the raw bytes of every sealed block, after sealing what is left.
type Bytes = (Vec<FrozenLine>, Vec<(Vec<u8>, Vec<u32>)>);

fn frozen_bytes(w: &mut World) -> Bytes {
    let l = lines(&w.s);
    w.s.frozen_mut().seal_now();
    let raw =
        w.s.frozen()
            .blocks()
            .map(|b| {
                let (p, o) = b.debug_payload();
                (p.to_vec(), o.to_vec())
            })
            .collect();
    (l, raw)
}

fn both(rows: u16, cols: u16, refused: bool, build: impl Fn(&mut World)) {
    let (mut a, mut b) = (
        world(true, rows, cols, refused),
        world(false, rows, cols, refused),
    );
    build(&mut a);
    build(&mut b);
    scroll_all(&mut a);
    scroll_all(&mut b);
    let (fast, slow) = (frozen_bytes(&mut a), frozen_bytes(&mut b));
    assert_eq!(fast, slow);
    assert!(!fast.0.is_empty(), "the rows froze into lines");
}

#[test]
fn every_four_cell_row_encodes_equal_to_the_per_cell_reference() {
    for refused in [false, true] {
        let total = KINDS.pow(4);
        for base in (0..total).step_by(64) {
            let rows = 64.min(total - base);
            both(u16::try_from(rows).unwrap(), 10, refused, |w| {
                for r in 0..rows {
                    let combo = base + r;
                    let kinds: Vec<usize> =
                        (0..4).map(|i| (combo / KINDS.pow(i)) % KINDS).collect();
                    fill_row(w, u16::try_from(r).unwrap(), &kinds);
                }
            });
        }
    }
}

#[test]
fn wrapped_rows_with_a_spacer_head_at_the_margin_encode_equal() {
    for refused in [false, true] {
        for head in [false, true] {
            for style in 0..3 {
                both(4, 6, refused, |w| {
                    let st = [D, w.sa, w.sl][style];
                    w.s.grid_mut().put_ascii(0, 0, b"abcde", st, NONE);
                    if head {
                        w.s.grid_mut().set_spacer_head(0);
                    } else {
                        w.s.grid_mut().put(0, 5, 'f', 1, st, NONE);
                    }
                    w.s.grid_mut()
                        .set_row_flags(0, RowFlags::EMPTY.with_wrap(true));
                    fill_row(w, 1, &[8, 9, 0]);
                    w.s.grid_mut()
                        .set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
                    fill_row(w, 2, &[4, 15, 6]);
                });
            }
        }
    }
}

/// A styled row that wraps short of its width: its blank tail is default-style text after a styled head.
#[test]
fn a_short_wrapped_styled_row_ends_its_run_at_the_extent() {
    for refused in [false, true] {
        for styled in [1, 2] {
            both(3, 8, refused, |w| {
                let st = [D, w.sa, w.sl][styled];
                w.s.grid_mut().put_ascii(0, 0, b"ab", st, NONE);
                w.s.grid_mut()
                    .set_row_flags(0, RowFlags::EMPTY.with_wrap(true));
                fill_row(w, 1, &[8, 0]);
                w.s.grid_mut()
                    .set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
            });
        }
    }
}

#[test]
fn a_cluster_at_the_last_cell_of_a_wide_row_encodes_equal() {
    for refused in [false, true] {
        both(2, 8, refused, |w| {
            fill_row(w, 0, &[8, 9, 15, 10]);
            fill_row(w, 1, &[9, 9, 9, 10]);
        });
    }
}

#[test]
fn a_degraded_cluster_in_a_wide_cell_is_padded_like_the_reference() {
    both(2, 8, true, |w| {
        let long = format!("e{}", "\u{301}".repeat(200));
        w.s.grid_mut()
            .put_cluster(&mut w.t, 0, 0, &long, 2, D, NONE);
        w.s.grid_mut()
            .put_cluster(&mut w.t, 0, 2, &long, 2, w.sa, NONE);
        w.s.grid_mut().put(0, 4, '\u{FFFD}', 1, D, NONE);
        w.s.grid_mut()
            .put_cluster(&mut w.t, 1, 0, "e\u{301}", 2, D, NONE);
    });
}

#[test]
fn trailing_blanks_with_and_without_a_style_encode_equal() {
    both(3, 8, false, |w| {
        w.s.grid_mut().put_ascii(0, 0, b"ab", w.sa, NONE);
        w.s.grid_mut().put_ascii(1, 0, b"ab  ", D, NONE);
        w.s.grid_mut().put_ascii(2, 0, b"ab", D, NONE);
        w.s.grid_mut().put(2, 4, 'x', 1, w.sb, NONE);
    });
}

/// The palette is cut in the middle of a row: the row's runs span the 4,096-entry limit.
#[test]
fn a_palette_cut_in_the_middle_of_a_row_encodes_equal() {
    let styles = 4_096 + 40;
    let rows = 80_u16;
    let (mut a, mut b) = (world(true, rows, 60, false), world(false, rows, 60, false));
    for w in [&mut a, &mut b] {
        for i in 0..styles {
            let st = w.t.intern_style(Style {
                bg: Color::Rgb((i % 251) as u8, (i / 251) as u8, 7),
                ..Style::default()
            });
            let (row, col) = (i / 60, i % 60);
            let row = u16::try_from(row).unwrap();
            if row < rows {
                w.s.grid_mut().put(row, col as u16, 'x', 1, st, NONE);
            }
        }
        scroll_all(w);
    }
    assert_eq!(frozen_bytes(&mut a), frozen_bytes(&mut b));
    assert!(
        a.s.frozen().blocks().count() >= 2,
        "the palette cap cut a block"
    );
}

#[test]
fn rows_past_the_line_limit_are_cut_into_equal_pieces() {
    for style in 0..2 {
        let (mut a, mut b) = (world(true, 9, 200, false), world(false, 9, 200, false));
        for w in [&mut a, &mut b] {
            let limit = FreezeLimits {
                max_line_bytes: 600,
                ..limits(w.s.frozen().limits().use_row_encoder)
            };
            w.s.frozen_mut().set_limits(limit);
            for r in 0..8_u16 {
                let st = if style == 0 { D } else { w.sa };
                let kinds: Vec<usize> = (0..66).map(|i| [8, 6, 9][i % 3]).collect();
                fill_row(w, r, &kinds);
                if style == 1 {
                    w.s.grid_mut().put(r, 199, 'z', 1, st, NONE);
                }
                if r < 7 {
                    w.s.grid_mut().set_row_flags(
                        r,
                        RowFlags::EMPTY
                            .with_wrap(true)
                            .with_wrap_continuation(r > 0),
                    );
                }
            }
            scroll_all(w);
        }
        assert_eq!(frozen_bytes(&mut a), frozen_bytes(&mut b));
    }
}

/// One random row: a token list, optional wrap and a style pick per token.
fn row_strategy() -> impl Strategy<Value = (Vec<usize>, bool)> {
    (proptest::collection::vec(0..KINDS, 0..14), any::<bool>())
}

proptest! {
    #[test]
    fn random_row_chains_encode_equal(
        chain in proptest::collection::vec(row_strategy(), 1..6),
        refused in any::<bool>(),
    ) {
        let n = u16::try_from(chain.len()).unwrap();
        let (mut a, mut b) = (world(true, n, 16, refused), world(false, n, 16, refused));
        for w in [&mut a, &mut b] {
            for (r, (kinds, wrap)) in chain.iter().enumerate() {
                let r = u16::try_from(r).unwrap();
                fill_row(w, r, kinds);
                let prev = r > 0 && chain[usize::from(r) - 1].1;
                let f = RowFlags::EMPTY.with_wrap(*wrap).with_wrap_continuation(prev);
                w.s.grid_mut().set_row_flags(r, f);
            }
            scroll_all(w);
        }
        prop_assert_eq!(frozen_bytes(&mut a), frozen_bytes(&mut b));
    }
}

/// Style ids far apart, each under several marks, side by side: a key that packs id and mark badly merges runs.
#[test]
fn distant_style_ids_and_marks_never_share_a_run() {
    for refused in [false, true] {
        both(4, 64, refused, |w| {
            let ids: Vec<StyleId> = (0..300)
                .map(|i| {
                    w.t.intern_style(Style {
                        fg: Color::Rgb((i % 251) as u8, (i / 251) as u8, 9),
                        ..Style::default()
                    })
                })
                .collect();
            let marks = [
                Semantic::None,
                Semantic::Prompt,
                Semantic::Input,
                Semantic::Output,
            ];
            for r in 0..4_u16 {
                for col in 0..64_u16 {
                    let n = usize::from(r) * 64 + usize::from(col);
                    let st = ids[(n * 37) % ids.len()];
                    let at = marked(marks[(n / 3) % 4]);
                    w.s.grid_mut().put(r, col, 'x', 1, st, at);
                    if n % 5 == 0 {
                        w.s.grid_mut()
                            .put(r, col, 'y', 1, ids[(n * 37 + 256) % ids.len()], at);
                    }
                }
            }
        });
    }
}

/// The palette fills at a chosen cell: the first column, the last, a wide cell, with a link or a mark there.
#[test]
fn a_palette_cut_at_the_first_or_last_column_encodes_equal() {
    const COLS: u16 = 60;
    for (pad, variant) in [
        (44_usize, 0),
        (44, 1),
        (44, 2),
        (43, 0),
        (43, 1),
        (43, 2),
        (42, 3),
        (0, 3),
        (45, 1),
    ] {
        let rows = 80_u16;
        let (mut a, mut b) = (
            world(true, rows, COLS, false),
            world(false, rows, COLS, false),
        );
        for w in [&mut a, &mut b] {
            let mut skip = false;
            for i in 0..4_136_usize {
                let lin = i + pad;
                let (row, col) = (
                    u16::try_from(lin / 60).unwrap(),
                    u16::try_from(lin % 60).unwrap(),
                );
                if skip {
                    skip = false;
                    continue;
                }
                let mut style = Style {
                    bg: Color::Rgb((i % 251) as u8, (i / 251) as u8, 7),
                    ..Style::default()
                };
                let at_cut = i == 4_096;
                if at_cut && variant == 1 {
                    style.link = w.t.intern_link(None, "https://cut.example/").unwrap();
                }
                let st = w.t.intern_style(style);
                let attrs = if at_cut && variant == 2 {
                    marked(Semantic::Output)
                } else {
                    NONE
                };
                if at_cut && variant == 3 && col < COLS - 1 {
                    w.s.grid_mut().put(row, col, '中', 2, st, attrs);
                    skip = true;
                } else {
                    w.s.grid_mut().put(row, col, 'x', 1, st, attrs);
                }
            }
            scroll_all(w);
        }
        assert_eq!(
            frozen_bytes(&mut a),
            frozen_bytes(&mut b),
            "pad {pad} variant {variant}"
        );
        assert!(a.s.frozen().blocks().count() >= 2, "the cap cut a block");
    }
}

/// The run loop starts rows it may encode whole, then a long cluster leaves too little room and the rest
/// of the row passes to the per-cell path.
#[test]
fn a_row_handed_to_the_per_cell_path_partway_encodes_equal() {
    let long = format!("\u{1F44D}{}", "\u{1F3FB}".repeat(64));
    for styled in [false, true] {
        let (mut a, mut b) = (world(true, 6, 100, false), world(false, 6, 100, false));
        for w in [&mut a, &mut b] {
            let limit = FreezeLimits {
                max_line_bytes: 520,
                ..limits(w.s.frozen().limits().use_row_encoder)
            };
            w.s.frozen_mut().set_limits(limit);
            for r in 0..6_u16 {
                let st = if styled { w.sa } else { D };
                for col in 0..20 {
                    w.s.grid_mut().put(r, col, 'a', 1, st, NONE);
                }
                w.s.grid_mut()
                    .put_cluster(&mut w.t, r, 20, &long, 1, st, NONE);
                for col in 21..100 {
                    w.s.grid_mut()
                        .put(r, col, if col % 7 == 0 { '中' } else { 'b' }, 1, st, NONE);
                }
            }
            scroll_all(w);
        }
        assert_eq!(frozen_bytes(&mut a), frozen_bytes(&mut b));
        let run = a.s.frozen().counters().run_cells;
        assert!(
            run > 0 && run < 6 * 100,
            "the loop ran, then handed over: {run}"
        );
    }
}
