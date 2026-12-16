//! `a=d`: every selector, the free flag, and what a delete may not reach.

mod store_support;

use store_support::Env;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::store::port::ScreenPort;

/// Images 1..=3, one placement each (p=1) at rows 0..=2, column 0.
fn env() -> Env {
    let mut env = Env::new(GraphicsLimits::default());
    for n in 1..=3 {
        env.px(n, 10, 20); // one cell each at 10x20 px
        env.scr.set_cursor((n - 1) as u16, 0);
        env.p(&format!("i={n},p=1"));
    }
    env
}

fn ids(env: &Env) -> Vec<u32> {
    env.state
        .store()
        .ids()
        .into_iter()
        .map(|i| i.get())
        .collect()
}

#[test]
fn a_deletes_the_visible_placements_and_keeps_the_images() {
    let mut env = env();
    env.d("d=a,i=1");
    assert!(env.placements().is_empty());
    assert_eq!(ids(&env), vec![1, 2, 3]);
    assert_eq!(env.scr.tracked(), 0);
    env.check();
}

#[test]
fn upper_a_also_frees_the_images_that_lost_a_placement() {
    let mut env = env();
    env.d("d=A");
    assert_eq!(ids(&env), Vec::<u32>::new());
    env.check();
}

#[test]
fn a_does_not_reach_placements_in_the_history() {
    let mut env = env();
    env.scr.scroll_up(3);
    env.d("d=a");
    assert_eq!(env.placements().len(), 3, "off the live screen: kept");
}

#[test]
fn a_does_not_reach_virtual_placements() {
    let mut env = env();
    env.p("i=1,p=9,U=1");
    env.d("d=a");
    assert_eq!(env.placements(), vec![(1, 9)]);
}

#[test]
fn i_with_a_placement_id_deletes_that_one_and_without_all_of_the_image() {
    let mut env = env();
    env.scr.set_cursor(5, 0);
    env.p("i=1,p=2");
    env.d("d=i,i=1,p=2");
    assert_eq!(env.placements(), vec![(1, 1), (2, 1), (3, 1)]);
    env.d("d=i,i=1");
    assert_eq!(env.placements(), vec![(2, 1), (3, 1)]);
    assert_eq!(ids(&env), vec![1, 2, 3], "lowercase keeps the image");
}

#[test]
fn upper_i_frees_the_image_even_with_other_placements() {
    let mut env = env();
    env.d("d=I,i=2");
    assert_eq!(ids(&env), vec![1, 3]);
    assert_eq!(env.placements(), vec![(1, 1), (3, 1)]);
    env.check();
}

#[test]
fn n_and_upper_n_select_the_newest_image_with_that_number() {
    let mut env = Env::new(GraphicsLimits::default());
    env.apc("a=t,f=32,s=1,v=1,I=4,q=2;AAAAAA==");
    env.apc("a=t,f=32,s=1,v=1,I=4,q=2;AAAAAA==");
    env.p("I=4,p=1");
    env.d("d=N,I=4");
    assert!(env.placements().is_empty());
    assert_eq!(ids(&env), vec![2_147_483_647], "only the newest was freed");
}

#[test]
fn c_deletes_what_covers_the_cursor_cell() {
    let mut env = env();
    env.scr.set_cursor(1, 0);
    env.d("d=c");
    assert_eq!(env.placements(), vec![(1, 1), (3, 1)]);
}

#[test]
fn p_and_q_select_a_cell_one_based_and_q_filters_by_z() {
    let mut env = env();
    env.d("d=p,x=1,y=2");
    assert_eq!(env.placements(), vec![(1, 1), (3, 1)]);
    env.scr.set_cursor(1, 0); // `env()` left the cursor on row 2
    env.p("i=1,p=2,z=4"); // at the cursor (row 1), z=4
    env.d("d=q,x=1,y=2,z=5");
    assert_eq!(env.placements().len(), 3, "z differs: nothing");
    env.d("d=q,x=1,y=2,z=4");
    assert_eq!(env.placements(), vec![(1, 1), (3, 1)]);
}

#[test]
fn a_zero_coordinate_or_a_huge_one_selects_nothing() {
    let mut env = env();
    env.d("d=p,x=0,y=1");
    env.d("d=p,x=1,y=0");
    env.d("d=x,x=4294967295");
    env.d("d=y,y=4294967295");
    assert_eq!(env.placements().len(), 3);
    assert_eq!(
        env.state.store().mutations(),
        6,
        "three images and three placements, no more"
    );
}

#[test]
fn r_deletes_a_range_of_ids_and_a_reversed_range_nothing() {
    let mut env = env();
    env.d("d=r,x=5,y=1");
    assert_eq!(env.placements().len(), 3);
    env.d("d=r,x=2,y=3");
    assert_eq!(env.placements(), vec![(1, 1)]);
    env.d("d=R,x=1,y=1");
    assert_eq!(ids(&env), vec![2, 3]);
    env.check();
}

#[test]
fn r_with_a_zero_start_starts_at_one() {
    let mut env = env();
    env.d("d=r,x=0,y=1");
    assert_eq!(env.placements(), vec![(2, 1), (3, 1)]);
}

#[test]
fn x_y_and_z_select_a_column_a_row_and_a_layer() {
    let mut env = env();
    env.d("d=y,y=3");
    assert_eq!(env.placements(), vec![(1, 1), (2, 1)]);
    env.d("d=x,x=1");
    assert!(env.placements().is_empty());
    let mut env = env_with_z();
    env.d("d=z,z=7");
    assert_eq!(env.placements(), vec![(2, 1)]);
}

fn env_with_z() -> Env {
    let mut env = Env::new(GraphicsLimits::default());
    for (n, z) in [(1, 7), (2, 2)] {
        env.px(n, 10, 20);
        env.scr.set_cursor((n - 1) as u16, 0);
        env.p(&format!("i={n},p=1,z={z}"));
    }
    env
}

#[test]
fn a_delete_that_removes_nothing_does_not_advance_the_mutation_counter() {
    let mut env = env();
    let before = env.state.store().mutations();
    env.scr.set_cursor(10, 5); // no placement there
    env.d("d=i,i=99");
    env.d("d=c");
    env.d("d=p,x=40,y=1");
    assert_eq!(env.state.store().mutations(), before);
}

#[test]
fn a_cascade_removes_children_and_upper_case_keeps_images_that_still_have_placements() {
    let mut env = env();
    env.p("i=2,p=2,P=1,Q=1");
    env.d("d=I,i=1");
    assert_eq!(
        ids(&env),
        vec![2, 3],
        "image 1 freed; image 2 still has its own placement"
    );
    assert_eq!(env.placements(), vec![(2, 1), (3, 1)]);
    env.check();
}

#[test]
fn deleting_when_the_meter_cannot_pay_is_ebusy_and_changes_nothing() {
    // `validated()` forbids a zero per-byte cost; a small burst and cap make the drain below total.
    let limits = GraphicsLimits::default()
        .with_work_burst(1_000)
        .with_work_cap(1_000)
        .with_work_per_byte(1);
    let mut env = Env::new(limits);
    for n in 1..=3 {
        env.px(n, 10, 20);
        env.scr.set_cursor((n - 1) as u16, 0);
        env.p(&format!("i={n},p=1"));
    }
    let credit = env.state.transfers().credit();
    env.state.transfers_mut().meter_mut().spend(credit);
    let mutations = env.state.store().mutations();
    // `d=a` ignores `i`, but naming it makes the reply visible (no id, no reply).
    let reply = env.d("d=a,i=1");
    assert!(reply.contains("EBUSY"), "{reply}");
    assert_eq!(env.placements().len(), 3);
    assert_eq!(env.state.store().mutations(), mutations);
    env.check();
}

#[test]
fn a_flood_of_delete_all_is_throttled_by_the_meter_even_when_nothing_is_visible() {
    let limits = GraphicsLimits::default()
        .with_placements(200)
        .with_work_burst(60_000)
        .with_work_cap(60_000);
    let mut env = Env::new(limits);
    env.px(1, 1, 1);
    for p in 1..=200 {
        env.p(&format!("i=1,p={p}"));
    }
    env.scr.scroll_up(30);
    assert_eq!(env.state.store().placement_count(), 200);
    // Each `a=d,d=a` looks at the screen's anchors; the store's own count is what it pays for.
    let busy = (0..100)
        .filter(|_| env.d("d=a,i=1").contains("EBUSY"))
        .count();
    assert!(busy >= 80, "only {busy} of 100 refused");
}
