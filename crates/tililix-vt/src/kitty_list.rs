//! The Kitty image list of one frame: what to draw, in which order, whether it changed, and
//! how stored pixels become RGBA. Plain values only; locks and FFI live elsewhere.

use crate::snapshot::ScreenKey;

/// Entries one frame draws, all layers together. Bounds the draw calls (and pixel copies) a
/// program can force on every frame.
pub const MAX_DRAWN_ENTRIES: usize = 1024;

/// Placements read from libghostty per frame, before ordering keeps [`MAX_DRAWN_ENTRIES`].
/// Four times the drawn count leaves room for the ordering to pick across layers and z; with
/// more visible placements, the drawn entries are chosen among the first `MAX_READ_ENTRIES`
/// libghostty hands out, not among all of them. Bounds the FFI calls made under the terminal
/// lock on each changed frame.
pub const MAX_READ_ENTRIES: usize = 4096;

/// Where an image draws relative to cell backgrounds and text. Declared in paint order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlacementLayer {
    /// Below cell backgrounds (z below `i32::MIN / 2`).
    BelowBackground,
    /// Above backgrounds, below text (z in `i32::MIN / 2..0`; every virtual placement).
    BelowText,
    /// Above text (z of 0 or more).
    AboveText,
}

/// How the program positioned a placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlacementKind {
    /// One run of placeholder cells in a single row.
    Virtual,
    /// Positioned relative to a parent placement.
    Relative,
    /// At a cell; scrolls with the text.
    Fixed,
}

/// One drawable placement, copied from the render-state image list. Pixel values are device
/// px; `viewport_*` may be negative (placements start above or left of the grid and are
/// clipped when drawn); the source rectangle is already inside the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageEntry {
    pub image_id: u32,
    /// Changes whenever the image's pixels do (animation frames included).
    pub generation: u64,
    pub layer: PlacementLayer,
    pub z: i32,
    pub kind: PlacementKind,
    /// 0 when the program gave none.
    pub placement_id: u32,
    pub viewport_col: i32,
    pub viewport_row: i32,
    pub grid_cols: u32,
    pub grid_rows: u32,
    /// Offset inside the top-left cell; a centred virtual image may exceed one cell.
    pub cell_offset_x: u32,
    pub cell_offset_y: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
}

/// What decides whether the Kitty part of a snapshot changed. Equality only: libghostty
/// documents the generation as wrapping and possibly moving without a visible change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KittyKey {
    pub active_screen: ScreenKey,
    pub placements_generation: u64,
}

/// Whether the Kitty frame must be rebuilt: there is no previous key, or it differs.
pub fn kitty_changed(previous: Option<KittyKey>, current: KittyKey) -> bool {
    previous != Some(current)
}

/// Indices of `entries` in draw order (layer, then z, then image id; ties keep their input
/// order), at most [`MAX_DRAWN_ENTRIES`].
pub fn draw_order(entries: &[ImageEntry]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    // `sort_by_key` is stable: equal keys keep the input order.
    order.sort_by_key(|&i| (entries[i].layer, entries[i].z, entries[i].image_id));
    order.truncate(MAX_DRAWN_ENTRIES);
    order
}

/// Pixel layouts libghostty-vt stores (PNG is decoded before storage).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb,
    Rgba,
    GrayAlpha,
    Gray,
}

impl PixelFormat {
    /// Bytes one pixel takes in this layout.
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb => 3,
            Self::Rgba => 4,
            Self::GrayAlpha => 2,
            Self::Gray => 1,
        }
    }
}

/// RGBA8 copy of `data`, or `None` when a side is 0, `data` is not exactly
/// `width × height × bytes per pixel` long, or the copy cannot be allocated.
pub fn to_rgba(format: PixelFormat, width: u32, height: u32, data: &[u8]) -> Option<Box<[u8]>> {
    if width == 0 || height == 0 {
        return None;
    }
    let pixels = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?;
    if data.len() != pixels.checked_mul(format.bytes_per_pixel())? {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    // Images come from untrusted programs: refuse instead of aborting on a failed allocation.
    out.try_reserve_exact(pixels.checked_mul(4)?).ok()?;
    match format {
        PixelFormat::Rgba => out.extend_from_slice(data),
        PixelFormat::Rgb => {
            for p in data.as_chunks::<3>().0 {
                out.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
        PixelFormat::Gray => {
            for &g in data {
                out.extend_from_slice(&[g, g, g, 255]);
            }
        }
        PixelFormat::GrayAlpha => {
            for p in data.as_chunks::<2>().0 {
                out.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
            }
        }
    }
    Some(out.into_boxed_slice())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::HashSet;

    fn entry(id: u32, layer: PlacementLayer, z: i32) -> ImageEntry {
        ImageEntry {
            image_id: id,
            generation: 1,
            layer,
            z,
            kind: PlacementKind::Fixed,
            placement_id: 0,
            viewport_col: 0,
            viewport_row: 0,
            grid_cols: 1,
            grid_rows: 1,
            cell_offset_x: 0,
            cell_offset_y: 0,
            pixel_width: 1,
            pixel_height: 1,
            source_x: 0,
            source_y: 0,
            source_width: 1,
            source_height: 1,
        }
    }

    fn key(screen: ScreenKey, generation: u64) -> KittyKey {
        KittyKey {
            active_screen: screen,
            placements_generation: generation,
        }
    }

    #[test]
    fn the_first_key_is_always_a_change() {
        assert!(kitty_changed(None, key(ScreenKey::Primary, 0)));
    }

    #[test]
    fn an_equal_key_is_no_change() {
        let k = key(ScreenKey::Primary, 7);
        assert!(!kitty_changed(Some(k), k));
    }

    #[test]
    fn a_new_generation_or_screen_is_a_change() {
        let k = key(ScreenKey::Primary, 7);
        assert!(kitty_changed(Some(k), key(ScreenKey::Primary, 8)));
        assert!(kitty_changed(Some(k), key(ScreenKey::Alternate, 7)));
        // Equality only: a wrap back to a smaller value is a change too.
        assert!(kitty_changed(
            Some(key(ScreenKey::Primary, u64::MAX)),
            key(ScreenKey::Primary, 0)
        ));
    }

    #[test]
    fn draw_order_sorts_by_layer_then_z_then_image_id() {
        use PlacementLayer::*;
        let entries = [
            entry(5, AboveText, 0),
            entry(2, BelowText, -1),
            entry(9, BelowBackground, i32::MIN),
            entry(1, AboveText, 0),
            entry(3, AboveText, -4),
        ];
        assert_eq!(draw_order(&entries), vec![2, 1, 4, 3, 0]);
    }

    #[test]
    fn draw_order_keeps_input_order_for_equal_keys() {
        let mut a = entry(4, PlacementLayer::AboveText, 0);
        let mut b = a;
        a.placement_id = 2;
        b.placement_id = 1;
        assert_eq!(draw_order(&[a, b]), vec![0, 1]);
        assert_eq!(draw_order(&[b, a]), vec![0, 1]);
    }

    #[test]
    fn draw_order_keeps_the_first_1024_in_draw_order() {
        let entries: Vec<ImageEntry> = (0..1500u32)
            .map(|i| entry(1500 - i, PlacementLayer::AboveText, 0))
            .collect();
        let order = draw_order(&entries);
        assert_eq!(order.len(), MAX_DRAWN_ENTRIES);
        // Ids 1..=1024 are the lowest, so the kept ones are the last 1024 inputs, reversed.
        assert_eq!(entries[order[0]].image_id, 1);
        assert_eq!(entries[order[1023]].image_id, 1024);
    }

    #[test]
    fn draw_order_of_nothing_is_nothing() {
        assert!(draw_order(&[]).is_empty());
    }

    fn arb_entry() -> impl Strategy<Value = ImageEntry> {
        (0u32..8, 0usize..3, any::<i32>(), 0u32..4).prop_map(|(id, layer, z, placement)| {
            let layer = [
                PlacementLayer::BelowBackground,
                PlacementLayer::BelowText,
                PlacementLayer::AboveText,
            ][layer];
            let mut e = entry(id, layer, z);
            e.placement_id = placement;
            e
        })
    }

    fn sort_key(e: &ImageEntry) -> (PlacementLayer, i32, u32) {
        (e.layer, e.z, e.image_id)
    }

    proptest! {
        /// Total (every index at most once), stable and sorted.
        #[test]
        fn draw_order_is_a_sorted_stable_selection(
            entries in prop::collection::vec(arb_entry(), 0..40)
        ) {
            let order = draw_order(&entries);
            prop_assert_eq!(order.len(), entries.len().min(MAX_DRAWN_ENTRIES));
            let unique: HashSet<usize> = order.iter().copied().collect();
            prop_assert_eq!(unique.len(), order.len());
            prop_assert!(order.iter().all(|&i| i < entries.len()));
            for pair in order.windows(2) {
                let (a, b) = (sort_key(&entries[pair[0]]), sort_key(&entries[pair[1]]));
                prop_assert!(a <= b);
                if a == b {
                    prop_assert!(pair[0] < pair[1], "unstable");
                }
            }
        }

        /// What the cap drops comes after everything it keeps.
        #[test]
        fn draw_order_drops_only_the_last(
            entries in prop::collection::vec(arb_entry(), 1024..1300)
        ) {
            let order = draw_order(&entries);
            let kept: HashSet<usize> = order.iter().copied().collect();
            prop_assert_eq!(order.len(), MAX_DRAWN_ENTRIES);
            for j in (0..entries.len()).filter(|j| !kept.contains(j)) {
                for &i in &order {
                    prop_assert!((sort_key(&entries[i]), i) < (sort_key(&entries[j]), j));
                }
            }
        }
    }

    #[test]
    fn rgb_gains_an_opaque_alpha() {
        let out = to_rgba(PixelFormat::Rgb, 2, 1, &[1, 2, 3, 4, 5, 6]).expect("valid");
        assert_eq!(&out[..], &[1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn rgba_is_copied_as_is() {
        let out = to_rgba(PixelFormat::Rgba, 1, 2, &[1, 2, 3, 4, 5, 6, 7, 8]).expect("valid");
        assert_eq!(&out[..], &[1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn gray_widens_to_opaque_grey() {
        let out = to_rgba(PixelFormat::Gray, 2, 1, &[7, 9]).expect("valid");
        assert_eq!(&out[..], &[7, 7, 7, 255, 9, 9, 9, 255]);
    }

    #[test]
    fn gray_alpha_keeps_its_alpha() {
        let out = to_rgba(PixelFormat::GrayAlpha, 2, 1, &[7, 100, 9, 200]).expect("valid");
        assert_eq!(&out[..], &[7, 7, 7, 100, 9, 9, 9, 200]);
    }

    #[test]
    fn a_wrong_length_or_empty_side_gives_nothing() {
        assert!(to_rgba(PixelFormat::Rgb, 2, 1, &[0; 5]).is_none());
        assert!(to_rgba(PixelFormat::Rgb, 2, 1, &[0; 7]).is_none());
        assert!(to_rgba(PixelFormat::Rgba, 0, 1, &[]).is_none());
        assert!(to_rgba(PixelFormat::Rgba, 1, 0, &[]).is_none());
    }

    #[test]
    fn absurd_dimensions_neither_overflow_nor_allocate() {
        assert!(to_rgba(PixelFormat::Rgba, u32::MAX, u32::MAX, &[]).is_none());
        assert!(to_rgba(PixelFormat::Gray, u32::MAX, 1, &[0; 4]).is_none());
    }

    proptest! {
        #[test]
        fn conversion_is_rgba_of_the_right_length(
            format in prop::sample::select(vec![
                PixelFormat::Rgb, PixelFormat::Rgba, PixelFormat::GrayAlpha, PixelFormat::Gray,
            ]),
            w in 1u32..9,
            h in 1u32..9,
            seed in any::<u8>(),
        ) {
            let len = w as usize * h as usize * format.bytes_per_pixel();
            let data: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
            let out = to_rgba(format, w, h, &data).expect("exact length converts");
            prop_assert_eq!(out.len(), w as usize * h as usize * 4);
            match format {
                PixelFormat::Rgba => prop_assert_eq!(&out[..], &data[..]),
                PixelFormat::Rgb | PixelFormat::Gray => {
                    prop_assert!(out.chunks(4).all(|p| p[3] == 255));
                }
                PixelFormat::GrayAlpha => {}
            }
            if matches!(format, PixelFormat::Gray | PixelFormat::GrayAlpha) {
                prop_assert!(out.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2]));
            }
            // One byte too many or too few is refused.
            let mut longer = data.clone();
            longer.push(0);
            prop_assert!(to_rgba(format, w, h, &longer).is_none());
            prop_assert!(to_rgba(format, w, h, &data[..len - 1]).is_none());
        }
    }
}
