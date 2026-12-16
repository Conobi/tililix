//! Structure-aware fuzz of history, snapshots and resize: invariants and snapshot isolation.

use bolero::check;
use tililix_engine::storage::{
    CellAttrs, CursorTrack, Fill, FreezeLimits, HistoryBudget, LineId, PromptRedraw, Region,
    ResizeOpts, Screen, ScreenKey, Size, StyleId, TableBudgets, Tables,
};

#[test]
fn history_ops_keep_the_invariants() {
    check!().with_type::<Vec<u8>>().for_each(|prog| run(prog));
}

fn line_id(raw: u64) -> LineId {
    LineId::ORIGIN.saturating_add(raw.saturating_sub(LineId::ORIGIN.get()))
}

fn run(prog: &[u8]) {
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 4, cols: 8 }).expect("screen");
    let mut t = Tables::new(TableBudgets::default(), 1);
    let limits = FreezeLimits {
        seal_lines: 3,
        compress_at_seal: false,
        batch_rows: 4,
        ..*s.frozen().limits()
    };
    s.frozen_mut().set_limits(limits);
    let mut snaps = Vec::new();
    let mut cur = CursorTrack {
        row: 0,
        col: 0,
        pending_wrap: false,
    };
    let mut it = prog.iter().copied();
    while let Some(op) = it.next() {
        let a = it.next().unwrap_or(0);
        let b = it.next().unwrap_or(0);
        match op % 9 {
            0..=2 => scroll_line(&mut s, &t, &mut cur, a),
            3 => {
                let size = Size {
                    rows: u16::from(a % 12) + 1,
                    cols: u16::from(b % 24) + 1,
                };
                let o = ResizeOpts {
                    reflow: a & 0x80 != 0,
                    pull_history: b & 0x80 != 0,
                    prompt: PromptRedraw::None,
                };
                let mut tr = [cur];
                let _ = s.resize(&mut t, size, o, &mut tr);
                cur = tr[0];
            }
            4 => {
                let budget =
                    HistoryBudget::new(Some(u64::from(a) + 1), 2 << 20, 520 + u32::from(b))
                        .expect("valid");
                s.set_history_budget(budget);
            }
            5 => snaps.push((s.history(), s.history_state().clear_epoch)),
            6 => s.erase_scrollback(),
            7 => {
                s.settle(&t);
            }
            _ => {
                let from = s.frozen().frozen_end().get().saturating_sub(u64::from(a));
                s.truncate_tail(line_id(from), b & 1 == 0);
            }
        }
        s.settle(&t);
        s.check_history().expect("invariants");
        for (snap, epoch) in &snaps {
            if s.history_state().clear_epoch != *epoch {
                assert!(
                    snap.is_stale(),
                    "a snapshot older than a clear must be stale"
                );
            }
            let _ = snap.line(snap.first_line());
        }
    }
}

fn scroll_line(s: &mut Screen, t: &Tables, cur: &mut CursorTrack, len: u8) {
    let cols = usize::from(s.size().cols).max(1);
    let text = vec![b'a' + len % 26; usize::from(len) % (cols * 3)];
    for chunk in text.chunks(cols) {
        s.grid_mut()
            .put_ascii(cur.row, 0, chunk, StyleId::DEFAULT, CellAttrs::NONE);
        if cur.row.saturating_add(1) >= s.size().rows {
            let full = Region::full(s.size());
            s.scroll_up(t, full, 1, Fill::BLANK);
        } else {
            cur.row += 1;
        }
    }
}
