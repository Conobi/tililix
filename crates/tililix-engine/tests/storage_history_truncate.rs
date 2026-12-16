//! Cutting the stored tail back to a line, for a prompt that redraws itself.

mod history_support;
use history_support::{id_at, Rig};
use tililix_engine::storage::{LineId, NoticeKind};

fn rig() -> Rig {
    let mut r = Rig::new(4, 10).small_blocks(4);
    r.lines(50, "t");
    r.s.settle(&r.t);
    r
}

/// Catches: `keep_blank = true` dropping the blank rows (the viewport would jump up).
#[test]
fn keep_blank_replaces_the_cut_lines_by_blank_lines_of_the_same_rows() {
    let mut r = rig();
    let all = r.frozen_lines();
    let from = id_at(r.s.frozen().first_line().get() + 40);
    let rep = r.s.truncate_tail(from, true);
    let now = r.frozen_lines();
    assert_eq!(rep.lines_removed, (all.len() - 40) as u64);
    assert_eq!(&now[..40], &all[..40]);
    assert!(now[40..].iter().all(String::is_empty));
    assert_eq!(
        now.len() - 40,
        rep.lines_removed as usize,
        "one blank hard line per row removed"
    );
    assert_eq!(rep.clamped_to, None);
    r.s.check_history()
        .expect("the live numbering follows the cut");
}

#[test]
fn without_keep_blank_the_lines_just_go() {
    let mut r = rig();
    let all = r.frozen_lines();
    let from = id_at(r.s.frozen().first_line().get() + 40);
    r.s.truncate_tail(from, false);
    assert_eq!(r.frozen_lines(), all[..40]);
}

/// Catches: a cut into the open line or the live grid changing history.
#[test]
fn a_cut_at_or_past_the_end_removes_nothing() {
    let mut r = rig();
    let all = r.frozen_lines();
    let end = r.s.frozen().frozen_end();
    let epoch = r.s.frozen().tail_epoch();
    let rep = r.s.truncate_tail(id_at(end.get() + 100), true);
    assert_eq!((rep.lines_removed, r.frozen_lines()), (0, all));
    assert_eq!(r.s.frozen().tail_epoch(), epoch, "no change, no epoch");
}

#[test]
fn a_cut_below_the_first_line_is_a_cut_of_everything_inside_the_bound() {
    let mut r = rig();
    let all_len = r.s.frozen().lines();
    let rep = r.s.truncate_tail(LineId::ORIGIN, false);
    assert_eq!((r.s.frozen().lines(), rep.lines_removed), (0, all_len));
}

#[test]
fn truncate_posts_a_thawed_notice_and_bumps_the_epoch() {
    let mut r = rig();
    let mut out = Vec::new();
    r.s.take_notices(&mut out);
    let epoch = r.s.frozen().tail_epoch();
    let from = id_at(r.s.frozen().first_line().get() + 30);
    r.s.truncate_tail(from, true);
    r.s.take_notices(&mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(
        (out[0].kind, out[0].lines.start),
        (NoticeKind::Thawed, from)
    );
    assert!(r.s.frozen().tail_epoch() > epoch);
}

/// Catches: an unbounded decode: a cut far below the end must clamp and say so.
#[test]
fn a_huge_cut_is_bounded_and_reports_the_clamp() {
    let mut r = Rig::new(4, 10).small_blocks(512);
    r.lines(40_000, "z");
    r.s.settle(&r.t);
    let rep = r.s.truncate_tail(LineId::ORIGIN, false);
    assert_eq!(rep.lines_removed, 16_384);
    let clamped = rep.clamped_to.expect("clamped");
    assert_eq!(r.s.frozen().frozen_end(), clamped);
}
