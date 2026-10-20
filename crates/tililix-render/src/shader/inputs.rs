//! The Tililix uniform blocks, CPU side: `TililixPane` (what gtk knows about the pane,
//! `PaneInputs`, and what the renderer knows, `FrameFacts`) and `TililixShader` (one running
//! shader's clocks). Instants are `glib::monotonic_time()` µs. std140, native endian.

/// Tililix clocks wrap at this period (8192 s): an `f32` below 8192 steps by under 0.5 ms.
pub const TILILIX_CLOCK_PERIOD_US: i64 = 8_192_000_000;
/// Largest `tililixTimeDelta`, seconds: after a still spell a simulation steps this far at most.
pub const TIME_STEP_CAP_S: f32 = 0.1;

/// Bytes of `TililixPane` under std140.
pub const TILILIX_PANE_SIZE: usize = 544;
/// Bytes allocated for `TililixShader` (GL may report 20, its last member's end).
pub const TILILIX_SHADER_SIZE: usize = 32;

/// `TililixPane`'s members and std140 offsets, in declaration order.
pub const TILILIX_PANE_MEMBERS: [(&str, usize); 43] = [
    ("tililixPaneRect", 0),
    ("tililixPaneContextColor", 16),
    ("tililixTabContextColor", 32),
    ("tililixCursorMoved", 48),
    ("tililixTabSize", 64),
    ("tililixCellSize", 72),
    ("tililixGridSize", 80),
    ("tililixCursorCell", 88),
    ("tililixClickPosition", 96),
    ("tililixTabTime", 104),
    ("tililixTimeDelta", 108),
    ("tililixKeyAge", 112),
    ("tililixOutputAge", 116),
    ("tililixOutputRate", 120),
    ("tililixBellAge", 124),
    ("tililixNotificationAge", 128),
    ("tililixClickAge", 132),
    ("tililixMouseButtons", 136),
    ("tililixSizeAge", 140),
    ("tililixCellSizeAge", 144),
    ("tililixMaximized", 148),
    ("tililixScrollOffset", 152),
    ("tililixScrollbackRows", 156),
    ("tililixAtBottom", 160),
    ("tililixTitleHash", 164),
    ("tililixTitleAge", 168),
    ("tililixTabNameHash", 172),
    ("tililixTabNameAge", 176),
    ("tililixDirectoryHash", 180),
    ("tililixDirectoryAge", 184),
    ("tililixEdges", 188),
    ("tililixNeighbours", 192),
    ("tililixPaneCount", 196),
    ("tililixPaneIndex", 200),
    ("tililixCursorDrawn", 204),
    ("tililixCellArea", 208),
    ("tililixDirectoryWorld", 224),
    ("tililixDirectoryDepth", 228),
    ("tililixDirectoryTail", 232),
    ("tililixDirectoryNames", 240),
    ("tililixNowMs", 272),
    ("tililixTypedCount", 276),
    ("tililixTypedCells", 288),
];

/// `TililixShader`'s members and std140 offsets.
pub const TILILIX_SHADER_MEMBERS: [(&str, usize); 2] =
    [("tililixBufferFrame", 0), ("tililixLoadTime", 16)];

/// Entries of `tililixTypedCells`.
pub const TYPED_CELLS: usize = 16;

/// The typed-cell list `TililixPane` carries: the first `count` (at most `TYPED_CELLS`)
/// `(col, row, birth ms)` entries, newest first; the rest are written as zeros.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TypedCells {
    pub count: usize,
    pub cells: [[u32; 3]; TYPED_CELLS],
}

/// Largest `f32` below the period: rounding never reaches 8192.
const LAST_BEFORE_PERIOD: f32 = 8192.0 - 1.0 / 2048.0;

/// How much the program wrote in the last second (`tililixOutputRate` 0, 1, 2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutputRate {
    #[default]
    Quiet = 0,
    Normal = 1,
    Flooding = 2,
}

/// A text known only by its hash (0 = none) and when that hash last changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextTrack {
    pub hash: u32,
    pub changed_us: Option<i64>,
}

/// The tree a directory route starts from (`tililixDirectoryWorld`, `TILILIX_WORLD_*`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DirectoryWorld {
    /// No directory reported.
    #[default]
    Unknown = 0,
    Root = 1,
    Home = 2,
}

/// Names a route hashes one by one (`tililixDirectoryNames`, two `uvec4`s).
pub const DIRECTORY_NAMES: usize = 8;

/// The working directory as a walk down from its world's root: `depth` components below it,
/// the text hashes of the first `DIRECTORY_NAMES` (0 past `depth`) and `tail`, the hash of the
/// rest joined by `/` (0: none). The default is the unknown directory, all zeros.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirectoryRoute {
    pub world: DirectoryWorld,
    pub depth: u32,
    pub names: [u32; DIRECTORY_NAMES],
    pub tail: u32,
}

/// A counted press: where (pane px, y up from the pane's bottom-left) and when.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Click {
    pub position: [f32; 2],
    pub at_us: i64,
}

/// The pane's mouse: Shadertoy `iMouse` (pane px, y up, Shadertoy signs), buttons held
/// (1 left, 2 middle, 4 right) and the last counted click.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MouseInputs {
    pub shadertoy: [f32; 4],
    pub buttons: u32,
    pub click: Option<Click>,
}

/// Where the pane sits in its tab: `rect` = the whole pane (header strip included) as
/// fractions of the tab area (x, y, w, h; y up); `tab_size_px` device px;
/// `edges`/`neighbours` bits 1 left, 2 right, 4 top, 8 bottom; `pane_index` 1-based.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneLayout {
    pub rect: [f32; 4],
    pub tab_size_px: [f32; 2],
    pub edges: u32,
    pub neighbours: u32,
    pub pane_count: u32,
    pub pane_index: u32,
}

/// One pane filling the tab: what a pane reports before its tab pushes a layout.
impl Default for PaneLayout {
    fn default() -> Self {
        Self {
            rect: [0.0, 0.0, 1.0, 1.0],
            tab_size_px: [0.0; 2],
            edges: 15,
            neighbours: 0,
            pane_count: 1,
            pane_index: 1,
        }
    }
}

/// Gtk-known inputs of one frame. Instants: monotonic µs; `None` = never happened.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PaneInputs {
    /// The tab clock's origin: the tab's first registration in the process.
    pub tab_origin_us: i64,
    pub key_us: Option<i64>,
    /// The last output wake that saw new bytes.
    pub output_us: Option<i64>,
    pub output_rate: OutputRate,
    pub bell_us: Option<i64>,
    pub notification_us: Option<i64>,
    pub mouse: MouseInputs,
    /// Pane title (OSC 0/2), full tab label, working directory.
    pub title: TextTrack,
    pub tab_name: TextTrack,
    pub directory: TextTrack,
    /// `directory`'s route; the pane moves both in one step, so they never differ by a frame.
    pub directory_route: DirectoryRoute,
    pub layout: PaneLayout,
    pub window_maximized: bool,
    /// Resolved context colours, raw sRGB / 255; alpha 0 = no context.
    pub pane_context: [f32; 4],
    pub tab_context: [f32; 4],
    /// Shadertoy `iDate`: year, month 0–11, day 1–31, local seconds since midnight.
    pub date: [f32; 4],
}

/// Renderer-known facts of one frame (filled by the stack frame).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameFacts {
    /// Columns, rows.
    pub grid_size: (u32, u32),
    /// Cell width, height, device px.
    pub cell_px: (u32, u32),
    /// Last change of the pane's pixel size; `None` before any change.
    pub size_changed_us: Option<i64>,
    /// Last change of the cell (font) size.
    pub cell_changed_us: Option<i64>,
    /// The cursor's real cell (col, row from the top-left); `None` when there is none.
    pub cursor_cell: Option<(u32, u32)>,
    /// `iCurrentCursor` convention, after letter moves.
    pub cursor_quad: [f32; 4],
    /// Tililix's cursor picture is non-empty this frame.
    pub cursor_drawn: bool,
    /// The cell area inside the pane (x, y, w, h), device px, y up from the pane's
    /// bottom-left: the pane minus its header strip, which is at the top.
    pub cell_area: [f32; 4],
    /// Rows between the view's bottom and the live bottom.
    pub scroll_offset: u32,
    /// History rows (total − visible).
    pub scrollback_rows: u32,
    /// Ghostty's `iTimeDelta` of this frame; packed capped at `TIME_STEP_CAP_S`.
    pub time_delta: f32,
    /// The youngest typed cells of the cell-age bookkeeping; empty with ages off.
    pub typed: TypedCells,
}

/// Seconds of `since_us` modulo the clock period: always in `0..8192`, within 0.5 ms of the
/// exact value; a negative span wraps too.
pub fn wrapped_seconds(since_us: i64) -> f32 {
    let wrapped = since_us.rem_euclid(TILILIX_CLOCK_PERIOD_US);
    ((wrapped as f64 / 1e6) as f32).min(LAST_BEFORE_PERIOD)
}

/// Seconds since `at_us` at `now_us`: −1 when it never happened, 0 for a later instant.
pub fn age_seconds(at_us: Option<i64>, now_us: i64) -> f32 {
    match at_us {
        None => -1.0,
        Some(at) => (now_us.saturating_sub(at).max(0) as f64 / 1e6) as f32,
    }
}

/// The cell clock of `tililixNowMs`, the one grid births are stamped with.
pub use crate::frame::age::cell_clock_ms;

/// `TililixPane` for one frame at `now_us`: clocks wrapped, instants as ages,
/// `tililixTimeDelta` capped at `TIME_STEP_CAP_S`, counts saturated at `i32::MAX`; the cursor
/// cell is (−1, −1) without a cursor and the click position (0, 0) before any click;
/// `tililixNowMs` is `cell_clock_ms(now_us)` and the typed list `facts.typed`.
pub fn pane_block(inputs: &PaneInputs, facts: &FrameFacts, now_us: i64) -> [u8; TILILIX_PANE_SIZE] {
    let age = |at: Option<i64>| age_seconds(at, now_us);
    let (layout, mouse) = (&inputs.layout, &inputs.mouse);
    let cursor_cell = facts
        .cursor_cell
        .map_or([-1, -1], |(col, row)| [int(col), int(row)]);
    let mut out = Pack::<TILILIX_PANE_SIZE>::new();
    out.floats(&layout.rect)
        .floats(&inputs.pane_context)
        .floats(&inputs.tab_context)
        .floats(&facts.cursor_quad)
        .floats(&layout.tab_size_px)
        .floats(&[facts.cell_px.0 as f32, facts.cell_px.1 as f32])
        .ints(&[int(facts.grid_size.0), int(facts.grid_size.1)])
        .ints(&cursor_cell)
        .floats(&mouse.click.map_or([0.0; 2], |click| click.position))
        .floats(&[
            wrapped_seconds(now_us.saturating_sub(inputs.tab_origin_us)),
            facts.time_delta.clamp(0.0, TIME_STEP_CAP_S),
            age(inputs.key_us),
            age(inputs.output_us),
        ])
        .ints(&[inputs.output_rate as i32])
        .floats(&[
            age(inputs.bell_us),
            age(inputs.notification_us),
            age(mouse.click.map(|click| click.at_us)),
        ])
        .ints(&[int(mouse.buttons)])
        .floats(&[age(facts.size_changed_us), age(facts.cell_changed_us)])
        .ints(&[
            i32::from(inputs.window_maximized),
            int(facts.scroll_offset),
            int(facts.scrollback_rows),
            i32::from(facts.scroll_offset == 0),
        ]);
    for track in [inputs.title, inputs.tab_name, inputs.directory] {
        out.uint(track.hash).floats(&[age(track.changed_us)]);
    }
    out.ints(&[
        int(layout.edges),
        int(layout.neighbours),
        int(layout.pane_count),
        int(layout.pane_index),
        i32::from(facts.cursor_drawn),
    ]);
    out.floats(&facts.cell_area);
    let route = &inputs.directory_route;
    out.ints(&[route.world as i32, int(route.depth)])
        .uint(route.tail)
        .align(16);
    for name in route.names {
        out.uint(name);
    }
    let count = facts.typed.count.min(TYPED_CELLS);
    out.uint(cell_clock_ms(now_us))
        .ints(&[i32::try_from(count).unwrap_or(i32::MAX)])
        .align(16);
    for (k, [col, row, birth]) in facts.typed.cells.into_iter().enumerate() {
        let entry = if k < count {
            [col, row, birth, 0]
        } else {
            [0; 4]
        };
        for word in entry {
            out.uint(word);
        }
    }
    out.bytes
}

/// `TililixShader` for one running shader at `now_us`: frames since each buffer A–D was
/// cleared, and the wrapped time since `load_origin_us` (its first frame in this pane).
pub fn shader_block(
    load_origin_us: i64,
    buffer_frames: [i32; 4],
    now_us: i64,
) -> [u8; TILILIX_SHADER_SIZE] {
    let mut out = Pack::<TILILIX_SHADER_SIZE>::new();
    out.ints(&buffer_frames)
        .floats(&[wrapped_seconds(now_us.saturating_sub(load_origin_us))]);
    out.bytes
}

/// `value` as a GLSL `int`, saturated.
fn int(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Sequential std140 writer: both Tililix blocks are 4-byte words in declaration order, so the
/// order gives the offsets; `align` skips the gaps std140 leaves before each `uvec4` array.
struct Pack<const N: usize> {
    bytes: [u8; N],
    at: usize,
}

impl<const N: usize> Pack<N> {
    fn new() -> Self {
        Self {
            bytes: [0; N],
            at: 0,
        }
    }

    fn word(&mut self, word: [u8; 4]) -> &mut Self {
        self.bytes[self.at..self.at + 4].copy_from_slice(&word);
        self.at += 4;
        self
    }

    fn floats(&mut self, values: &[f32]) -> &mut Self {
        for value in values {
            self.word(value.to_ne_bytes());
        }
        self
    }

    fn ints(&mut self, values: &[i32]) -> &mut Self {
        for value in values {
            self.word(value.to_ne_bytes());
        }
        self
    }

    fn uint(&mut self, value: u32) -> &mut Self {
        self.word(value.to_ne_bytes())
    }

    /// Moves to the next multiple of `to` bytes; the skipped bytes stay 0.
    fn align(&mut self, to: usize) -> &mut Self {
        self.at = self.at.next_multiple_of(to);
        self
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn word(bytes: &[u8], at: usize) -> [u8; 4] {
        bytes[at..at + 4].try_into().expect("4 bytes")
    }
    fn f(bytes: &[u8], at: usize) -> f32 {
        f32::from_ne_bytes(word(bytes, at))
    }
    fn i(bytes: &[u8], at: usize) -> i32 {
        i32::from_ne_bytes(word(bytes, at))
    }
    fn u(bytes: &[u8], at: usize) -> u32 {
        u32::from_ne_bytes(word(bytes, at))
    }
    fn offset(name: &str) -> usize {
        TILILIX_PANE_MEMBERS
            .iter()
            .find(|(member, _)| *member == name)
            .map(|&(_, at)| at)
            .expect("a member")
    }

    fn sample() -> (PaneInputs, FrameFacts, i64) {
        let now = 50_000_000_000;
        let inputs = PaneInputs {
            tab_origin_us: now - TILILIX_CLOCK_PERIOD_US - 1_500_000,
            key_us: Some(now - 250_000),
            output_us: Some(now - 2_000_000),
            output_rate: OutputRate::Flooding,
            bell_us: Some(now - 3_000_000),
            notification_us: None,
            mouse: MouseInputs {
                shadertoy: [1.0, 2.0, 3.0, -4.0],
                buttons: 5,
                click: Some(Click {
                    position: [10.5, 20.5],
                    at_us: now - 500_000,
                }),
            },
            title: TextTrack {
                hash: 0xD503_D7BF,
                changed_us: Some(now - 4_000_000),
            },
            tab_name: TextTrack {
                hash: 7,
                changed_us: None,
            },
            directory: TextTrack {
                hash: 0xF448_83B6,
                changed_us: Some(now + 1_000),
            },
            directory_route: DirectoryRoute {
                world: DirectoryWorld::Home,
                depth: 11,
                names: [1, 2, 3, 4, 5, 6, 7, 8],
                tail: 0xABCD,
            },
            layout: PaneLayout {
                rect: [0.5, 0.0, 0.5, 0.75],
                tab_size_px: [1600.0, 900.0],
                edges: 2 | 8,
                neighbours: 1 | 4,
                pane_count: 3,
                pane_index: 2,
            },
            window_maximized: true,
            pane_context: [0.1, 0.2, 0.3, 1.0],
            tab_context: [0.4, 0.5, 0.6, 1.0],
            date: [2026.0, 9.0, 11.0, 3600.0],
        };
        let facts = FrameFacts {
            grid_size: (80, 24),
            cell_px: (9, 18),
            size_changed_us: Some(now - 6_000_000),
            cell_changed_us: None,
            cursor_cell: Some((5, 3)),
            cursor_quad: [45.0, 312.0, 9.0, 18.0],
            cursor_drawn: true,
            cell_area: [0.0, 0.0, 720.0, 432.0],
            scroll_offset: 12,
            scrollback_rows: 1000,
            time_delta: 0.25,
            typed: TypedCells::default(),
        };
        (inputs, facts, now)
    }

    #[test]
    fn pane_block_offsets() {
        let (inputs, facts, now) = sample();
        let b = pane_block(&inputs, &facts, now);
        let fs = |name: &str, n: usize| -> Vec<f32> {
            (0..n).map(|k| f(&b, offset(name) + 4 * k)).collect()
        };
        let is = |name: &str, n: usize| -> Vec<i32> {
            (0..n).map(|k| i(&b, offset(name) + 4 * k)).collect()
        };
        assert_eq!(fs("tililixPaneRect", 4), [0.5, 0.0, 0.5, 0.75]);
        assert_eq!(fs("tililixPaneContextColor", 4), [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(fs("tililixTabContextColor", 4), [0.4, 0.5, 0.6, 1.0]);
        assert_eq!(fs("tililixCursorMoved", 4), [45.0, 312.0, 9.0, 18.0]);
        assert_eq!(fs("tililixTabSize", 2), [1600.0, 900.0]);
        assert_eq!(fs("tililixCellSize", 2), [9.0, 18.0]);
        assert_eq!(is("tililixGridSize", 2), [80, 24]);
        assert_eq!(is("tililixCursorCell", 2), [5, 3]);
        assert_eq!(fs("tililixClickPosition", 2), [10.5, 20.5]);
        assert_eq!(fs("tililixCellArea", 4), [0.0, 0.0, 720.0, 432.0]);
        let floats = [
            ("tililixTabTime", 1.5),
            ("tililixTimeDelta", 0.1),
            ("tililixKeyAge", 0.25),
            ("tililixOutputAge", 2.0),
            ("tililixBellAge", 3.0),
            ("tililixNotificationAge", -1.0),
            ("tililixClickAge", 0.5),
            ("tililixSizeAge", 6.0),
            ("tililixCellSizeAge", -1.0),
            ("tililixTitleAge", 4.0),
            ("tililixTabNameAge", -1.0),
            ("tililixDirectoryAge", 0.0),
        ];
        for (name, value) in floats {
            assert_eq!(f(&b, offset(name)), value, "{name}");
        }
        let ints = [
            ("tililixOutputRate", 2),
            ("tililixMouseButtons", 5),
            ("tililixMaximized", 1),
            ("tililixScrollOffset", 12),
            ("tililixScrollbackRows", 1000),
            ("tililixAtBottom", 0),
            ("tililixEdges", 10),
            ("tililixNeighbours", 5),
            ("tililixPaneCount", 3),
            ("tililixPaneIndex", 2),
            ("tililixCursorDrawn", 1),
        ];
        for (name, value) in ints {
            assert_eq!(i(&b, offset(name)), value, "{name}");
        }
        assert_eq!(u(&b, offset("tililixTitleHash")), 0xD503_D7BF);
        assert_eq!(u(&b, offset("tililixTabNameHash")), 7);
        assert_eq!(u(&b, offset("tililixDirectoryHash")), 0xF448_83B6);
        assert_eq!(i(&b, offset("tililixDirectoryWorld")), 2);
        assert_eq!(i(&b, offset("tililixDirectoryDepth")), 11);
        assert_eq!(u(&b, offset("tililixDirectoryTail")), 0xABCD);
        assert_eq!(
            &b[236..240],
            &[0; 4],
            "std140 padding before the uvec4 array"
        );
        let names: Vec<u32> = (0..8)
            .map(|k| u(&b, offset("tililixDirectoryNames") + 4 * k))
            .collect();
        assert_eq!(names, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            TILILIX_PANE_MEMBERS.last(),
            Some(&("tililixTypedCells", TILILIX_PANE_SIZE - TYPED_CELLS * 16)),
            "the block ends with uvec4[16]"
        );
    }

    #[test]
    fn pane_block_defaults_mean_never_and_one_pane() {
        let b = pane_block(&PaneInputs::default(), &FrameFacts::default(), 1_000_000);
        for (name, _) in TILILIX_PANE_MEMBERS
            .iter()
            .filter(|(n, _)| n.ends_with("Age"))
        {
            assert_eq!(f(&b, offset(name)), -1.0, "{name}");
        }
        assert_eq!([i(&b, 88), i(&b, 92)], [-1, -1]);
        assert_eq!(
            [f(&b, 0), f(&b, 4), f(&b, 8), f(&b, 12)],
            [0.0, 0.0, 1.0, 1.0]
        );
        let ints = [
            "tililixEdges",
            "tililixPaneCount",
            "tililixPaneIndex",
            "tililixAtBottom",
        ];
        assert_eq!(ints.map(|name| i(&b, offset(name))), [15, 1, 1, 1]);
        assert_eq!(f(&b, offset("tililixTabTime")), 1.0);
        assert!(
            b[offset("tililixDirectoryWorld")..offset("tililixNowMs")]
                .iter()
                .all(|&byte| byte == 0),
            "an unknown directory: world, depth, tail and names 0"
        );
        assert_eq!(u(&b, offset("tililixNowMs")), 1_000);
        assert!(
            b[offset("tililixTypedCount")..]
                .iter()
                .all(|&byte| byte == 0),
            "no typed cell"
        );
    }

    #[test]
    fn pane_block_writes_the_clock_and_the_typed_list() {
        let (inputs, mut facts, now) = sample();
        let mut cells = [[0u32; 3]; TYPED_CELLS];
        cells[0] = [3, 1, 900];
        cells[1] = [2, 1, 800];
        cells[2] = [9, 9, 9];
        facts.typed = TypedCells { count: 2, cells };
        let b = pane_block(&inputs, &facts, now);
        assert_eq!(u(&b, offset("tililixNowMs")), cell_clock_ms(now));
        assert_eq!(i(&b, offset("tililixTypedCount")), 2);
        assert_eq!(
            &b[280..288],
            &[0; 8],
            "std140 padding before the uvec4 array"
        );
        let at = offset("tililixTypedCells");
        let entry = |k: usize| -> [u32; 4] { std::array::from_fn(|w| u(&b, at + 16 * k + 4 * w)) };
        assert_eq!(entry(0), [3, 1, 900, 0], "newest first");
        assert_eq!(entry(1), [2, 1, 800, 0]);
        for k in 2..TYPED_CELLS {
            assert_eq!(entry(k), [0; 4], "entry {k} past the count is zero");
        }
        facts.typed.count = 40;
        let b = pane_block(&inputs, &facts, now);
        assert_eq!(i(&b, offset("tililixTypedCount")), 16, "at most 16");
    }

    #[test]
    fn shader_block_offsets() {
        assert_eq!(
            TILILIX_SHADER_MEMBERS,
            [("tililixBufferFrame", 0), ("tililixLoadTime", 16)]
        );
        let b = shader_block(
            2_000_000,
            [1, 0, 7, i32::MAX],
            2_000_000 + TILILIX_CLOCK_PERIOD_US + 250_000,
        );
        assert_eq!(
            [i(&b, 0), i(&b, 4), i(&b, 8), i(&b, 12)],
            [1, 0, 7, i32::MAX]
        );
        assert_eq!(f(&b, 16), 0.25);
        assert!(b[20..].iter().all(|&byte| byte == 0));
    }

    /// Every member's value as the shader reads it, in declaration order.
    fn expected_words(inputs: &PaneInputs, facts: &FrameFacts, now: i64) -> Vec<[u8; 4]> {
        let fw = |v: f32| v.to_ne_bytes();
        let iw = |v: i64| (v.clamp(0, i64::from(i32::MAX)) as i32).to_ne_bytes();
        let age = |at: Option<i64>| fw(age_seconds(at, now));
        let (layout, mouse) = (&inputs.layout, &inputs.mouse);
        let mut words: Vec<[u8; 4]> = layout
            .rect
            .iter()
            .chain(&inputs.pane_context)
            .chain(&inputs.tab_context)
            .chain(&facts.cursor_quad)
            .chain(&layout.tab_size_px)
            .map(|v| fw(*v))
            .collect();
        words.extend([fw(facts.cell_px.0 as f32), fw(facts.cell_px.1 as f32)]);
        words.extend([iw(facts.grid_size.0.into()), iw(facts.grid_size.1.into())]);
        let cell = facts
            .cursor_cell
            .map_or([(-1i32).to_ne_bytes(); 2], |(c, r)| {
                [iw(c.into()), iw(r.into())]
            });
        words.extend(cell);
        words.extend(mouse.click.map_or([0.0; 2], |c| c.position).map(fw));
        words.push(fw(wrapped_seconds(
            now.saturating_sub(inputs.tab_origin_us),
        )));
        words.push(fw(facts.time_delta.clamp(0.0, TIME_STEP_CAP_S)));
        words.extend([age(inputs.key_us), age(inputs.output_us)]);
        let rate = match inputs.output_rate {
            OutputRate::Quiet => 0,
            OutputRate::Normal => 1,
            OutputRate::Flooding => 2,
        };
        words.push(iw(rate));
        words.extend([
            age(inputs.bell_us),
            age(inputs.notification_us),
            age(mouse.click.map(|c| c.at_us)),
        ]);
        words.push(iw(mouse.buttons.into()));
        words.extend([age(facts.size_changed_us), age(facts.cell_changed_us)]);
        words.extend([
            iw(inputs.window_maximized.into()),
            iw(facts.scroll_offset.into()),
            iw(facts.scrollback_rows.into()),
            iw((facts.scroll_offset == 0).into()),
        ]);
        for track in [inputs.title, inputs.tab_name, inputs.directory] {
            words.extend([track.hash.to_ne_bytes(), age(track.changed_us)]);
        }
        for v in [
            layout.edges,
            layout.neighbours,
            layout.pane_count,
            layout.pane_index,
        ] {
            words.push(iw(v.into()));
        }
        words.push(iw(facts.cursor_drawn.into()));
        words.extend(facts.cell_area.map(fw));
        let route = &inputs.directory_route;
        words.extend([
            (route.world as i32).to_ne_bytes(),
            iw(route.depth.into()),
            route.tail.to_ne_bytes(),
            [0; 4],
        ]);
        words.extend(route.names.map(u32::to_ne_bytes));
        let count = facts.typed.count.min(TYPED_CELLS);
        words.push(cell_clock_ms(now).to_ne_bytes());
        words.push(iw(count as i64));
        words.extend([[0; 4], [0; 4]]);
        for (k, [col, row, birth]) in facts.typed.cells.into_iter().enumerate() {
            let entry = if k < count {
                [col, row, birth, 0]
            } else {
                [0; 4]
            };
            words.extend(entry.map(u32::to_ne_bytes));
        }
        words
    }

    fn instant() -> impl Strategy<Value = Option<i64>> {
        prop::option::of(any::<i64>())
    }

    fn floats4() -> impl Strategy<Value = [f32; 4]> {
        prop::array::uniform4(any::<f32>())
    }

    prop_compose! {
        fn directory_route()(
            world in 0..3usize,
            depth in any::<u32>(),
            names in prop::array::uniform8(any::<u32>()),
            tail in any::<u32>(),
        ) -> DirectoryRoute {
            DirectoryRoute {
                world: [DirectoryWorld::Unknown, DirectoryWorld::Root, DirectoryWorld::Home][world],
                depth,
                names,
                tail,
            }
        }
    }

    prop_compose! {
        fn typed_cells()(
            count in 0..=TYPED_CELLS + 2,
            cells in prop::array::uniform16(prop::array::uniform3(any::<u32>())),
        ) -> TypedCells {
            TypedCells { count, cells }
        }
    }

    prop_compose! {
        fn pane_inputs()(
            origin in any::<i64>(),
            instants in prop::array::uniform6(instant()),
            rate in 0..3usize,
            shadertoy in floats4(),
            buttons in any::<u32>(),
            click in prop::option::of((prop::array::uniform2(any::<f32>()), any::<i64>())),
            hashes in prop::array::uniform3(any::<u32>()),
            colours in prop::array::uniform3(floats4()),
            tab_size in prop::array::uniform2(any::<f32>()),
            counts in prop::array::uniform4(any::<u32>()),
            maximized in any::<bool>(),
            route in directory_route(),
        ) -> PaneInputs {
            let track = |hash, changed_us| TextTrack { hash, changed_us };
            PaneInputs {
                tab_origin_us: origin,
                key_us: instants[0],
                output_us: instants[1],
                output_rate: [OutputRate::Quiet, OutputRate::Normal, OutputRate::Flooding][rate],
                bell_us: instants[2],
                notification_us: instants[3],
                mouse: MouseInputs {
                    shadertoy,
                    buttons,
                    click: click.map(|(position, at_us)| Click { position, at_us }),
                },
                title: track(hashes[0], instants[4]),
                tab_name: track(hashes[1], instants[5]),
                directory: track(hashes[2], instants[0]),
                directory_route: route,
                layout: PaneLayout {
                    rect: colours[0],
                    tab_size_px: tab_size,
                    edges: counts[0],
                    neighbours: counts[1],
                    pane_count: counts[2],
                    pane_index: counts[3],
                },
                window_maximized: maximized,
                pane_context: colours[1],
                tab_context: colours[2],
                date: shadertoy,
            }
        }
    }

    prop_compose! {
        fn frame_facts()(
            sizes in prop::array::uniform4(any::<u32>()),
            changes in prop::array::uniform2(instant()),
            cursor_cell in prop::option::of((any::<u32>(), any::<u32>())),
            cursor_quad in floats4(),
            cursor_drawn in any::<bool>(),
            cell_area in floats4(),
            scroll in prop::array::uniform2(any::<u32>()),
            time_delta in any::<f32>(),
            typed in typed_cells(),
        ) -> FrameFacts {
            FrameFacts {
                grid_size: (sizes[0], sizes[1]),
                cell_px: (sizes[2], sizes[3]),
                size_changed_us: changes[0],
                cell_changed_us: changes[1],
                cursor_cell,
                cursor_quad,
                cursor_drawn,
                cell_area,
                scroll_offset: scroll[0],
                scrollback_rows: scroll[1],
                time_delta,
                typed,
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn pane_block_packs_every_member(
            inputs in pane_inputs(),
            facts in frame_facts(),
            now in any::<i64>(),
        ) {
            let words = expected_words(&inputs, &facts, now);
            prop_assert_eq!(words.len(), TILILIX_PANE_SIZE / 4);
            prop_assert_eq!(pane_block(&inputs, &facts, now).to_vec(), words.concat());
        }
    }

    #[test]
    fn wrapped_seconds_wraps_at_the_period() {
        assert_eq!(wrapped_seconds(0), 0.0);
        assert_eq!(wrapped_seconds(1_500_000), 1.5);
        assert_eq!(wrapped_seconds(TILILIX_CLOCK_PERIOD_US), 0.0);
        assert_eq!(wrapped_seconds(TILILIX_CLOCK_PERIOD_US + 250_000), 0.25);
        assert_eq!(wrapped_seconds(-250_000), 8191.75);
        assert!(wrapped_seconds(TILILIX_CLOCK_PERIOD_US - 1) < 8192.0);
        assert!(wrapped_seconds(i64::MIN) < 8192.0 && wrapped_seconds(i64::MAX) >= 0.0);
    }

    #[test]
    fn age_is_minus_one_for_never_and_zero_for_the_future() {
        assert_eq!(age_seconds(None, 5), -1.0);
        assert_eq!(age_seconds(Some(10), 5), 0.0);
        assert_eq!(age_seconds(Some(i64::MAX), i64::MIN), 0.0);
    }

    #[test]
    fn age_counts_seconds_since_the_event() {
        assert_eq!(age_seconds(Some(1_000_000), 3_500_000), 2.5);
        assert_eq!(age_seconds(Some(7), 7), 0.0);
        assert_eq!(
            age_seconds(Some(i64::MIN), i64::MAX),
            (i64::MAX as f64 / 1e6) as f32
        );
    }

    #[test]
    fn pane_layout_default_is_one_pane_filling_the_tab() {
        assert_eq!(
            PaneLayout::default(),
            PaneLayout {
                rect: [0.0, 0.0, 1.0, 1.0],
                tab_size_px: [0.0; 2],
                edges: 15,
                neighbours: 0,
                pane_count: 1,
                pane_index: 1,
            }
        );
        assert_eq!(PaneInputs::default().output_rate, OutputRate::Quiet);
        fn send_static<T: Send + 'static>() {}
        send_static::<PaneInputs>();
        send_static::<FrameFacts>();
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn wrapped_seconds_step_below_half_ms(since in any::<i64>()) {
            let exact = since.rem_euclid(TILILIX_CLOCK_PERIOD_US) as f64 / 1e6;
            let value = wrapped_seconds(since);
            prop_assert!((0.0..8192.0).contains(&value), "{}", value);
            prop_assert!((f64::from(value) - exact).abs() < 0.0005, "{} vs {}", value, exact);
            if let Some(later) = since.checked_add(1_000).filter(|_| exact < 8191.99) {
                let step = f64::from(wrapped_seconds(later)) - f64::from(value);
                prop_assert!((0.0005..0.0015).contains(&step), "step {}", step);
            }
        }
    }

    /// What `tililixNowMs` reads at the two instants that would give 0 (`frame::age`'s own
    /// test covers the rest of the mapping).
    #[test]
    fn the_cell_clock_never_reads_zero() {
        assert_eq!(cell_clock_ms(0), 1, "0 means unknown: read as 1");
        assert_eq!(
            cell_clock_ms((1i64 << 32) * 1_000),
            1,
            "wraps at 2^32 ms, onto 0"
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// `tililixNowMs` and the grid's births read one clock: ms modulo 2^32, 0 read as 1.
        #[test]
        fn the_cell_clock_is_ms_modulo_two_to_the_32(at in any::<i64>()) {
            let exact = at.div_euclid(1_000).rem_euclid(1i64 << 32);
            let want = u32::try_from(exact).expect("below 2^32").max(1);
            prop_assert_eq!(cell_clock_ms(at), want);
        }
    }
}
