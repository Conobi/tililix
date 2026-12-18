//! Seeded operation traces over a `Screen`, hashed after every operation. The digests are recorded
//! on the grid as it stands before the cell ring and every step must leave them unmoved.
//!
//! Record: `TILILIX_GRID_TRACE_UPDATE=1 build.sh <id> cargo test -p tililix-engine --test storage_grid_trace`
//! (a variable named UPDATE keeps `build.sh` on the laptop, where the file lands in the worktree).

use std::fmt::Write as _;
use std::path::PathBuf;

use tililix_engine::storage::{
    changed_since, CellAttrs, Color, CursorTrack, Fill, FreezeLimits, Gen, PromptRedraw, Region,
    ResizeOpts, RowFlags, Screen, ScreenKey, Size, Style, StyleId, TableBudgets, Tables,
};

const SEEDS: u64 = 256;
const OPS: usize = 48;
const D: StyleId = StyleId::DEFAULT;
const NONE: CellAttrs = CellAttrs::NONE;
const LETTERS: &[u8] = b"abcdefghij klmnopqrstuvwxyz";

/// FNV-1a over 64-bit words.
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn byte(&mut self, b: u8) {
        self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    fn word(&mut self, v: u64) {
        v.to_le_bytes().into_iter().for_each(|b| self.byte(b));
    }
}

/// xorshift64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    /// A number below `n` (`n` of 0 counts as 1).
    fn below(&mut self, n: u16) -> u16 {
        u16::try_from(self.next() % u64::from(n.max(1))).unwrap_or(0)
    }
}

/// What a trace reached, so a generator that never leaves the grid cannot pass unnoticed.
#[derive(Default, Clone, Copy)]
struct Cover {
    into_history: u64,
    wide_puts: u64,
    resizes: u64,
    band_scrolls: u64,
    stored_lines: u64,
}

struct World {
    s: Screen,
    t: Tables,
    style: StyleId,
    gen: Gen,
    h: Fnv,
    cover: Cover,
}

fn region(w: &mut World, rng: &mut Rng, full_width: bool) -> Region {
    let size = w.s.size();
    let top = rng.below(size.rows);
    let bottom = top.saturating_add(rng.below(size.rows.saturating_sub(top)));
    let (left, right) = if full_width {
        (0, size.cols.saturating_sub(1))
    } else {
        let left = rng.below(size.cols);
        (
            left,
            left.saturating_add(rng.below(size.cols.saturating_sub(left))),
        )
    };
    Region {
        top,
        bottom,
        left,
        right,
    }
}

fn fill(w: &World, rng: &mut Rng) -> Fill {
    if rng.below(4) == 0 {
        Fill::background(w.style)
    } else {
        Fill::BLANK
    }
}

fn text(rng: &mut Rng, cols: u16) -> Vec<u8> {
    let len = rng.below(cols.saturating_add(2)).max(1);
    (0..len)
        .map(|_| LETTERS[usize::from(rng.below(u16::try_from(LETTERS.len()).unwrap_or(1)))])
        .collect()
}

/// One random operation.
fn step(w: &mut World, rng: &mut Rng) {
    let size = w.s.size();
    let (row, col) = (rng.below(size.rows), rng.below(size.cols));
    match rng.below(15) {
        0 => {
            let bytes = text(rng, size.cols);
            w.s.grid_mut().put_ascii(row, col, &bytes, D, NONE);
        }
        1 => {
            let _ = w.s.grid_mut().put(row, col, '世', 2, D, NONE);
            w.cover.wide_puts += 1;
        }
        2 => {
            let bytes = text(rng, size.cols);
            let style = w.style;
            w.s.grid_mut().put_ascii(row, col, &bytes, style, NONE);
        }
        3 => {
            let flags = RowFlags::EMPTY
                .with_wrap(rng.below(2) == 0)
                .with_wrap_continuation(rng.below(3) == 0);
            w.s.grid_mut().set_row_flags(row, flags);
        }
        4 => {
            let end = col.saturating_add(rng.below(size.cols));
            let f = fill(w, rng);
            w.s.grid_mut().erase_cells(row, col..end, f);
        }
        5 => {
            let end = row.saturating_add(rng.below(size.rows).max(1));
            let f = fill(w, rng);
            w.s.grid_mut().erase_rows(row..end, f);
        }
        6 => {
            let right = col.saturating_add(rng.below(size.cols));
            let n = rng.below(size.cols).max(1);
            let f = fill(w, rng);
            if rng.below(2) == 0 {
                w.s.grid_mut().insert_cells(row, col, n, right, f);
            } else {
                w.s.grid_mut().delete_cells(row, col, n, right, f);
            }
        }
        7 => {
            let full = Region::full(size);
            let n = rng.below(size.rows.saturating_add(1)).max(1);
            let f = fill(w, rng);
            let r = w.s.scroll_up(&w.t, full, n, f);
            w.cover.into_history += u64::from(r.into_history);
        }
        8 => {
            let band = rng.below(3) == 0;
            let r = region(w, rng, !band);
            let n = rng.below(size.rows.saturating_add(1)).max(1);
            let f = fill(w, rng);
            let rep = w.s.scroll_up(&w.t, r, n, f);
            w.cover.into_history += u64::from(rep.into_history);
            w.cover.band_scrolls += u64::from(band);
        }
        9 => {
            let full = rng.below(3) != 0;
            let r = region(w, rng, full);
            let n = rng.below(size.rows.saturating_add(1)).max(1);
            let f = fill(w, rng);
            w.s.scroll_down(r, n, f);
        }
        10 => {
            let full = rng.below(3) != 0;
            let r = region(w, rng, full);
            let at = r
                .top
                .saturating_add(rng.below(r.bottom.saturating_sub(r.top).saturating_add(1)));
            let n = rng.below(size.rows).max(1);
            let f = fill(w, rng);
            if rng.below(2) == 0 {
                w.s.insert_lines(at, n, r, f);
            } else {
                w.s.delete_lines(at, n, r, f);
            }
        }
        11 => {
            w.s.freeze_pending(&w.t);
        }
        12 => {
            w.s.settle(&w.t);
            lines(w);
        }
        13 => {
            let to = Size {
                rows: 2 + rng.below(8),
                cols: 2 + rng.below(11),
            };
            let opts = ResizeOpts {
                reflow: true,
                pull_history: true,
                prompt: PromptRedraw::None,
            };
            let mut tracks: [CursorTrack; 0] = [];
            if w.s.resize(&mut w.t, to, opts, &mut tracks).is_ok() {
                w.cover.resizes += 1;
            }
        }
        _ => w.gen = w.s.begin_capture(),
    }
}

/// Everything about the live grid that a step must not change.
fn grid(w: &mut World) {
    let g = w.s.grid();
    w.h.word(u64::from(g.rows()) << 16 | u64::from(g.cols()));
    for r in 0..g.rows() {
        for c in g.row_cells(r) {
            w.h.word(
                u64::from(c.content().bits())
                    | u64::from(c.style().get()) << 32
                    | u64::from(c.flags().bits()) << 48,
            );
        }
        // The row hints added after the digests were recorded are masked out: the digests pin the older bits.
        w.h.word(u64::from(g.hint_flags(r).bits() & 0x03FF));
        w.h.word(u64::from(g.row_extent(r)));
        w.h.word(u64::from(g.hint_text_style(r).get()));
        w.h.word(u64::from(g.slot_of_row(r).unwrap_or(u16::MAX)));
        if let Some(live) = g.live_row(r) {
            w.h.word(live.uid.get());
            w.h.word(u64::from(changed_since(live.changed_at, w.gen)));
        }
    }
    w.s.departed()
        .iter()
        .for_each(|&slot| w.h.word(u64::from(slot)));
    w.h.word(w.s.first_live_line().get());
}

/// The stored lines after a settle: where the pending ring and the stage have drained.
fn lines(w: &mut World) {
    let f = w.s.frozen();
    w.h.word(f.first_line().get());
    w.h.word(f.frozen_end().get());
    let mut id = f.first_line();
    while id < f.frozen_end() {
        match f.line(id) {
            Some(Ok(line)) => {
                line.text.bytes().for_each(|b| w.h.byte(b));
                w.h.word(u64::from(line.cells));
                format!("{:?}", line.flags)
                    .bytes()
                    .for_each(|b| w.h.byte(b));
                w.h.word(u64::try_from(line.runs.len()).unwrap_or(0));
                w.cover.stored_lines += 1;
            }
            _ => w.h.word(u64::MAX),
        }
        id = id.saturating_add(1);
    }
}

fn run(seed: u64) -> (u64, Cover) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let size = Size {
        rows: 2 + rng.below(8),
        cols: 2 + rng.below(11),
    };
    let mut s = Screen::new(ScreenKey::Primary, size).expect("screen");
    let mut t = Tables::new(TableBudgets::default(), 5);
    s.set_history(rng.below(4) != 0);
    let batch_rows = [1_usize, 3, 64][usize::from(rng.below(3))];
    let limits = FreezeLimits {
        batch_rows,
        seal_lines: 4,
        ..*s.frozen().limits()
    };
    s.frozen_mut().set_limits(limits);
    let style = t.intern_style(Style {
        bg: Color::Palette(1),
        ..Style::default()
    });
    let gen = s.begin_capture();
    let mut w = World {
        s,
        t,
        style,
        gen,
        h: Fnv::new(),
        cover: Cover::default(),
    };
    for _ in 0..OPS {
        step(&mut w, &mut rng);
        grid(&mut w);
    }
    w.s.settle(&w.t);
    lines(&mut w);
    assert!(w.s.check_history().is_ok(), "seed {seed}");
    assert_eq!(w.s.grid().validate(&w.t), Ok(()), "seed {seed}");
    (w.h.0, w.cover)
}

fn digest_file() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/grid-trace-digests.txt")
}

#[test]
fn every_seeded_trace_matches_its_recorded_digest() {
    let got: Vec<u64> = (0..SEEDS).map(|seed| run(seed).0).collect();
    let path = digest_file();
    if std::env::var_os("TILILIX_GRID_TRACE_UPDATE").is_some() {
        let mut out = String::new();
        for (seed, d) in got.iter().enumerate() {
            writeln!(out, "{seed} {d:016x}").expect("string write");
        }
        std::fs::write(&path, out).expect("write the digest file");
        return;
    }
    let file = std::fs::read_to_string(&path)
        .expect("no tests/data/grid-trace-digests.txt: record it with TILILIX_GRID_TRACE_UPDATE=1");
    let want: Vec<(u64, u64)> = file
        .lines()
        .map(|l| {
            let (seed, hex) = l.split_once(' ').expect("`seed hex16` lines");
            (
                seed.parse().expect("seed"),
                u64::from_str_radix(hex, 16).expect("hex"),
            )
        })
        .collect();
    assert_eq!(want.len(), got.len(), "one line per seed");
    for ((seed, want), got) in want.iter().zip(&got) {
        assert_eq!(got, want, "seed {seed}: the trace moved");
    }
}

#[test]
fn a_seed_replays_to_the_same_digest() {
    assert_eq!(run(7).0, run(7).0);
    assert_ne!(run(7).0, run(8).0);
}

#[test]
fn the_traces_reach_history_resizes_wide_rows_and_bands() {
    let total = (0..SEEDS)
        .map(|s| run(s).1)
        .fold(Cover::default(), |a, c| Cover {
            into_history: a.into_history + c.into_history,
            wide_puts: a.wide_puts + c.wide_puts,
            resizes: a.resizes + c.resizes,
            band_scrolls: a.band_scrolls + c.band_scrolls,
            stored_lines: a.stored_lines + c.stored_lines,
        });
    assert!(total.into_history > 500, "{}", total.into_history);
    assert!(total.stored_lines > 500, "{}", total.stored_lines);
    assert!(total.wide_puts > 100 && total.resizes > 100 && total.band_scrolls > 50);
}
