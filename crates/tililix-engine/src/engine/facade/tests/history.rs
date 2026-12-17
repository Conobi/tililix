use super::*;
use crate::engine::ViewScroll;
use crate::storage::batch::MaintainBudget;
use crate::storage::{AnchorPolicy, BlockCache, ViewTop, MIN_CACHE_BYTES};

fn lines(n: usize) -> Vec<u8> {
    (0..n)
        .flat_map(|i| format!("line {i}\r\n").into_bytes())
        .collect()
}

fn pos0(e: &Engine) -> crate::storage::Pos {
    e.m.screens
        .get(ScreenKey::Primary)
        .pos_of_cell(0, 0)
        .expect("a cell")
}

#[test]
fn maintain_runs_once_per_feed_batch_and_never_inside_the_loop() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(&vec![b'a'; 3072], &mut fx);
    assert_eq!(e.wiring_stats().maintains, 1);
    e.feed(b"b\x1b[?1049hc", &mut fx);
    assert_eq!(
        e.wiring_stats().maintains,
        2,
        "a cold resume inside the call is still one call"
    );
}

#[test]
fn a_one_byte_feed_leaves_the_tables_unswept_and_cheap() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let before = e.m.screens.stats().sweeps;
    for _ in 0..1000 {
        e.feed(b"x", &mut fx);
    }
    assert_eq!(
        e.m.screens.stats().sweeps,
        before,
        "a keystroke never starts a sweep"
    );
}

#[test]
fn work_remaining_drives_the_host_timer() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(&lines(5000), &mut fx);
    for _ in 0..200 {
        if e.work_remaining().is_empty() {
            break;
        }
        e.maintain(MaintainBudget::IDLE);
    }
    assert!(e.work_remaining().is_empty());
}

#[test]
fn history_events_route_per_screen_and_return_the_rest() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    const PLACE: &[u8] = b"\x1b_Ga=T,f=32,s=1,v=1,i=1,C=1,q=2;AAAAAA==\x1b\\";
    e.feed(PLACE, &mut fx);
    let pos = pos0(&e);
    let host =
        e.m.screens
            .get_mut(ScreenKey::Primary)
            .track_host(pos, AnchorPolicy::DropOnChange)
            .expect("anchor");
    // The rows holding both anchors scroll into history, then the alternate screen gets its own image.
    e.feed(&b"\r\n".repeat(10), &mut fx);
    e.feed(b"\x1b[?1049h", &mut fx);
    e.feed(PLACE, &mut fx);
    assert_eq!((placements_on(&e, 0), placements_on(&e, 1)), (1, 1));
    e.m.screens.get_mut(ScreenKey::Primary).erase_scrollback();
    let (mut notices, mut rest) = (Vec::new(), Vec::new());
    e.take_history_events(&mut notices, &mut rest);
    assert_eq!(
        (placements_on(&e, 0), placements_on(&e, 1)),
        (0, 1),
        "the primary's graphics saw its own drop; the alternate's stayed"
    );
    assert!(rest.iter().all(|r| r.screen == ScreenKey::Primary));
    assert!(rest.iter().any(|r| r.event.anchor == host));
}

#[test]
fn a_dropped_view_anchor_returns_the_view_to_follow() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let pos = pos0(&e);
    e.m.view = ViewTop::At(
        e.m.screens
            .get_mut(ScreenKey::Primary)
            .track_host(pos, AnchorPolicy::DropOnChange)
            .expect("anchor"),
    );
    e.feed(&lines(50), &mut fx);
    e.feed(b"\x1b[3J", &mut fx);
    assert!(
        matches!(e.view_top(), ViewTop::Follow),
        "ED 3 returns the view at once, before the host drains the events"
    );
    e.take_history_events(&mut Vec::new(), &mut Vec::new());
    assert!(matches!(e.view_top(), ViewTop::Follow));
}

#[test]
fn ed3_and_ris_bump_the_clear_epoch_and_revoke_snapshots() {
    for clear in [&b"\x1b[3J"[..], b"\x1bc"] {
        let mut e = engine(4, 10);
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        e.feed(&lines(30), &mut fx);
        let handle = e.clear_epoch_handle();
        let before = handle.current();
        let snap = e.history_snapshot();
        e.feed(clear, &mut fx);
        assert!(handle.current() > before, "{clear:?}");
        assert!(
            snap.total_rows(10, &mut BlockCache::new(MIN_CACHE_BYTES))
                .is_err(),
            "the old snapshot is revoked"
        );
    }
}

#[test]
fn history_snapshot_is_primary_only() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(&lines(30), &mut fx);
    let rows = |e: &mut Engine| {
        e.history_snapshot()
            .total_rows(10, &mut BlockCache::new(MIN_CACHE_BYTES))
            .expect("rows")
            .rows
    };
    let primary = rows(&mut e);
    e.feed(b"\x1b[?1049h", &mut fx);
    assert_eq!(rows(&mut e), primary);
}

#[test]
fn set_graphics_limit_zero_clears_and_disables() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b_Ga=T,f=32,s=1,v=1,i=1,q=2;AAAAAA==\x1b\\", &mut fx);
    assert_eq!(placements_on(&e, 0), 1);
    e.set_graphics_limit(0);
    assert_eq!(placements_on(&e, 0), 0);
    e.feed(b"\x1b_Ga=T,f=32,s=1,v=1,i=2;AAAAAA==\x1b\\", &mut fx);
    assert_eq!(
        placements_on(&e, 0),
        0,
        "a zero limit refuses every transmit"
    );
}

#[test]
fn frame_inputs_carry_the_side_state_of_the_active_screen() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let live = crate::engine::facade::HostLive {
        cell_px: (7, 15),
        ..e.m.live
    };
    e.update_host(live).expect("host");
    e.feed(b"\x1b[?25l\x1b[?5h\x1b[?1000h\x1b[?2026h", &mut fx);
    let side = e.frame_inputs(0).side;
    assert!(!side.cursor.visible);
    assert!(side.modes.reverse_video && side.modes.mouse_tracking && side.modes.sync_output);
    assert!(!side.modes.alt_screen);
    assert_eq!(side.cell_px, (7, 15));
    e.feed(b"\x1b[?1049h", &mut fx);
    assert!(e.frame_inputs(0).side.modes.alt_screen);
}

#[test]
fn kitty_tick_is_inert_with_graphics_off() {
    let mut e = engine(4, 10);
    let out = e.kitty_tick(1_000);
    assert!(!out.advanced);
    assert_eq!(out.next_ms, None);
}

#[test]
fn kitty_tick_advances_a_running_animation_and_names_the_next_change() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    // Two frames of 40 ms each, placed, then animation started in loop mode (s=3).
    e.feed(
        b"\x1b_Ga=t,f=32,s=1,v=1,i=1,z=40,q=2;AAAAAA==\x1b\\\
          \x1b_Ga=f,f=32,s=1,v=1,i=1,z=40,X=1,q=2;/wAAAA==\x1b\\\
          \x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\\
          \x1b_Ga=a,i=1,s=3,z=40,q=2\x1b\\",
        &mut fx,
    );
    // The renderer reports the images it shows; the first tick anchors the clock, a later one advances.
    let id = crate::graphics::placement::ImageId::new(1).expect("id");
    e.m.graphics.states[0]
        .as_mut()
        .expect("graphics state")
        .note_visible(&[id], 0);
    let first = e.kitty_tick(0);
    assert_eq!(
        first.next_ms,
        Some(40),
        "the second frame is due after the first one's gap"
    );
    let later = e.kitty_tick(40);
    assert_eq!(
        later.next_ms,
        Some(80),
        "the clock moved on to the next frame: {later:?}"
    );
    assert!(later.generation >= first.generation);
}

fn history_engine() -> Engine {
    let mut e = engine(4, 10);
    e.feed(&lines(50), &mut Effects::new(DrainBudget::DEFAULT));
    e
}

fn feed_lines(e: &mut Engine, n: usize) {
    e.feed(&lines(n), &mut Effects::new(DrainBudget::DEFAULT));
}

/// The text of the stored line the view anchor `a` sits on (closed tail lines only).
fn line_text(e: &Engine, a: crate::storage::Anchor) -> String {
    let screen = e.m.screens.get(ScreenKey::Primary);
    let (crate::storage::AnchorState::At(pos) | crate::storage::AnchorState::Clamped(pos)) =
        screen.anchor_pos(a)
    else {
        panic!("the view anchor is gone")
    };
    screen
        .frozen()
        .line(pos.line)
        .expect("a stored line")
        .expect("decodes")
        .text
}

/// Seals everything the maintenance step can seal, so the sealed part of the history is non-empty.
fn seal(e: &mut Engine) {
    for _ in 0..10_000 {
        e.maintain(MaintainBudget::IDLE);
        if e.work_remaining().is_empty() {
            return;
        }
    }
    panic!("maintenance did not finish");
}

#[test]
fn scroll_lines_up_then_down_returns_to_follow() {
    let mut e = history_engine();
    assert!(matches!(
        e.scroll_view(ViewScroll::Lines(-3)),
        ViewTop::At(_)
    ));
    assert!(matches!(
        e.scroll_view(ViewScroll::Lines(3)),
        ViewTop::Follow
    ));
}

#[test]
fn top_and_bottom() {
    let mut e = history_engine();
    let ViewTop::At(a) = e.scroll_view(ViewScroll::Top) else {
        panic!("Top is an anchor")
    };
    assert_eq!(line_text(&e, a), "line 0", "the first stored line");
    assert!(matches!(e.scroll_view(ViewScroll::Bottom), ViewTop::Follow));
}

#[test]
fn pages_move_by_the_window_height() {
    let (mut a, mut b) = (history_engine(), history_engine());
    let (ViewTop::At(x), ViewTop::At(y)) = (
        a.scroll_view(ViewScroll::Pages(-1)),
        b.scroll_view(ViewScroll::Lines(-4)),
    ) else {
        panic!()
    };
    assert_eq!(line_text(&a, x), line_text(&b, y));
}

#[test]
fn scrolling_past_the_oldest_clamps_and_past_the_newest_follows() {
    let mut e = history_engine();
    let ViewTop::At(a) = e.scroll_view(ViewScroll::Lines(-1_000_000)) else {
        panic!()
    };
    assert_eq!(line_text(&e, a), "line 0");
    assert!(matches!(
        e.scroll_view(ViewScroll::Lines(1_000_000)),
        ViewTop::Follow
    ));
}

#[test]
fn the_alternate_screen_is_always_follow() {
    let mut e = history_engine();
    e.feed(b"\x1b[?1049h", &mut Effects::new(DrainBudget::DEFAULT));
    assert!(matches!(
        e.scroll_view(ViewScroll::Lines(-1)),
        ViewTop::Follow
    ));
}

#[test]
fn a_screen_switch_returns_to_follow() {
    let mut e = history_engine();
    e.scroll_view(ViewScroll::Lines(-3));
    e.feed(b"\x1b[?1049h", &mut Effects::new(DrainBudget::DEFAULT));
    assert!(matches!(e.view_top(), ViewTop::Follow));
}

#[test]
fn a_reset_with_no_history_leaves_nothing_to_scroll_to() {
    let mut e = history_engine();
    e.scroll_view(ViewScroll::Lines(-3));
    e.feed(b"\x1bc", &mut Effects::new(DrainBudget::DEFAULT));
    assert!(matches!(e.view_top(), ViewTop::Follow));
    assert!(matches!(
        e.scroll_view(ViewScroll::Lines(-1)),
        ViewTop::Follow
    ));
}

#[test]
fn the_view_anchor_uses_a_host_slot() {
    let mut e = history_engine();
    let pos = pos0(&e);
    let screen = e.m.screens.get_mut(ScreenKey::Primary);
    while screen.track(pos, AnchorPolicy::DropOnChange).is_ok() {}
    assert!(matches!(
        e.scroll_view(ViewScroll::Lines(-3)),
        ViewTop::At(_)
    ));
    let screen = e.m.screens.get_mut(ScreenKey::Primary);
    while screen.track_host(pos, AnchorPolicy::DropOnChange).is_ok() {}
    let before = e.view_top();
    assert_eq!(
        format!("{:?}", e.scroll_view(ViewScroll::Lines(-1))),
        format!("{before:?}"),
        "no slot: the view stays"
    );
}

#[test]
fn the_view_anchor_follows_its_text_through_new_output() {
    let mut e = history_engine();
    let ViewTop::At(a) = e.scroll_view(ViewScroll::Lines(-3)) else {
        panic!()
    };
    let text = line_text(&e, a);
    feed_lines(&mut e, 20);
    assert_eq!(line_text(&e, a), text);
}

#[test]
fn a_wheel_tick_in_a_big_unsealed_tail_does_not_copy_it() {
    let mut e = engine(4, 10);
    feed_lines(&mut e, 20_000);
    for _ in 0..50 {
        assert!(matches!(
            e.scroll_view(ViewScroll::Lines(-3)),
            ViewTop::At(_)
        ));
    }
    assert_eq!(
        e.m.view_tail_copies, 0,
        "a target in the closed tail needs no copy of it"
    );
}

#[test]
fn a_target_in_the_open_line_copies_the_tail_once() {
    let mut e = engine(4, 10);
    feed_lines(&mut e, 200);
    // A wrapped line that has not ended: its first rows are in the grid, the rest open.
    e.feed(&[b'x'; 100], &mut Effects::new(DrainBudget::DEFAULT));
    e.scroll_view(ViewScroll::Lines(-1));
    assert!(e.m.view_tail_copies <= 1);
}

/// One capture of the frame at the engine's own view, returning its scrollbar numbers.
fn numbers(
    e: &mut Engine,
    frame: &mut crate::readers::frame::Frame,
) -> crate::readers::view::Viewport {
    use crate::readers::frame::ViewRequest;
    let rows = e.size().rows;
    let req = match e.view_top() {
        ViewTop::Follow => ViewRequest::follow(rows),
        ViewTop::At(a) => ViewRequest::at(a, rows),
    };
    for _ in 0..64 {
        let report = frame
            .begin(e.frame_inputs(0), req)
            .expect("begin")
            .complete();
        if !report.needs_retry {
            break;
        }
    }
    frame.viewport()
}

#[test]
fn the_wheel_and_the_scrollbar_agree_through_sealed_tail_and_live_rows() {
    let mut e = engine(4, 20);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    // Wrapped lines (45 cells at width 20) so row and line counts differ.
    for chunk in 0..6 {
        let text: Vec<u8> = (0..500)
            .flat_map(|i| format!("{chunk}-{i:04}{}\r\n", "x".repeat(38)).into_bytes())
            .collect();
        e.feed(&text, &mut fx);
        if chunk == 3 {
            seal(&mut e);
        }
    }
    seal(&mut e);
    let hs = e.m.screens.get(ScreenKey::Primary).history_state();
    assert!(hs.first_line < hs.sealed_end, "a sealed part");
    feed_lines(&mut e, 700);
    seal(&mut e);
    let hs = e.m.screens.get(ScreenKey::Primary).history_state();
    assert!(
        hs.sealed_end < hs.frozen_end,
        "and an unsealed tail: {hs:?}"
    );
    let mut frame = crate::readers::frame::Frame::new();
    let first = numbers(&mut e, &mut frame);
    assert!(first.exact, "{first:?}");
    let max_top = first.total - first.len;
    assert_eq!(first.offset, max_top, "Follow is at the bottom");
    let mut want = max_top;
    let steps: [ViewScroll; 11] = [
        ViewScroll::Lines(-1),
        ViewScroll::Lines(-7),
        ViewScroll::Pages(-3),
        ViewScroll::Lines(-900),
        ViewScroll::Lines(-1500),
        ViewScroll::Pages(2),
        ViewScroll::Lines(3),
        ViewScroll::Lines(-5000),
        ViewScroll::Lines(2500),
        ViewScroll::Pages(1),
        ViewScroll::Lines(1_000_000),
    ];
    for by in steps {
        let delta = match by {
            ViewScroll::Lines(n) => i64::from(n),
            ViewScroll::Pages(n) => i64::from(n) * 4,
            _ => unreachable!(),
        };
        want = u64::try_from(
            (i64::try_from(want).expect("fits") + delta)
                .clamp(0, i64::try_from(max_top).expect("fits")),
        )
        .expect("non-negative");
        e.scroll_view(by);
        let vp = numbers(&mut e, &mut frame);
        assert_eq!(vp.total, first.total, "{by:?}");
        if want == max_top {
            assert!(matches!(e.view_top(), ViewTop::Follow), "{by:?}");
        }
        assert_eq!(
            vp.offset, want,
            "{by:?}: the wheel and the scrollbar disagree"
        );
    }
    e.scroll_view(ViewScroll::Top);
    assert_eq!(numbers(&mut e, &mut frame).offset, 0);
    e.scroll_view(ViewScroll::Bottom);
    assert_eq!(numbers(&mut e, &mut frame).offset, max_top);
}
