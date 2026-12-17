//! IL and DL inside soft-wrapped lines: a wrap flag left dangling above the opened gap must number
//! the same way for the anchor walk, the line keys and the line reader.

mod history_support;
mod reader_support;
use history_support::row_text;
use proptest::prelude::*;
use reader_support::*;
use tililix_engine::storage::{
    AnchorPolicy, BlockCache, Fill, LineResume, Pos, ReadLimits, Region, DEFAULT_CACHE_BYTES,
};

/// The logical line starting at `p.line`, as the line reader returns it.
fn line_text(rig: &Rig, p: Pos) -> Option<String> {
    let lines = rig.s.lines(&rig.t).ok()?;
    if p.line < lines.bounds().first_line {
        return None;
    }
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = String::new();
    let lim = ReadLimits {
        max_lines: 1,
        max_bytes: 1 << 20,
        max_blocks_decoded: 64,
    };
    let start = Pos {
        line: p.line,
        off: 0,
    };
    lines
        .read_lines(start, &lim, LineResume::default(), &mut cache, &mut out)
        .ok()?;
    Some(out)
}

/// Every non-blank live row's key must land on its own text in the line the reader returns.
fn keys_match_reader(rig: &Rig) -> Result<(), String> {
    for r in 0..rig.s.size().rows {
        let text = row_text(rig.s.grid().row_cells(r));
        let text = text.trim_end();
        let Some(p) = rig.s.pos_of_cell(r, 0) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let Some(line) = line_text(rig, p) else {
            continue;
        };
        let off = usize::try_from(p.off).unwrap_or(usize::MAX);
        if line.get(off..).is_none_or(|t| !t.starts_with(text)) {
            return Err(format!(
                "row {r} {p:?} text {text:?} not at off of line {line:?}"
            ));
        }
    }
    Ok(())
}

/// Rows below the top keep their key through a one-line scroll, anchors on them follow.
fn scroll_keeps_keys(rig: &mut Rig) -> Result<(), String> {
    let rows = rig.s.size().rows;
    let shift = |a: Pos, b: Pos| a.line.get().wrapping_sub(b.line.get());
    let before: Vec<Pos> = (0..rows).filter_map(|r| rig.s.pos_of_cell(r, 0)).collect();
    let anchors: Vec<_> = before
        .iter()
        .map(|p| rig.s.track(*p, AnchorPolicy::ClampOnChange))
        .collect();
    let full = Region::full(rig.s.size());
    rig.s.scroll_up(&rig.t, full, 1, Fill::BLANK);
    // without history a scrolled-off line is not counted, so the numbering may shift by one constant,
    // and the rows left of a line cut by the discard lose their offsets
    let cut = if rig.s.history_enabled() {
        None
    } else {
        before.first().map(|p| p.line)
    };
    let first = before
        .iter()
        .position(|p| Some(p.line) != cut)
        .unwrap_or(before.len())
        .max(1);
    let k = match (before.get(first), first.checked_sub(1)) {
        (Some(b), Some(_)) if cut.is_some() => rig
            .s
            .pos_of_cell(u16::try_from(first - 1).unwrap(), 0)
            .map_or(0, |n| shift(*b, n)),
        _ => 0,
    };
    for r in first..before.len() {
        let now = rig.s.pos_of_cell(u16::try_from(r - 1).unwrap(), 0);
        let ok = now.is_some_and(|n| shift(before[r], n) == k && n.off == before[r].off);
        if !ok {
            return Err(format!(
                "row {r} was {:?}, after a scroll {now:?}",
                before[r]
            ));
        }
        if let Ok(a) = &anchors[r] {
            if rig.s.history_enabled() && pos_of(&rig.s, *a) != before[r] {
                return Err(format!(
                    "anchor of row {r} moved to {:?}",
                    pos_of(&rig.s, *a)
                ));
            }
            rig.s.untrack(*a);
        }
    }
    Ok(())
}

fn wrapped_screen(history: bool) -> Rig {
    let mut rig = Rig::new(6, 2);
    rig.s.set_history(history);
    rig.lines(8, "seed");
    rig
}

#[test]
fn il_inside_a_wrapped_line_keeps_keys_and_reader_in_step() {
    for history in [true, false] {
        let mut rig = wrapped_screen(history);
        let full = Region::full(rig.s.size());
        rig.s.insert_lines(3, 1, full, Fill::BLANK);
        keys_match_reader(&rig).unwrap();
        scroll_keeps_keys(&mut rig).unwrap();
        rig.s.insert_lines(2, 1, full, Fill::BLANK);
        keys_match_reader(&rig).unwrap();
        scroll_keeps_keys(&mut rig).unwrap();
        keys_match_reader(&rig).unwrap();
    }
}

#[test]
fn dl_inside_a_wrapped_line_keeps_keys_and_reader_in_step() {
    for history in [true, false] {
        let mut rig = wrapped_screen(history);
        let full = Region::full(rig.s.size());
        rig.s.delete_lines(3, 1, full, Fill::BLANK);
        keys_match_reader(&rig).unwrap();
        scroll_keeps_keys(&mut rig).unwrap();
        rig.s.delete_lines(2, 2, full, Fill::BLANK);
        keys_match_reader(&rig).unwrap();
        scroll_keeps_keys(&mut rig).unwrap();
    }
}

#[derive(Clone, Debug)]
enum Op {
    Line(usize),
    Il(u16, u16),
    Dl(u16, u16),
    Scroll,
    Resize(u16, u16, bool, bool),
}

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (1usize..9).prop_map(Op::Line),
        2 => (0u16..8, 1u16..4).prop_map(|(r, n)| Op::Il(r, n)),
        2 => (0u16..8, 1u16..4).prop_map(|(r, n)| Op::Dl(r, n)),
        2 => Just(Op::Scroll),
        1 => (2u16..9, 2u16..9, any::<bool>(), any::<bool>())
            .prop_map(|(r, c, a, b)| Op::Resize(r, c, a, b)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]
    #[test]
    fn il_and_dl_in_wrapped_lines_keep_keys_and_reader_in_step(
        history in any::<bool>(),
        ops in proptest::collection::vec(op(), 1..40),
    ) {
        let mut rig = Rig::new(6, 3);
        rig.s.set_history(history);
        for (i, o) in ops.iter().enumerate() {
            let size = rig.s.size();
            let full = Region::full(size);
            match *o {
                Op::Line(n) => rig.line(&"abcdefghi"[..n]),
                Op::Il(r, n) => { rig.s.insert_lines(r % size.rows, n, full, Fill::BLANK); }
                Op::Dl(r, n) => { rig.s.delete_lines(r % size.rows, n, full, Fill::BLANK); }
                Op::Scroll => scroll_keeps_keys(&mut rig).map_err(|e| TestCaseError::fail(format!("op {i} {o:?}: {e}")))?,
                Op::Resize(r, c, reflow, pull) => { rig.resize(r, c, reflow, pull); }
            }
            keys_match_reader(&rig).map_err(|e| TestCaseError::fail(format!("op {i} {o:?}: {e}")))?;
        }
    }
}
