//! The signatures later readers code calls. A change here is a change of contract.

use tililix_engine::readers::frame::{
    CaptureError, CaptureReport, Colours, CursorCell, CursorView, Frame, FrameInputs, FrameModes,
    FrameRow, Pending, RowId, RowKind, RowPlan, SideState, ViewRequest, FRAME_MAX_CELLS,
};
use tililix_engine::storage::{Cell, RowFlags, RowKey, Screen, ScreenKey, Style, StyleId, Tables};

/// `Pending::complete` takes the pending capture by value.
#[allow(clippy::extra_unused_lifetimes)] // the lifetime names the early-bound one of the method
fn pin_complete<'a>() {
    let _: fn(Pending<'a>) -> CaptureReport = Pending::complete;
}

/// `FrameInputs::new` borrows the screen, the tables and the side state for one lifetime.
#[allow(clippy::extra_unused_lifetimes)] // the lifetime names the early-bound one of the method
fn pin_inputs<'a>() {
    let _: fn(&'a mut Screen, &'a mut Tables, SideState<'a>) -> FrameInputs<'a> = FrameInputs::new;
}

/// The graphics builders keep the inputs' lifetime and borrow what they are given for it.
#[allow(clippy::extra_unused_lifetimes)] // the lifetime names the early-bound one of the method
fn pin_graphics_builders<'a>() {
    let _: fn(
        FrameInputs<'a>,
        &'a mut tililix_engine::graphics::store::GraphicsState,
    ) -> FrameInputs<'a> = FrameInputs::with_graphics;
    let _: fn(FrameInputs<'a>, u64) -> FrameInputs<'a> = FrameInputs::with_now_ms;
    let _: fn(
        FrameInputs<'a>,
        &'a mut dyn tililix_engine::graphics::resolve::ViewLocator,
    ) -> FrameInputs<'a> = FrameInputs::with_locator;
}

#[test]
fn the_frame_api() {
    let _: fn() -> Frame = Frame::new;
    let _: fn(usize) -> Frame = Frame::with_cell_cap;
    let _: for<'a, 'b> fn(
        &'a mut Frame,
        FrameInputs<'b>,
        ViewRequest,
    ) -> Result<Pending<'a>, CaptureError> = Frame::begin;
    let _: fn(&mut Frame) = Frame::release;
    let _: fn(&Frame) -> &tililix_engine::sync::Arc<tililix_engine::graphics::resolve::KittyFrame> =
        Frame::kitty;
    let _: fn(&Frame) -> u64 = Frame::generation;
    let _: fn(&Frame) -> usize = Frame::rows;
    let _: fn(&Frame) -> usize = Frame::cols;
    let _: fn(&Frame) -> (usize, usize) = Frame::size;
    let _: fn(&Frame, usize) -> &FrameRow = Frame::row;
    let _: fn(&Frame, usize) -> u64 = Frame::row_generation;
    let _: fn(&Frame) -> &[RowId] = Frame::row_ids;
    let _: fn(&Frame) -> &[RowPlan] = Frame::row_plan;
    let _: fn(&Frame) -> Option<CursorCell> = Frame::cursor;
    let _: fn(&Frame) -> &Colours = Frame::colours;
    let _: fn(&Frame) -> FrameModes = Frame::modes;
    let _: fn(&Frame) -> ScreenKey = Frame::screen_key;
    let _: fn(&Frame) -> u64 = Frame::live_epoch;
    let _: fn(&Frame) -> u64 = Frame::table_epoch;
    let _: fn(&Frame) -> &CaptureReport = Frame::last_report;
    let _: fn(&Frame) -> (u32, u32) = Frame::cell_px;
    let _: fn(&Frame, usize, StyleId) -> Style = Frame::style;
    let _: for<'a, 'b> fn(&'a Frame, usize, &'b Cell) -> &'a str = Frame::cluster;
    let _: fn(&Frame) -> usize = Frame::memory_bytes;
    pin_complete();
    let _: fn(u16) -> ViewRequest = ViewRequest::follow;
    pin_inputs();
    pin_graphics_builders();
    assert_eq!(FRAME_MAX_CELLS, 8 << 20);
}

#[test]
fn the_row_api() {
    let _: fn(&FrameRow) -> &[Cell] = FrameRow::cells;
    let _: fn(&FrameRow) -> RowKind = FrameRow::kind;
    let _: fn(&FrameRow) -> Option<RowKey> = FrameRow::key;
    let _: fn(&FrameRow) -> bool = FrameRow::wraps;
    let _: fn(&FrameRow) -> RowFlags = FrameRow::flags;
    let _: fn(&FrameRow) -> RowId = FrameRow::id;
    let _ = (
        RowKind::Frozen,
        RowKind::Corrupt,
        RowKind::Blank,
        RowKind::Live,
    );
    let _ = RowId::None;
}

#[test]
fn a_frame_and_its_values_cross_threads() {
    fn is_send_sync_static<T: Send + Sync + 'static>() {}
    is_send_sync_static::<Frame>();
    is_send_sync_static::<FrameRow>();
    is_send_sync_static::<CaptureReport>();
    is_send_sync_static::<CaptureError>();
    is_send_sync_static::<Colours>();
    is_send_sync_static::<CursorView>();
}
