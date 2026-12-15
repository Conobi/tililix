//! The pane's mouse state: the held-button set and the motion-dedup cell.

use super::types::{GridCell, MouseButton};

/// Buttons in held-bit order, which is GDK's order for buttons 1 to 9.
const HELD_ORDER: [MouseButton; 9] = [
    MouseButton::Left,
    MouseButton::Middle,
    MouseButton::Right,
    MouseButton::Four,
    MouseButton::Five,
    MouseButton::Six,
    MouseButton::Seven,
    MouseButton::Eight,
    MouseButton::Nine,
];

/// Motion-dedup cell and the set of buttons the toolkit holds; owned by the pane's input
/// object and updated only by [`encode_mouse`](super::encode_mouse).
///
/// The set mirrors the toolkit, not the program's mode: it changes for every press and
/// release, even when the tracking mode reports nothing. `Unknown`, `Ten` and `Eleven` are
/// never inserted.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct MouseState {
    last_cell: Option<GridCell>,
    held: u16,
}

impl MouseState {
    /// The empty state, same as `Default`.
    pub const fn new() -> Self {
        Self {
            last_cell: None,
            held: 0,
        }
    }

    /// Forgets the dedup cell, not the held set. The host calls it when the tracking mode,
    /// the format or the pane size changes.
    pub fn reset(&mut self) {
        self.last_cell = None;
    }

    /// Removes a button without reporting it, for a release the program no longer tracks.
    pub fn forget(&mut self, button: MouseButton) {
        self.release(button);
    }

    /// True when the toolkit holds `button`.
    pub fn is_held(&self, button: MouseButton) -> bool {
        button.held_bit().is_some_and(|bit| self.held & bit != 0)
    }

    /// True when any button is held.
    pub fn any_held(&self) -> bool {
        self.held != 0
    }

    /// The held button with the lowest GDK number, the one the host reports on motion.
    pub fn lowest_held(&self) -> Option<MouseButton> {
        let index = usize::try_from(self.held.trailing_zeros()).ok()?;
        HELD_ORDER.get(index).copied()
    }

    /// The cell of the last event that reached the format step (the dedup cell).
    pub fn last_cell(&self) -> Option<GridCell> {
        self.last_cell
    }

    pub(super) fn press(&mut self, button: MouseButton) {
        if let Some(bit) = button.held_bit() {
            self.held |= bit;
        }
    }

    pub(super) fn release(&mut self, button: MouseButton) {
        if let Some(bit) = button.held_bit() {
            self.held &= !bit;
        }
    }

    pub(super) fn set_last_cell(&mut self, cell: GridCell) {
        self.last_cell = Some(cell);
    }
}
