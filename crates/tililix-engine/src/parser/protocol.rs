//! Value types shared by the actions and the behaviour layer, one definition each.
//!
//! `Scheme`, `ModeState`, `Da1`, `ColourSlot`, `HostText`, `Notification` and `ProgressState` live in
//! `effects` (the reply writer needed them first); they are re-exported here so behaviour code has one
//! import path for everything the parser hands over.

pub use crate::effects::{
    ColourSlot, Da1, HostText, ModeState, Notification, ProgressState, Scheme,
};

/// A character set a G slot can designate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharsetId {
    /// US ASCII (`B`).
    Ascii,
    /// British, `#` is the pound sign (`A`).
    British,
    /// DEC special graphics, line drawing (`0`).
    DecSpecial,
}

/// One of the four graphic-set slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GSlot {
    /// G0.
    G0,
    /// G1.
    G1,
    /// G2.
    G2,
    /// G3.
    G3,
}

/// The shape part of a DECSCUSR style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    /// Filled cell.
    Block,
    /// Line under the cell.
    Underline,
    /// Vertical bar.
    Bar,
}

/// Which display DECSASD directs output to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusDisplay {
    /// The main display.
    Main,
    /// The host-writable status line (its output is discarded).
    StatusLine,
}

/// The region an erase-in-display clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EraseDisplay {
    /// From the cursor to the end (0).
    Below,
    /// From the start to the cursor (1).
    Above,
    /// The whole screen (2).
    All,
    /// The scrollback (3).
    Scrollback,
    /// Scroll the screen into history, then clear it (22, Kitty).
    ScrollThenClear,
}

/// The region an erase-in-line clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EraseLine {
    /// From the cursor to the end (0).
    Right,
    /// From the start to the cursor (1).
    Left,
    /// The whole line (2).
    All,
    /// Right, but not while a wrap is pending. The decoder never yields it: libghostty rejects `CSI 4 K`.
    RightUnlessPendingWrap,
}

/// A colour with 8-bit channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// Builds a colour from its channels.
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }
}
