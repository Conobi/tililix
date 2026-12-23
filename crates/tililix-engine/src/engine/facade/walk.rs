//! The relative walker: moves a view position by a number of display rows, line by line from
//! where it stands, counting only the lines it steps over. It reads no total, so a history whose
//! row counts are still arriving moves as fast as an exact one.

use crate::storage::freeze::id_of;
use crate::storage::line_api::{line_rows, offset_at_row, row_before, LineText};
use crate::storage::{BlockSpan, LineId, Pos};

/// Lines one call steps over individually (the engine lock is held meanwhile, about 2 ms).
pub(crate) const WALK_MAX_LINES: usize = 20_000;

/// Bytes of text one call may decode.
pub(crate) const WALK_MAX_BYTES: u64 = 2 << 20;

/// A read the walk cannot go on without (a revoked snapshot). A block that fails to decode is
/// not one: the source counts its lines one row each, as the width scan does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unreadable;

/// The lines a walk steps over, oldest to newest, ending at the top row of the live grid
/// (`follow`), which no walk passes.
pub(crate) trait WalkLines {
    /// The oldest line the view may show.
    fn first(&self) -> u64;
    /// The position of the live grid's top row: the view there is `Follow`.
    fn follow(&self) -> Pos;
    /// Rows of `line`, at least 1; charges the work limit. A line the source does not hold counts
    /// one row.
    fn rows(&mut self, line: u64) -> Result<u32, Unreadable>;
    /// The text of `line`, to place a cell offset in a row.
    fn text(&mut self, line: u64) -> Result<LineText, Unreadable>;
    /// The sealed block holding `line`, when its row count is final and it lies above `first`.
    fn span(&mut self, line: u64) -> Option<BlockSpan>;
    /// The work limit is reached.
    fn spent(&self) -> bool;
}

/// Where a walk ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dest {
    /// The start of a row.
    At(Pos),
    /// The live grid's top row or below.
    Follow,
}

/// The result of a walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Walked {
    pub(crate) dest: Dest,
    /// Rows really moved, negative toward history.
    pub(crate) moved: i64,
    /// The work limit ended the walk before the rows asked for.
    pub(crate) stopped_early: bool,
}

/// Row of cell `off` inside `line`.
fn row_in<L: WalkLines>(src: &mut L, width: u16, line: u64, off: u32) -> Result<u32, Unreadable> {
    if off == 0 {
        return Ok(0);
    }
    Ok(row_before(&src.text(line)?, width, off))
}

/// Moves `rows` display rows from `from` (negative toward the oldest), stopping at the first row
/// and at the live grid, and at the work limit.
pub(crate) fn walk<L: WalkLines>(
    src: &mut L,
    width: u16,
    from: Pos,
    rows: i64,
) -> Result<Walked, Unreadable> {
    let (line, k) = (
        from.line.get(),
        row_in(src, width, from.line.get(), from.off)?,
    );
    let ask = rows.unsigned_abs();
    if rows < 0 {
        up(src, width, line, k, ask)
    } else {
        down(src, width, line, k, ask)
    }
}

/// Lands on row `k` of `line`, `ask - left` rows from where the walk began.
fn land<L: WalkLines>(
    src: &mut L,
    width: u16,
    at: (u64, u32),
    moved: i64,
    stopped_early: bool,
) -> Result<Walked, Unreadable> {
    let (line, k) = at;
    let off = if k == 0 {
        0
    } else {
        offset_at_row(&src.text(line)?, width, k)
    };
    Ok(Walked {
        dest: Dest::At(Pos {
            line: id_of(line),
            off,
        }),
        moved,
        stopped_early,
    })
}

fn signed(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn up<L: WalkLines>(
    src: &mut L,
    width: u16,
    mut line: u64,
    mut k: u32,
    ask: u64,
) -> Result<Walked, Unreadable> {
    if u64::from(k) >= ask {
        let k = k.saturating_sub(u32::try_from(ask).unwrap_or(0));
        return land(src, width, (line, k), signed(ask).saturating_neg(), false);
    }
    let mut left = ask.saturating_sub(u64::from(k));
    k = 0;
    let first = src.first();
    let mut stopped = false;
    while left > 0 && line > first {
        if src.spent() {
            stopped = true;
            break;
        }
        let prev = line.saturating_sub(1);
        if let Some(sp) = src.span(prev) {
            if sp.exact
                && sp.end.get() == line
                && sp.first.get() >= first
                && sp.first.get() < line
                && sp.rows < left
            {
                left = left.saturating_sub(sp.rows);
                line = sp.first.get();
                continue;
            }
        }
        let r = u64::from(src.rows(prev)?);
        line = prev;
        if left <= r {
            k = u32::try_from(r.saturating_sub(left)).unwrap_or(0);
            left = 0;
        } else {
            left = left.saturating_sub(r);
        }
    }
    land(
        src,
        width,
        (line, k),
        signed(ask.saturating_sub(left)).saturating_neg(),
        stopped,
    )
}

fn down<L: WalkLines>(
    src: &mut L,
    width: u16,
    mut line: u64,
    mut k: u32,
    ask: u64,
) -> Result<Walked, Unreadable> {
    let follow = src.follow();
    let (fline, fk) = (
        follow.line.get(),
        row_in(src, width, follow.line.get(), follow.off)?,
    );
    let mut left = ask;
    loop {
        if line >= fline {
            let room = if line == fline {
                u64::from(fk.saturating_sub(k))
            } else {
                0
            };
            if left >= room {
                return Ok(Walked {
                    dest: Dest::Follow,
                    moved: signed(ask.saturating_sub(left.saturating_sub(room))),
                    stopped_early: false,
                });
            }
            let k = k.saturating_add(u32::try_from(left).unwrap_or(0));
            return land(src, width, (line, k), signed(ask), false);
        }
        if left == 0 {
            return land(src, width, (line, k), signed(ask), false);
        }
        if src.spent() {
            return land(
                src,
                width,
                (line, k),
                signed(ask.saturating_sub(left)),
                true,
            );
        }
        if k == 0 {
            if let Some(sp) = src.span(line) {
                if sp.exact
                    && sp.first.get() == line
                    && sp.end.get() > line
                    && sp.end.get() <= fline
                    && sp.rows < left
                {
                    left = left.saturating_sub(sp.rows);
                    line = sp.end.get();
                    continue;
                }
            }
        }
        let r = u64::from(src.rows(line)?);
        let below = r.saturating_sub(1).saturating_sub(u64::from(k));
        if left <= below {
            k = k.saturating_add(u32::try_from(left).unwrap_or(0));
            return land(src, width, (line, k), signed(ask), false);
        }
        left = left.saturating_sub(below.saturating_add(1));
        line = line.saturating_add(1);
        k = 0;
    }
}

/// Rows of `line` from its own text, for sources that hold it.
pub(crate) fn rows_of_text(text: &LineText, width: u16) -> u32 {
    line_rows(text, width).max(1)
}

/// The position `row_in_line` rows into the line `line`, counting across the stored pieces that
/// continue it; the last row of the last piece when the rows run out. Every piece decoded is
/// charged to the walker's limit: when it runs out the position is the start of the piece reached,
/// and the flag says the walk stopped early.
pub(crate) fn piece_at<L: WalkLines>(
    src: &mut L,
    width: u16,
    line: LineId,
    row_in_line: u32,
) -> Result<(Pos, bool), Unreadable> {
    use crate::storage::block::LineFlags;
    let (mut raw, mut left) = (line.get(), row_in_line);
    for _ in 0..PIECES_MAX {
        if src.spent() {
            return Ok((
                Pos {
                    line: id_of(raw),
                    off: 0,
                },
                true,
            ));
        }
        let text = src.text(raw)?;
        let rows = rows_of_text(&text, width);
        if left < rows || !text.flags.has(LineFlags::CONTINUES) {
            let k = left.min(rows.saturating_sub(1));
            let off = if k == 0 {
                0
            } else {
                offset_at_row(&text, width, k)
            };
            return Ok((
                Pos {
                    line: id_of(raw),
                    off,
                },
                false,
            ));
        }
        left = left.saturating_sub(rows);
        raw = raw.saturating_add(1);
    }
    Ok((
        Pos {
            line: id_of(raw),
            off: 0,
        },
        true,
    ))
}

/// Pieces of one logical line a search placement walks at most.
const PIECES_MAX: usize = 4_096;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::block::LineFlags;

    /// Raw id of line 0 of the model.
    const BASE: u64 = LineId::ORIGIN.get();

    /// Lines of `rows[i]` rows each, 10 cells per row, followed by the live grid at line `n`.
    struct Model {
        rows: Vec<u32>,
        left: usize,
    }

    impl Model {
        fn at(&self, line: u64) -> u32 {
            let i = line - BASE;
            self.rows.get(i as usize).copied().unwrap_or(1)
        }
    }

    impl WalkLines for Model {
        fn first(&self) -> u64 {
            BASE
        }
        fn follow(&self) -> Pos {
            Pos {
                line: id_of(BASE + self.rows.len() as u64),
                off: 0,
            }
        }
        fn rows(&mut self, line: u64) -> Result<u32, Unreadable> {
            self.left = self.left.saturating_sub(1);
            Ok(self.at(line))
        }
        fn text(&mut self, line: u64) -> Result<LineText, Unreadable> {
            let r = self.at(line);
            Ok(LineText {
                text: "x".repeat(r as usize * 10),
                cells: r * 10,
                flags: LineFlags::empty(),
            })
        }
        fn span(&mut self, _: u64) -> Option<BlockSpan> {
            None
        }
        fn spent(&self) -> bool {
            self.left == 0
        }
    }

    fn at(line: u64, off: u32) -> Pos {
        Pos {
            line: id_of(BASE + line),
            off,
        }
    }

    #[test]
    fn a_walk_up_crosses_lines_and_clamps_at_the_first_row() {
        let mut m = Model {
            rows: vec![1, 3, 1, 2],
            left: usize::MAX,
        };
        let w = walk(&mut m, 10, at(3, 10), -3).expect("walk");
        assert_eq!((w.dest, w.moved), (Dest::At(at(1, 20)), -3));
        let w = walk(&mut m, 10, at(3, 0), -100).expect("walk");
        assert_eq!((w.dest, w.moved), (Dest::At(at(0, 0)), -5));
    }

    #[test]
    fn a_walk_down_ends_in_follow_with_the_rows_it_took() {
        let mut m = Model {
            rows: vec![1, 3, 1, 2],
            left: usize::MAX,
        };
        let w = walk(&mut m, 10, at(1, 10), 100).expect("walk");
        assert_eq!((w.dest, w.moved), (Dest::Follow, 5));
    }

    #[test]
    fn a_walk_stops_at_the_work_limit_and_reports_the_rows_walked() {
        let mut m = Model {
            rows: vec![1; 50],
            left: 10,
        };
        let w = walk(&mut m, 10, at(50, 0), -1_000).expect("walk");
        assert!(w.stopped_early);
        assert_eq!(w.dest, Dest::At(at(40, 0)));
        assert_eq!(w.moved, -10);
    }
}
