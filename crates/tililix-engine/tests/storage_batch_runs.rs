//! The per-run loop writes what the per-cell path writes, and the palette memo changes no style.

mod batch_support;
use batch_support::*;
use tililix_engine::storage::{
    CellAttrs, Color, FreezeLimits, FreezeReport, FrozenLine, Semantic, Style, StyleId, Tables,
};

/// Forty rows of random text from a pool of narrow, wide, accented and control scalars, each fitting `cols`
/// columns; `true` marks a row painted with a style on every fourth column.
fn rows(cols: u16, seed: u32) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let pool = ['a', '世', '界', 'é', ' ', '\u{7}', '😀', 'z', '界'];
    let mut x = seed;
    for _ in 0..40 {
        let mut s = String::new();
        let mut w = 0;
        while w < cols {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let c = pool[(x >> 16) as usize % pool.len()];
            let cw = if matches!(c, '世' | '界' | '😀') {
                2
            } else {
                1
            };
            if w + cw > cols {
                break;
            }
            s.push(c);
            w += cw;
        }
        out.push((s, x.is_multiple_of(3)));
    }
    out
}

fn freeze_all(limit_bytes: usize, cols: u16, seed: u32) -> (Vec<FrozenLine>, FreezeReport) {
    let (mut s, mut t) = world(4, cols);
    s.frozen_mut().set_limits(FreezeLimits {
        max_staged_bytes: 0,
        batch_rows: 8,
        ..FreezeLimits::default().with_max_line_bytes(limit_bytes)
    });
    let st = t.intern_style(Style {
        fg: Color::Palette(3),
        ..Style::default()
    });
    for (text, styled) in rows(cols, seed) {
        let mut col = 0;
        for c in text.chars() {
            let w = if matches!(c, '世' | '界' | '😀') {
                2
            } else {
                1
            };
            let _ = s.grid_mut().put(
                0,
                col,
                c,
                w,
                if styled && col % 4 == 0 {
                    st
                } else {
                    StyleId::DEFAULT
                },
                NONE,
            );
            col += u16::from(w);
        }
        scroll(&mut s, &t, 1);
    }
    s.settle(&t);
    (lines(&s), s.frozen().counters())
}

/// Axes varied: three widths (so a wide scalar lands at every offset), 40 seeds of 40 rows each, styled and
/// plain rows. Axes fixed: a 520-byte line cap for the reference, which puts every span above `cap / 4` cells on
/// the per-cell path. Catches: a run loop that drops a style change, counts a wide scalar as one cell, keeps a
/// control character, or writes a spacer.
#[test]
fn the_run_loop_equals_the_per_cell_path() {
    for cols in [140_u16, 200, 256] {
        for seed in 0..40 {
            let (fast, fast_report) = freeze_all(1 << 20, cols, seed);
            let (slow, slow_report) = freeze_all(520, cols, seed);
            assert_eq!(fast, slow, "cols {cols} seed {seed}");
            assert!(
                fast_report.run_cells > 0,
                "the loop ran: cols {cols} seed {seed}"
            );
            assert_eq!(
                slow_report.run_cells, 0,
                "the reference never takes the loop: cols {cols}"
            );
        }
    }
}

/// Short rows always take the loop, so they are checked against the text that was written instead.
#[test]
fn short_rows_read_back_the_text_they_were_written_with() {
    for cols in [7_u16, 20] {
        for seed in 0..40 {
            let (got, report) = freeze_all(1 << 20, cols, seed);
            assert!(report.run_cells > 0);
            for (line, (text, styled)) in got.iter().zip(rows(cols, seed)) {
                if styled {
                    continue;
                }
                let want = text.trim_end_matches(' ').replace('\u{7}', " ");
                let cells: u32 = text
                    .trim_end_matches(' ')
                    .chars()
                    .map(|c| {
                        if matches!(c, '世' | '界' | '😀') {
                            2
                        } else {
                            1
                        }
                    })
                    .sum();
                assert_eq!(
                    (line.text.as_str(), line.cells),
                    (want.as_str(), cells),
                    "cols {cols} seed {seed}"
                );
            }
        }
    }
}

fn limits() -> FreezeLimits {
    FreezeLimits {
        max_staged_bytes: 0,
        batch_rows: 8,
        seal_lines: 100,
        ..FreezeLimits::default()
    }
}

#[test]
fn a_repeated_pattern_of_twenty_styles_keeps_equal_runs() {
    let (mut s, mut t) = world(3, 40);
    s.frozen_mut().set_limits(limits());
    let styles: Vec<StyleId> = (0..20)
        .map(|i| {
            t.intern_style(Style {
                fg: Color::Palette(i),
                ..Style::default()
            })
        })
        .collect();
    for _ in 0..50 {
        for (i, st) in styles.iter().enumerate() {
            s.grid_mut()
                .put_ascii(0, u16::try_from(i * 2).unwrap(), b"ab", *st, NONE);
        }
        scroll(&mut s, &t, 1);
    }
    s.settle(&t);
    let l = lines(&s);
    assert_eq!(l.len(), 50);
    assert!(l.iter().all(|x| x.runs.len() == 20 && x.runs == l[0].runs));
    assert_eq!(l[0].runs[3].style.fg, Color::Palette(3));
}

/// Style ids above the memo's cap (16,384) take the keyed path and still read back their own colour.
#[test]
fn ids_above_the_memo_cap_read_back_correctly() {
    let (mut s, mut t) = world(3, 40);
    s.frozen_mut().set_limits(limits());
    let all: Vec<StyleId> = (0..17_000_u32)
        .map(|i| {
            t.intern_style(Style {
                fg: Color::Rgb(0, (i >> 8) as u8, i as u8),
                ..Style::default()
            })
        })
        .collect();
    assert!(
        all.iter().any(|id| id.get() > 16_384),
        "the table issued ids past the cap"
    );
    let pick = |r: usize, c: usize| (r * 40 + c) * 37 % 17_000;
    for r in 0..100 {
        for c in 0..40 {
            s.grid_mut()
                .put_ascii(0, c as u16, b"x", all[pick(r, c)], NONE);
        }
        scroll(&mut s, &t, 1);
    }
    s.settle(&t);
    let l = lines(&s);
    assert_eq!(l.len(), 100);
    for (r, line) in l.iter().enumerate() {
        assert_eq!(line.runs.len(), 40, "row {r}");
        for (c, run) in line.runs.iter().enumerate() {
            let i = pick(r, c);
            assert_eq!(
                (run.start, run.style.fg),
                (c as u32, Color::Rgb(0, (i >> 8) as u8, i as u8)),
                "row {r} col {c}"
            );
        }
    }
}

/// The memo key includes the mark: one style id under three marks keeps three palette entries.
#[test]
fn one_style_under_different_marks_reads_back_each_mark() {
    let (mut s, t) = world(3, 10);
    s.frozen_mut().set_limits(limits());
    for sem in [
        Semantic::Prompt,
        Semantic::Input,
        Semantic::None,
        Semantic::Prompt,
    ] {
        s.grid_mut().put_ascii(
            0,
            0,
            b"ab",
            D,
            CellAttrs {
                protected: false,
                semantic: sem,
            },
        );
        scroll(&mut s, &t, 1);
    }
    s.settle(&t);
    let marks: Vec<Semantic> = lines(&s)
        .iter()
        .map(|l| l.runs.first().map_or(Semantic::None, |r| r.semantic))
        .collect();
    assert_eq!(
        marks,
        [
            Semantic::Prompt,
            Semantic::Input,
            Semantic::None,
            Semantic::Prompt
        ]
    );
    let _ = Tables::new(Default::default(), 1);
}

/// Axes varied: two maximal-ish clusters followed by wide-in-bytes scalars (3 bytes each) in one row that is
/// narrow enough for the run loop at the entry check. Axes fixed: 130 columns, a 520-byte line cap, no stage.
/// Catches: a run loop that budgets only 4 bytes per cell up front and then lets clusters push the line past
/// the cap, or one that keeps writing scalars after a cluster grew the line.
#[test]
fn clusters_inside_a_run_never_push_a_line_past_its_cap() {
    let big = format!("e{}", "\u{0E31}".repeat(64));
    let (mut s, mut t) = world(2, 130);
    s.frozen_mut().set_limits(FreezeLimits {
        max_staged_bytes: 0,
        batch_rows: 4,
        ..FreezeLimits::default().with_max_line_bytes(520)
    });
    let mut want = String::new();
    for round in 0..20 {
        want.clear();
        for col in 0..2 {
            let _ = s.grid_mut().put_cluster(&mut t, 0, col, &big, 1, D, NONE);
            want.push_str(&big);
        }
        for col in 2..130 {
            let _ = s.grid_mut().put(0, col, '\u{20AC}', 1, D, NONE);
            want.push('\u{20AC}');
        }
        scroll(&mut s, &t, 1);
        let _ = round;
    }
    s.settle(&t);
    let all = lines(&s);
    assert!(
        all.iter().all(|l| l.text.len() <= 520),
        "a piece passed the cap"
    );
    let text: String = all.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(text, want.repeat(20));
}
