//! A pane that took a flood of long, non-ASCII lines scrolls within a few idle steps, not after the
//! idle timer has walked the whole history at a trickle (the owner's `journalctl` run kept the
//! scrollbar stuck for minutes: its long lines with `⏎` cannot be counted from their cell counts).

use tililix_engine::engine::ViewScroll;
use tililix_engine::storage::batch::MaintainBudget;
use tililix_engine::storage::ViewTop;
use tililix_term::term::{Term, TermConfig};

/// Idle steps the view may wait for; each is one timer fire, 16 ms apart in the app.
const MAX_IDLE_STEPS: usize = 100;

/// A line of about `len` cells holding one wide-text character, so its rows need its text walked.
fn long_line(i: usize, len: usize) -> Vec<u8> {
    let mut s = format!("{i} [Members <IMicrosoftGraphConversationMember[]>] \u{23ce} ");
    while s.len() < len {
        s.push_str("a collection of membership records ");
    }
    s.push_str("\r\n");
    s.into_bytes()
}

#[test]
fn a_flood_of_long_non_ascii_lines_scrolls_within_a_few_idle_steps() {
    let mut t = Term::new(TermConfig {
        scrollback_lines: 0,
        ..TermConfig::test(28, 96)
    })
    .expect("term");
    let mut pending = Vec::new();
    for i in 0..4_000 {
        pending.extend_from_slice(&long_line(i, 2_800));
        if pending.len() >= 64 << 10 {
            t.feed(&pending);
            pending.clear();
        }
    }
    t.feed(&pending);
    for step in 0..=MAX_IDLE_STEPS {
        if matches!(
            t.engine_mut().scroll_view(ViewScroll::Lines(-3)),
            ViewTop::At(_)
        ) {
            println!("the view moved after {step} idle steps");
            return;
        }
        assert!(
            step < MAX_IDLE_STEPS,
            "the view is still stuck after {MAX_IDLE_STEPS} idle steps: work {:?}",
            t.work_remaining()
        );
        t.maintain(MaintainBudget::IDLE);
    }
}

/// Sealing alone, with no width scan at all, makes a history of long `⏎` lines exact: the rows of a
/// line with no wide cell come from its cell count, so the view moves before one scan step ran.
#[test]
fn a_history_of_long_narrow_non_ascii_lines_scrolls_with_no_width_scan() {
    let mut t = Term::new(TermConfig {
        scrollback_lines: 0,
        ..TermConfig::test(28, 96)
    })
    .expect("term");
    let mut pending = Vec::new();
    for i in 0..4_000 {
        pending.extend_from_slice(&long_line(i, 2_800));
        if pending.len() >= 64 << 10 {
            t.feed(&pending);
            pending.clear();
        }
    }
    t.feed(&pending);
    let seal_only = MaintainBudget {
        fed_bytes: 0,
        compress_bytes: 0,
        width_scan_bytes: 0,
    };
    for _ in 0..50 {
        t.maintain(seal_only);
    }
    assert!(
        matches!(
            t.engine_mut().scroll_view(ViewScroll::Lines(-3)),
            ViewTop::At(_)
        ),
        "the view is stuck with no width scan run: work {:?}",
        t.work_remaining()
    );
}

/// Lines with a wide character still need their text walked to count, but the view moves with
/// 0 idle steps: a move walks lines from the anchor and reads no total.
#[test]
fn a_history_of_long_lines_with_wide_cells_scrolls_with_zero_idle_steps() {
    let mut t = Term::new(TermConfig {
        scrollback_lines: 0,
        ..TermConfig::test(28, 96)
    })
    .expect("term");
    let mut pending = Vec::new();
    for i in 0..4_000 {
        let mut s = format!("{i} \u{4e16}\u{754c} ");
        while s.len() < 2_800 {
            s.push_str("a collection of membership records ");
        }
        s.push_str("\r\n");
        pending.extend_from_slice(s.as_bytes());
        if pending.len() >= 64 << 10 {
            t.feed(&pending);
            pending.clear();
        }
    }
    t.feed(&pending);
    let seal_only = MaintainBudget {
        fed_bytes: 0,
        compress_bytes: 0,
        width_scan_bytes: 0,
    };
    for _ in 0..50 {
        t.maintain(seal_only);
    }
    let moved = t.engine_mut().scroll_view_by(ViewScroll::Lines(-3));
    assert!(
        matches!(moved.top, ViewTop::At(_)) && moved.rows_moved == -3,
        "the view is stuck with no width scan run: {moved:?}"
    );
    let scrolled_again = t.engine_mut().scroll_view_by(ViewScroll::Lines(-3));
    assert_eq!(scrolled_again.rows_moved, -3);
}
