//! Ghostty's custom-shader uniforms: the std140 `Globals` block and the per-pane history that
//! fills it on each shader frame. Colours are raw sRGB / 255, as Ghostty passes them (not
//! linearised); positions are device px, y up from the pane's bottom-left.

use std::time::Duration;

use tililix_vt::snapshot::{CursorShape, Rgb, SnapshotColors};

use crate::types::SrgbAlpha;

/// Bytes of the `Globals` block under std140 (vec3 and array elements padded to 16).
pub const STD140_SIZE: usize = 4496;

/// Each `Globals` member's GLSL name (arrays by their first element, stride 16) and its std140
/// offset, as measured on Mesa (llvmpipe, iris) for 430 core, 330 core and 300 es.
pub const STD140_MEMBERS: [(&str, usize); 27] = [
    ("iResolution", 0),
    ("iTime", 12),
    ("iTimeDelta", 16),
    ("iFrameRate", 20),
    ("iFrame", 24),
    ("iChannelTime[0]", 32),
    ("iChannelResolution[0]", 96),
    ("iMouse", 160),
    ("iDate", 176),
    ("iSampleRate", 192),
    ("iCurrentCursor", 208),
    ("iPreviousCursor", 224),
    ("iCurrentCursorColor", 240),
    ("iPreviousCursorColor", 256),
    ("iCurrentCursorStyle", 272),
    ("iPreviousCursorStyle", 276),
    ("iCursorVisible", 280),
    ("iTimeCursorChange", 284),
    ("iTimeFocus", 288),
    ("iFocus", 292),
    ("iPalette[0]", 304),
    ("iBackgroundColor", 4400),
    ("iForegroundColor", 4416),
    ("iCursorColor", 4432),
    ("iCursorText", 4448),
    ("iSelectionForegroundColor", 4464),
    ("iSelectionBackgroundColor", 4480),
];

/// Ghostty's `Globals` block, CPU side, member for member. Colours raw sRGB / 255; positions
/// device px.
#[derive(Debug, Clone, PartialEq)]
pub struct ShaderUniforms {
    pub resolution: [f32; 3],
    pub time: f32,
    pub time_delta: f32,
    pub frame_rate: f32,
    pub frame: i32,
    pub channel_time: [f32; 4],
    pub channel_resolution: [[f32; 3]; 4],
    pub mouse: [f32; 4],
    pub date: [f32; 4],
    pub sample_rate: f32,
    pub current_cursor: [f32; 4],
    pub previous_cursor: [f32; 4],
    pub current_cursor_color: [f32; 4],
    pub previous_cursor_color: [f32; 4],
    pub current_cursor_style: i32,
    pub previous_cursor_style: i32,
    pub cursor_visible: i32,
    pub time_cursor_change: f32,
    pub time_focus: f32,
    pub focus: i32,
    pub palette: [[f32; 3]; 256],
    pub background_color: [f32; 3],
    pub foreground_color: [f32; 3],
    pub cursor_color: [f32; 3],
    pub cursor_text: [f32; 3],
    pub selection_foreground_color: [f32; 3],
    pub selection_background_color: [f32; 3],
}

/// Every member zero.
impl Default for ShaderUniforms {
    fn default() -> Self {
        Self {
            resolution: [0.0; 3],
            time: 0.0,
            time_delta: 0.0,
            frame_rate: 0.0,
            frame: 0,
            channel_time: [0.0; 4],
            channel_resolution: [[0.0; 3]; 4],
            mouse: [0.0; 4],
            date: [0.0; 4],
            sample_rate: 0.0,
            current_cursor: [0.0; 4],
            previous_cursor: [0.0; 4],
            current_cursor_color: [0.0; 4],
            previous_cursor_color: [0.0; 4],
            current_cursor_style: 0,
            previous_cursor_style: 0,
            cursor_visible: 0,
            time_cursor_change: 0.0,
            time_focus: 0.0,
            focus: 0,
            palette: [[0.0; 3]; 256],
            background_color: [0.0; 3],
            foreground_color: [0.0; 3],
            cursor_color: [0.0; 3],
            cursor_text: [0.0; 3],
            selection_foreground_color: [0.0; 3],
            selection_background_color: [0.0; 3],
        }
    }
}

/// Writes scalars at byte offsets of a std140 image, native endian (the GPU reads host
/// memory as is).
struct Std140([u8; STD140_SIZE]);

impl Std140 {
    /// Consecutive floats from `at`; arrays of vec3 call it once per 16-byte element.
    fn f32s(&mut self, at: usize, values: &[f32]) {
        for (k, value) in values.iter().enumerate() {
            self.0[at + 4 * k..at + 4 * k + 4].copy_from_slice(&value.to_ne_bytes());
        }
    }

    /// One `int` at `at`.
    fn i32(&mut self, at: usize, value: i32) {
        self.0[at..at + 4].copy_from_slice(&value.to_ne_bytes());
    }
}

impl ShaderUniforms {
    /// std140 bytes at the offsets of `STD140_MEMBERS`; padding bytes are zero.
    pub fn to_std140(&self) -> [u8; STD140_SIZE] {
        let mut out = Std140([0; STD140_SIZE]);
        out.f32s(0, &self.resolution);
        out.f32s(12, &[self.time, self.time_delta, self.frame_rate]);
        out.i32(24, self.frame);
        for (i, time) in self.channel_time.iter().enumerate() {
            out.f32s(32 + 16 * i, &[*time]);
        }
        for (i, resolution) in self.channel_resolution.iter().enumerate() {
            out.f32s(96 + 16 * i, resolution);
        }
        out.f32s(160, &self.mouse);
        out.f32s(176, &self.date);
        out.f32s(192, &[self.sample_rate]);
        out.f32s(208, &self.current_cursor);
        out.f32s(224, &self.previous_cursor);
        out.f32s(240, &self.current_cursor_color);
        out.f32s(256, &self.previous_cursor_color);
        out.i32(272, self.current_cursor_style);
        out.i32(276, self.previous_cursor_style);
        out.i32(280, self.cursor_visible);
        out.f32s(284, &[self.time_cursor_change, self.time_focus]);
        out.i32(292, self.focus);
        for (i, colour) in self.palette.iter().enumerate() {
            out.f32s(304 + 16 * i, colour);
        }
        out.f32s(4400, &self.background_color);
        out.f32s(4416, &self.foreground_color);
        out.f32s(4432, &self.cursor_color);
        out.f32s(4448, &self.cursor_text);
        out.f32s(4464, &self.selection_foreground_color);
        out.f32s(4480, &self.selection_background_color);
        out.0
    }
}

/// The cursor quad drawn this frame: device px, top-down, origin at the cell area's top-left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorQuad {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

/// `[left, h − top, width, height]` with `h` the cell area's height: Ghostty's cursor vector,
/// xy the quad's top-left corner with y up from the pane's bottom. The header strip is at the
/// top, so the pane's bottom is the cell area's.
pub fn cursor_uniform(quad: CursorQuad, cell_area_height: u32) -> [f32; 4] {
    [
        quad.left as f32,
        cell_area_height as f32 - quad.top as f32,
        quad.width as f32,
        quad.height as f32,
    ]
}

/// What one shader frame of a pane knows.
#[derive(Debug, Clone, Copy)]
pub struct UniformInputs<'a> {
    /// Pane time: frame-clock time of this frame minus that of the pane's first drawn frame on
    /// any path. Never reset.
    pub frame_time: Duration,
    /// Pane size, device px, header strip included: `iResolution` and `iChannelResolution[0]`.
    pub pane_px: (u32, u32),
    /// Height of the header strip at the pane's top, device px.
    pub top_inset_px: u32,
    /// None when no cursor quad is drawn this frame (hidden, blinked off).
    pub cursor_drawn: Option<CursorQuad>,
    /// The drawn cursor's colour, straight sRGB.
    pub cursor_rgba: [u8; 4],
    /// Terminal-requested (DECSCUSR), not the unfocused hollow override.
    pub requested_shape: CursorShape,
    /// DECTCEM, not the blink phase.
    pub cursor_visible: bool,
    /// The snapshot moved since the previous shader frame.
    pub snapshot_changed: bool,
    pub focused: bool,
    pub colors: &'a SnapshotColors,
    pub selection: SrgbAlpha,
    /// Shadertoy `iMouse` (pane px, y up, Shadertoy signs).
    pub mouse: [f32; 4],
    /// Shadertoy `iDate`: year, month 0–11, day 1–31, local seconds since midnight.
    pub date: [f32; 4],
}

/// Per-pane uniform history (frame count, previous frame time, cursor and focus tracks), as
/// Ghostty keeps it per renderer: starts with the cursor at zero and focus assumed.
#[derive(Debug, Clone, Default)]
pub struct UniformState {
    frame: i32,
    last_time: Option<Duration>,
    cursor: [f32; 4],
    drawn_cursor_color: [f32; 4],
    previous_cursor: [f32; 4],
    previous_cursor_color: [f32; 4],
    time_cursor_change: f32,
    /// `iCursorColor`: the terminal's cursor colour, kept when the snapshot has none.
    cursor_color: [f32; 3],
    style: i32,
    previous_style: i32,
    focus_lost: bool,
    time_focus: f32,
}

impl UniformState {
    /// No shader frame yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// One shader frame: `iTime = frame_time`, `iTimeDelta` since the previous call (0 on the
    /// first), `iFrame` += 1. The cursor vectors move only on a drawn quad whose position or
    /// colour changed (previous ← current, `iTimeCursorChange` = `iTime`); the style shifts on
    /// a snapshot change; `iTimeFocus` = `iTime` of the first frame after regaining focus;
    /// `iCursorColor` keeps its last value when the snapshot has no cursor colour. `iMouse` and
    /// `iDate` are the inputs' values.
    pub fn advance(&mut self, inputs: &UniformInputs<'_>) -> ShaderUniforms {
        let time = inputs.frame_time.as_secs_f32();
        let time_delta = self.last_time.map_or(0.0, |last| {
            inputs.frame_time.saturating_sub(last).as_secs_f32()
        });
        self.last_time = Some(inputs.frame_time);
        self.frame = self.frame.wrapping_add(1);
        let (width, height) = inputs.pane_px;
        let resolution = [width as f32, height as f32, 1.0];
        if let Some(quad) = inputs.cursor_drawn {
            let cursor = cursor_uniform(quad, height.saturating_sub(inputs.top_inset_px));
            let colour = inputs.cursor_rgba.map(|c| f32::from(c) / 255.0);
            if cursor != self.cursor || colour != self.drawn_cursor_color {
                self.previous_cursor = self.cursor;
                self.previous_cursor_color = self.drawn_cursor_color;
                self.cursor = cursor;
                self.drawn_cursor_color = colour;
                self.time_cursor_change = time;
            }
        }
        if inputs.snapshot_changed {
            self.previous_style = self.style;
            self.style = style_code(inputs.requested_shape);
        }
        if !inputs.focused {
            self.focus_lost = true;
        } else if self.focus_lost {
            self.focus_lost = false;
            self.time_focus = time;
        }
        let colors = inputs.colors;
        if let Some(cursor) = colors.cursor {
            self.cursor_color = rgb(cursor);
        }
        ShaderUniforms {
            resolution,
            time,
            time_delta,
            frame_rate: 60.0,
            frame: self.frame,
            channel_time: [0.0; 4],
            channel_resolution: [resolution, [0.0; 3], [0.0; 3], [0.0; 3]],
            mouse: inputs.mouse,
            date: inputs.date,
            sample_rate: 0.0,
            current_cursor: self.cursor,
            previous_cursor: self.previous_cursor,
            current_cursor_color: self.drawn_cursor_color,
            previous_cursor_color: self.previous_cursor_color,
            current_cursor_style: self.style,
            previous_cursor_style: self.previous_style,
            cursor_visible: i32::from(inputs.cursor_visible),
            time_cursor_change: self.time_cursor_change,
            time_focus: self.time_focus,
            focus: i32::from(inputs.focused),
            palette: colors.palette.map(rgb),
            background_color: rgb(colors.background),
            foreground_color: rgb(colors.foreground),
            cursor_color: self.cursor_color,
            cursor_text: [0.0; 3],
            selection_foreground_color: [0.0; 3],
            selection_background_color: inputs.selection.rgb.map(|c| f32::from(c) / 255.0),
        }
    }
}

/// Ghostty's `CURSORSTYLE_*` codes.
fn style_code(shape: CursorShape) -> i32 {
    match shape {
        CursorShape::Block => 0,
        CursorShape::BlockHollow => 1,
        CursorShape::Bar => 2,
        CursorShape::Underline => 3,
    }
}

/// Raw sRGB / 255, not linearised, as Ghostty passes colours.
fn rgb(colour: Rgb) -> [f32; 3] {
    [colour.r, colour.g, colour.b].map(|c| f32::from(c) / 255.0)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;
    use tililix_vt::snapshot::{CursorShape, Rgb, SnapshotColors};

    use super::{
        cursor_uniform, CursorQuad, ShaderUniforms, UniformInputs, UniformState, STD140_MEMBERS,
        STD140_SIZE,
    };
    use crate::types::SrgbAlpha;

    /// The measured table: (member, offset, scalars per element, elements).
    const TABLE: [(&str, usize, usize, usize); 27] = [
        ("iResolution", 0, 3, 1),
        ("iTime", 12, 1, 1),
        ("iTimeDelta", 16, 1, 1),
        ("iFrameRate", 20, 1, 1),
        ("iFrame", 24, 1, 1),
        ("iChannelTime[0]", 32, 1, 4),
        ("iChannelResolution[0]", 96, 3, 4),
        ("iMouse", 160, 4, 1),
        ("iDate", 176, 4, 1),
        ("iSampleRate", 192, 1, 1),
        ("iCurrentCursor", 208, 4, 1),
        ("iPreviousCursor", 224, 4, 1),
        ("iCurrentCursorColor", 240, 4, 1),
        ("iPreviousCursorColor", 256, 4, 1),
        ("iCurrentCursorStyle", 272, 1, 1),
        ("iPreviousCursorStyle", 276, 1, 1),
        ("iCursorVisible", 280, 1, 1),
        ("iTimeCursorChange", 284, 1, 1),
        ("iTimeFocus", 288, 1, 1),
        ("iFocus", 292, 1, 1),
        ("iPalette[0]", 304, 3, 256),
        ("iBackgroundColor", 4400, 3, 1),
        ("iForegroundColor", 4416, 3, 1),
        ("iCursorColor", 4432, 3, 1),
        ("iCursorText", 4448, 3, 1),
        ("iSelectionForegroundColor", 4464, 3, 1),
        ("iSelectionBackgroundColor", 4480, 3, 1),
    ];

    /// Byte offset of every scalar, in member order (arrays element by element, stride 16).
    fn scalar_offsets() -> Vec<usize> {
        TABLE
            .iter()
            .flat_map(|&(_, offset, scalars, elements)| {
                (0..elements).flat_map(move |e| (0..scalars).map(move |s| offset + 16 * e + 4 * s))
            })
            .collect()
    }

    /// Fills every member in declaration order from `words` (bit patterns).
    struct Words<'a>(std::slice::Iter<'a, u32>);

    impl Words<'_> {
        fn u(&mut self) -> u32 {
            *self.0.next().expect("one word per scalar")
        }
        fn f(&mut self) -> f32 {
            f32::from_bits(self.u())
        }
        fn i(&mut self) -> i32 {
            i32::from_ne_bytes(self.u().to_ne_bytes())
        }
        fn v3(&mut self) -> [f32; 3] {
            [self.f(), self.f(), self.f()]
        }
        fn v4(&mut self) -> [f32; 4] {
            [self.f(), self.f(), self.f(), self.f()]
        }
    }

    fn from_words(words: &[u32]) -> ShaderUniforms {
        let mut w = Words(words.iter());
        ShaderUniforms {
            resolution: w.v3(),
            time: w.f(),
            time_delta: w.f(),
            frame_rate: w.f(),
            frame: w.i(),
            channel_time: [w.f(), w.f(), w.f(), w.f()],
            channel_resolution: [w.v3(), w.v3(), w.v3(), w.v3()],
            mouse: w.v4(),
            date: w.v4(),
            sample_rate: w.f(),
            current_cursor: w.v4(),
            previous_cursor: w.v4(),
            current_cursor_color: w.v4(),
            previous_cursor_color: w.v4(),
            current_cursor_style: w.i(),
            previous_cursor_style: w.i(),
            cursor_visible: w.i(),
            time_cursor_change: w.f(),
            time_focus: w.f(),
            focus: w.i(),
            palette: std::array::from_fn(|_| w.v3()),
            background_color: w.v3(),
            foreground_color: w.v3(),
            cursor_color: w.v3(),
            cursor_text: w.v3(),
            selection_foreground_color: w.v3(),
            selection_background_color: w.v3(),
        }
    }

    fn read_f32(bytes: &[u8], at: usize) -> f32 {
        f32::from_ne_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
    }

    fn read_i32(bytes: &[u8], at: usize) -> i32 {
        i32::from_ne_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
    }

    #[test]
    fn std140_offsets() {
        assert_eq!(STD140_SIZE, 4496);
        let names: Vec<(&str, usize)> = TABLE.iter().map(|&(n, o, _, _)| (n, o)).collect();
        assert_eq!(STD140_MEMBERS.to_vec(), names);
        let u = ShaderUniforms {
            resolution: [1.0, 2.0, 3.0],
            time: 4.0,
            frame: 5,
            channel_time: [0.0, 6.0, 0.0, 0.0],
            channel_resolution: [[0.0; 3], [0.0; 3], [0.0; 3], [7.0, 0.0, 0.0]],
            current_cursor_style: 8,
            focus: 9,
            palette: std::array::from_fn(|i| [i as f32, 0.0, 0.0]),
            selection_background_color: [0.0, 0.0, 10.0],
            ..ShaderUniforms::default()
        };
        let bytes = u.to_std140();
        assert_eq!(read_f32(&bytes, 8), 3.0);
        assert_eq!(read_f32(&bytes, 12), 4.0);
        assert_eq!(read_i32(&bytes, 24), 5);
        assert_eq!(read_f32(&bytes, 48), 6.0);
        assert_eq!(read_f32(&bytes, 144), 7.0);
        assert_eq!(read_i32(&bytes, 272), 8);
        assert_eq!(read_i32(&bytes, 292), 9);
        assert_eq!(read_f32(&bytes, 304 + 16 * 255), 255.0);
        assert_eq!(read_f32(&bytes, 4488), 10.0);
    }

    #[test]
    fn std140_default_is_all_zero() {
        assert!(ShaderUniforms::default()
            .to_std140()
            .iter()
            .all(|&b| b == 0));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn std140_packs_every_member_at_its_offset_and_zeroes_padding(
            words in prop::collection::vec(any::<u32>(), 840)
        ) {
            let offsets = scalar_offsets();
            prop_assert_eq!(offsets.len(), 840);
            let bytes = from_words(&words).to_std140();
            let mut covered = [false; STD140_SIZE];
            for (word, &at) in words.iter().zip(&offsets) {
                prop_assert_eq!(&bytes[at..at + 4], &word.to_ne_bytes()[..], "offset {}", at);
                covered[at..at + 4].fill(true);
            }
            for (at, byte) in bytes.iter().enumerate() {
                prop_assert!(covered[at] || *byte == 0, "padding byte {} is {}", at, byte);
            }
        }
    }

    #[test]
    fn cursor_uniform_block_bar_underline_hollow_at_each_scale() {
        // Cursor at row 3, column 5 of a 400 px pane with a 34 px header, at device scale s:
        // cell round(9s) × round(18s), header round(34s), bar/underline round(2s) thick.
        let quad = |left, top, width, height| CursorQuad {
            left,
            top,
            width,
            height,
        };
        let cases = [
            // scale 1: cell 9×18, cell area 400 − 34 = 366, thickness 2.
            (366, quad(45, 54, 9, 18), [45.0, 312.0, 9.0, 18.0]),
            (366, quad(45, 54, 2, 18), [45.0, 312.0, 2.0, 18.0]),
            (366, quad(45, 70, 9, 2), [45.0, 296.0, 9.0, 2.0]),
            // scale 1.25: cell 11×23, cell area 500 − 43 = 457, thickness 3.
            (457, quad(55, 69, 11, 23), [55.0, 388.0, 11.0, 23.0]),
            (457, quad(55, 69, 3, 23), [55.0, 388.0, 3.0, 23.0]),
            (457, quad(55, 89, 11, 3), [55.0, 368.0, 11.0, 3.0]),
            // scale 1.5: cell 14×27, cell area 600 − 51 = 549, thickness 3.
            (549, quad(70, 81, 14, 27), [70.0, 468.0, 14.0, 27.0]),
            (549, quad(70, 81, 3, 27), [70.0, 468.0, 3.0, 27.0]),
            (549, quad(70, 105, 14, 3), [70.0, 444.0, 14.0, 3.0]),
            // scale 2: cell 18×36, cell area 800 − 68 = 732, thickness 4.
            (732, quad(90, 108, 18, 36), [90.0, 624.0, 18.0, 36.0]),
            (732, quad(90, 108, 4, 36), [90.0, 624.0, 4.0, 36.0]),
            (732, quad(90, 140, 18, 4), [90.0, 592.0, 18.0, 4.0]),
        ];
        // Rows per scale: block (a hollow cursor reports the same cell quad), bar, underline.
        for (height, quad, expected) in cases {
            assert_eq!(
                cursor_uniform(quad, height),
                expected,
                "{quad:?} in {height}"
            );
        }
    }

    fn colors() -> SnapshotColors {
        let grey = |v| Rgb { r: v, g: v, b: v };
        SnapshotColors {
            foreground: Rgb {
                r: 255,
                g: 128,
                b: 0,
            },
            background: grey(0),
            cursor: None,
            palette: std::array::from_fn(|i| grey(i as u8)),
        }
    }

    fn inputs(colors: &SnapshotColors, ms: u64) -> UniformInputs<'_> {
        UniformInputs {
            frame_time: Duration::from_millis(ms),
            pane_px: (800, 400),
            top_inset_px: 34,
            cursor_drawn: Some(CursorQuad {
                left: 45,
                top: 54,
                width: 9,
                height: 18,
            }),
            cursor_rgba: [255, 0, 0, 255],
            requested_shape: CursorShape::Block,
            cursor_visible: true,
            snapshot_changed: true,
            focused: true,
            colors,
            selection: SrgbAlpha {
                rgb: [51, 102, 153],
                alpha: 0.5,
            },
            mouse: [0.0; 4],
            date: [0.0; 4],
        }
    }

    #[test]
    fn uniforms_mouse_and_date_reach_globals() {
        let colors = colors();
        let mouse = [12.5, 40.0, 10.0, -30.0];
        let date = [2026.0, 9.0, 11.0, 45_296.5];
        let u = UniformState::new().advance(&UniformInputs {
            mouse,
            date,
            ..inputs(&colors, 1_000)
        });
        assert_eq!((u.mouse, u.date), (mouse, date));
        let bytes = u.to_std140();
        let read =
            |at: usize| -> Vec<f32> { (0..4).map(|k| read_f32(&bytes, at + 4 * k)).collect() };
        assert_eq!(read(160), mouse);
        assert_eq!(read(176), date);
    }

    #[test]
    fn uniforms_time_is_pane_time_with_delta_since_the_previous_shader_frame() {
        let colors = colors();
        let mut state = UniformState::new();
        let first = state.advance(&inputs(&colors, 5_000));
        assert_eq!((first.time, first.time_delta, first.frame), (5.0, 0.0, 1));
        let second = state.advance(&inputs(&colors, 5_500));
        assert_eq!(
            (second.time, second.time_delta, second.frame),
            (5.5, 0.5, 2)
        );
        let third = state.advance(&inputs(&colors, 9_500));
        assert_eq!((third.time, third.time_delta, third.frame), (9.5, 4.0, 3));
    }

    #[test]
    fn uniforms_cursor_is_y_up_from_the_pane_bottom_below_the_header_strip() {
        let colors = colors();
        let u = UniformState::new().advance(&inputs(&colors, 1_000));
        // 54 px below the cell area's top, which is 34 px below the pane's top.
        assert_eq!(u.current_cursor, [45.0, 400.0 - 34.0 - 54.0, 9.0, 18.0]);
    }

    #[test]
    fn uniforms_time_is_never_reset() {
        let colors = colors();
        let mut state = UniformState::new();
        state.advance(&inputs(&colors, 1_000));
        let unfocused = state.advance(&UniformInputs {
            focused: false,
            pane_px: (400, 200),
            ..inputs(&colors, 2_000)
        });
        assert_eq!(unfocused.time, 2.0);
        let back = state.advance(&inputs(&colors, 3_000));
        assert_eq!((back.time, back.frame), (3.0, 3));
    }

    #[test]
    fn uniforms_cursor_change_shifts_current_to_previous() {
        let colors = colors();
        let mut state = UniformState::new();
        let first = state.advance(&inputs(&colors, 1_000));
        assert_eq!(first.current_cursor, [45.0, 312.0, 9.0, 18.0]);
        assert_eq!(first.previous_cursor, [0.0; 4]);
        assert_eq!(first.current_cursor_color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(first.previous_cursor_color, [0.0; 4]);
        assert_eq!(first.time_cursor_change, 1.0);
        let same = state.advance(&inputs(&colors, 2_000));
        assert_eq!(same.time_cursor_change, 1.0);
        assert_eq!(same.previous_cursor, [0.0; 4]);
        let moved = state.advance(&UniformInputs {
            cursor_drawn: Some(CursorQuad {
                left: 54,
                top: 54,
                width: 9,
                height: 18,
            }),
            ..inputs(&colors, 3_000)
        });
        assert_eq!(moved.current_cursor, [54.0, 312.0, 9.0, 18.0]);
        assert_eq!(moved.previous_cursor, [45.0, 312.0, 9.0, 18.0]);
        assert_eq!(moved.time_cursor_change, 3.0);
    }

    #[test]
    fn uniforms_cursor_colour_change_is_a_change() {
        let colors = colors();
        let mut state = UniformState::new();
        state.advance(&inputs(&colors, 1_000));
        let recoloured = state.advance(&UniformInputs {
            cursor_rgba: [0, 255, 0, 255],
            ..inputs(&colors, 2_000)
        });
        assert_eq!(recoloured.current_cursor_color, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(recoloured.previous_cursor_color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(recoloured.previous_cursor, recoloured.current_cursor);
        assert_eq!(recoloured.time_cursor_change, 2.0);
    }

    #[test]
    fn uniforms_hidden_cursor_keeps_its_values() {
        let colors = colors();
        let mut state = UniformState::new();
        let shown = state.advance(&inputs(&colors, 1_000));
        let hidden = state.advance(&UniformInputs {
            cursor_drawn: None,
            cursor_visible: false,
            ..inputs(&colors, 2_000)
        });
        assert_eq!(hidden.current_cursor, shown.current_cursor);
        assert_eq!(hidden.previous_cursor, shown.previous_cursor);
        assert_eq!(hidden.current_cursor_color, shown.current_cursor_color);
        assert_eq!(hidden.time_cursor_change, 1.0);
        assert_eq!(hidden.cursor_visible, 0);
    }

    #[test]
    fn uniforms_style_follows_the_requested_shape() {
        let colors = colors();
        let mut state = UniformState::new();
        let step = |state: &mut UniformState, shape, changed, ms| {
            let u = state.advance(&UniformInputs {
                requested_shape: shape,
                snapshot_changed: changed,
                ..inputs(&colors, ms)
            });
            (u.current_cursor_style, u.previous_cursor_style)
        };
        assert_eq!(step(&mut state, CursorShape::Bar, true, 1), (2, 0));
        assert_eq!(step(&mut state, CursorShape::Bar, false, 2), (2, 0));
        assert_eq!(step(&mut state, CursorShape::Bar, true, 3), (2, 2));
        assert_eq!(step(&mut state, CursorShape::BlockHollow, true, 4), (1, 2));
        assert_eq!(step(&mut state, CursorShape::Underline, true, 5), (3, 1));
        assert_eq!(step(&mut state, CursorShape::Block, true, 6), (0, 3));
    }

    #[test]
    fn uniforms_focus_time_marks_the_first_frame_after_gaining_focus() {
        let colors = colors();
        let mut state = UniformState::new();
        let focus = |state: &mut UniformState, focused, ms| {
            let u = state.advance(&UniformInputs {
                focused,
                ..inputs(&colors, ms)
            });
            (u.focus, u.time_focus)
        };
        assert_eq!(focus(&mut state, true, 1_000), (1, 0.0));
        assert_eq!(focus(&mut state, false, 2_000), (0, 0.0));
        assert_eq!(focus(&mut state, false, 3_000), (0, 0.0));
        assert_eq!(focus(&mut state, true, 4_000), (1, 4.0));
        assert_eq!(focus(&mut state, true, 5_000), (1, 4.0));
        assert_eq!(focus(&mut state, false, 6_000), (0, 4.0));
        assert_eq!(focus(&mut state, true, 7_000), (1, 7.0));
    }

    #[test]
    fn uniforms_colours_are_raw_srgb() {
        let mut colors = colors();
        let mut state = UniformState::new();
        let u = state.advance(&inputs(&colors, 1_000));
        assert_eq!(u.palette[0], [0.0; 3]);
        assert_eq!(u.palette[51], [0.2; 3]);
        assert_eq!(u.palette[255], [1.0; 3]);
        assert_eq!(u.foreground_color, [1.0, 128.0 / 255.0, 0.0]);
        assert_eq!(u.background_color, [0.0; 3]);
        assert_eq!(u.cursor_color, [0.0; 3]);
        assert_eq!(u.selection_background_color, [0.2, 0.4, 0.6]);
        colors.cursor = Some(Rgb { r: 0, g: 0, b: 255 });
        let u = state.advance(&inputs(&colors, 2_000));
        assert_eq!(u.cursor_color, [0.0, 0.0, 1.0]);
        // None after Some keeps Some (Ghostty sets it only when the terminal has one).
        colors.cursor = None;
        let u = state.advance(&inputs(&colors, 3_000));
        assert_eq!(u.cursor_color, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn uniforms_fixed_values_match_ghostty() {
        let colors = colors();
        let u = UniformState::new().advance(&inputs(&colors, 1_000));
        // The whole pane, header strip included.
        assert_eq!(u.resolution, [800.0, 400.0, 1.0]);
        assert_eq!(
            u.channel_resolution,
            [[800.0, 400.0, 1.0], [0.0; 3], [0.0; 3], [0.0; 3]]
        );
        assert_eq!(u.frame_rate, 60.0);
        assert_eq!(
            (u.channel_time, u.mouse, u.date, u.sample_rate),
            ([0.0; 4], [0.0; 4], [0.0; 4], 0.0)
        );
        assert_eq!(
            (u.cursor_text, u.selection_foreground_color),
            ([0.0; 3], [0.0; 3])
        );
        assert_eq!(u.cursor_visible, 1);
    }
}
