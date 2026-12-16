//! The prompt-redraw option of a resize.

mod history_support;
use history_support::{id_at, Rig};
use tililix_engine::storage::{CursorTrack, PromptRedraw, ResizeOpts, Size};

fn resize_with(
    r: &mut Rig,
    rows: u16,
    cols: u16,
    prompt: PromptRedraw,
) -> tililix_engine::storage::ResizeReport {
    let mut tr = [CursorTrack {
        row: r.cur,
        col: 0,
        pending_wrap: false,
    }];
    let o = ResizeOpts {
        reflow: true,
        pull_history: false,
        prompt,
    };
    let rep =
        r.s.resize(&mut r.t, Size { rows, cols }, o, &mut tr)
            .unwrap();
    r.cur = tr[0].row;
    rep
}

/// Catches: the truncate running before the reflow (it would cut at pre-reflow ids) or never.
#[test]
fn truncate_cuts_the_stored_tail_from_the_prompt_line_and_keeps_blank_rows() {
    let mut r = Rig::new(4, 12).small_blocks(4);
    r.lines(30, "h");
    r.s.settle(&r.t);
    let from = id_at(r.s.frozen().frozen_end().get() - 3);
    let all = r.frozen_lines();
    // Fewer rows, so the resize itself freezes rows that must go with the cut.
    let rep = resize_with(&mut r, 2, 6, PromptRedraw::Truncate(from));
    assert!(rep.tail_changed && rep.rows_frozen > 0);
    let now = r.frozen_lines();
    assert_eq!(&now[..all.len() - 3], &all[..all.len() - 3]);
    assert!(now[all.len() - 3..].iter().all(String::is_empty));
}

#[test]
fn a_same_size_resize_still_truncates() {
    let mut r = Rig::new(4, 12).small_blocks(4);
    r.lines(20, "h");
    r.s.settle(&r.t);
    let from = id_at(r.s.frozen().frozen_end().get() - 2);
    let epoch = r.s.frozen().tail_epoch();
    let rep = resize_with(&mut r, 4, 12, PromptRedraw::Truncate(from));
    assert!(rep.tail_changed && r.s.frozen().tail_epoch() > epoch);
}

#[test]
fn a_truncate_point_past_the_end_changes_nothing() {
    let mut r = Rig::new(4, 12).small_blocks(4);
    r.lines(20, "h");
    r.s.settle(&r.t);
    let from = id_at(r.s.frozen().frozen_end().get() + 5);
    let rep = resize_with(&mut r, 4, 12, PromptRedraw::Truncate(from));
    assert!(!rep.tail_changed);
}

#[test]
fn none_does_not_touch_the_tail() {
    let mut r = Rig::new(4, 12).small_blocks(4);
    r.lines(20, "h");
    r.s.settle(&r.t);
    let epoch = r.s.frozen().tail_epoch();
    resize_with(&mut r, 4, 7, PromptRedraw::None);
    assert_eq!(r.s.frozen().tail_epoch(), epoch);
}

#[test]
fn a_refused_resize_does_not_truncate() {
    let mut r = Rig::new(4, 12).small_blocks(4);
    r.lines(20, "h");
    r.s.settle(&r.t);
    let all = r.frozen_lines();
    let mut tr = [];
    let from = id_at(r.s.frozen().first_line().get());
    let o = ResizeOpts {
        reflow: true,
        pull_history: false,
        prompt: PromptRedraw::Truncate(from),
    };
    assert!(r
        .s
        .resize(
            &mut r.t,
            Size {
                rows: u16::MAX,
                cols: u16::MAX
            },
            o,
            &mut tr
        )
        .is_err());
    assert_eq!(r.frozen_lines(), all);
}

/// Catches: the truncate running before the grid is rebuilt: rows the shrink then freezes would
/// land after the cut and survive it as text.
#[test]
fn rows_frozen_by_the_resize_are_cut_with_the_rest() {
    let mut r = Rig::new(4, 12).small_blocks(4);
    r.lines(30, "h");
    r.s.settle(&r.t);
    let from = id_at(r.s.frozen().frozen_end().get() - 1);
    let rep = resize_with(&mut r, 2, 12, PromptRedraw::Truncate(from));
    assert!(rep.rows_frozen > 0 && rep.tail_changed);
    let now = r.frozen_lines();
    let cut = r.s.frozen().frozen_end().get() - from.get();
    assert!(cut >= 2);
    assert!(now[now.len() - usize::try_from(cut).unwrap()..]
        .iter()
        .all(String::is_empty));
}
