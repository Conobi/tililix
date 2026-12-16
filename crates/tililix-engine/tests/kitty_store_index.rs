//! The index keeps its maps and sets in step, and walks chains and subtrees iteratively.

use std::collections::BTreeSet;

use tililix_engine::graphics::budget::WorkMeter;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::{
    Anchored, ChainFault, Geometry, ImageId, Placement, PlacementIndex, PlacementKey, PlacementSlot,
};
use tililix_engine::graphics::request::test_lease;
use tililix_engine::graphics::store::port::Anchor;

fn key(image: u32, id: u32) -> PlacementKey {
    PlacementKey {
        image: ImageId::new(image).expect("non zero"),
        slot: PlacementSlot::External(id),
    }
}

fn fixed(k: PlacementKey, created: u64, slot: u32) -> Placement {
    let anchor = Anchor::new(slot, 1);
    Placement::new(
        k,
        Anchored::Fixed { anchor },
        Geometry::default(),
        created,
        0,
        test_lease(256),
    )
}

fn rel(k: PlacementKey, parent: PlacementKey, created: u64) -> Placement {
    let anchored = Anchored::Relative {
        parent,
        dh: 0,
        dv: 0,
    };
    Placement::new(
        k,
        anchored,
        Geometry::default(),
        created,
        0,
        test_lease(256),
    )
}

fn chain(n: u32) -> PlacementIndex {
    let mut i = PlacementIndex::default();
    i.insert(fixed(key(1, 1), 1, 1));
    for id in 2..=n {
        i.insert(rel(key(1, id), key(1, id - 1), u64::from(id)));
    }
    i
}

#[test]
fn insert_and_remove_keep_every_index_in_step() {
    let mut i = PlacementIndex::default();
    i.insert(fixed(key(1, 1), 1, 1));
    i.insert(rel(key(1, 2), key(1, 1), 2));
    i.insert(rel(key(1, 3), key(1, 2), 3));
    assert_eq!(i.len(), 3);
    assert_eq!(
        i.children_of(key(1, 1)).collect::<Vec<_>>(),
        vec![key(1, 2)]
    );
    assert_eq!(i.roots(), BTreeSet::from([key(1, 1)]));
    assert_eq!(i.owner_of(Anchor::new(1, 1)), Some(key(1, 1)));
    assert_eq!(i.by_z_keys(0).len(), 3);
    assert_eq!(
        (i.created_len(), i.anchors_len(), i.children_len()),
        (1, 1, 2)
    );
    let gone = i.remove(key(1, 2)).expect("present");
    assert_eq!(gone.key, key(1, 2));
    assert!(i.children_of(key(1, 1)).next().is_none());
    assert!(i.roots().is_empty(), "no children left under the only root");
    assert!(
        i.has_children(key(1, 2)),
        "its own child link stays until that child goes"
    );
    i.remove(key(1, 1));
    assert_eq!((i.created_len(), i.anchors_len()), (0, 0));
    assert!(i.owner_of(Anchor::new(1, 1)).is_none());
}

#[test]
fn external_ids_sort_before_internal_ones_and_first_of_is_the_lowest() {
    let mut i = PlacementIndex::default();
    let image = ImageId::new(1).expect("non zero");
    i.insert(fixed(key(1, 7), 1, 1));
    i.insert(fixed(key(1, 3), 2, 2));
    let internal = PlacementKey {
        image,
        slot: PlacementSlot::Internal(1),
    };
    i.insert(fixed(internal, 3, 3));
    assert_eq!(i.first_of(image), Some(key(1, 3)));
    assert!(i.first_of(ImageId::new(2).expect("non zero")).is_none());
}

#[test]
fn fresh_internal_skips_taken_keys() {
    let mut i = PlacementIndex::default();
    let image = ImageId::new(1).expect("non zero");
    let taken = |n| PlacementKey {
        image,
        slot: PlacementSlot::Internal(n),
    };
    i.insert(fixed(taken(1), 1, 1));
    i.insert(fixed(taken(2), 2, 2));
    assert_eq!(i.fresh_internal(image), Some(PlacementSlot::Internal(3)));
    assert_eq!(i.fresh_internal(image), Some(PlacementSlot::Internal(4)));
}

#[test]
fn a_subtree_lists_each_node_once_parents_before_children() {
    let mut i = PlacementIndex::default();
    i.insert(fixed(key(1, 1), 1, 1));
    i.insert(rel(key(1, 2), key(1, 1), 2));
    i.insert(rel(key(1, 3), key(1, 1), 3));
    i.insert(rel(key(1, 4), key(1, 2), 4));
    let order = i.subtree(key(1, 1));
    assert_eq!(order.len(), 4);
    assert_eq!(order.iter().copied().collect::<BTreeSet<_>>().len(), 4);
    let at = |k| order.iter().position(|x| *x == k).expect("listed");
    assert!(at(key(1, 1)) < at(key(1, 2)) && at(key(1, 2)) < at(key(1, 4)));
    assert!(at(key(1, 1)) < at(key(1, 3)));
}

#[test]
fn up_chain_counts_links_and_reports_cycles_depth_and_gaps() {
    let i = chain(3);
    assert_eq!(i.up_chain(key(1, 3), key(1, 9)), Ok(2));
    assert_eq!(i.up_chain(key(1, 1), key(1, 9)), Ok(0));
    assert_eq!(
        i.up_chain(key(1, 3), key(1, 1)),
        Err(ChainFault::Cycle),
        "meets its own key"
    );
    let mut gap = chain(2);
    gap.insert(rel(key(1, 5), key(1, 99), 5));
    assert_eq!(gap.up_chain(key(1, 5), key(1, 8)), Err(ChainFault::Missing));
    assert_eq!(
        chain(10).up_chain(key(1, 10), key(1, 99)),
        Err(ChainFault::TooDeep)
    );
    assert_eq!(chain(9).up_chain(key(1, 9), key(1, 99)), Ok(8));
}

#[test]
fn bump_heights_raises_each_ancestor_by_its_distance() {
    let mut i = chain(3);
    i.bump_heights(key(1, 3), 0);
    let h = |n| i.get(key(1, n)).expect("present").height();
    assert_eq!((h(3), h(2), h(1)), (1, 2, 3));
}

#[test]
fn exact_height_walks_the_subtree_and_pays_per_node() {
    let i = chain(3);
    let limits = GraphicsLimits::tiny();
    let mut meter = WorkMeter::new(&limits);
    let before = meter.credit();
    assert_eq!(i.exact_height(key(1, 1), &mut meter), Some(2));
    assert_eq!(before - meter.credit(), 3 * 64);
    let mut short = WorkMeter::new(&limits.with_work_burst(100).with_work_cap(100));
    assert!(
        i.exact_height(key(1, 1), &mut short).is_none(),
        "3 nodes need 192 units"
    );
}

#[test]
fn replacing_a_root_keeps_its_children_linked() {
    let mut i = chain(3);
    let old = i.remove(key(1, 1)).expect("present");
    assert!(i.children_of(key(1, 1)).next().is_some());
    i.insert(fixed(key(1, 1), 9, 5));
    drop(old);
    assert_eq!(i.roots(), BTreeSet::from([key(1, 1)]));
    assert_eq!(i.children_of(key(1, 1)).count(), 1);
}

#[test]
fn the_port_speaks_storages_anchor_types() {
    let a: tililix_engine::storage::Anchor = Anchor::new(3, 1);
    let r: tililix_engine::storage::DropReason =
        tililix_engine::graphics::store::port::DropReason::Pruned;
    assert_eq!((a.slot(), a.generation()), (3, 1));
    assert_eq!(r, tililix_engine::storage::DropReason::Pruned);
}
