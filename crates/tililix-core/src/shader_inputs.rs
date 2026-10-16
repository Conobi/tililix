//! Pure rules behind what a pane's shaders read: the text hash, the directory route, the tab
//! layout, the output rate and Shadertoy's mouse. No GTK and no clock: callers pass instants
//! in µs.

use std::collections::VecDeque;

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

/// Which tree a directory route starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum World {
    Root,
    Home,
}

/// Names hashed one by one in a [`Route`]; deeper components fold into its `tail`.
pub const ROUTE_NAMES: usize = 8;

/// A directory as a walk down from its world's root: `depth` components below it, the
/// `text_hash` of the first [`ROUTE_NAMES`] (0 past `depth`), and `tail`, the `text_hash` of
/// the rest joined by `/` (0 when there is none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub world: World,
    pub depth: u32,
    pub names: [u32; ROUTE_NAMES],
    pub tail: u32,
}

/// The route to the absolute `path` (OSC 7 bytes, any encoding). It is in the `home` world
/// when its components start with all of `home`'s, so `/home/al` never matches
/// `/home/alice2`; empty components and `.` are dropped from both first. `..` is kept as a
/// literal name: OSC 7 paths are canonical in practice, and resolving it would need the
/// filesystem. A `home` that is relative, `/` or empty gives no home world.
pub fn directory_route(path: &[u8], home: Option<&[u8]>) -> Route {
    let below_root = components(path);
    let home = home
        .filter(|home| home.first() == Some(&b'/'))
        .map(components)
        .filter(|home| !home.is_empty());
    let (world, below) = match home {
        Some(home) if below_root.starts_with(&home) => (World::Home, &below_root[home.len()..]),
        _ => (World::Root, &below_root[..]),
    };
    let mut names = [0; ROUTE_NAMES];
    for (slot, name) in names.iter_mut().zip(below) {
        *slot = text_hash(name);
    }
    let tail = below
        .get(ROUTE_NAMES..)
        .map_or(0, |rest| text_hash(&rest.join(&b'/')));
    Route {
        world,
        depth: u32::try_from(below.len()).unwrap_or(u32::MAX),
        names,
        tail,
    }
}

/// `path`'s components without empty ones and `.`.
fn components(path: &[u8]) -> Vec<&[u8]> {
    path.split(|&b| b == b'/')
        .filter(|name| !name.is_empty() && *name != b".")
        .collect()
}

/// A rectangle in logical px, y down (GTK's coordinates).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A pane's place as shaders read it: `rect` = the whole pane, header strip included, as
/// fractions of the tab area (x, y, w, h; y up from the tab's bottom), which is what shaders
/// draw on; edge bits 1 left, 2 right, 4 top, 8 bottom;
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

/// Each pane's place in `tab`; `panes` (whole boxes, header included) in any order, the
/// result in the same order. The index sorts by top edge (tops within 1 px are level), then left edge; `neighbours` are the
/// sides not on a tab edge. `maximized` names the pane shown alone: it reads as the only one
/// (count 1, index 1, every edge, no neighbour) and the hidden others get index 0.
pub fn tab_layout(tab: Rect, panes: &[Rect], maximized: Option<usize>) -> Vec<LayoutSlot> {
    if let Some(shown) = maximized.filter(|&i| i < panes.len()) {
        return panes
            .iter()
            .enumerate()
            .map(|(i, pane)| {
                if i == shown {
                    LayoutSlot {
                        rect: fractions(tab, *pane),
                        edges: ALL_EDGES,
                        neighbours: 0,
                        pane_count: 1,
                        pane_index: 1,
                    }
                } else {
                    LayoutSlot {
                        rect: [0.0; 4],
                        edges: 0,
                        neighbours: 0,
                        pane_count: 1,
                        pane_index: 0,
                    }
                }
            })
            .collect();
    }
    let count = u32::try_from(panes.len()).unwrap_or(u32::MAX);
    panes
        .iter()
        .zip(reading_order(panes))
        .map(|(pane, pane_index)| {
            let edges = edges_touched(tab, *pane);
            LayoutSlot {
                rect: fractions(tab, *pane),
                edges,
                neighbours: !edges & ALL_EDGES,
                pane_count: count,
                pane_index,
            }
        })
        .collect()
}

/// `pane` as fractions of `tab`, y up from the tab's bottom; zeros for an empty tab.
fn fractions(tab: Rect, pane: Rect) -> [f32; 4] {
    if tab.w <= 0.0 || tab.h <= 0.0 {
        return [0.0; 4];
    }
    [
        ((pane.x - tab.x) / tab.w) as f32,
        ((tab.y + tab.h - (pane.y + pane.h)) / tab.h) as f32,
        (pane.w / tab.w) as f32,
        (pane.h / tab.h) as f32,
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
fn reading_order(panes: &[Rect]) -> Vec<u32> {
    let mut by_top: Vec<usize> = (0..panes.len()).collect();
    by_top.sort_by(|&a, &b| panes[a].y.total_cmp(&panes[b].y));
    let mut row = vec![0usize; panes.len()];
    let mut row_top: Option<f64> = None;
    let mut current = 0;
    for &i in &by_top {
        let top = panes[i].y;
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
            .then(panes[a].x.total_cmp(&panes[b].x))
            .then(a.cmp(&b))
    });
    let mut index = vec![0u32; panes.len()];
    for (rank, &i) in order.iter().enumerate() {
        index[i] = u32::try_from(rank + 1).unwrap_or(u32::MAX);
    }
    index
}

/// How busy a pane's program output is over the last second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputRate {
    /// No byte in the last second.
    Quiet,
    Normal,
    /// At least `FLOOD_BYTES` in the last second.
    Flooding,
}

/// The window `OutputMeter` looks back over, µs.
const OUTPUT_WINDOW_US: i64 = 1_000_000;
/// Bytes in one window that make output a flood.
const FLOOD_BYTES: u64 = 1024 * 1024;

/// Samples of a pane's running byte count, kept for one second.
#[derive(Debug, Default)]
pub struct OutputMeter {
    /// `(instant µs, bytes fed so far)`, oldest first; only counts that moved.
    samples: VecDeque<(i64, u64)>,
    /// The count at the newest dropped sample (0 before any): the window's base.
    before: u64,
}

impl OutputMeter {
    /// Records `bytes_fed` (the terminal's running count) seen at `now_us`, at each output
    /// wake; an unchanged count adds nothing. Drops samples a second old or more.
    pub fn sample(&mut self, now_us: i64, bytes_fed: u64) {
        let last = self.samples.back().map_or(self.before, |s| s.1);
        if bytes_fed > last {
            self.samples.push_back((now_us, bytes_fed));
        }
        while let Some(&(at, bytes)) = self.samples.front() {
            if now_us - at < OUTPUT_WINDOW_US {
                break;
            }
            self.before = bytes;
            self.samples.pop_front();
        }
    }

    /// The rate over the second before `now_us` (`now_us` ≥ the last sample's instant).
    pub fn rate(&self, now_us: i64) -> OutputRate {
        let latest = self.samples.back().map_or(self.before, |s| s.1);
        let base = self
            .samples
            .iter()
            .rev()
            .find(|s| now_us - s.0 >= OUTPUT_WINDOW_US)
            .map_or(self.before, |s| s.1);

        match latest.saturating_sub(base) {
            0 => OutputRate::Quiet,
            n if n >= FLOOD_BYTES => OutputRate::Flooding,
            _ => OutputRate::Normal,
        }
    }
}

/// One pane's mouse as Shadertoy's `iMouse` sees it, plus held buttons and the last click.
/// Positions are pane px (header strip included), y up from the pane's bottom.
#[derive(Debug, Default)]
pub struct MouseTrack {
    position: [f32; 2],
    left_press: [f32; 2],
    left_held: bool,
    /// The left press has not been seen by a frame yet.
    fresh: bool,
    buttons: u32,
    click: Option<([f32; 2], i64)>,
}

/// GDK button → shader bit: left 1, middle 2, right 4; others 0 (not counted).
fn button_bit(button: u32) -> u32 {
    match button {
        1 => 1,
        2 => 2,
        3 => 4,
        _ => 0,
    }
}

impl MouseTrack {
    /// A press of GDK `button` at `at`, `now_us`. Only presses inside the cell area reach it;
    /// buttons other than 1–3 are ignored. Any counted press is the last click; a left press
    /// also moves Shadertoy's position and press point.
    pub fn press(&mut self, button: u32, at: [f32; 2], now_us: i64) {
        let bit = button_bit(button);
        if bit == 0 {
            return;
        }
        self.buttons |= bit;
        self.click = Some((at, now_us));
        if bit == 1 {
            self.position = at;
            self.left_press = at;
            self.left_held = true;
            self.fresh = true;
        }
    }

    /// The pointer is at `at` (may lie outside the pane). True while a counted button
    /// is held: the motion is a drag. Shadertoy's position follows a held left button only.
    pub fn motion(&mut self, at: [f32; 2]) -> bool {
        if self.left_held {
            self.position = at;
        }
        self.buttons != 0
    }

    /// GDK `button` went up. True when it ended a counted press; releasing a button never
    /// pressed here (a press on the header strip, an uncounted button) changes nothing.
    pub fn release(&mut self, button: u32) -> bool {
        let bit = button_bit(button);
        let held = self.buttons & bit != 0;
        self.buttons &= !bit;
        if bit == 1 {
            self.left_held = false;
        }
        held
    }

    /// The press sequence was cancelled (a grab broke, a popover took the pointer): every
    /// held button counts as released, so later motion is no drag. True when one was held.
    pub fn cancel(&mut self) -> bool {
        let held = self.buttons != 0;
        self.buttons = 0;
        self.left_held = false;
        held
    }

    /// Shadertoy `iMouse` for the frame being built (xy position, z press x positive while
    /// held, w press y positive only in this first frame after the press), the held buttons
    /// and the last click `(position, µs)`. Consumes the "just clicked" sign.
    #[expect(
        clippy::type_complexity,
        reason = "the shape callers destructure at once: iMouse, buttons, last click"
    )]
    pub fn take_frame(&mut self) -> ([f32; 4], u32, Option<([f32; 2], i64)>) {
        let z = if self.left_held {
            self.left_press[0]
        } else {
            -self.left_press[0]
        };
        let w = if self.fresh {
            self.left_press[1]
        } else {
            -self.left_press[1]
        };
        self.fresh = false;
        (
            [self.position[0], self.position[1], z, w],
            self.buttons,
            self.click,
        )
    }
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
        assert_eq!(
            text_hash(concat!("/home/user", "/src").as_bytes()),
            0x8204_9EB8
        );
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

    const HOME: Option<&[u8]> = Some(b"/srv/ann");

    /// Name slots holding the hashes of `expected`, zeros after.
    fn names(expected: &[&str]) -> [u32; ROUTE_NAMES] {
        let mut names = [0; ROUTE_NAMES];
        for (slot, name) in names.iter_mut().zip(expected) {
            *slot = text_hash(name.as_bytes());
        }
        names
    }

    fn route(world: World, below: &[&str], tail: u32) -> Route {
        Route {
            world,
            depth: below.len() as u32,
            names: names(below),
            tail,
        }
    }

    #[test]
    fn directory_route_root_is_depth_zero() {
        assert_eq!(directory_route(b"/", HOME), route(World::Root, &[], 0));
        assert_eq!(directory_route(b"//", HOME), route(World::Root, &[], 0));
    }

    #[test]
    fn directory_route_home_itself_is_home_at_depth_zero() {
        for path in [
            &b"/srv/ann"[..],
            b"/srv/ann/",
            b"//srv//ann//",
            b"/srv/./ann",
        ] {
            assert_eq!(
                directory_route(path, HOME),
                route(World::Home, &[], 0),
                "{:?}",
                String::from_utf8_lossy(path)
            );
        }
        for home in [&b"/srv/ann/"[..], b"//srv//ann", b"/srv/ann/."] {
            assert_eq!(
                directory_route(b"/srv/ann/src", Some(home)),
                route(World::Home, &["src"], 0),
                "HOME {:?}",
                String::from_utf8_lossy(home)
            );
        }
    }

    #[test]
    fn directory_route_home_ends_on_a_component_boundary() {
        assert_eq!(
            directory_route(b"/srv/anna", HOME),
            route(World::Root, &["srv", "anna"], 0)
        );
        assert_eq!(
            directory_route(b"/srv/ann2/x", HOME),
            route(World::Root, &["srv", "ann2", "x"], 0)
        );
        assert_eq!(
            directory_route(b"/srv", HOME),
            route(World::Root, &["srv"], 0),
            "a parent of HOME is not in it"
        );
        assert_eq!(
            directory_route(b"/srv/ann/src/tililix", HOME),
            route(World::Home, &["src", "tililix"], 0)
        );
    }

    #[test]
    fn directory_route_drops_empty_and_dot_but_keeps_dot_dot() {
        assert_eq!(
            directory_route(b"/usr//./lib/", HOME),
            route(World::Root, &["usr", "lib"], 0)
        );
        assert_eq!(
            directory_route(b"/srv/ann/..", HOME),
            route(World::Home, &[".."], 0),
            "`..` is a literal name"
        );
        assert_eq!(
            directory_route(b"/.../..", HOME),
            route(World::Root, &["...", ".."], 0)
        );
    }

    #[test]
    fn directory_route_without_a_usable_home_is_always_root() {
        let path: &[u8] = b"/srv/ann/src";
        let root = route(World::Root, &["srv", "ann", "src"], 0);
        let homes: [&[u8]; 5] = [b"", b"/", b"///", b"/.", b"srv/ann"];
        assert_eq!(directory_route(path, None), root, "HOME unset");
        for home in homes {
            assert_eq!(directory_route(path, Some(home)), root, "HOME {home:?}");
        }
    }

    #[test]
    fn directory_route_names_are_bytes() {
        let path: &[u8] = b"/srv/ann/caf\xe9/\xff\xfe";
        let route = directory_route(path, HOME);
        assert_eq!((route.world, route.depth), (World::Home, 2));
        assert_eq!(route.names[0], text_hash(b"caf\xe9"));
        assert_eq!(route.names[1], text_hash(b"\xff\xfe"));
        assert_eq!(
            directory_route(path, Some(b"/srv/ann/caf\xe9")).depth,
            1,
            "a non-UTF-8 HOME matches by bytes"
        );
    }

    #[test]
    fn directory_route_folds_the_ninth_component_on_into_the_tail() {
        let eight = ["a", "b", "c", "d", "e", "f", "g", "h"];
        assert_eq!(
            directory_route(b"/a/b/c/d/e/f/g/h", HOME),
            route(World::Root, &eight, 0),
            "exactly eight: no tail"
        );
        let nine = directory_route(b"/a/b/c/d/e/f/g/h/i", HOME);
        assert_eq!((nine.depth, nine.names), (9, names(&eight)));
        assert_eq!(nine.tail, text_hash(b"i"));
        let deep = directory_route(b"/srv/ann/a/b/c/d/e/f/g/h/i//j/./k/", HOME);
        assert_eq!((deep.world, deep.depth), (World::Home, 11));
        assert_eq!(deep.tail, text_hash(b"i/j/k"));
    }

    #[test]
    fn directory_route_tail_tells_deep_suffixes_apart() {
        let tail = |suffix: &str| {
            directory_route(format!("/a/b/c/d/e/f/g/h/{suffix}").as_bytes(), None).tail
        };
        let tails = ["i", "j", "i/j", "j/i", "ij", "i/j/k", "..", "i/.."].map(tail);
        for (k, a) in tails.iter().enumerate() {
            assert_ne!(*a, 0);
            for b in &tails[k + 1..] {
                assert_ne!(a, b, "{tails:?}");
            }
        }
    }

    #[test]
    fn directory_route_depth_counts_far_past_the_names() {
        let path = "/d".repeat(2000);
        let route = directory_route(path.as_bytes(), HOME);
        assert_eq!((route.world, route.depth), (World::Root, 2000));
        assert_eq!(route.tail, text_hash(vec!["d"; 1992].join("/").as_bytes()));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        /// Any path under HOME, however it is slashed, is Home at its depth below HOME, with
        /// names and tail matching the same path read from the root.
        #[test]
        fn directory_route_home_is_the_root_route_minus_home(
            below in proptest::collection::vec(
                proptest::collection::vec(any::<u8>().prop_filter("no slash", |b| *b != b'/'), 1..6),
                0..12,
            ),
            slashes in 1usize..3,
        ) {
            let sep = vec![b'/'; slashes];
            let mut path = b"/srv/ann".to_vec();
            for name in &below {
                path.extend_from_slice(&sep);
                path.extend_from_slice(name);
            }
            let home = directory_route(&path, HOME);
            let root = directory_route(&path, None);
            let kept: Vec<&Vec<u8>> = below.iter().filter(|n| n.as_slice() != b".").collect();
            prop_assert_eq!(home.world, World::Home);
            prop_assert_eq!(home.depth as usize, kept.len());
            prop_assert_eq!(root.depth, home.depth + 2);
            prop_assert_eq!(&home.names[..ROUTE_NAMES - 2], &root.names[2..]);
            prop_assert_eq!(home.tail == 0, kept.len() <= ROUTE_NAMES);
            for (slot, name) in home.names.iter().zip(&kept) {
                prop_assert_eq!(*slot, text_hash(name));
            }
        }
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    /// A tall pane on the left and two stacked on the right read 1, 2, 3, whatever order
    /// they are given in.
    #[test]
    fn tab_layout_spec_example() {
        let tab = rect(0.0, 0.0, 900.0, 600.0);
        let left = rect(0.0, 0.0, 450.0, 600.0);
        let top_right = rect(454.0, 0.0, 446.0, 298.0);
        let bottom_right = rect(454.0, 302.0, 446.0, 298.0);
        let slots = tab_layout(tab, &[bottom_right, left, top_right], None);
        let index: Vec<u32> = slots.iter().map(|s| s.pane_index).collect();
        assert_eq!(index, [3, 1, 2]);
        assert!(slots.iter().all(|s| s.pane_count == 3));
        assert!(close(slots[1].rect, [0.0, 0.0, 0.5, 1.0]), "{:?}", slots[1]);
        assert!(
            close(
                slots[2].rect,
                [454.0 / 900.0, 302.0 / 600.0, 446.0 / 900.0, 298.0 / 600.0]
            ),
            "{:?}",
            slots[2]
        );
    }

    #[test]
    fn tab_layout_edges_and_neighbours() {
        let tab = rect(0.0, 0.0, 1000.0, 800.0);
        let panes = [
            rect(0.6, 0.0, 497.4, 398.0),
            rect(502.0, 0.0, 498.0, 398.0),
            rect(0.0, 402.0, 498.0, 398.0),
            rect(502.0, 402.0, 498.0, 398.5),
        ];
        let slots = tab_layout(tab, &panes, None);
        let got: Vec<(u32, u32, u32)> = slots
            .iter()
            .map(|s| (s.edges, s.neighbours, s.pane_index))
            .collect();
        assert_eq!(
            got,
            [
                (1 | 4, 2 | 8, 1),
                (2 | 4, 1 | 8, 2),
                (1 | 8, 2 | 4, 3),
                (2 | 8, 1 | 4, 4)
            ]
        );
    }

    #[test]
    fn tab_layout_maximized() {
        let tab = rect(0.0, 0.0, 800.0, 600.0);
        let hidden = rect(0.0, 0.0, 398.0, 600.0);
        let shown = rect(0.0, 0.0, 800.0, 600.0);
        let slots = tab_layout(tab, &[hidden, shown], Some(1));
        assert!(close(slots[1].rect, [0.0, 0.0, 1.0, 1.0]), "{:?}", slots[1]);
        assert_eq!(
            (
                slots[1].edges,
                slots[1].neighbours,
                slots[1].pane_count,
                slots[1].pane_index
            ),
            (15, 0, 1, 1)
        );
        assert_eq!(
            slots[0],
            LayoutSlot {
                rect: [0.0; 4],
                edges: 0,
                neighbours: 0,
                pane_count: 1,
                pane_index: 0
            }
        );
    }

    /// Two columns, each split in two: the right divider moving below the left one swaps 3 and 4.
    #[test]
    fn tab_layout_index_follows_the_top_edges() {
        let tab = rect(0.0, 0.0, 900.0, 600.0);
        let columns = |left_split: f64, right_split: f64| {
            [
                rect(0.0, 0.0, 450.0, left_split),
                rect(0.0, left_split + 4.0, 450.0, 596.0 - left_split),
                rect(454.0, 0.0, 446.0, right_split),
                rect(454.0, right_split + 4.0, 446.0, 596.0 - right_split),
            ]
        };
        let index = |panes: [Rect; 4]| -> Vec<u32> {
            tab_layout(tab, &panes, None)
                .iter()
                .map(|s| s.pane_index)
                .collect()
        };
        assert_eq!(index(columns(300.0, 200.0)), [1, 4, 2, 3]);
        assert_eq!(index(columns(300.0, 400.0)), [1, 3, 2, 4]);
        assert_eq!(
            index(columns(300.0, 300.5)),
            [1, 3, 2, 4],
            "tops within 1 px are level"
        );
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
                (
                    rect(b.x, b.y, w, b.h),
                    rect(b.x + w + 4.0, b.y, b.w - w - 4.0, b.h),
                )
            } else {
                if b.h < 60.0 {
                    continue;
                }
                let h = (b.h - 4.0) * fraction;
                (
                    rect(b.x, b.y, b.w, h),
                    rect(b.x, b.y + h + 4.0, b.w, b.h - h - 4.0),
                )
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
            let panes: Vec<Rect> = partition(tab, &ops);
            let slots = tab_layout(tab, &panes, None);
            let mut index: Vec<u32> = slots.iter().map(|s| s.pane_index).collect();
            index.sort_unstable();
            prop_assert_eq!(index, (1..=panes.len() as u32).collect::<Vec<_>>());
            for (pane, slot) in panes.iter().zip(&slots) {
                prop_assert_eq!(slot.pane_count, panes.len() as u32);
                prop_assert_eq!(slot.neighbours, !slot.edges & 15);
                prop_assert!(slot.rect.iter().all(|v| (-1e-4..=1.0 + 1e-4).contains(v)), "{:?}", slot);
                if pane.x == 0.0 && pane.y == 0.0 {
                    prop_assert_eq!(slot.pane_index, 1);
                }
            }
        }
    }

    #[test]
    fn output_meter_starts_quiet() {
        assert_eq!(OutputMeter::default().rate(0), OutputRate::Quiet);
    }

    #[test]
    fn output_meter_counts_the_last_second() {
        let mut meter = OutputMeter::default();
        meter.sample(0, 100);
        assert_eq!(meter.rate(500_000), OutputRate::Normal);
        assert_eq!(meter.rate(999_999), OutputRate::Normal);
        assert_eq!(
            meter.rate(1_000_000),
            OutputRate::Quiet,
            "a sample exactly 1 s old is out"
        );
    }

    #[test]
    fn output_meter_floods_at_one_mib() {
        let mut meter = OutputMeter::default();
        meter.sample(100, 512 * 1024);
        meter.sample(200, 1024 * 1024);
        assert_eq!(meter.rate(300), OutputRate::Flooding);
        assert_eq!(
            meter.rate(1_000_150),
            OutputRate::Normal,
            "only the second half is recent"
        );
        assert_eq!(meter.rate(1_000_250), OutputRate::Quiet);
    }

    #[test]
    fn output_meter_keeps_only_the_last_second() {
        let mut meter = OutputMeter::default();
        meter.sample(0, 10);
        meter.sample(10, 10);
        assert_eq!(meter.samples.len(), 1, "an unchanged count adds no sample");
        meter.sample(2_000_000, 20);
        assert_eq!(meter.samples.len(), 1);
        assert_eq!(
            meter.rate(2_000_001),
            OutputRate::Normal,
            "10 bytes since the dropped sample"
        );
    }

    #[test]
    fn mouse_track_shadertoy_starts_at_zero() {
        assert_eq!(MouseTrack::default().take_frame(), ([0.0; 4], 0, None));
    }

    #[test]
    fn mouse_track_shadertoy_press_drag_release() {
        let mut mouse = MouseTrack::default();
        mouse.press(1, [10.0, 20.0], 5);
        assert_eq!(
            mouse.take_frame(),
            ([10.0, 20.0, 10.0, 20.0], 1, Some(([10.0, 20.0], 5)))
        );
        assert!(
            mouse.motion([30.0, 40.0]),
            "a held press makes motion a drag"
        );
        assert_eq!(mouse.take_frame().0, [30.0, 40.0, 10.0, -20.0]);
        mouse.release(1);
        assert_eq!(mouse.take_frame().0, [30.0, 40.0, -10.0, -20.0]);
        assert!(!mouse.motion([50.0, 60.0]), "no button: plain motion");
        assert_eq!(
            mouse.take_frame(),
            ([30.0, 40.0, -10.0, -20.0], 0, Some(([10.0, 20.0], 5)))
        );
    }

    #[test]
    fn mouse_track_shadertoy_click_sign_is_consumed_once() {
        let mut mouse = MouseTrack::default();
        mouse.press(1, [10.0, 20.0], 5);
        mouse.release(1);
        assert_eq!(
            mouse.take_frame().0,
            [10.0, 20.0, -10.0, 20.0],
            "first frame after the press"
        );
        assert_eq!(mouse.take_frame().0, [10.0, 20.0, -10.0, -20.0]);
    }

    #[test]
    fn mouse_track_shadertoy_other_buttons_are_held_and_clicked_only() {
        let mut mouse = MouseTrack::default();
        mouse.press(3, [1.0, 2.0], 7);
        assert!(mouse.motion([5.0, 6.0]));
        assert_eq!(mouse.take_frame(), ([0.0; 4], 4, Some(([1.0, 2.0], 7))));
        mouse.press(2, [3.0, 4.0], 8);
        assert_eq!(mouse.take_frame().1, 4 | 2);
        mouse.release(3);
        mouse.release(2);
        assert!(!mouse.motion([5.0, 6.0]));
        mouse.press(8, [9.0, 9.0], 9);
        assert_eq!(
            mouse.take_frame(),
            ([0.0; 4], 0, Some(([3.0, 4.0], 8))),
            "button 8 is not counted"
        );
    }

    #[test]
    fn mouse_track_release_reports_a_counted_press() {
        let mut mouse = MouseTrack::default();
        assert!(!mouse.release(1), "nothing was pressed here");
        mouse.press(1, [1.0, 2.0], 3);
        mouse.press(3, [1.0, 2.0], 4);
        assert!(!mouse.release(2), "middle was never pressed");
        assert!(!mouse.release(8), "button 8 is never counted");
        assert!(mouse.release(1));
        assert!(!mouse.release(1), "already up");
        assert!(mouse.release(3));
    }

    #[test]
    fn mouse_track_cancel_ends_every_held_press() {
        let mut mouse = MouseTrack::default();
        assert!(!mouse.cancel(), "nothing held");
        mouse.press(1, [10.0, 20.0], 5);
        mouse.press(3, [10.0, 20.0], 6);
        assert!(mouse.cancel());
        assert!(
            !mouse.motion([30.0, 40.0]),
            "no drag after a cancelled press"
        );
        assert_eq!(
            mouse.take_frame(),
            ([10.0, 20.0, -10.0, 20.0], 0, Some(([10.0, 20.0], 6))),
            "released sign, no button, the click kept"
        );
        assert!(!mouse.cancel());
    }
}
