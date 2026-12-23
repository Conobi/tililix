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
