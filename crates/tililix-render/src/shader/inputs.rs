//! The Tililix uniform blocks, CPU side: `TililixPane` (what gtk knows about the pane,
//! `PaneInputs`, and what the renderer knows, `FrameFacts`) and `TililixShader` (one running
//! shader's clocks). Instants are `glib::monotonic_time()` µs. std140, native endian.

/// Tililix clocks wrap at this period (8192 s): an `f32` below 8192 steps by under 0.5 ms.
pub const TILILIX_CLOCK_PERIOD_US: i64 = 8_192_000_000;
/// Largest `tililixTimeDelta`, seconds: after a still spell a simulation steps this far at most.
pub const TIME_STEP_CAP_S: f32 = 0.1;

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

/// A counted press: where (cell-area px, y up) and when.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Click {
    pub position: [f32; 2],
    pub at_us: i64,
}

/// The pane's mouse: Shadertoy `iMouse` (cell-area px, y up, Shadertoy signs), buttons held
/// (1 left, 2 middle, 4 right) and the last counted click.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MouseInputs {
    pub shadertoy: [f32; 4],
    pub buttons: u32,
    pub click: Option<Click>,
}

/// Where the pane sits in its tab: `rect` = cell area as fractions of the tab area (x, y, w,
/// h; y up); `tab_size_px` device px; `edges`/`neighbours` bits 1 left, 2 right, 4 top,
/// 8 bottom; `pane_index` 1-based.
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
    /// Last change of the cell area's pixel size; `None` before any change.
    pub size_changed_us: Option<i64>,
    /// Last change of the cell (font) size.
    pub cell_changed_us: Option<i64>,
    /// The cursor's real cell (col, row from the top-left); `None` when there is none.
    pub cursor_cell: Option<(u32, u32)>,
    /// `iCurrentCursor` convention, after letter moves.
    pub cursor_quad: [f32; 4],
    /// Tililix's cursor picture is non-empty this frame.
    pub cursor_drawn: bool,
    /// Rows between the view's bottom and the live bottom.
    pub scroll_offset: u32,
    /// History rows (total − visible).
    pub scrollback_rows: u32,
    /// Ghostty's `iTimeDelta` of this frame; packed capped at `TIME_STEP_CAP_S`.
    pub time_delta: f32,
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

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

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
}
