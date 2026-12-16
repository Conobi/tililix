//! The state a frame copies besides rows, as plain data.
//!
//! `CursorView` and `Colours` are the engine's types, re-exported here; the `Default` for `CursorView`
//! lives with the frame because only frame tests and empty frames need it.

pub use crate::engine::{Colours, CursorView};
use crate::parser::CursorShape;

impl Default for CursorView {
    fn default() -> CursorView {
        CursorView {
            row: 0,
            col: 0,
            pending_wrap: false,
            shape: CursorShape::Block,
            visible: true,
            blinking: false,
            colour: None,
        }
    }
}

/// The cursor on a frame: inside the grid, in frame coordinates.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CursorCell {
    /// Frame row.
    pub row: usize,
    /// Frame column.
    pub col: usize,
    /// Block, underline or bar.
    pub shape: CursorShape,
    /// Shown.
    pub visible: bool,
    /// Blinks.
    pub blinking: bool,
    /// A wrap is pending after the last column.
    pub pending_wrap: bool,
}

/// The modes a renderer reads; `sync_output` is informational (the widget decides before `begin`).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct FrameModes {
    /// DECSCNM: swap the default colours when drawing.
    pub reverse_video: bool,
    /// Some mouse-tracking mode is on.
    pub mouse_tracking: bool,
    /// The alternate screen is active.
    pub alt_screen: bool,
    /// Synchronized output (mode 2026) is set.
    pub sync_output: bool,
}

/// The side state `begin` reads, handed out by the facade under the same lock hold as the rows.
#[derive(Clone, Copy, Debug)]
pub struct SideState<'a> {
    /// The cursor.
    pub cursor: CursorView,
    /// Colours; the frame keeps a copy and replaces it when `colours_gen` moves.
    pub colours: &'a Colours,
    /// The modes.
    pub modes: FrameModes,
    /// Cell size in device pixels, for the renderer.
    pub cell_px: (u32, u32),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Rgb;

    #[test]
    fn the_defaults_are_a_visible_block_cursor_and_generation_zero() {
        let cursor = CursorView::default();
        assert_eq!((cursor.row, cursor.col), (0, 0));
        assert!(cursor.visible && !cursor.blinking && !cursor.pending_wrap);
        assert_eq!(cursor.shape, CursorShape::Block);
        let colours = Colours::default();
        assert_eq!(colours.colours_gen, 0);
        assert_eq!(colours.palette_set, [0; 4]);
        assert_eq!(
            FrameModes::default(),
            FrameModes {
                reverse_video: false,
                mouse_tracking: false,
                alt_screen: false,
                sync_output: false,
            }
        );
    }

    #[test]
    fn colours_compare_by_value() {
        let mut a = Colours::default();
        let b = a.clone();
        assert_eq!(a, b);
        a.palette[1] = Rgb::new(1, 2, 3);
        assert_ne!(a, b);
    }
}
