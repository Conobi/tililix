//! FontSystem entries: sharing, refcounts, the one warm entry, metrics and fresh atlas state.

mod font_common;

use tililix_render::font::atlas::ATLAS_START_SIDE;
use tililix_render::font::system::FontSystem;
use tililix_render::types::{
    AtlasFormat, CellMetrics, FontError, FontRenderOptions, FontSpec, FontStats, HintStyle,
};

fn spec(points: f64) -> FontSpec {
    FontSpec::new(
        "Fira Mono",
        points,
        96.0,
        1.0,
        FontRenderOptions {
            hint_style: HintStyle::Slight,
        },
    )
}

fn system() -> FontSystem {
    font_common::init();
    FontSystem::new()
}

#[test]
fn equal_specs_share_one_entry() {
    let mut fonts = system();
    let a = fonts.acquire(&spec(11.0)).expect("acquire");
    let b = fonts.acquire(&spec(11.0)).expect("acquire");
    let c = fonts.acquire(&spec(12.0)).expect("acquire");
    assert_eq!(a.id(), b.id());
    assert_ne!(a.id(), c.id());
    let mut full = spec(11.0);
    full.options.hint_style = HintStyle::Full;
    assert_ne!(
        fonts.acquire(&full).expect("acquire").id(),
        a.id(),
        "render options are in the key"
    );
}

#[test]
fn metrics_are_those_of_measure() {
    let mut fonts = system();
    let grid = fonts.acquire(&spec(11.0)).expect("acquire");
    let ctx = font_common::context(1.0);
    assert_eq!(
        fonts.metrics(&grid),
        CellMetrics::measure(&ctx, &spec(11.0)).expect("measure")
    );
}

#[test]
fn one_released_entry_stays_warm() {
    let mut fonts = system();
    let a = fonts.acquire(&spec(10.0)).expect("acquire");
    let a_id = a.id();
    drop(a);
    let b = fonts.acquire(&spec(11.0)).expect("acquire");
    let b_id = b.id();
    drop(b);
    assert_eq!(
        fonts.take_dropped(),
        vec![a_id],
        "b was released last and stays warm"
    );
    assert!(fonts.take_dropped().is_empty(), "drained");
    assert_eq!(
        fonts.acquire(&spec(11.0)).expect("acquire").id(),
        b_id,
        "the warm entry is reused"
    );
    assert_ne!(
        fonts.acquire(&spec(10.0)).expect("acquire").id(),
        a_id,
        "a dropped entry is rebuilt"
    );
}

#[test]
fn a_live_clone_keeps_its_entry() {
    let mut fonts = system();
    let a = fonts.acquire(&spec(10.0)).expect("acquire");
    let keep = a.clone();
    drop(a);
    drop(fonts.acquire(&spec(11.0)).expect("acquire"));
    drop(fonts.acquire(&spec(12.0)).expect("acquire"));
    let dropped = fonts.take_dropped();
    assert_eq!(dropped.len(), 1, "one of the two idle entries goes");
    assert!(!dropped.contains(&keep.id()));
}

#[test]
fn invalid_sizes_are_errors() {
    let mut fonts = system();
    for size_px in [f64::NAN, 0.0, -3.0, f64::INFINITY] {
        let bad = FontSpec {
            size_px,
            ..spec(11.0)
        };
        assert!(
            matches!(fonts.acquire(&bad), Err(FontError::Size(_))),
            "{size_px}"
        );
    }
}

#[test]
fn a_new_entry_starts_with_empty_start_size_atlases() {
    let mut fonts = system();
    let grid = fonts.acquire(&spec(11.0)).expect("acquire");
    let side = ATLAS_START_SIDE as usize;
    for (format, bpp) in [(AtlasFormat::R8, 1), (AtlasFormat::Rgba8, 4)] {
        let view = fonts.atlas(&grid, format);
        assert_eq!(
            (view.side as usize, view.pixels.len()),
            (side, side * side * bpp)
        );
        assert!(view.dirty.is_empty());
        assert_eq!((view.epoch, view.modified), (0, 0));
        assert!(view.pixels.iter().all(|&p| p == 0));
    }
    assert_eq!(fonts.epoch(&grid), 0);
    let bytes = (side * side * 5) as u64;
    assert_eq!(fonts.atlas_memory(&grid), (bytes, bytes));
    assert_eq!(fonts.take_stats(), FontStats::default());
}

#[test]
fn a_handle_from_another_system_is_harmless() {
    let mut mine = system();
    let mut theirs = FontSystem::new();
    let foreign = theirs.acquire(&spec(11.0)).expect("acquire");
    mine.begin_frame();
    assert_eq!(mine.epoch(&foreign), 0);
    assert_eq!(mine.atlas(&foreign, AtlasFormat::R8).side, 0);
    assert_eq!(mine.atlas_memory(&foreign), (0, 0));
    mine.mark_synced(&foreign, AtlasFormat::R8);
}
