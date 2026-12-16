mod display_support;

use display_support::DEnv;
use tililix_engine::graphics::display::cursor::cursor_plan;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::storage::{Region, Size};

fn env() -> DEnv<FakeScreen> {
    DEnv::new(FakeScreen::new(24, 80, (10, 20)))
}

#[test]
fn the_cursor_ends_below_an_image_taller_than_the_screen() {
    let mut e = env();
    e.px(1, 20, 1_000); // 2 x 50 cells
    let base = e.scr.cursor_pos().line.get();
    e.p("i=1,q=2");
    assert_eq!(e.scr.index_calls, 49);
    assert_eq!(e.scr.cursor(), (23, 2), "the last row, right of the image");
    assert_eq!(
        e.scr.cursor_pos().line.get() - base,
        23 + 26,
        "the screen scrolled 26 rows"
    );
    e.check();
}

#[test]
fn a_huge_row_count_scrolls_no_more_than_the_tallest_image() {
    let mut e = env();
    e.px(1, 10, 10);
    let base = e.scr.cursor_pos().line.get();
    e.p("i=1,c=1,r=4294967295,q=2");
    assert_eq!(
        e.scr.index_calls, 524,
        "23 rows to the bottom plus 501 of scrolling"
    );
    assert_eq!(e.scr.cursor(), (23, 1));
    assert!(
        e.scr.cursor_pos().line.get() - base - 23 <= 501,
        "scrollback is bounded"
    );
}

// Catches: dropping the wrap term of the cursor plan.
#[test]
fn the_wrap_term_adds_one_index_call() {
    let mut e = env();
    e.px(1, 100, 40); // 10 x 2 cells
    e.scr.set_cursor(0, 75);
    e.p("i=1,q=2");
    assert_eq!(e.scr.index_calls, 2, "one row down plus one for the wrap");
    assert_eq!(e.scr.cursor(), (2, 0), "the wrap moves to column 0");
    let mut e = env();
    e.px(1, 100, 40);
    e.p("i=1,q=2");
    assert_eq!(e.scr.index_calls, 1);
    assert_eq!(e.scr.cursor(), (1, 10));
}

#[test]
fn relative_virtual_and_keep_cursor_placements_never_move_the_cursor() {
    let mut e = env();
    e.px(1, 100, 40);
    e.p("i=1,p=1,C=1,q=2");
    e.p("i=1,p=2,P=1,Q=1,q=2");
    e.p("i=1,p=3,U=1,c=2,r=2,q=2");
    assert_eq!(e.scr.cursor(), (0, 0));
    assert_eq!(e.scr.index_calls, 0);
    assert_eq!(e.state.store().placement_count(), 3);
}

#[test]
fn a_short_meter_replies_busy_and_places_nothing() {
    let limits = GraphicsLimits::default()
        .with_work_burst(500)
        .with_work_cap(500)
        .with_work_per_byte(1);
    let mut e = DEnv::with_limits(FakeScreen::new(24, 80, (10, 20)), limits);
    e.px(1, 10, 10);
    let before = e.state.store().mutations();
    let reply = e.p("i=1,c=1,r=100");
    assert!(reply.contains("EBUSY"), "{reply}");
    assert_eq!(e.state.store().placement_count(), 0);
    assert_eq!(e.state.store().mutations(), before);
    assert_eq!(e.scr.index_calls, 0);
}

#[test]
fn cursor_plan_numbers_for_the_documented_cases() {
    let size = Size { rows: 24, cols: 80 };
    let full = Region::full(size);
    let plan = cursor_plan(size, (10, 20), full, (0, 0), (1, u32::MAX));
    assert_eq!(
        (plan.index_calls, plan.wraps, plan.target_col),
        (524, false, 1)
    );
    let plan = cursor_plan(size, (0, 0), full, (0, 0), (1, u32::MAX));
    assert_eq!(
        plan.index_calls,
        23 + 24,
        "an unknown cell height bounds the scroll by the screen"
    );
    let inside = Region {
        top: 5,
        bottom: 15,
        left: 0,
        right: 79,
    };
    assert_eq!(
        cursor_plan(size, (10, 20), inside, (10, 0), (1, 4)).index_calls,
        3
    );
    let outside = cursor_plan(size, (10, 20), inside, (20, 0), (1, u32::MAX));
    assert_eq!(
        outside.index_calls, 501,
        "outside the region nothing counts as rows before the scroll"
    );
}

proptest::proptest! {
    #[test]
    fn index_calls_stay_within_the_bound_for_every_input(
        rows in 1_u16..200, cols in 1_u16..300, cell_h in 0_u32..100,
        top in 0_u16..200, span in 0_u16..200, left in 0_u16..300, width in 0_u16..300,
        cur_r in 0_u16..200, cur_c in 0_u16..300, gc in 0_u32..=u32::MAX, gr in 0_u32..=u32::MAX,
    ) {
        let size = Size { rows, cols };
        let top = top % rows;
        let bottom = top + span % (rows - top);
        let left = left % cols;
        let right = left + width % (cols - left);
        let region = Region { top, bottom, left, right };
        let plan = cursor_plan(size, (10, cell_h), region, (cur_r % rows, cur_c % cols), (gc, gr));
        let max_scroll = if cell_h == 0 { u64::from(rows) } else { u64::from(rows).max(10_000_u64.div_ceil(u64::from(cell_h))) + 1 };
        proptest::prop_assert!(u64::from(plan.index_calls) <= u64::from(rows) + max_scroll);
        proptest::prop_assert!(plan.target_col < cols || plan.wraps);
    }
}
