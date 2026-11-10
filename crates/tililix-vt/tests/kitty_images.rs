//! The Kitty image list through real libghostty-vt and real escape sequences.
#![deny(unsafe_code)]

mod common;

use common::{bands, transmit, Rig, CELL};
use std::sync::Arc;
use tililix_vt::{PlacementKind, PlacementLayer};

const RED: &str = "/wAA/w==";
const GREEN: &str = "AP8A/w==";

/// 1x1 red RGBA transmit-and-display with `keys`.
fn red(keys: &str) -> Vec<u8> {
    format!("\x1b_Ga=T,f=32,s=1,v=1,{keys},q=2;{RED}\x1b\\").into_bytes()
}

/// 1x1 green RGBA, transmitted only.
fn green_unplaced(id: u32) -> Vec<u8> {
    format!("\x1b_Ga=t,f=32,s=1,v=1,i={id},q=2;{GREEN}\x1b\\").into_bytes()
}

/// A placeholder cell: U+10EEEE, row diacritic, column diacritic.
fn placeholder(row: usize, col: usize) -> String {
    const DIACRITICS: [char; 3] = ['\u{305}', '\u{30D}', '\u{30E}'];
    format!("\u{10EEEE}{}{}", DIACRITICS[row], DIACRITICS[col])
}

#[test]
fn a_fixed_placement_is_listed_with_its_geometry() {
    let mut rig = Rig::new(10, 40);
    let mut bytes = b"\x1b[4;3H".to_vec();
    bytes.extend(red("c=4,r=2,i=7,p=5,C=1"));
    let kitty = rig.feed(&bytes);
    assert_eq!(kitty.entries.len(), 1, "{:?}", kitty.entries);
    let e = kitty.entries[0];
    assert_eq!(
        (e.kind, e.layer, e.z),
        (PlacementKind::Fixed, PlacementLayer::AboveText, 0)
    );
    assert_eq!((e.image_id, e.placement_id), (7, 5));
    assert_eq!((e.viewport_col, e.viewport_row), (2, 3));
    assert_eq!((e.grid_cols, e.grid_rows), (4, 2));
    assert_eq!((e.pixel_width, e.pixel_height), (40, 40));
    assert_eq!((e.cell_offset_x, e.cell_offset_y), (0, 0));
    assert_eq!(
        (e.source_x, e.source_y, e.source_width, e.source_height),
        (0, 0, 1, 1)
    );
    assert_ne!(e.generation, 0);
    assert_eq!(&kitty.images[&7].rgba[..], &[255, 0, 0, 255]);
}

#[test]
fn a_relative_chain_is_listed_at_its_resolved_cells() {
    let mut rig = Rig::new(10, 40);
    let mut bytes = b"\x1b[3;3H".to_vec();
    bytes.extend(red("c=1,r=1,i=1,p=1,C=1"));
    bytes.extend(green_unplaced(2));
    bytes.extend_from_slice(b"\x1b_Ga=p,i=2,p=2,P=1,Q=1,H=2,V=0,c=1,r=1,C=1,q=2\x1b\\");
    bytes.extend(green_unplaced(3));
    bytes.extend_from_slice(b"\x1b_Ga=p,i=3,p=3,P=2,Q=2,H=2,V=1,c=1,r=1,C=1,q=2\x1b\\");
    let kitty = rig.feed(&bytes);
    let at = |id: u32| {
        let e = kitty
            .entries
            .iter()
            .find(|e| e.image_id == id)
            .unwrap_or_else(|| panic!("image {id} missing: {:?}", kitty.entries));
        (e.kind, e.viewport_col, e.viewport_row, e.placement_id)
    };
    assert_eq!(at(1), (PlacementKind::Fixed, 2, 2, 1));
    assert_eq!(at(2), (PlacementKind::Relative, 4, 2, 2));
    assert_eq!(at(3), (PlacementKind::Relative, 6, 3, 3));
    let order: Vec<u32> = kitty.entries.iter().map(|e| e.image_id).collect();
    assert_eq!(order, vec![1, 2, 3], "same layer and z: by image id");
}

#[test]
fn a_relative_placement_whose_fixed_parent_scrolled_out_is_still_listed() {
    let mut rig = Rig::new(5, 20);
    let mut bytes = b"\x1b[1;1H".to_vec();
    bytes.extend(red("c=1,r=1,i=1,p=1,C=1"));
    bytes.extend(green_unplaced(2));
    bytes.extend_from_slice(b"\x1b_Ga=p,i=2,p=2,P=1,Q=1,H=0,V=3,c=1,r=1,C=1,q=2\x1b\\");
    let kitty = rig.feed(&bytes);
    assert_eq!(kitty.entries.len(), 2);
    // Two lines of output scroll the parent (row 0) out; the child (row 3) is now row 1.
    let kitty = rig.feed(b"\x1b[5;1H\r\n\r\n");
    assert!(
        kitty.entries.iter().all(|e| e.image_id != 1),
        "the scrolled-out parent is not listed: {:?}",
        kitty.entries
    );
    let child = kitty
        .entries
        .iter()
        .find(|e| e.image_id == 2)
        .expect("child");
    assert_eq!(
        (child.kind, child.viewport_row),
        (PlacementKind::Relative, 1)
    );
}

#[test]
fn a_relative_placement_whose_virtual_parent_scrolled_out_is_not_listed() {
    let mut rig = Rig::new(5, 20);
    let mut bytes = transmit_virtual_red(3, 1);
    bytes.extend_from_slice(
        format!("\x1b[1;1H\x1b[38;5;3;58;5;1m{}\x1b[0m", placeholder(0, 0)).as_bytes(),
    );
    bytes.extend(green_unplaced(4));
    bytes.extend_from_slice(b"\x1b_Ga=p,i=4,p=2,P=3,Q=1,H=1,V=0,c=1,r=1,C=1,q=2\x1b\\");
    let kitty = rig.feed(&bytes);
    assert!(
        kitty.entries.iter().any(|e| e.image_id == 4),
        "drawn while the parent shows: {:?}",
        kitty.entries
    );
    let kitty = rig.feed(b"\x1b[5;1H\r\n\r\n\r\n");
    assert!(
        kitty
            .entries
            .iter()
            .all(|e| e.image_id != 3 && e.image_id != 4),
        "not drawn once the placeholder cells scrolled out: {:?}",
        kitty.entries
    );
}

/// A 1x1 red image with a virtual placement (`U=1`) of one cell.
fn transmit_virtual_red(id: u32, placement: u32) -> Vec<u8> {
    format!("\x1b_Ga=T,U=1,f=32,s=1,v=1,i={id},p={placement},c=1,r=1,q=2;{RED}\x1b\\").into_bytes()
}

/// A 10x60 image in red/green/blue bands over a 1x3-cell virtual placement, shown by three
/// placeholder rows at column 0 starting at screen row 1.
fn banded_virtual() -> Vec<u8> {
    let mut bytes = transmit("a=T,U=1,i=3,p=1,c=1,r=3,q=2", 10, 60, 4, &bands(10, 60));
    for row in 0..3 {
        bytes.extend_from_slice(
            format!(
                "\x1b[{};1H\x1b[38;5;3;58;5;1m{}\x1b[0m",
                row + 1,
                placeholder(row, 0)
            )
            .as_bytes(),
        );
    }
    bytes
}

#[test]
fn a_virtual_placement_is_one_entry_per_placeholder_row() {
    let mut rig = Rig::new(5, 20);
    let kitty = rig.feed(&banded_virtual());
    assert_eq!(kitty.entries.len(), 3, "{:?}", kitty.entries);
    for (row, e) in kitty.entries.iter().enumerate() {
        assert_eq!(
            (e.kind, e.layer, e.z),
            (PlacementKind::Virtual, PlacementLayer::BelowText, -1)
        );
        assert_eq!((e.image_id, e.placement_id), (3, 1));
        assert_eq!((e.viewport_col, e.viewport_row), (0, row as i32));
        assert_eq!((e.grid_cols, e.grid_rows), (1, 1));
        assert_eq!((e.pixel_width, e.pixel_height), (10, 20));
        assert_eq!(
            (e.source_x, e.source_y, e.source_width, e.source_height),
            (0, 20 * row as u32, 10, 20),
            "row {row} shows its own third of the image"
        );
    }
    assert_eq!(kitty.images.len(), 1);
    assert_eq!(kitty.images[&3].rgba.len(), 10 * 60 * 4);
}

#[test]
fn a_virtual_image_half_scrolled_out_lists_only_its_visible_rows() {
    let mut rig = Rig::new(5, 20);
    rig.feed(&banded_virtual());
    // Two lines scroll the first two image rows into the history.
    let kitty = rig.feed(b"\x1b[5;1H\r\n\r\n");
    assert_eq!(kitty.entries.len(), 1, "{:?}", kitty.entries);
    let e = kitty.entries[0];
    assert_eq!(e.viewport_row, 0);
    assert_eq!((e.source_y, e.source_height), (40, 20), "the last band");
}

#[test]
fn a_virtual_image_smaller_than_its_cells_is_centred() {
    let mut rig = Rig::new(5, 20);
    // A 1x1 image in a 4x1-cell placement (40x20 px): fitted, not stretched.
    let mut bytes = format!(
        "\x1b_Ga=T,U=1,f=32,s=1,v=1,i=3,p=1,c=4,r=1,q=2;{RED}\x1b\\\x1b[1;1H\x1b[38;5;3;58;5;1m"
    )
    .into_bytes();
    for col in 0..3 {
        bytes.extend_from_slice(placeholder(0, col).as_bytes());
    }
    bytes.extend_from_slice("\u{10EEEE}\u{305}\u{310}".as_bytes());
    let kitty = rig.feed(&bytes);
    assert_eq!(
        kitty.entries.len(),
        1,
        "one run of four cells: {:?}",
        kitty.entries
    );
    let e = kitty.entries[0];
    assert_eq!((e.grid_cols, e.grid_rows), (4, 1));
    assert!(e.cell_offset_x > 0, "centred horizontally: {e:?}");
    assert!(e.cell_offset_x + e.pixel_width <= 4 * CELL.0, "{e:?}");
    assert!(e.cell_offset_y + e.pixel_height <= CELL.1, "{e:?}");
}

#[test]
fn a_fixed_image_above_the_viewport_overlapping_row_zero_is_listed_whole() {
    let mut rig = Rig::new(3, 20);
    let mut bytes = b"\x1b[1;1H".to_vec();
    bytes.extend(red("c=2,r=2,i=1,C=1"));
    bytes.extend_from_slice(b"\x1b[3;1H\n");
    let kitty = rig.feed(&bytes);
    let e = kitty
        .entries
        .iter()
        .find(|e| e.image_id == 1)
        .expect("listed");
    assert_eq!(
        (e.viewport_row, e.grid_rows),
        (-1, 2),
        "full size, starting above: {e:?}"
    );
}

#[test]
fn an_image_still_arriving_is_not_listed_until_complete() {
    let mut rig = Rig::new(5, 20);
    let kitty = rig.feed(b"\x1b_Ga=T,f=32,s=1,v=1,i=9,m=1,q=2;/wAA\x1b\\");
    assert!(kitty.entries.is_empty() && kitty.images.is_empty());
    let kitty = rig.feed(b"\x1b_Gm=0;/w==\x1b\\");
    assert_eq!(kitty.entries.len(), 1, "{:?}", kitty.entries);
    assert_eq!(&kitty.images[&9].rgba[..], &[255, 0, 0, 255]);
}

#[test]
fn deleting_an_image_empties_the_frame() {
    let mut rig = Rig::new(5, 20);
    rig.feed(&red("c=1,r=1,i=1,C=1"));
    let kitty = rig.feed(b"\x1b_Ga=d,d=A,q=2\x1b\\");
    assert!(kitty.entries.is_empty() && kitty.images.is_empty());
}

#[test]
fn the_other_screen_has_its_own_images() {
    let mut rig = Rig::new(5, 20);
    rig.feed(&red("c=1,r=1,i=1,C=1"));
    let kitty = rig.feed(b"\x1b[?1049h");
    assert!(
        kitty.entries.is_empty(),
        "alternate screen: {:?}",
        kitty.entries
    );
    let kitty = rig.feed(b"\x1b[?1049l");
    assert_eq!(kitty.entries.len(), 1, "back on the primary screen");
}

#[test]
fn text_that_moves_nothing_keeps_the_frame_untouched() {
    let mut rig = Rig::new(5, 20);
    rig.feed(&red("c=1,r=1,i=7,C=1"));
    let first = Arc::clone(&rig.snap.kitty().images[&7]);
    let generation = rig.snap.generation();
    let kitty = rig.feed(b"\x1b[5;1Hmore text");
    assert!(
        Arc::ptr_eq(&first, &kitty.images[&7]),
        "pixels were copied again"
    );
    assert_ne!(
        rig.snap.generation(),
        generation,
        "the text itself is a change"
    );
}

#[test]
fn an_unchanged_refresh_does_not_move_the_snapshot_generation() {
    let mut rig = Rig::new(5, 20);
    rig.feed(&red("c=1,r=1,i=7,C=1"));
    rig.refresh();
    let generation = rig.snap.generation();
    rig.refresh();
    assert_eq!(
        rig.snap.generation(),
        generation,
        "an image on screen is not a change by itself"
    );
}

#[test]
fn a_retransmitted_image_gets_a_new_generation_and_pixels() {
    let mut rig = Rig::new(5, 20);
    rig.feed(&red("c=1,r=1,i=7,C=1"));
    let before = rig.snap.kitty().entries[0].generation;
    let kitty = rig.feed(b"\x1b[1;1H\x1b_Ga=T,f=32,s=1,v=1,c=1,r=1,i=7,C=1,q=2;AAD//w==\x1b\\");
    assert_ne!(kitty.entries[0].generation, before);
    assert_eq!(&kitty.images[&7].rgba[..], &[0, 0, 255, 255]);
    assert_eq!(kitty.images[&7].fingerprint, kitty.entries[0].generation);
}

#[test]
fn an_rgb_image_switching_to_rgba_gets_a_new_generation() {
    let mut rig = Rig::new(5, 20);
    rig.feed(b"\x1b_Ga=T,f=24,s=1,v=1,c=1,r=1,i=8,C=1,q=2;AP8A\x1b\\");
    let before = Arc::clone(&rig.snap.kitty().images[&8]);
    assert_eq!(&before.rgba[..], &[0, 255, 0, 255]);
    // The first animation command converts the stored image to RGBA.
    let kitty = rig.feed(b"\x1b_Ga=f,f=32,i=8,s=1,v=1,z=40,q=2;AAD//w==\x1b\\");
    let after = &kitty.images[&8];
    assert_ne!(after.fingerprint, before.fingerprint);
    assert_eq!(
        &after.rgba[..],
        &[0, 255, 0, 255],
        "the shown frame is still the first"
    );
}

#[test]
fn more_than_1024_placements_keep_the_first_1024_in_draw_order() {
    let mut rig = Rig::new(2, 10);
    let mut bytes = b"\x1b_Ga=t,f=32,s=1,v=1,i=5,q=2;/wAA/w==\x1b\\\x1b[1;1H".to_vec();
    for n in 1..=1100 {
        bytes.extend_from_slice(format!("\x1b_Ga=p,i=5,p={n},c=1,r=1,C=1,q=2\x1b\\").as_bytes());
    }
    let kitty = rig.feed(&bytes);
    assert_eq!(kitty.entries.len(), tililix_vt::MAX_DRAWN_ENTRIES);
    assert_eq!(kitty.images.len(), 1);
}

#[test]
fn ten_thousand_placements_are_read_up_to_the_cap_and_drawn_up_to_the_limit() {
    let mut rig = Rig::new(2, 10);
    let mut bytes = b"\x1b_Ga=t,f=32,s=1,v=1,i=5,q=2;/wAA/w==\x1b\\\x1b[1;1H".to_vec();
    for n in 1..=10_000 {
        bytes.extend_from_slice(format!("\x1b_Ga=p,i=5,p={n},c=1,r=1,C=1,q=2\x1b\\").as_bytes());
    }
    let kitty = rig.feed(&bytes);
    assert_eq!(kitty.placements_read, tililix_vt::MAX_READ_ENTRIES);
    assert_eq!(kitty.entries.len(), tililix_vt::MAX_DRAWN_ENTRIES);
    let key = |e: &tililix_vt::ImageEntry| (e.layer, e.z, e.image_id);
    assert!(kitty.entries.windows(2).all(|w| key(&w[0]) <= key(&w[1])));
}

#[test]
fn without_a_cell_size_nothing_is_listed() {
    let mut rig = Rig::new(5, 20);
    rig.term.set_cell_size(0, 0);
    let kitty = rig.feed(&red("c=2,r=1,i=1,C=1"));
    assert!(kitty.entries.is_empty(), "{:?}", kitty.entries);
}

#[test]
fn a_key_from_another_render_state_counts_as_changed() {
    // Two terminals reach the same key (same screen, same generation) with different
    // content; one snapshot refreshed from both must show the second's image.
    let mut a = Rig::new(5, 20);
    let mut b = Rig::new(5, 20);
    a.feed(&red("c=1,r=1,i=1,C=1"));
    b.feed(&green_unplaced(1));
    b.term.feed(b"\x1b_Ga=p,i=1,c=1,r=1,C=1,q=2\x1b\\");
    let mut snap = a.snap.clone();
    let render_b = b.term.render_handle();
    let mut guard = render_b.lock();
    b.term.begin_snapshot(&mut guard, &mut snap);
    guard.finish_snapshot(&mut snap);
    drop(guard);
    assert_eq!(snap.kitty().entries.len(), 1);
    assert_eq!(
        &snap.kitty().images[&1].rgba[..],
        &[0, 255, 0, 255],
        "not the first terminal's frame"
    );
}

#[test]
fn releasing_the_snapshot_re_reads_the_list() {
    let mut rig = Rig::new(5, 20);
    rig.feed(&red("c=1,r=1,i=7,C=1"));
    let first = Arc::clone(&rig.snap.kitty().images[&7]);
    rig.snap.release_memory();
    assert!(rig.snap.kitty().entries.is_empty());
    let kitty = rig.refresh();
    assert_eq!(kitty.entries.len(), 1);
    assert!(
        !Arc::ptr_eq(&first, &kitty.images[&7]),
        "pixels are copied again after a release"
    );
}

#[test]
fn lowering_the_image_memory_evicts_and_zero_turns_images_off() {
    let mut rig = Rig::new(5, 20);
    let mut bytes = red("c=1,r=1,i=1,C=1");
    bytes.extend(red("c=1,r=1,i=2,C=1"));
    assert_eq!(rig.feed(&bytes).entries.len(), 2);
    // Each image is 4 bytes: a 4-byte limit keeps one.
    rig.term.set_kitty_image_storage_limit(4).expect("limit");
    assert_eq!(rig.refresh().images.len(), 1);
    rig.term.set_kitty_image_storage_limit(0).expect("limit");
    let kitty = rig.refresh();
    assert!(kitty.entries.is_empty() && kitty.images.is_empty());
    let kitty = rig.feed(&red("c=1,r=1,i=3,C=1"));
    assert!(kitty.entries.is_empty(), "transmissions are refused at 0");
    rig.term
        .set_kitty_image_storage_limit(1 << 20)
        .expect("limit");
    let kitty = rig.feed(&red("c=1,r=1,i=4,C=1"));
    assert_eq!(
        kitty.entries.len(),
        1,
        "accepted again; deleted images stay deleted"
    );
    assert_eq!(rig.term.kitty_image_storage_limit(), Some(1 << 20));
}
