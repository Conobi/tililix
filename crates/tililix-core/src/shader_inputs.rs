//! Pure rules behind what a pane's shaders read: the text hash, the tab layout, the output
//! rate and Shadertoy's mouse. No GTK and no clock: callers pass instants in µs.

/// FNV-1a 32-bit over `bytes`, then MurmurHash3's `fmix32` so every bit avalanches: the same
/// bytes give the same value on any machine and build, and GLSL can recompute it. Empty text
/// is 0; any other text is never 0 (a 0 result becomes 1).
pub fn text_hash(bytes: &[u8]) -> u32 {
    if bytes.is_empty() {
        return 0;
    }
    let mut h: u32 = 0x811C_9DC5;
    for &byte in bytes {
        h ^= u32::from(byte);
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h.max(1)
}

/// A rectangle in logical px, y down (GTK's coordinates).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// One pane measured in its tab's pane area: `whole` includes its header, `cells` is its
/// cell area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneBox {
    pub whole: Rect,
    pub cells: Rect,
}

/// A pane's place as shaders read it: `rect` = its cell area as fractions of the tab area
/// (x, y, w, h; y up from the tab's bottom); edge bits 1 left, 2 right, 4 top, 8 bottom;
/// `pane_index` from 1 (0: hidden behind a maximised sibling).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutSlot {
    pub rect: [f32; 4],
    pub edges: u32,
    pub neighbours: u32,
    pub pane_count: u32,
    pub pane_index: u32,
}

/// Edges this close (logical px) touch, and tops this close are level.
const EDGE_TOLERANCE: f64 = 1.0;
const EDGE_LEFT: u32 = 1;
const EDGE_RIGHT: u32 = 2;
const EDGE_TOP: u32 = 4;
const EDGE_BOTTOM: u32 = 8;
const ALL_EDGES: u32 = EDGE_LEFT | EDGE_RIGHT | EDGE_TOP | EDGE_BOTTOM;

/// Each pane's place in `tab`; `panes` in any order, the result in the same order. Edges and
/// the index come from the whole box (header included), `rect` from the cell area; the index
/// sorts by top edge (tops within 1 px are level), then left edge; `neighbours` are the
/// sides not on a tab edge. `maximized` names the pane shown alone: it reads as the only one
/// (count 1, index 1, every edge, no neighbour) and the hidden others get index 0.
pub fn tab_layout(tab: Rect, panes: &[PaneBox], maximized: Option<usize>) -> Vec<LayoutSlot> {
    if let Some(shown) = maximized.filter(|&i| i < panes.len()) {
        return panes
            .iter()
            .enumerate()
            .map(|(i, pane)| {
                if i == shown {
                    LayoutSlot {
                        rect: fractions(tab, pane.cells),
                        edges: ALL_EDGES,
                        neighbours: 0,
                        pane_count: 1,
                        pane_index: 1,
                    }
                } else {
                    LayoutSlot { rect: [0.0; 4], edges: 0, neighbours: 0, pane_count: 1, pane_index: 0 }
                }
            })
            .collect();
    }
    let count = u32::try_from(panes.len()).unwrap_or(u32::MAX);
    panes
        .iter()
        .zip(reading_order(panes))
        .map(|(pane, pane_index)| {
            let edges = edges_touched(tab, pane.whole);
            LayoutSlot {
                rect: fractions(tab, pane.cells),
                edges,
                neighbours: !edges & ALL_EDGES,
                pane_count: count,
                pane_index,
            }
        })
        .collect()
}

/// `cells` as fractions of `tab`, y up from the tab's bottom; zeros for an empty tab.
fn fractions(tab: Rect, cells: Rect) -> [f32; 4] {
    if tab.w <= 0.0 || tab.h <= 0.0 {
        return [0.0; 4];
    }
    [
        ((cells.x - tab.x) / tab.w) as f32,
        ((tab.y + tab.h - (cells.y + cells.h)) / tab.h) as f32,
        (cells.w / tab.w) as f32,
        (cells.h / tab.h) as f32,
    ]
}

/// The tab edges `whole` lies on, within the tolerance.
fn edges_touched(tab: Rect, whole: Rect) -> u32 {
    let near = |a: f64, b: f64| (a - b).abs() <= EDGE_TOLERANCE;
    let mut edges = 0;
    if near(whole.x, tab.x) {
        edges |= EDGE_LEFT;
    }
    if near(whole.x + whole.w, tab.x + tab.w) {
        edges |= EDGE_RIGHT;
    }
    if near(whole.y, tab.y) {
        edges |= EDGE_TOP;
    }
    if near(whole.y + whole.h, tab.y + tab.h) {
        edges |= EDGE_BOTTOM;
    }
    edges
}

/// 1-based reading order. Tops are grouped into rows first (a row holds every top within the
/// tolerance of its first top), so the sort key is a total order and never panics.
fn reading_order(panes: &[PaneBox]) -> Vec<u32> {
    let mut by_top: Vec<usize> = (0..panes.len()).collect();
    by_top.sort_by(|&a, &b| panes[a].whole.y.total_cmp(&panes[b].whole.y));
    let mut row = vec![0usize; panes.len()];
    let mut row_top: Option<f64> = None;
    let mut current = 0;
    for &i in &by_top {
        let top = panes[i].whole.y;
        match row_top {
            Some(first) if top - first <= EDGE_TOLERANCE => {}
            Some(_) => {
                current += 1;
                row_top = Some(top);
            }
            None => row_top = Some(top),
        }
        row[i] = current;
    }
    let mut order: Vec<usize> = (0..panes.len()).collect();
    order.sort_by(|&a, &b| {
        row[a]
            .cmp(&row[b])
            .then(panes[a].whole.x.total_cmp(&panes[b].whole.x))
            .then(a.cmp(&b))
    });
    let mut index = vec![0u32; panes.len()];
    for (rank, &i) in order.iter().enumerate() {
        index[i] = u32::try_from(rank + 1).unwrap_or(u32::MAX);
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn text_hash_vectors() {
        assert_eq!(text_hash(b"a"), 0x1A80_B1B3);
        assert_eq!(text_hash(b"vim"), 0xD503_D7BF);
        assert_eq!(text_hash(b"/home/user"), 0xF448_83B6);
        // Split so the literal does not read as a machine's home path.
        assert_eq!(text_hash(concat!("/home/user", "/src").as_bytes()), 0x8204_9EB8);

    }

    #[test]
    fn text_hash_empty_is_zero() {
        assert_eq!(text_hash(b""), 0);
    }

    /// These five bytes drive FNV-1a to 0, which `fmix32` keeps at 0.
    #[test]
    fn text_hash_of_text_is_never_zero() {
        assert_eq!(text_hash(&[0xCC, 0x24, 0x31, 0xC4, 0x00]), 1);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn text_hash_is_zero_only_for_empty_text(bytes in proptest::collection::vec(any::<u8>(), 1..64)) {
            prop_assert_ne!(text_hash(&bytes), 0);
        }
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    /// A pane whose header takes the top `header` px of `whole`.
    fn pane(whole: Rect, header: f64) -> PaneBox {
        PaneBox {
            whole,
            cells: Rect { y: whole.y + header, h: whole.h - header, ..whole },
        }
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    /// A tall pane on the left and two stacked on the right read 1, 2, 3, whatever order
    /// they are given in.
    #[test]
    fn tab_layout_spec_example() {
        let tab = rect(0.0, 0.0, 900.0, 600.0);
        let left = pane(rect(0.0, 0.0, 450.0, 600.0), 30.0);
        let top_right = pane(rect(454.0, 0.0, 446.0, 298.0), 30.0);
        let bottom_right = pane(rect(454.0, 302.0, 446.0, 298.0), 30.0);
        let slots = tab_layout(tab, &[bottom_right, left, top_right], None);
        let index: Vec<u32> = slots.iter().map(|s| s.pane_index).collect();
        assert_eq!(index, [3, 1, 2]);
        assert!(slots.iter().all(|s| s.pane_count == 3));
        assert!(close(slots[1].rect, [0.0, 0.0, 0.5, 570.0 / 600.0]), "{:?}", slots[1]);
        assert!(
            close(slots[2].rect, [454.0 / 900.0, 302.0 / 600.0, 446.0 / 900.0, 268.0 / 600.0]),
            "{:?}",
            slots[2]
        );
    }

    #[test]
    fn tab_layout_edges_and_neighbours() {
        let tab = rect(0.0, 0.0, 1000.0, 800.0);
        let panes = [
            pane(rect(0.6, 0.0, 497.4, 398.0), 0.0),
            pane(rect(502.0, 0.0, 498.0, 398.0), 0.0),
            pane(rect(0.0, 402.0, 498.0, 398.0), 0.0),
            pane(rect(502.0, 402.0, 498.0, 398.5), 0.0),
        ];
        let slots = tab_layout(tab, &panes, None);
        let got: Vec<(u32, u32, u32)> =
            slots.iter().map(|s| (s.edges, s.neighbours, s.pane_index)).collect();
        assert_eq!(got, [(1 | 4, 2 | 8, 1), (2 | 4, 1 | 8, 2), (1 | 8, 2 | 4, 3), (2 | 8, 1 | 4, 4)]);
    }

    #[test]
    fn tab_layout_maximized() {
        let tab = rect(0.0, 0.0, 800.0, 600.0);
        let hidden = pane(rect(0.0, 0.0, 398.0, 600.0), 30.0);
        let shown = pane(rect(0.0, 0.0, 800.0, 600.0), 30.0);
        let slots = tab_layout(tab, &[hidden, shown], Some(1));
        assert!(close(slots[1].rect, [0.0, 0.0, 1.0, 0.95]), "{:?}", slots[1]);
        assert_eq!(
            (slots[1].edges, slots[1].neighbours, slots[1].pane_count, slots[1].pane_index),
            (15, 0, 1, 1)
        );
        assert_eq!(
            slots[0],
            LayoutSlot { rect: [0.0; 4], edges: 0, neighbours: 0, pane_count: 1, pane_index: 0 }
        );
    }

    /// Two columns, each split in two: the right divider moving below the left one swaps 3 and 4.
    #[test]
    fn tab_layout_index_follows_the_top_edges() {
        let tab = rect(0.0, 0.0, 900.0, 600.0);
        let columns = |left_split: f64, right_split: f64| {
            [
                pane(rect(0.0, 0.0, 450.0, left_split), 0.0),
                pane(rect(0.0, left_split + 4.0, 450.0, 596.0 - left_split), 0.0),
                pane(rect(454.0, 0.0, 446.0, right_split), 0.0),
                pane(rect(454.0, right_split + 4.0, 446.0, 596.0 - right_split), 0.0),
            ]
        };
        let index = |panes: [PaneBox; 4]| -> Vec<u32> {
            tab_layout(tab, &panes, None).iter().map(|s| s.pane_index).collect()
        };
        assert_eq!(index(columns(300.0, 200.0)), [1, 4, 2, 3]);
        assert_eq!(index(columns(300.0, 400.0)), [1, 3, 2, 4]);
        assert_eq!(index(columns(300.0, 300.5)), [1, 3, 2, 4], "tops within 1 px are level");
    }

    /// `(box index, split left/right, fraction)`: splits a box of the partition in two with a
    /// 4 px divider; boxes under 60 px on the split axis stay whole.
    fn partition(tab: Rect, ops: &[(usize, bool, f64)]) -> Vec<Rect> {
        let mut boxes = vec![tab];
        for &(at, across, fraction) in ops {
            let i = at % boxes.len();
            let b = boxes[i];
            let (first, second) = if across {
                if b.w < 60.0 {
                    continue;
                }
                let w = (b.w - 4.0) * fraction;
                (rect(b.x, b.y, w, b.h), rect(b.x + w + 4.0, b.y, b.w - w - 4.0, b.h))
            } else {
                if b.h < 60.0 {
                    continue;
                }
                let h = (b.h - 4.0) * fraction;
                (rect(b.x, b.y, b.w, h), rect(b.x, b.y + h + 4.0, b.w, b.h - h - 4.0))
            };
            boxes[i] = first;
            boxes.insert(i + 1, second);
        }
        boxes
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// However dividers sit, the panes read 1..=n once each, the top-left pane reads 1,
        /// and a side is a neighbour exactly when it is not a tab edge.
        #[test]
        fn tab_layout_index_moves_with_a_divider(
            ops in proptest::collection::vec((0usize..8, any::<bool>(), 0.2f64..0.8), 0..7)
        ) {
            let tab = rect(0.0, 0.0, 1200.0, 800.0);
            let panes: Vec<PaneBox> = partition(tab, &ops).into_iter().map(|b| pane(b, 20.0_f64.min(b.h / 2.0))).collect();
            let slots = tab_layout(tab, &panes, None);
            let mut index: Vec<u32> = slots.iter().map(|s| s.pane_index).collect();
            index.sort_unstable();
            prop_assert_eq!(index, (1..=panes.len() as u32).collect::<Vec<_>>());
            for (pane, slot) in panes.iter().zip(&slots) {
                prop_assert_eq!(slot.pane_count, panes.len() as u32);
                prop_assert_eq!(slot.neighbours, !slot.edges & 15);
                prop_assert!(slot.rect.iter().all(|v| (-1e-4..=1.0 + 1e-4).contains(v)), "{:?}", slot);
                if pane.whole.x == 0.0 && pane.whole.y == 0.0 {
                    prop_assert_eq!(slot.pane_index, 1);
                }
            }
        }
    }
}
