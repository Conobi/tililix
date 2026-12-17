//! REP under insert mode: the row-batched path equals the same number of single IRM prints.

use super::Fx;
use crate::engine::modes::Mode;
use crate::engine::print::{print_one, repeat, row_batchable, RepBudget};
use crate::storage::{Region, ScreenKey};

/// xorshift64: deterministic and dependency free.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn short(&mut self, n: u16) -> u16 {
        u16::try_from(self.below(u64::from(n))).unwrap_or(0)
    }
}

/// One random terminal: size, contents (narrow and wide), margins, autowrap, cursor, pending wrap, IRM on.
const REPEATED: [char; 5] = ['x', '─', 'é', '世', '+'];

fn setup(seed: u64) -> (Fx, u64, char) {
    setup_with(seed, false)
}

fn setup_with(seed: u64, prepends: bool) -> (Fx, u64, char) {
    let mut rng = Rng(seed | 1);
    for _ in 0..4 {
        rng.below(2);
    }
    let (rows, cols) = (1 + rng.short(4), 2 + rng.short(8));
    let mut fx = Fx::new(rows, cols);
    for row in 0..rows {
        let mut col = 0;
        while col < cols {
            match rng.below(4) {
                0 if col + 1 < cols => {
                    fx.put_char(row, col, '世', 2);
                    col += 2;
                }
                1 if prepends => {
                    fx.put_char(row, col, '\u{600}', 1);
                    col += 1;
                }
                _ => {
                    fx.put_char(
                        row,
                        col,
                        char::from(b'a' + u8::try_from(rng.below(26)).unwrap_or(0)),
                        1,
                    );
                    col += 1;
                }
            }
        }
    }
    if rng.below(2) == 0 {
        let left = rng.short(cols);
        let right = left + rng.short(cols - left);
        let top = rng.short(rows);
        let bottom = top + rng.short(rows - top);
        fx.term.modes.set(Mode::LeftRightMargins, true);
        fx.term.region = Region {
            top,
            bottom,
            left,
            right,
        };
    }
    fx.term.modes.set(Mode::Wraparound, rng.below(4) != 0);
    fx.term.modes.set(Mode::Insert, true);
    fx.at(rng.short(rows), rng.short(cols));
    if rng.below(4) == 0 {
        fx.term.screen_state_mut().cursor.pending_wrap = true;
    }
    let scalar = REPEATED[usize::try_from(rng.below(5)).unwrap_or(0)];
    fx.term.previous_char = Some(scalar);
    fx.term.modes.set(Mode::GraphemeCluster, rng.below(2) == 0);
    let screen = u64::from(rows) * u64::from(cols);
    (fx, 1 + rng.below(2 * screen), scalar)
}

/// Everything a viewer can see: text, wide kinds, wrap flags, cursor.
fn view(fx: &Fx) -> String {
    let grid = fx.screens.get(ScreenKey::Primary).grid();
    let mut out = format!("{:?} {:?}\n", fx.rows(), fx.cursor());
    for row in 0..fx.term.size.rows {
        out.push_str(&format!(
            "{}{} ",
            u8::from(fx.wrapped(row)),
            u8::from(fx.continuation(row))
        ));
        for col in 0..fx.term.size.cols {
            out.push_str(&format!("{:?},", grid.cell(row, col).wide()));
        }
        out.push('\n');
    }
    out
}

#[test]
fn row_batched_rep_under_insert_mode_equals_single_prints() {
    // Key mutation: the shift of a batch differs from k single shifts (drop, margins, wide pairs, wrap).
    let mut ran = 0;
    for seed in 1..=4000u64 {
        let (mut single, count, scalar) = setup(seed);
        let (mut batched, _, _) = setup(seed);
        single.run(|cx| {
            for _ in 0..count {
                print_one(cx, scalar);
            }
        });
        let want = u16::try_from(count).unwrap_or(u16::MAX);
        batched.run(|cx| repeat(cx, &mut RepBudget::new(u64::MAX / 4), want));
        if u64::from(want) == count {
            assert_eq!(view(&batched), view(&single), "seed {seed}, count {count}");
            batched.ok();
            ran += 1;
        }
    }
    assert_eq!(ran, 4000);
}

#[test]
fn an_ordinary_line_of_dashes_under_insert_mode_prints_in_full() {
    // Key mutation: a print under IRM costs a row's width, so a 24 x 80 screen allows only a few dozen.
    let mut rig = crate::engine::rig::Rig::new(24, 80);
    rig.feed(b"\x1b[4h-\x1b[79b");
    assert_eq!(rig.rows_text()[0], "-".repeat(80));
    rig.feed(b"\r\n\x1b[79b");
    assert_eq!(rig.rows_text()[1], "-".repeat(79));
}

#[test]
fn rep_under_insert_mode_costs_cells_not_row_widths() {
    // Key mutation: the cost of a print under IRM is its row's width.
    let mut fx = Fx::new(24, 80);
    fx.term.modes.set(Mode::Insert, true);
    fx.term.previous_char = Some('-');
    let mut budget = RepBudget::new(1000);
    fx.run(|cx| repeat(cx, &mut budget, 79));
    assert_eq!(budget.remaining(), 1000 - 79);
    assert_eq!(fx.text(0), "-".repeat(79));
}

#[test]
fn box_drawing_and_latin_1_lines_under_insert_mode_print_in_full() {
    // Key mutation: only ASCII goes a row at a time, so `─` or `é` pays a row's width per copy.
    for (c, clusters) in [('─', true), ('─', false), ('é', true), ('+', true)] {
        let mut fx = Fx::new(24, 80);
        fx.term.modes.set(Mode::Insert, true);
        fx.term.modes.set(Mode::GraphemeCluster, clusters);
        fx.run(|cx| print_one(cx, c));
        let mut budget = RepBudget::new(1000);
        fx.run(|cx| repeat(cx, &mut budget, 79));
        assert_eq!(
            fx.text(0),
            c.to_string().repeat(80),
            "{c} clusters {clusters}"
        );
        assert_eq!(budget.remaining(), 1000 - 79, "{c}: one cell per copy");
    }
}

#[test]
fn scalars_that_can_join_stay_on_the_per_print_path() {
    // Key mutation: a joiner, a regional indicator, a combining mark, a jamo or a wide scalar is batched.
    let verdict = |c: char, clusters: bool| {
        let mut fx = Fx::new(2, 8);
        fx.term.modes.set(Mode::GraphemeCluster, clusters);
        fx.run(|cx| row_batchable(cx, c))
    };
    for c in ['x', '+', 'é', '─', '█', 'α'] {
        assert!(verdict(c, true) && verdict(c, false), "{c} goes by rows");
    }
    for c in [
        '\u{200d}',
        '\u{301}',
        '\u{1f1e6}',
        '\u{1100}',
        '\u{1160}',
        '世',
        '\u{600}',
        '\u{903}',
    ] {
        assert!(!verdict(c, true), "{c:?} stays per print with clusters on");
    }
    assert!(
        !verdict('\u{301}', false) && !verdict('世', false),
        "zero-width and wide never batch"
    );
}

#[test]
fn a_run_after_a_wrap_never_joins_the_cell_left_of_it() {
    // Key mutation: the first copy of a run reads the cell left of the cursor, which after a wrap under a left
    // margin is a prepend character no single print would have joined.
    for seed in 1..=4000u64 {
        let (mut single, count, scalar) = setup_with(seed, true);
        let (mut batched, _, _) = setup_with(seed, true);
        single.run(|cx| {
            for _ in 0..count {
                print_one(cx, scalar);
            }
        });
        let want = u16::try_from(count).unwrap_or(u16::MAX);
        batched.run(|cx| repeat(cx, &mut RepBudget::new(u64::MAX / 4), want));
        if u64::from(want) == count {
            assert_eq!(view(&batched), view(&single), "seed {seed}, count {count}");
        }
    }
}
