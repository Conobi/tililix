mod display_support;
mod frame_support;

use display_support::{DEnv, TestView};
use frame_support::Rig;
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::readers::frame::{Frame, ViewRequest};
use tililix_engine::sync::Arc;

const CELL: (u32, u32) = (8, 16); // the Rig's cell size

fn graphics() -> DEnv<FakeScreen> {
    let mut e = DEnv::new(FakeScreen::new(24, 80, CELL));
    e.px(1, 80, 32); // 10 x 2 cells
    e.scr.set_cursor(3, 5);
    e.p("i=1,p=1,C=1,q=2");
    e
}

#[test]
fn a_capture_with_graphics_lists_the_placement() {
    let mut rig = Rig::new(24, 80);
    let mut e = graphics();
    let mut frame = Frame::new();
    let mut view = TestView::new(&mut e.scr, 24, 80, CELL);
    let inputs = rig
        .inputs()
        .with_graphics(&mut e.state)
        .with_locator(&mut view)
        .with_now_ms(5);
    frame
        .begin(inputs, ViewRequest::follow(24))
        .unwrap()
        .complete();
    let kitty = frame.kitty();
    assert_eq!(kitty.placements.len(), 1);
    assert_eq!(
        (kitty.placements[0].view_row, kitty.placements[0].view_col),
        (3, 5)
    );
}

#[test]
fn text_that_moves_nothing_keeps_the_kitty_frame_untouched() {
    let mut rig = Rig::new(24, 80);
    let mut e = graphics();
    let mut frame = Frame::new();
    let capture = |rig: &mut Rig, e: &mut DEnv<FakeScreen>, frame: &mut Frame| {
        let mut view = TestView::new(&mut e.scr, 24, 80, CELL);
        let inputs = rig
            .inputs()
            .with_graphics(&mut e.state)
            .with_locator(&mut view);
        frame
            .begin(inputs, ViewRequest::follow(24))
            .unwrap()
            .complete()
    };
    capture(&mut rig, &mut e, &mut frame);
    let (kept, generation) = (Arc::clone(frame.kitty()), frame.kitty().generation);
    rig.write(10, 0, "hello");
    let report = capture(&mut rig, &mut e, &mut frame);
    assert!(report.changed, "the text changed the frame");
    assert!(Arc::ptr_eq(&kept, frame.kitty()), "but not the Kitty list");
    assert_eq!(frame.kitty().generation, generation);
}

#[test]
fn a_changed_kitty_list_bumps_the_frame_generation_and_marks_the_report() {
    let mut rig = Rig::new(24, 80);
    let mut e = graphics();
    let mut frame = Frame::new();
    let capture = |rig: &mut Rig, e: &mut DEnv<FakeScreen>, frame: &mut Frame| {
        let mut view = TestView::new(&mut e.scr, 24, 80, CELL);
        let inputs = rig
            .inputs()
            .with_graphics(&mut e.state)
            .with_locator(&mut view);
        frame
            .begin(inputs, ViewRequest::follow(24))
            .unwrap()
            .complete()
    };
    capture(&mut rig, &mut e, &mut frame);
    capture(&mut rig, &mut e, &mut frame); // settle: nothing changes in this one
    let before = frame.generation();
    e.d("d=i,i=1");
    let report = capture(&mut rig, &mut e, &mut frame);
    assert!(report.changed);
    assert!(frame.generation() > before);
    assert!(frame.kitty().placements.is_empty());
}

// Catches: a view that is not ready flipping the pending flag without telling the renderer.
#[test]
fn a_view_that_is_not_ready_marks_the_report_changed() {
    let mut rig = Rig::new(24, 80);
    let mut e = graphics();
    let mut frame = Frame::new();
    let capture = |rig: &mut Rig, e: &mut DEnv<FakeScreen>, frame: &mut Frame, rows: u16| {
        let mut view = TestView::new(&mut e.scr, rows, 80, CELL);
        let inputs = rig
            .inputs()
            .with_graphics(&mut e.state)
            .with_locator(&mut view);
        frame
            .begin(inputs, ViewRequest::follow(24))
            .unwrap()
            .complete()
    };
    capture(&mut rig, &mut e, &mut frame, 24);
    capture(&mut rig, &mut e, &mut frame, 24);
    let before = frame.generation();
    let report = capture(&mut rig, &mut e, &mut frame, 0);
    assert!(frame.kitty().pending);
    assert!(report.changed, "the pending flag changed");
    assert!(frame.generation() > before);
}

#[test]
fn a_capture_without_graphics_has_an_empty_kitty_frame() {
    let mut rig = Rig::new(24, 80);
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    assert!(frame.kitty().placements.is_empty() && frame.kitty().images.is_empty());
}
