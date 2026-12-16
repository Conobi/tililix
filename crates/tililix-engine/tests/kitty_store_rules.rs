//! The store's pure rules, exhaustively over their small domains, and the interim grid extent of a placement.

use tililix_engine::graphics::command::{Command, Control, Display, Payload};
use tililix_engine::graphics::placement::{Geometry, ImageId, PlacementKey, PlacementSlot};
use tililix_engine::graphics::store::rules::{
    depth_fits, height_after, last_true, range_bounds, rank_of, Rank,
};

fn display(keys: &str) -> Display {
    match Command::parse(keys.as_bytes(), Payload::None)
        .expect("parses")
        .control
    {
        Control::Display(d) => d,
        other => panic!("{other:?}"),
    }
}

#[test]
fn rank_puts_transient_then_unused_then_used_then_placed() {
    for placements in [0_u32, 1, 7] {
        for used in [false, true] {
            for transient in [false, true] {
                let r = rank_of(placements, used, transient);
                if placements > 0 {
                    assert_eq!(r, Rank::Placed);
                } else if used {
                    assert_eq!(r, Rank::UnplacedUsed);
                } else if transient {
                    assert_eq!(r, Rank::UnplacedTransient);
                } else {
                    assert_eq!(r, Rank::Unplaced);
                }
            }
        }
    }
    assert!(Rank::UnplacedTransient < Rank::Unplaced);
    assert!(Rank::Unplaced < Rank::UnplacedUsed);
    assert!(Rank::UnplacedUsed < Rank::Placed);
}

#[test]
fn depth_fits_matches_wide_arithmetic_for_every_small_triple() {
    for up in 0..=12_u8 {
        for height in 0..=12_u8 {
            for max in 0..=8_u8 {
                let want = u32::from(up) + 1 + u32::from(height) <= u32::from(max);
                assert_eq!(depth_fits(up, height, max), want, "{up} {height} {max}");
            }
        }
    }
}

#[test]
fn height_after_is_the_larger_bound_and_saturates() {
    for ancestor in 0..=10_u8 {
        for child in 0..=10_u8 {
            for distance in 0..=10_u8 {
                assert_eq!(
                    height_after(ancestor, child, distance),
                    ancestor.max(child + distance)
                );
            }
        }
    }
    assert_eq!(height_after(250, 250, 10), 255);
}

#[test]
fn range_bounds_is_some_exactly_when_an_id_lies_in_the_range() {
    for first in 0..=6_u32 {
        for last in 0..=6_u32 {
            let lo = first.max(1);
            match range_bounds(first, last) {
                Some((a, b)) => {
                    assert!(lo <= last);
                    assert_eq!((a.get(), b.get()), (lo, last));
                }
                None => assert!(lo > last, "{first}..={last}"),
            }
        }
    }
    assert!(range_bounds(5, 1).is_none());
    assert!(range_bounds(u32::MAX, u32::MAX).is_some());
    assert!(range_bounds(u32::MAX, 0).is_none());
}

#[test]
fn last_true_finds_the_boundary_of_a_monotone_predicate() {
    for rows in 0..=40_u16 {
        for k in 0..=45_u16 {
            let want = if k == 0 || rows == 0 {
                None
            } else {
                Some(k.min(rows) - 1)
            };
            assert_eq!(last_true(rows, |r| r < k), want, "rows {rows} k {k}");
        }
    }
}

#[test]
fn keys_sort_external_before_internal_and_bound_an_image() {
    let image = ImageId::new(7).expect("non zero");
    let (first, last) = (PlacementKey::first(image), PlacementKey::last(image));
    let ext = PlacementKey {
        image,
        slot: PlacementSlot::External(u32::MAX),
    };
    let int = PlacementKey {
        image,
        slot: PlacementSlot::Internal(0),
    };
    assert!(first <= ext && ext < int && int <= last);
    assert!(ImageId::new(0).is_none());
    assert!(PlacementKey::MIN <= first && last <= PlacementKey::MAX);
}

#[test]
fn offsets_clamp_inside_the_first_cell_when_the_cell_size_is_known() {
    let d = display("a=p,i=1,X=99,Y=99");
    let g = Geometry::from_display(&d, (10, 20));
    assert_eq!((g.x_offset, g.y_offset), (9, 19));
    let g = Geometry::from_display(&d, (0, 0));
    assert_eq!(
        (g.x_offset, g.y_offset),
        (99, 99),
        "unknown cell: clamped later"
    );
}

#[test]
fn extent_follows_the_display_rule() {
    let cell = (10, 20);
    let e = |keys: &str, w: u32, h: u32| {
        Geometry::from_display(&display(keys), cell).extent(w, h, cell)
    };
    assert_eq!(e("a=p,i=1", 100, 50), Some((10, 3)));
    assert_eq!(
        e("a=p,i=1,c=4", 100, 50),
        Some((4, 1)),
        "rows by the aspect ratio"
    );
    assert_eq!(
        e("a=p,i=1,r=2", 100, 50),
        Some((8, 2)),
        "columns by the aspect ratio"
    );
    assert_eq!(
        e("a=p,i=1,c=3,r=3", 100, 50),
        Some((3, 3)),
        "both set: stretched"
    );
    assert_eq!(
        e("a=p,i=1,x=10,w=30,h=20", 100, 50),
        Some((3, 1)),
        "source rect first"
    );
    assert_eq!(
        e("a=p,i=1,c=1,X=5", 100, 50),
        Some((1, 1)),
        "an offset is taken off the requested width"
    );
    assert_eq!(
        e("a=p,i=1,x=200", 100, 50),
        None,
        "a source rect past the image"
    );
    let none = Geometry::from_display(&display("a=p,i=1"), (0, 0)).extent(10, 10, (0, 0));
    assert_eq!(none, None, "no cell size lists nothing");
}

#[test]
fn extent_saturates_on_untrusted_dimensions() {
    let cell = (10, 10);
    let g = Geometry::from_display(&display("a=p,i=1,c=4294967295"), cell);
    // pixel sizes saturate at u32 as in libghostty
    assert_eq!(g.extent(1, 1, cell), Some((429_496_730, 429_496_730)));
    let g = Geometry::from_display(&display("a=p,i=1,r=4294967295,c=4294967295"), cell);
    assert_eq!(
        g.extent(u32::MAX, u32::MAX, cell),
        Some((u32::MAX, u32::MAX))
    );
}

#[test]
fn one_insertion_keeps_both_height_invariants_for_every_small_case() {
    for max in 1..=8_u8 {
        for k in 0..=8_u8 {
            for d in 1..=k + 1 {
                let depth = k + 1 - d;
                for truth in 0..=8_u8 {
                    for bound in truth..=10 {
                        for child_truth in 0..=8_u8 {
                            for child_bound in child_truth..=10 {
                                if depth + truth > max || !depth_fits(k, child_bound, max) {
                                    continue;
                                }
                                let new_bound = height_after(bound, child_bound, d);
                                let new_truth = truth.max(child_truth + d);
                                assert!(
                                    new_bound >= new_truth,
                                    "I1 {max} {k} {d} {bound} {child_bound}"
                                );
                                assert!(
                                    depth + new_truth <= max,
                                    "I2 {max} {k} {d} {truth} {child_truth}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
