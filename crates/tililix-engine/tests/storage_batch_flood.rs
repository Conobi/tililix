//! A flood far past the pending ring's cap freezes inline: nothing reaches the drop fail-safe.

mod batch_support;
use batch_support::*;
use tililix_engine::storage::{Color, Style};

/// A flood far past the pending ring's cap, with no `maintain` between scrolls, freezes inline: the
/// drop fail-safe is never reached and every scrolled row gets its line id.
#[test]
fn a_flood_far_past_the_pending_cap_drops_nothing_and_numbers_every_line() {
    const ROWS: u64 = 120_000;
    for styled_every in [0_u64, 3] {
        let (mut s, mut t) = world(24, 80);
        let st = t.intern_style(Style {
            bg: Color::Palette(2),
            ..Style::default()
        });
        s.set_max_pending_bytes(64 * 1024);
        let start = s.frozen().frozen_end().get();
        for i in 0..ROWS {
            if styled_every > 0 && i % styled_every == 0 {
                s.grid_mut()
                    .put_ascii(23, 0, b"styled row of the flood", st, NONE);
            } else {
                put(&mut s, 23, "plain row of the flood");
            }
            scroll(&mut s, &t, 1);
        }
        assert_eq!(
            s.stats().pending_dropped,
            0,
            "styled {styled_every}: a row was dropped"
        );
        let scrolled = ROWS;
        assert_eq!(
            s.frozen().counters().rows as u64 + s.pending_len() as u64,
            scrolled,
            "every scrolled row was frozen or is pending (styled {styled_every})"
        );
        s.settle(&t);
        assert_eq!(s.pending_len(), 0);
        assert_eq!(
            s.frozen().frozen_end().get() - start,
            scrolled,
            "one line id per scrolled row (styled {styled_every})"
        );
    }
}
