use super::*;
use crate::clipboard::ReadPolicy;
use crate::effects::{Answer, ClipboardContents, Scheme};
use crate::engine::facade::HostLive;
use crate::engine::modes::Mode;
use crate::graphics::response::KittyMessage;
use crate::input::mouse::MouseTracking;
use crate::parser::Rgb;
use crate::storage::{AnchorPolicy, ViewTop};

fn huge() -> Size {
    Size {
        rows: 65535,
        cols: 65535,
    }
}

#[test]
fn resize_refuses_an_oversized_grid_and_changes_nothing() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"hi\x1b[?2026h", &mut fx);
    assert!(e.resize(huge(), &mut fx).is_err());
    assert_eq!(e.size(), Size { rows: 4, cols: 10 });
    assert_eq!(text(&e)[0], "hi");
    assert!(e.m.term.modes.get(Mode::SyncOutput));
}

#[test]
fn resize_cancels_a_suspended_request_before_the_grid_changes() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let id = e.feed(READ, &mut fx).suspended.expect("suspended");
    fx.clear();
    e.resize(Size { rows: 5, cols: 12 }, &mut fx)
        .expect("resize");
    assert_eq!(reply_bytes(&e), kitty_reply(KittyMessage::Cancelled));
    assert!(fx
        .drain()
        .any(|f| matches!(f, Effect::RequestCancelled(i) if i == id)));
    assert_eq!(e.outstanding().count(), 0);
    assert_eq!(e.size(), Size { rows: 5, cols: 12 });
}

#[test]
fn the_cancelled_answer_frees_its_reservation_before_the_size_report_is_queued() {
    use crate::effects::{ReplyQueue, SLOT_OVERHEAD};
    use crate::graphics::response::KITTY_REPLY_MAX;
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b[?2048h", &mut fx);
    let report: &[u8] = b"\x1b[48;5;12;100;120t";
    // Room for the report only once the reservation has shrunk to the cancelled reply.
    e.m.queue = ReplyQueue::new(KITTY_REPLY_MAX + SLOT_OVERHEAD + report.len() + SLOT_OVERHEAD - 1);
    e.feed(READ, &mut fx);
    e.resize(Size { rows: 5, cols: 12 }, &mut fx)
        .expect("resize");
    let mut want = kitty_reply(KittyMessage::Cancelled);
    want.extend_from_slice(report);
    assert_eq!(reply_bytes(&e), want);
}

#[test]
fn a_refused_resize_does_not_cancel_a_suspended_request() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let id = e.feed(READ, &mut fx).suspended.expect("suspended");
    assert!(e.resize(huge(), &mut fx).is_err());
    assert_eq!(e.outstanding().next(), Some(id));
}

#[test]
fn resize_ends_a_synchronized_output_hold_and_marks_it() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b[?2026h", &mut fx);
    fx.clear();
    e.resize(Size { rows: 4, cols: 12 }, &mut fx)
        .expect("resize");
    assert!(!e.m.term.modes.get(Mode::SyncOutput));
    assert!(fx.drain().any(|f| matches!(f, Effect::SyncModeChanged)));
}

#[test]
fn resize_with_mode_2048_sends_one_size_report() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let live = HostLive {
        cell_px: (7, 15),
        ..e.m.live
    };
    e.update_host(live).expect("host");
    e.feed(b"\x1b[?2048h", &mut fx);
    e.consume_replies(reply_bytes(&e).len());
    e.resize(Size { rows: 5, cols: 12 }, &mut fx)
        .expect("resize");
    assert_eq!(reply_bytes(&e), b"\x1b[48;5;12;75;84t");
}

#[test]
fn resize_moves_a_pending_wrap_cursor_off_the_edge() {
    let mut e = engine(2, 80);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(&[b'x'; 80], &mut fx);
    let c = e.m.term.screen_state().cursor;
    assert_eq!((c.col, c.pending_wrap), (79, true));
    e.resize(Size { rows: 2, cols: 100 }, &mut fx)
        .expect("resize");
    let c = e.m.term.screen_state().cursor;
    assert_eq!((c.col, c.pending_wrap), (80, false));
}

#[test]
fn reset_cancels_a_suspended_request_then_resets_everything() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"a\r\nb\x1b[?1000h", &mut fx);
    let screen = e.m.screens.get_mut(ScreenKey::Primary);
    let pos = screen.pos_of_cell(0, 0).expect("a cell");
    e.m.view = ViewTop::At(
        e.m.screens
            .get_mut(ScreenKey::Primary)
            .track_host(pos, AnchorPolicy::ClampOnChange)
            .expect("anchor"),
    );
    e.feed(READ, &mut fx).suspended.expect("suspended");
    e.reset(&mut fx);
    assert_eq!(e.outstanding().count(), 0);
    assert!(matches!(e.m.view, ViewTop::Follow));
    assert_eq!(e.mouse_modes().tracking, MouseTracking::None);
    assert_eq!(text(&e)[0], "");
}

#[test]
fn a_host_reset_drops_a_half_received_string() {
    // Key mutation: the parser survives the reset, so the text lands in the dead title string.
    let mut e = engine(4, 20);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b]0;half a title", &mut fx);
    e.reset(&mut fx);
    e.feed(b"hello", &mut fx);
    assert_eq!(text(&e)[0], "hello");
    // A scalar cut by the reset does not complete with the next bytes either.
    e.reset(&mut fx);
    e.feed(b"\xe4\xb8", &mut fx);
    e.reset(&mut fx);
    e.feed(b"\x96", &mut fx);
    assert_eq!(text(&e)[0], "\u{FFFD}");
}

#[test]
fn a_host_reset_tells_the_host_the_working_directory_is_gone() {
    let mut e = engine(4, 20);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b]7;file:///tmp/x\x07", &mut fx);
    assert!(fx
        .drain()
        .any(|f| matches!(f, Effect::Pwd(p) if p == b"file:///tmp/x")));
    e.reset(&mut fx);
    assert!(fx
        .drain()
        .any(|f| matches!(f, Effect::Pwd(p) if p.is_empty())));
    e.reset(&mut fx);
    assert!(
        !fx.drain().any(|f| matches!(f, Effect::Pwd(_))),
        "nothing to clear the second time"
    );
}

#[test]
fn update_host_never_replies_and_validates() {
    let mut e = engine(4, 10);
    let before = e.m.facts.cell_px;
    let bad = HostLive {
        cell_px: (5000, 1),
        ..e.m.live
    };
    assert!(e.update_host(bad).is_err());
    assert_eq!(e.m.facts.cell_px, before);
    let good = HostLive {
        cell_px: (8, 16),
        ..e.m.live
    };
    e.update_host(good).expect("host");
    assert_eq!(reply_bytes(&e), b"");
}

#[test]
fn update_host_while_suspended_keeps_the_issued_policy() {
    let mut e = engine_with_clipboard(ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    });
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b]52;c;?\x07", &mut fx);
    let (id, _) = take_request(&mut fx).expect("a request");
    let deny = HostLive {
        clipboard: ClipboardPolicy::DENY_ALL,
        ..e.m.live
    };
    e.update_host(deny).expect("host");
    e.answer(
        id,
        Answer::Clipboard(Some(ClipboardContents::new(b"hi".to_vec()))),
        &mut fx,
    );
    assert_eq!(reply_bytes(&e), b"\x1b]52;c;aGk=\x07");
}

#[test]
fn update_host_keeps_a_colour_a_program_set() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b]11;rgb:12/34/56\x07", &mut fx);
    let mut colours = e.m.live.colours;
    colours.background = Rgb { r: 1, g: 2, b: 3 };
    e.update_host(HostLive {
        colours,
        ..e.m.live
    })
    .expect("host");
    assert_eq!(
        e.colours().bg,
        Rgb {
            r: 0x12,
            g: 0x34,
            b: 0x56
        }
    );
    e.feed(b"\x1b]111\x07", &mut fx);
    assert_eq!(e.colours().bg, Rgb { r: 1, g: 2, b: 3 });
}

#[test]
fn set_focused_replies_only_on_change_with_mode_1004() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.set_focused(true);
    assert_eq!(reply_bytes(&e), b"", "mode 1004 is off");
    e.feed(b"\x1b[?1004h", &mut fx);
    assert_eq!(
        reply_bytes(&e),
        b"\x1b[I",
        "turning the mode on reports the focus"
    );
    e.set_focused(true);
    assert_eq!(reply_bytes(&e), b"\x1b[I", "no change");
    e.set_focused(false);
    assert_eq!(reply_bytes(&e), b"\x1b[I\x1b[O");
    e.set_focused(true);
    assert_eq!(reply_bytes(&e), b"\x1b[I\x1b[O\x1b[I");
}

#[test]
fn turning_1004_on_while_focused_queues_the_current_focus() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let mut e = engine(4, 10);
    e.set_focused(true);
    e.feed(b"\x1b[?1004h", &mut fx);
    assert_eq!(reply_bytes(&e), b"\x1b[I");
    // Already on: setting it again is no edge.
    e.feed(b"\x1b[?1004h", &mut fx);
    assert_eq!(reply_bytes(&e), b"\x1b[I");

    let mut e = engine(4, 10);
    e.feed(b"\x1b[?1004h", &mut fx);
    assert_eq!(
        reply_bytes(&e),
        b"\x1b[O",
        "unfocused pane reports focus out"
    );
}

#[test]
fn set_visible_and_scheme_changes_reply_only_with_their_modes() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.set_visible(false);
    e.color_scheme_changed(Scheme::Light);
    assert_eq!(reply_bytes(&e), b"");
    e.feed(b"\x1b[?2033h\x1b[?2031h", &mut fx);
    e.consume_replies(reply_bytes(&e).len());
    e.set_visible(true);
    e.color_scheme_changed(Scheme::Dark);
    assert_eq!(reply_bytes(&e), b"\x1b[?999;1n\x1b[?997;1n");
}

#[test]
fn feed_while_suspended_consumes_nothing_and_host_calls_stay_allowed() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let id = e.feed(READ, &mut fx).suspended.expect("suspended");
    let fed = e.feed(b"abc", &mut fx);
    assert_eq!((fed.consumed, fed.suspended), (0, Some(id)));
    e.set_focused(true);
    let live = e.m.live;
    assert!(e.update_host(live).is_ok());
    assert_eq!(e.cursor().row, 0);
}

#[test]
fn da1_lists_the_clipboard_only_while_writes_are_allowed() {
    let mut e = engine(4, 10);
    assert_eq!(
        drained(&mut e, b"\x1b[c").0,
        DA1,
        "writes are denied by default"
    );
    let allowed = HostLive {
        clipboard: ClipboardPolicy {
            write: true,
            read: ReadPolicy::Deny,
        },
        ..e.m.live
    };
    e.update_host(allowed).expect("host");
    assert_eq!(drained(&mut e, b"\x1b[c").0, DA1_52);
    let denied = HostLive {
        clipboard: ClipboardPolicy::DENY_ALL,
        ..e.m.live
    };
    e.update_host(denied).expect("host");
    assert_eq!(drained(&mut e, b"\x1b[c").0, DA1);
    // A configured policy counts from the start too.
    let mut e = engine_with_clipboard(allowed.clipboard);
    assert_eq!(drained(&mut e, b"\x1b[c").0, DA1_52);
}

fn tn_reply(e: &mut Engine) -> String {
    let (reply, _) = drained(e, b"\x1bP+q544e\x1b\\");
    String::from_utf8(reply).expect("ASCII reply")
}

fn hex_of(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02X}")).collect()
}

#[test]
fn terminfo_name_can_change_after_construction() {
    let mut e = engine(4, 10);
    assert!(tn_reply(&mut e).contains(&hex_of("xterm-tililix-256color")));
    e.set_terminfo_name(crate::effects::HostText::new("xterm-256color").expect("text"));
    let after = tn_reply(&mut e);
    assert!(after.contains(&hex_of("xterm-256color")), "{after}");
    assert!(
        !after.contains(&hex_of("xterm-tililix-256color")),
        "{after}"
    );
}

#[test]
fn default_cursor_follows_the_host_until_a_program_sets_one() {
    use crate::engine::CursorDefault;
    use crate::parser::CursorShape;
    let cursor = |shape, blink| CursorDefault {
        shape,
        blink: Some(blink),
    };
    let mut e = engine(4, 10);
    e.set_default_cursor(cursor(CursorShape::Block, true));
    e.set_default_cursor(cursor(CursorShape::Bar, false));
    let c = e.cursor();
    assert_eq!((c.shape, c.blinking), (CursorShape::Bar, false));

    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b[3 q", &mut fx);
    e.set_default_cursor(cursor(CursorShape::Block, true));
    assert_eq!(
        e.cursor().shape,
        CursorShape::Underline,
        "program's style kept"
    );

    e.feed(b"\x1b[0 q", &mut fx);
    let c = e.cursor();
    assert_eq!((c.shape, c.blinking), (CursorShape::Block, true));

    // A reset returns to the host's new default, not the construction one.
    e.feed(b"\x1b[5 q\x1bc", &mut fx);
    assert_eq!(e.cursor().shape, CursorShape::Block);
}
