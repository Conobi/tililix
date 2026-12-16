//! Wrap links between rows, and the open line, stay consistent through any resize sequence.

mod history_support;
use history_support::Rig;
use tililix_engine::storage::{CursorTrack, PromptRedraw, ResizeOpts, Size};

fn assert_linked(r: &Rig, ctx: &str) {
    let g = r.s.grid();
    let last = g.rows() - 1;
    for row in 0..last {
        assert_eq!(
            g.row_flags(row).wrap(),
            g.row_flags(row + 1).wrap_continuation(),
            "{ctx}: rows {row} and {} disagree about a wrap",
            row + 1
        );
    }
    assert!(
        !g.row_flags(last).wrap(),
        "{ctx}: the last row wraps into nothing"
    );
    // An erased or truncated open line may leave the flag behind (harmless: nothing to join), but
    // an open line must always have its continuing row.
    assert!(
        !r.s.frozen().has_open_line() || g.row_flags(0).wrap_continuation(),
        "{ctx}: a stored line is open but the top row does not continue it"
    );
}

/// Catches: a wrap or continuation flag left on a row after a thaw, a reflow, a cut or a
/// prompt truncate, which would join unrelated lines on the next reflow.
#[test]
fn wrap_flags_pair_up_through_random_resizes_with_every_option() {
    let mut x = 0x2545_F491_u32;
    let mut rnd = |n: u32| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x % n
    };
    let mut r = Rig::new(5, 17).small_blocks(4);
    for i in 0..40 {
        r.line(&"w".repeat(rnd(60) as usize));
        r.line(&format!("short {i}"));
    }
    r.s.settle(&r.t);
    for step in 0..300 {
        let (rows, cols) = (1 + rnd(12) as u16, 1 + rnd(40) as u16);
        let prompt = if rnd(4) == 0 {
            let end = r.s.frozen().frozen_end().get();
            PromptRedraw::Truncate(history_support::id_at(end - u64::from(rnd(3)).min(end)))
        } else {
            PromptRedraw::None
        };
        let o = ResizeOpts {
            reflow: rnd(5) != 0,
            pull_history: rnd(2) == 0,
            prompt,
        };
        let mut tr = [CursorTrack {
            row: r.cur.min(r.s.size().rows - 1),
            col: 0,
            pending_wrap: false,
        }];
        r.s.resize(&mut r.t, Size { rows, cols }, o, &mut tr)
            .unwrap();
        r.cur = tr[0].row;
        assert_linked(&r, &format!("step {step} {rows}x{cols} {o:?}"));
        r.s.check_history().unwrap();
        if rnd(3) == 0 {
            r.line(&"v".repeat(rnd(50) as usize));
            r.s.settle(&r.t);
            assert_linked(&r, &format!("step {step} after a line"));
        }
    }
}
