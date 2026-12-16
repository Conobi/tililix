//! Raw FFI bindings for libghostty-vt.
//!
//! Hand-written `extern "C"` declarations for the subset of the libghostty-vt
//! C API that tililix-vt needs, and the safe functions that wrap each call.
//! All handles are represented as opaque pointers and must only be used
//! through the safe types in other modules.
//!
//! # Safety
//!
//! This module is the **only** place where `unsafe` code is allowed in the
//! crate: the crate root denies `unsafe_code` and only this module is exempt.
//! The `extern` functions and the wrappers taking raw handles are
//! crate-private; a wrapper's "caller contract" (a live handle) is upheld by
//! the type that owns the handle. Other crates see only the constants and
//! types.

#![allow(non_camel_case_types, dead_code)]

use crate::callbacks::CallbackState;
use std::os::raw::{c_char, c_void};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Result type
// ---------------------------------------------------------------------------

/// Result code returned by libghostty-vt functions.
pub type GhosttyResult = i32;

/// Operation completed successfully.
pub const GHOSTTY_SUCCESS: GhosttyResult = 0;
/// Operation failed due to allocation failure.
pub const GHOSTTY_OUT_OF_MEMORY: GhosttyResult = -1;
/// Operation failed due to invalid value.
pub const GHOSTTY_INVALID_VALUE: GhosttyResult = -2;
/// Operation failed because the provided buffer was too small.
pub const GHOSTTY_OUT_OF_SPACE: GhosttyResult = -3;
/// A queried value is unset (e.g. an unlimited scrollback limit).
pub const GHOSTTY_NO_VALUE: GhosttyResult = -4;

// ---------------------------------------------------------------------------
// Opaque handles
// ---------------------------------------------------------------------------

/// Opaque terminal handle.
#[repr(C)]
pub struct GhosttyTerminalOpaque {
    _private: [u8; 0],
}
/// Terminal handle pointer.
pub type GhosttyTerminal = *mut GhosttyTerminalOpaque;

/// Opaque render state handle.
#[repr(C)]
pub struct GhosttyRenderStateOpaque {
    _private: [u8; 0],
}
/// Render state handle pointer.
pub type GhosttyRenderState = *mut GhosttyRenderStateOpaque;

/// Opaque row iterator handle.
#[repr(C)]
pub struct GhosttyRenderStateRowIteratorOpaque {
    _private: [u8; 0],
}
/// Row iterator handle pointer.
pub type GhosttyRenderStateRowIterator = *mut GhosttyRenderStateRowIteratorOpaque;

/// Opaque row cells handle.
#[repr(C)]
pub struct GhosttyRenderStateRowCellsOpaque {
    _private: [u8; 0],
}
/// Row cells handle pointer.
pub type GhosttyRenderStateRowCells = *mut GhosttyRenderStateRowCellsOpaque;

/// Opaque handle to a render-state image iterator.
#[repr(C)]
pub struct GhosttyRenderStateImageIteratorOpaque {
    _private: [u8; 0],
}
/// Render-state image iterator pointer.
pub type GhosttyRenderStateImageIterator = *mut GhosttyRenderStateImageIteratorOpaque;

// ---------------------------------------------------------------------------
// String
// ---------------------------------------------------------------------------

/// Borrowed byte string (pointer + length).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyString {
    /// Pointer to the string bytes.
    pub ptr: *const u8,
    /// Length of the string in bytes.
    pub len: usize,
}

// ---------------------------------------------------------------------------
// Color types
// ---------------------------------------------------------------------------

/// RGB color value (8 bits per channel).
#[repr(C)]
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq)]
pub struct GhosttyColorRgb {
    /// Red component (0-255).
    pub r: u8,
    /// Green component (0-255).
    pub g: u8,
    /// Blue component (0-255).
    pub b: u8,
}

/// Palette color index (0-255).
pub type GhosttyColorPaletteIndex = u8;

/// A caller-provided buffer for codepoints (`GhosttyCodepointBuffer`): the
/// library writes up to `cap` of them and sets `len` to the total, whether
/// or not they all fit.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyCodepointBuffer {
    pub ptr: *mut u32,
    pub cap: usize,
    pub len: usize,
}

/// A render-state row's identity across updates (`GhosttyRenderStateRowId`).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyRenderStateRowId {
    pub bits: [u64; 2],
}

// ---------------------------------------------------------------------------
// Style types
// ---------------------------------------------------------------------------

/// Style color tag saying which [`GhosttyStyleColorValue`] field is active.
///
/// C writes it, so it is a plain byte: a tag from a newer library stays
/// representable (a Rust enum would make it undefined behaviour) and reads
/// as "no colour".
pub type GhosttyStyleColorTag = u8;
/// No color set (use default).
pub const GHOSTTY_STYLE_COLOR_NONE: GhosttyStyleColorTag = 0;
/// Palette index color.
pub const GHOSTTY_STYLE_COLOR_PALETTE: GhosttyStyleColorTag = 1;
/// Direct RGB color.
pub const GHOSTTY_STYLE_COLOR_RGB: GhosttyStyleColorTag = 2;

/// `GhosttySgrUnderline` values (`sgr.h`), carried in `GhosttyStyle::underline`.
pub const GHOSTTY_SGR_UNDERLINE_NONE: i32 = 0;
pub const GHOSTTY_SGR_UNDERLINE_SINGLE: i32 = 1;
pub const GHOSTTY_SGR_UNDERLINE_DOUBLE: i32 = 2;
pub const GHOSTTY_SGR_UNDERLINE_CURLY: i32 = 3;
pub const GHOSTTY_SGR_UNDERLINE_DOTTED: i32 = 4;
pub const GHOSTTY_SGR_UNDERLINE_DASHED: i32 = 5;

/// Style color value union (3 bytes).
#[repr(C)]
#[derive(Copy, Clone)]
pub union GhosttyStyleColorValue {
    /// Palette index (valid when tag is Palette).
    pub palette: GhosttyColorPaletteIndex,
    /// Direct RGB color (valid when tag is Rgb).
    pub rgb: GhosttyColorRgb,
}

/// Tagged union for a style color.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct GhosttyStyleColor {
    /// Tag indicating which union variant is active.
    pub tag: GhosttyStyleColorTag,
    /// Color value.
    pub value: GhosttyStyleColorValue,
}

impl GhosttyStyleColor {
    /// Whether a palette or RGB colour is set; `NONE` and unknown tags are not.
    pub fn is_set(&self) -> bool {
        matches!(
            self.tag,
            GHOSTTY_STYLE_COLOR_PALETTE | GHOSTTY_STYLE_COLOR_RGB
        )
    }
}

/// Bit set of the boolean SGR attributes plus the underline kind
/// (`GhosttyStyleFlags`).
pub type GhosttyStyleFlags = u16;
pub const GHOSTTY_STYLE_FLAG_BOLD: GhosttyStyleFlags = 1 << 0;
pub const GHOSTTY_STYLE_FLAG_ITALIC: GhosttyStyleFlags = 1 << 1;
pub const GHOSTTY_STYLE_FLAG_FAINT: GhosttyStyleFlags = 1 << 2;
pub const GHOSTTY_STYLE_FLAG_BLINK: GhosttyStyleFlags = 1 << 3;
pub const GHOSTTY_STYLE_FLAG_INVERSE: GhosttyStyleFlags = 1 << 4;
pub const GHOSTTY_STYLE_FLAG_INVISIBLE: GhosttyStyleFlags = 1 << 5;
pub const GHOSTTY_STYLE_FLAG_STRIKETHROUGH: GhosttyStyleFlags = 1 << 6;
pub const GHOSTTY_STYLE_FLAG_OVERLINE: GhosttyStyleFlags = 1 << 7;
/// Bit position of the underline kind (a `GHOSTTY_SGR_UNDERLINE_*` value) in the flags.
pub const GHOSTTY_STYLE_UNDERLINE_SHIFT: u32 = 8;
/// The underline kind's bits in the flags.
pub const GHOSTTY_STYLE_UNDERLINE_MASK: GhosttyStyleFlags = 0x7 << GHOSTTY_STYLE_UNDERLINE_SHIFT;

/// Terminal cell style attributes: three colours and a flag word. All-zero
/// is the default style.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct GhosttyStyle {
    /// Foreground color.
    pub fg_color: GhosttyStyleColor,
    /// Background color.
    pub bg_color: GhosttyStyleColor,
    /// Underline color.
    pub underline_color: GhosttyStyleColor,
    /// Attribute bits, `GHOSTTY_STYLE_FLAG_*` plus the underline kind.
    pub flags: GhosttyStyleFlags,
    /// Reserved; always zero.
    pub reserved: u16,
}

impl Default for GhosttyStyle {
    fn default() -> Self {
        let none = GhosttyStyleColor {
            tag: GHOSTTY_STYLE_COLOR_NONE,
            value: GhosttyStyleColorValue {
                rgb: GhosttyColorRgb { r: 0, g: 0, b: 0 },
            },
        };
        Self {
            fg_color: none,
            bg_color: none,
            underline_color: none,
            flags: 0,
            reserved: 0,
        }
    }
}

impl GhosttyStyle {
    /// Whether every bit of `flag` (a `GHOSTTY_STYLE_FLAG_*`) is set.
    pub fn has(&self, flag: GhosttyStyleFlags) -> bool {
        self.flags & flag == flag
    }

    /// Sets or clears `flag` (a `GHOSTTY_STYLE_FLAG_*`).
    pub fn set(&mut self, flag: GhosttyStyleFlags, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    /// The underline kind, one of `GHOSTTY_SGR_UNDERLINE_*`.
    pub fn underline(&self) -> i32 {
        i32::from((self.flags & GHOSTTY_STYLE_UNDERLINE_MASK) >> GHOSTTY_STYLE_UNDERLINE_SHIFT)
    }

    /// Sets the underline kind (a `GHOSTTY_SGR_UNDERLINE_*` value of 0 to 7).
    pub fn set_underline(&mut self, kind: u8) {
        self.flags = (self.flags & !GHOSTTY_STYLE_UNDERLINE_MASK)
            | ((GhosttyStyleFlags::from(kind) << GHOSTTY_STYLE_UNDERLINE_SHIFT)
                & GHOSTTY_STYLE_UNDERLINE_MASK);
    }
}

// ---------------------------------------------------------------------------
// Terminal types
// ---------------------------------------------------------------------------

/// Scrollbar state for the terminal viewport.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyTerminalScrollbar {
    /// Total size of the scrollable area in rows.
    pub total: u64,
    /// Offset into the total area that the viewport is at.
    pub offset: u64,
    /// Length of the visible area in rows.
    pub len: u64,
}

// Terminal data types for ghostty_terminal_get().
pub const GHOSTTY_TERMINAL_DATA_COLS: i32 = 1;
pub const GHOSTTY_TERMINAL_DATA_ROWS: i32 = 2;
pub const GHOSTTY_TERMINAL_DATA_CURSOR_X: i32 = 3;
pub const GHOSTTY_TERMINAL_DATA_CURSOR_Y: i32 = 4;
pub const GHOSTTY_TERMINAL_DATA_CURSOR_PENDING_WRAP: i32 = 5;
pub const GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN: i32 = 6;
pub const GHOSTTY_TERMINAL_DATA_CURSOR_VISIBLE: i32 = 7;
/// The active screen's Kitty keyboard flags (`GhosttyKittyKeyFlags`, a `uint8_t`).
pub const GHOSTTY_TERMINAL_DATA_KITTY_KEYBOARD_FLAGS: i32 = 8;
pub const GHOSTTY_TERMINAL_DATA_SCROLLBAR: i32 = 9;
pub const GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING: i32 = 11;
pub const GHOSTTY_TERMINAL_DATA_TITLE: i32 = 12;
pub const GHOSTTY_TERMINAL_DATA_PWD: i32 = 13;
pub const GHOSTTY_TERMINAL_DATA_TOTAL_ROWS: i32 = 14;
pub const GHOSTTY_TERMINAL_DATA_SCROLLBACK_ROWS: i32 = 15;
/// The active screen's selection (`GhosttySelection`); `GHOSTTY_NO_VALUE` without one.
pub const GHOSTTY_TERMINAL_DATA_SELECTION: i32 = 31;
pub const GHOSTTY_TERMINAL_DATA_WIDTH_PX: i32 = 16;
pub const GHOSTTY_TERMINAL_DATA_HEIGHT_PX: i32 = 17;
pub const GHOSTTY_TERMINAL_DATA_SCROLLBACK_MAX_BYTES: i32 = 34;
pub const GHOSTTY_TERMINAL_DATA_SCROLLBACK_MAX_LINES: i32 = 35;
pub const GHOSTTY_TERMINAL_DATA_MODE: i32 = 37;
/// Effective colours: an OSC override, else the default (`GhosttyColorRgb`).
pub const GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND: i32 = 18;
pub const GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND: i32 = 19;
pub const GHOSTTY_TERMINAL_DATA_COLOR_CURSOR: i32 = 20;
/// Current palette, OSC 4 overrides included (`GhosttyColorRgb[256]`).
pub const GHOSTTY_TERMINAL_DATA_COLOR_PALETTE: i32 = 21;
/// Defaults only, ignoring OSC overrides.
#[cfg(test)]
pub const GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND_DEFAULT: i32 = 22;
#[cfg(test)]
pub const GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND_DEFAULT: i32 = 23;
pub const GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT: i32 = 25;

// Terminal option types for ghostty_terminal_set().
pub const GHOSTTY_TERMINAL_OPT_USERDATA: i32 = 1;
pub const GHOSTTY_TERMINAL_OPT_WRITE_PTY: i32 = 2;
pub const GHOSTTY_TERMINAL_OPT_BELL: i32 = 3;
pub const GHOSTTY_TERMINAL_OPT_XTVERSION: i32 = 5;
pub const GHOSTTY_TERMINAL_OPT_TITLE_CHANGED: i32 = 6;
pub const GHOSTTY_TERMINAL_OPT_SIZE: i32 = 7;
pub const GHOSTTY_TERMINAL_OPT_DEVICE_ATTRIBUTES: i32 = 9;
pub const GHOSTTY_TERMINAL_OPT_PWD: i32 = 11;
/// Default dynamic colours (`GhosttyColorRgb*`, NULL clears).
pub const GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND: i32 = 12;
pub const GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND: i32 = 13;
pub const GHOSTTY_TERMINAL_OPT_COLOR_CURSOR: i32 = 14;
/// Default palette (`GhosttyColorRgb[256]*`, NULL restores the stock one).
pub const GHOSTTY_TERMINAL_OPT_COLOR_PALETTE: i32 = 15;
/// Cursor style DECSCUSR 0 resets to (`GhosttyCursorStyle*`, NULL = block).
pub const GHOSTTY_TERMINAL_OPT_DEFAULT_CURSOR_STYLE: i32 = 23;
/// Whether that default cursor blinks (`bool*`, NULL = steady).
pub const GHOSTTY_TERMINAL_OPT_DEFAULT_CURSOR_BLINK: i32 = 24;
pub const GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES: i32 = 28;
/// Terminfo entry name answered to XTGETTCAP `TN` (`GhosttyString*`, copied; at most 128 bytes).
pub const GHOSTTY_TERMINAL_OPT_TERMINFO_NAME: i32 = 38;
pub const GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES: i32 = 29;
/// `GhosttyTerminalScrollbackBytesMode`: the byte cap bounds the uncompressed size.
pub const GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_LOGICAL: i32 = 0;
/// `GhosttyTerminalScrollbackBytesMode`: the byte cap bounds what pages really take.
pub const GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_STORED: i32 = 1;
pub const GHOSTTY_TERMINAL_OPT_SCROLLBACK_BYTES_MODE: i32 = 49;
pub const GHOSTTY_TERMINAL_OPT_SCROLLBACK_RESIDENT_BUDGET: i32 = 50;
/// Reflow only the newest pages on a column resize (`bool*`; NULL restores off).
pub const GHOSTTY_TERMINAL_OPT_LAZY_REFLOW: i32 = 51;
/// Answer DECRQCRA checksum requests (`bool*`; NULL or false disables). Harness only.
#[cfg(feature = "oracle-checksum")]
pub const GHOSTTY_TERMINAL_OPT_XT_CHECKSUM_REPORT: i32 = 45;
/// The XTCHECKSUM bits DECRQCRA uses after a reset (`uint8_t*`, 0..=31). Harness only.
#[cfg(feature = "oracle-checksum")]
pub const GHOSTTY_TERMINAL_OPT_XT_CHECKSUM_EXTENSION: i32 = 46;
/// `GhosttyTerminalData`: the lazy reflow state (`GhosttyTerminalReflowState`, sized).
pub const GHOSTTY_TERMINAL_DATA_REFLOW_STATE: i32 = 44;
/// `GhosttyTerminalReflowStepState`: stale history remains.
pub const GHOSTTY_TERMINAL_REFLOW_STEP_STATE_PENDING: i32 = 0;
/// `GhosttyTerminalReflowStepState`: no stale history remains.
pub const GHOSTTY_TERMINAL_REFLOW_STEP_STATE_IDLE: i32 = 1;
/// Bytes the primary screen's pages count against a stored cap (`size_t`).
pub const GHOSTTY_TERMINAL_DATA_SCROLLBACK_STORED_BYTES: i32 = 43;
pub const GHOSTTY_TERMINAL_OPT_DESKTOP_NOTIFICATION: i32 = 30;
pub const GHOSTTY_TERMINAL_OPT_PROGRESS_REPORT: i32 = 31;
/// Clipboard write callback (`GhosttyTerminalClipboardWriteFn`).
pub const GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE: i32 = 27;
/// OSC 5522 write cap in decoded bytes (`size_t*`; NULL restores 64 MiB).
pub const GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE_MAX_BYTES: i32 = 40;
/// Reads the OSC 5522 write cap (`size_t`).
pub const GHOSTTY_TERMINAL_DATA_CLIPBOARD_WRITE_MAX_BYTES: i32 = 40;
/// `GhosttyTerminalData`: the memory the terminal holds (`GhosttyTerminalMemoryUsage`, sized).
pub const GHOSTTY_TERMINAL_DATA_MEMORY_USAGE: i32 = 42;

/// `GhosttyTerminalCompressionMode`: one bounded step for idle scheduling.
pub const GHOSTTY_TERMINAL_COMPRESSION_MODE_INCREMENTAL: i32 = 0;
/// `GhosttyTerminalCompressionMode`: one synchronous scan; can stall on large history.
pub const GHOSTTY_TERMINAL_COMPRESSION_MODE_FULL: i32 = 1;
/// `GhosttyTerminalCompressionResult`: this target cannot reclaim memory.
pub const GHOSTTY_TERMINAL_COMPRESSION_RESULT_UNSUPPORTED: i32 = 0;
/// `GhosttyTerminalCompressionResult`: more incremental work remains.
pub const GHOSTTY_TERMINAL_COMPRESSION_RESULT_PENDING: i32 = 1;
/// `GhosttyTerminalCompressionResult`: no continuation until the activity token changes.
pub const GHOSTTY_TERMINAL_COMPRESSION_RESULT_COMPLETE: i32 = 2;
/// Clipboard read callback (`GhosttyTerminalClipboardReadFn`); installing it
/// also makes DECRQM `?5522` report the mode.
pub const GHOSTTY_TERMINAL_OPT_CLIPBOARD_READ: i32 = 39;
/// Sets the active screen's selection (`const GhosttySelection*`, copied into
/// tracked pins during the call; NULL clears).
pub const GHOSTTY_TERMINAL_OPT_SELECTION: i32 = 22;

// `GhosttyClipboardLocation`.
pub const GHOSTTY_CLIPBOARD_LOCATION_STANDARD: i32 = 0;
pub const GHOSTTY_CLIPBOARD_LOCATION_SELECTION: i32 = 1;
pub const GHOSTTY_CLIPBOARD_LOCATION_PRIMARY: i32 = 2;

// `GhosttyClipboardWriteResult` (OSC 5522: DONE, EPERM, EINVAL).
pub const GHOSTTY_CLIPBOARD_WRITE_RESULT_SUCCESS: i32 = 0;
pub const GHOSTTY_CLIPBOARD_WRITE_RESULT_DENIED: i32 = 1;
pub const GHOSTTY_CLIPBOARD_WRITE_RESULT_INVALID_DATA: i32 = 4;

// Cell/row types.
/// Opaque cell value (packed u64).
pub type GhosttyCell = u64;
/// Opaque row value (packed u64).
pub type GhosttyRow = u64;
/// `ghostty_row_get` key for the soft-wrap flag (`bool`); `GhosttyRowData`
/// in `include/ghostty/vt/screen.h`.
pub const GHOSTTY_ROW_DATA_WRAP: i32 = 1;

// Cell data types for ghostty_cell_get().
pub const GHOSTTY_CELL_DATA_CODEPOINT: i32 = 1;
pub const GHOSTTY_CELL_DATA_CONTENT_TAG: i32 = 2;
pub const GHOSTTY_CELL_DATA_WIDE: i32 = 3;
pub const GHOSTTY_CELL_DATA_HAS_TEXT: i32 = 4;
/// `ghostty_cell_get` key for "the cell has an OSC 8 link" (`bool`).
pub const GHOSTTY_CELL_DATA_HAS_HYPERLINK: i32 = 7;

// Cell content tags.
pub const GHOSTTY_CELL_CONTENT_CODEPOINT: i32 = 0;
pub const GHOSTTY_CELL_CONTENT_CODEPOINT_GRAPHEME: i32 = 1;

// Cell wide values.
pub const GHOSTTY_CELL_WIDE_NARROW: i32 = 0;
pub const GHOSTTY_CELL_WIDE_WIDE: i32 = 1;
pub const GHOSTTY_CELL_WIDE_SPACER_TAIL: i32 = 2;
pub const GHOSTTY_CELL_WIDE_SPACER_HEAD: i32 = 3;

// Render state data types.
pub const GHOSTTY_RENDER_STATE_DATA_COLS: i32 = 1;
pub const GHOSTTY_RENDER_STATE_DATA_ROWS: i32 = 2;
pub const GHOSTTY_RENDER_STATE_DATA_DIRTY: i32 = 3;
pub const GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR: i32 = 4;
pub const GHOSTTY_RENDER_STATE_DATA_CURSOR_VISIBLE: i32 = 11;
pub const GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_HAS_VALUE: i32 = 14;
pub const GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_X: i32 = 15;
pub const GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_Y: i32 = 16;
pub const GHOSTTY_RENDER_STATE_DATA_COLOR_CURSOR: i32 = 7;
pub const GHOSTTY_RENDER_STATE_DATA_COLOR_CURSOR_HAS_VALUE: i32 = 8;
pub const GHOSTTY_RENDER_STATE_DATA_CURSOR_VISUAL_STYLE: i32 = 10;
pub const GHOSTTY_RENDER_STATE_DATA_CURSOR_BLINKING: i32 = 12;
pub const GHOSTTY_RENDER_STATE_DATA_COLORS: i32 = 19;

// Cursor visual style enum values (returned by CURSOR_VISUAL_STYLE).
pub const GHOSTTY_CURSOR_STYLE_BAR: i32 = 0;
pub const GHOSTTY_CURSOR_STYLE_BLOCK: i32 = 1;
pub const GHOSTTY_CURSOR_STYLE_UNDERLINE: i32 = 2;
pub const GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW: i32 = 3;

// Render state dirty values.
pub const GHOSTTY_RENDER_STATE_DIRTY_FALSE: i32 = 0;

// Render state options.
pub const GHOSTTY_RENDER_STATE_OPT_DIRTY: i32 = 1;

// Row data types for ghostty_render_state_row_get().
pub const GHOSTTY_RENDER_STATE_ROW_DATA_DIRTY: i32 = 1;
pub const GHOSTTY_RENDER_STATE_ROW_DATA_RAW: i32 = 2;
pub const GHOSTTY_RENDER_STATE_ROW_DATA_CELLS: i32 = 3;
/// `GhosttyRenderStateRowSelection`: the row's selected columns; `GHOSTTY_NO_VALUE` when none.
pub const GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION: i32 = 4;
/// `GhosttyRenderStateRowId` (two `uint64_t`): the row's identity across updates.
pub const GHOSTTY_RENDER_STATE_ROW_DATA_ID: i32 = 7;

// Row options.
pub const GHOSTTY_RENDER_STATE_ROW_OPT_DIRTY: i32 = 1;

// Row cells data types.
pub const GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW: i32 = 1;
pub const GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE: i32 = 2;
pub const GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_LEN: i32 = 3;
pub const GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF: i32 = 4;
pub const GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR: i32 = 5;
pub const GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR: i32 = 6;

// ---------------------------------------------------------------------------
// Point types
// ---------------------------------------------------------------------------

/// A coordinate in the terminal grid.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyPointCoordinate {
    /// Column (0-indexed).
    pub x: u16,
    /// Row (0-indexed).
    pub y: u32,
}

/// Point value union.
#[repr(C)]
#[derive(Copy, Clone)]
pub union GhosttyPointValue {
    /// Coordinate value.
    pub coordinate: GhosttyPointCoordinate,
    /// Padding for ABI compatibility.
    pub _padding: [u64; 2],
}

/// Tagged union for a point in the terminal grid.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct GhosttyPoint {
    /// Tag indicating coordinate system.
    pub tag: i32,
    /// Point value.
    pub value: GhosttyPointValue,
}

/// Active area coordinate system.
pub const GHOSTTY_POINT_TAG_ACTIVE: i32 = 0;
/// Viewport coordinate system.
pub const GHOSTTY_POINT_TAG_VIEWPORT: i32 = 1;
/// Full screen including scrollback: row 0 is the oldest scrollback row.
pub const GHOSTTY_POINT_TAG_SCREEN: i32 = 2;
/// Scrollback history only (before the active area).
pub const GHOSTTY_POINT_TAG_HISTORY: i32 = 3;

// ---------------------------------------------------------------------------
// Grid reference
// ---------------------------------------------------------------------------

/// A resolved reference to a terminal cell position, valid until the
/// terminal next changes.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct GhosttyGridRef {
    /// Internal node pointer.
    pub node: *mut c_void,
    /// Column position.
    pub x: u16,
    /// Row position.
    pub y: u16,
}

impl GhosttyGridRef {
    /// A reference to nothing: the starting value of an out-parameter.
    pub fn empty() -> Self {
        Self {
            node: std::ptr::null_mut(),
            x: 0,
            y: 0,
        }
    }
}

/// A linear range between two untracked grid refs (inclusive), valid only
/// until the next terminal change.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct GhosttySelection {
    pub start: GhosttyGridRef,
    pub end: GhosttyGridRef,
    pub rectangle: bool,
}

// ---------------------------------------------------------------------------
// Render state colors (sized-struct pattern)
// ---------------------------------------------------------------------------

/// Render-state color information.
///
/// Sized struct: `size` must be set to `size_of::<Self>()`.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct GhosttyRenderStateColors {
    /// Size of this struct in bytes.
    pub size: usize,
    /// Default background color.
    pub background: GhosttyColorRgb,
    /// Default foreground color.
    pub foreground: GhosttyColorRgb,
    /// Cursor color (only valid if cursor_has_value is true).
    pub cursor: GhosttyColorRgb,
    /// Whether cursor color is explicitly set.
    pub cursor_has_value: bool,
    /// Active 256-color palette.
    pub palette: [GhosttyColorRgb; 256],
}

impl GhosttyRenderStateColors {
    /// Create a zeroed colors struct with the `size` field set.
    pub fn init_sized() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.size = std::mem::size_of::<Self>();
        s
    }
}

/// Memory held by a terminal (sized struct, `GHOSTTY_TERMINAL_DATA_MEMORY_USAGE`).
///
/// Each screen has its own `primary_` and `alternate_` set; `resident_bytes`
/// is physical memory and already counts a compressed page's compressed size.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyTerminalMemoryUsage {
    pub size: usize,
    pub compression_supported: bool,
    pub primary_pages: u64,
    pub primary_virtual_bytes: u64,
    pub primary_resident_bytes: u64,
    pub primary_compressed_pages: u64,
    pub primary_compressed_bytes: u64,
    pub primary_image_bytes: u64,
    pub alternate_pages: u64,
    pub alternate_virtual_bytes: u64,
    pub alternate_resident_bytes: u64,
    pub alternate_compressed_pages: u64,
    pub alternate_compressed_bytes: u64,
    pub alternate_image_bytes: u64,
}

impl GhosttyTerminalMemoryUsage {
    /// A zeroed struct with `size` set, as the library requires before a read.
    pub fn init_sized() -> Self {
        // SAFETY: integers and `bool` are valid all-zero.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.size = std::mem::size_of::<Self>();
        s
    }
}

/// What one reflow step did (sized struct, filled by `ghostty_terminal_reflow_step`).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyTerminalReflowResult {
    pub size: usize,
    /// A `GHOSTTY_TERMINAL_REFLOW_STEP_STATE_*` value.
    pub state: i32,
    pub rows_reflowed: u64,
    pub rows_delta: i64,
    pub viewport_changed: bool,
}

impl GhosttyTerminalReflowResult {
    /// A zeroed struct with `size` set, as the library requires before a step.
    pub fn init_sized() -> Self {
        // SAFETY: integers and `bool` are valid all-zero.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.size = std::mem::size_of::<Self>();
        s
    }
}

/// The lazy reflow state of the primary screen (sized struct,
/// `GHOSTTY_TERMINAL_DATA_REFLOW_STATE`).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyTerminalReflowState {
    pub size: usize,
    pub stale_rows: u64,
    pub resize_generation: u64,
    pub layout_generation: u64,
    pub viewport_stale: bool,
}

impl GhosttyTerminalReflowState {
    /// A zeroed struct with `size` set, as the library requires before a read.
    pub fn init_sized() -> Self {
        // SAFETY: integers and `bool` are valid all-zero.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.size = std::mem::size_of::<Self>();
        s
    }
}

/// `GhosttyTerminalData`: the line counters (`GhosttyTerminalLineState`, sized).
pub const GHOSTTY_TERMINAL_DATA_LINE_STATE: i32 = 45;
/// The `screen_row` of a cell whose row was pruned, and the start row of a line
/// that cannot be located.
pub const GHOSTTY_ROW_PRUNED: u64 = 0xFFFF_FFFF_FFFF_FFFF;

/// One change to the lines of the history (`ghostty_terminal_line_edits`).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyLineEdit {
    pub seq: u64,
    pub first_line: u64,
    /// Lines rewritten from `first_line`; zero with `first_line == 0` marks
    /// lost edits.
    pub lines: u64,
}

/// The line counters of the primary screen (sized struct,
/// `GHOSTTY_TERMINAL_DATA_LINE_STATE`).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyTerminalLineState {
    pub size: usize,
    pub first_line: u64,
    pub end_line: u64,
    pub rows_pruned: u64,
    pub history_rows: u64,
    pub edit_seq: u64,
    pub edits_overflowed: bool,
    pub index_ready: bool,
}

impl GhosttyTerminalLineState {
    /// A zeroed struct with `size` set, as the library requires before a read.
    pub fn init_sized() -> Self {
        // SAFETY: integers and `bool` are valid all-zero.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.size = std::mem::size_of::<Self>();
        s
    }
}

/// Where `ghostty_terminal_read_lines` goes on inside an unfinished line; all
/// zero starts a line at its beginning.
#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct GhosttyLineResume {
    pub row: u64,
    pub blanks: usize,
    pub skip: u64,
}

/// What `ghostty_terminal_read_lines` did.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyLineRead {
    pub lines: u64,
    pub bytes: u64,
    pub next_line: u64,
    pub rows_formatted: u64,
    pub next: GhosttyLineResume,
    pub reached_end: bool,
    pub page_boundary: bool,
}

/// Where a byte of a line's text is on screen (`ghostty_terminal_locate_bytes`).
#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct GhosttyLineCell {
    pub screen_row: u64,
    pub col: u32,
}

/// Where `ghostty_terminal_locate_bytes` goes on after stopping short; all zero
/// starts at the line's beginning.
#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct GhosttyLocateResume {
    pub row: u64,
    pub byte_base: u64,
    pub blanks: usize,
}

/// What `ghostty_terminal_locate_bytes` achieved.
#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct GhosttyLocateResult {
    pub located: usize,
    pub complete: bool,
    pub next: GhosttyLocateResume,
}

// ---------------------------------------------------------------------------
// Device attributes types
// ---------------------------------------------------------------------------

/// Primary device attributes (DA1).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyDeviceAttributesPrimary {
    /// Conformance level.
    pub conformance_level: u16,
    /// Feature codes.
    pub features: [u16; 64],
    /// Number of valid feature entries.
    pub num_features: usize,
}

/// Secondary device attributes (DA2).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyDeviceAttributesSecondary {
    /// Device type identifier.
    pub device_type: u16,
    /// Firmware version.
    pub firmware_version: u16,
    /// ROM cartridge number.
    pub rom_cartridge: u16,
}

/// Tertiary device attributes (DA3).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyDeviceAttributesTertiary {
    /// Unit ID.
    pub unit_id: u32,
}

/// Combined device attributes for all three DA levels.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyDeviceAttributes {
    /// Primary (DA1).
    pub primary: GhosttyDeviceAttributesPrimary,
    /// Secondary (DA2).
    pub secondary: GhosttyDeviceAttributesSecondary,
    /// Tertiary (DA3).
    pub tertiary: GhosttyDeviceAttributesTertiary,
}

/// Size report response structure.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttySizeReportSize {
    /// Terminal row count.
    pub rows: u16,
    /// Terminal column count.
    pub columns: u16,
    /// Cell width in pixels.
    pub cell_width: u32,
    /// Cell height in pixels.
    pub cell_height: u32,
}

// DA conformance levels.
pub const GHOSTTY_DA_CONFORMANCE_VT220: u16 = 62;

// DA feature codes.
pub const GHOSTTY_DA_FEATURE_COLUMNS_132: u16 = 1;
pub const GHOSTTY_DA_FEATURE_SELECTIVE_ERASE: u16 = 6;
pub const GHOSTTY_DA_FEATURE_ANSI_COLOR: u16 = 22;
/// DA1 feature: clipboard access through OSC 52.
pub const GHOSTTY_DA_FEATURE_CLIPBOARD: u16 = 52;

// DA2 device types.
pub const GHOSTTY_DA_DEVICE_TYPE_VT220: u16 = 1;

// ---------------------------------------------------------------------------
// Scroll viewport types
// ---------------------------------------------------------------------------

/// `GhosttyTerminalScrollViewportTag`: scroll to the top of scrollback.
pub const GHOSTTY_TERMINAL_SCROLL_VIEWPORT_TOP: i32 = 0;
/// Scroll to the bottom (active area).
pub const GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM: i32 = 1;
/// Scroll by a delta amount.
pub const GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA: i32 = 2;
/// Scroll so a screen row is the viewport's first.
pub const GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW: i32 = 3;
/// Scroll by a number of shell prompts (negative = up).
pub const GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA_PROMPT: i32 = 4;

/// Scroll viewport value union.
#[repr(C)]
#[derive(Copy, Clone)]
pub union GhosttyTerminalScrollViewportValue {
    /// Scroll delta (negative = up, positive = down).
    pub delta: isize,
    /// Screen row to show first (`GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW`), in the row
    /// space of the scrollbar's `offset`.
    pub row: usize,
    /// Prompts to scroll by (`GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA_PROMPT`).
    pub delta_prompt: isize,
    /// Padding for ABI compatibility.
    pub _padding: [u64; 2],
}

/// Tagged union for scroll viewport behavior.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct GhosttyTerminalScrollViewport {
    /// Scroll behavior tag.
    pub tag: i32,
    /// Scroll value.
    pub value: GhosttyTerminalScrollViewportValue,
}

// ---------------------------------------------------------------------------
// Mode types
// ---------------------------------------------------------------------------

/// Packed 16-bit terminal mode.
pub type GhosttyMode = u16;

/// The type manifest the linked library reports for its own target: every
/// public type with its size, alignment and field offsets, as JSON.
///
/// Computed by Zig for the target the library was built for, so it is the
/// layout truth on architectures upstream publishes no golden for.
pub fn type_json() -> &'static str {
    // SAFETY: the library returns a NUL-terminated UTF-8 string that lives as long as the process.
    unsafe { std::ffi::CStr::from_ptr(ghostty_type_json()) }
        .to_str()
        .expect("the type manifest is UTF-8")
}

/// Construct a GhosttyMode from a mode value and ANSI flag.
pub const fn ghostty_mode_new(value: u16, ansi: bool) -> GhosttyMode {
    (value & 0x7FFF) | ((ansi as u16) << 15)
}

/// Focus reporting mode (DECSET 1004).
pub const GHOSTTY_MODE_FOCUS_EVENT: GhosttyMode = ghostty_mode_new(1004, false);

/// Bracketed paste mode (DECSET 2004).
pub const GHOSTTY_MODE_BRACKETED_PASTE: GhosttyMode = ghostty_mode_new(2004, false);

/// Application cursor keys (DECCKM, DEC private mode 1).
pub const GHOSTTY_MODE_CURSOR_KEYS: GhosttyMode = ghostty_mode_new(1, false);

/// Alternate scroll (DEC private mode 1007, on by default).
pub const GHOSTTY_MODE_ALTERNATE_SCROLL: GhosttyMode = ghostty_mode_new(1007, false);

/// Application keypad (DECKPAM, DEC private mode 66).
pub const GHOSTTY_MODE_KEYPAD_KEYS: GhosttyMode = ghostty_mode_new(66, false);

/// Backarrow key sends BS (DECBKM, DEC private mode 67).
pub const GHOSTTY_MODE_BACKARROW_KEY_MODE: GhosttyMode = ghostty_mode_new(67, false);

/// Keypad stays numeric whatever DECKPAM says (DEC private mode 1035, on by default).
pub const GHOSTTY_MODE_IGNORE_KEYPAD_WITH_NUMLOCK: GhosttyMode = ghostty_mode_new(1035, false);

/// Alt sends an ESC prefix (DEC private mode 1036, on by default).
pub const GHOSTTY_MODE_ALT_ESC_PREFIX: GhosttyMode = ghostty_mode_new(1036, false);

/// A mode and its value, as `GHOSTTY_TERMINAL_DATA_MODE` reads it
/// (`mode` in, `value` out). Frozen layout upstream.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyTerminalModeConfig {
    pub mode: GhosttyMode,
    pub value: bool,
}

// ---------------------------------------------------------------------------
// Focus types
// ---------------------------------------------------------------------------

/// Focus gained event.
pub const GHOSTTY_FOCUS_GAINED: i32 = 0;
/// Focus lost event.
pub const GHOSTTY_FOCUS_LOST: i32 = 1;

// ---------------------------------------------------------------------------
// Key encoder types
// ---------------------------------------------------------------------------

/// Opaque key encoder handle.
#[repr(C)]
pub struct GhosttyKeyEncoderOpaque {
    _private: [u8; 0],
}
/// Key encoder handle pointer.
pub type GhosttyKeyEncoder = *mut GhosttyKeyEncoderOpaque;

/// Opaque key event handle.
#[repr(C)]
pub struct GhosttyKeyEventOpaque {
    _private: [u8; 0],
}
/// Key event handle pointer.
pub type GhosttyKeyEvent = *mut GhosttyKeyEventOpaque;

/// Modifier bitmask type.
pub type GhosttyMods = u16;

pub const GHOSTTY_MODS_SHIFT: GhosttyMods = 1 << 0;
pub const GHOSTTY_MODS_CTRL: GhosttyMods = 1 << 1;
pub const GHOSTTY_MODS_ALT: GhosttyMods = 1 << 2;
pub const GHOSTTY_MODS_SUPER: GhosttyMods = 1 << 3;
pub const GHOSTTY_MODS_CAPS_LOCK: GhosttyMods = 1 << 4;
pub const GHOSTTY_MODS_NUM_LOCK: GhosttyMods = 1 << 5;
pub const GHOSTTY_MODS_SHIFT_SIDE: GhosttyMods = 1 << 6;
pub const GHOSTTY_MODS_CTRL_SIDE: GhosttyMods = 1 << 7;
pub const GHOSTTY_MODS_ALT_SIDE: GhosttyMods = 1 << 8;
pub const GHOSTTY_MODS_SUPER_SIDE: GhosttyMods = 1 << 9;

/// Key action: release.
pub const GHOSTTY_KEY_ACTION_RELEASE: i32 = 0;
/// Key action: press.
pub const GHOSTTY_KEY_ACTION_PRESS: i32 = 1;
/// Key action: repeat.
pub const GHOSTTY_KEY_ACTION_REPEAT: i32 = 2;

// Key codes (W3C UI Events).
pub const GHOSTTY_KEY_UNIDENTIFIED: i32 = 0;
pub const GHOSTTY_KEY_BACKQUOTE: i32 = 1;
pub const GHOSTTY_KEY_BACKSLASH: i32 = 2;
pub const GHOSTTY_KEY_BRACKET_LEFT: i32 = 3;
pub const GHOSTTY_KEY_BRACKET_RIGHT: i32 = 4;
pub const GHOSTTY_KEY_COMMA: i32 = 5;
pub const GHOSTTY_KEY_DIGIT_0: i32 = 6;
pub const GHOSTTY_KEY_DIGIT_1: i32 = 7;
pub const GHOSTTY_KEY_DIGIT_2: i32 = 8;
pub const GHOSTTY_KEY_DIGIT_3: i32 = 9;
pub const GHOSTTY_KEY_DIGIT_4: i32 = 10;
pub const GHOSTTY_KEY_DIGIT_5: i32 = 11;
pub const GHOSTTY_KEY_DIGIT_6: i32 = 12;
pub const GHOSTTY_KEY_DIGIT_7: i32 = 13;
pub const GHOSTTY_KEY_DIGIT_8: i32 = 14;
pub const GHOSTTY_KEY_DIGIT_9: i32 = 15;
pub const GHOSTTY_KEY_EQUAL: i32 = 16;
pub const GHOSTTY_KEY_INTL_BACKSLASH: i32 = 17;
pub const GHOSTTY_KEY_INTL_RO: i32 = 18;
pub const GHOSTTY_KEY_INTL_YEN: i32 = 19;
pub const GHOSTTY_KEY_A: i32 = 20;
pub const GHOSTTY_KEY_B: i32 = 21;
pub const GHOSTTY_KEY_C: i32 = 22;
pub const GHOSTTY_KEY_D: i32 = 23;
pub const GHOSTTY_KEY_E: i32 = 24;
pub const GHOSTTY_KEY_F: i32 = 25;
pub const GHOSTTY_KEY_G: i32 = 26;
pub const GHOSTTY_KEY_H: i32 = 27;
pub const GHOSTTY_KEY_I: i32 = 28;
pub const GHOSTTY_KEY_J: i32 = 29;
pub const GHOSTTY_KEY_K: i32 = 30;
pub const GHOSTTY_KEY_L: i32 = 31;
pub const GHOSTTY_KEY_M: i32 = 32;
pub const GHOSTTY_KEY_N: i32 = 33;
pub const GHOSTTY_KEY_O: i32 = 34;
pub const GHOSTTY_KEY_P: i32 = 35;
pub const GHOSTTY_KEY_Q: i32 = 36;
pub const GHOSTTY_KEY_R: i32 = 37;
pub const GHOSTTY_KEY_S: i32 = 38;
pub const GHOSTTY_KEY_T: i32 = 39;
pub const GHOSTTY_KEY_U: i32 = 40;
pub const GHOSTTY_KEY_V: i32 = 41;
pub const GHOSTTY_KEY_W: i32 = 42;
pub const GHOSTTY_KEY_X: i32 = 43;
pub const GHOSTTY_KEY_Y: i32 = 44;
pub const GHOSTTY_KEY_Z: i32 = 45;
pub const GHOSTTY_KEY_MINUS: i32 = 46;
pub const GHOSTTY_KEY_PERIOD: i32 = 47;
pub const GHOSTTY_KEY_QUOTE: i32 = 48;
pub const GHOSTTY_KEY_SEMICOLON: i32 = 49;
pub const GHOSTTY_KEY_SLASH: i32 = 50;
pub const GHOSTTY_KEY_ALT_LEFT: i32 = 51;
pub const GHOSTTY_KEY_ALT_RIGHT: i32 = 52;
pub const GHOSTTY_KEY_BACKSPACE: i32 = 53;
pub const GHOSTTY_KEY_CAPS_LOCK: i32 = 54;
pub const GHOSTTY_KEY_CONTEXT_MENU: i32 = 55;
pub const GHOSTTY_KEY_CONTROL_LEFT: i32 = 56;
pub const GHOSTTY_KEY_CONTROL_RIGHT: i32 = 57;
pub const GHOSTTY_KEY_ENTER: i32 = 58;
pub const GHOSTTY_KEY_META_LEFT: i32 = 59;
pub const GHOSTTY_KEY_META_RIGHT: i32 = 60;
pub const GHOSTTY_KEY_SHIFT_LEFT: i32 = 61;
pub const GHOSTTY_KEY_SHIFT_RIGHT: i32 = 62;
pub const GHOSTTY_KEY_SPACE: i32 = 63;
pub const GHOSTTY_KEY_TAB: i32 = 64;
pub const GHOSTTY_KEY_CONVERT: i32 = 65;
pub const GHOSTTY_KEY_KANA_MODE: i32 = 66;
pub const GHOSTTY_KEY_NON_CONVERT: i32 = 67;
pub const GHOSTTY_KEY_DELETE: i32 = 68;
pub const GHOSTTY_KEY_END: i32 = 69;
pub const GHOSTTY_KEY_HELP: i32 = 70;
pub const GHOSTTY_KEY_HOME: i32 = 71;
pub const GHOSTTY_KEY_INSERT: i32 = 72;
pub const GHOSTTY_KEY_PAGE_DOWN: i32 = 73;
pub const GHOSTTY_KEY_PAGE_UP: i32 = 74;
pub const GHOSTTY_KEY_ARROW_DOWN: i32 = 75;
pub const GHOSTTY_KEY_ARROW_LEFT: i32 = 76;
pub const GHOSTTY_KEY_ARROW_RIGHT: i32 = 77;
pub const GHOSTTY_KEY_ARROW_UP: i32 = 78;
pub const GHOSTTY_KEY_NUM_LOCK: i32 = 79;
pub const GHOSTTY_KEY_NUMPAD_0: i32 = 80;
pub const GHOSTTY_KEY_NUMPAD_1: i32 = 81;
pub const GHOSTTY_KEY_NUMPAD_2: i32 = 82;
pub const GHOSTTY_KEY_NUMPAD_3: i32 = 83;
pub const GHOSTTY_KEY_NUMPAD_4: i32 = 84;
pub const GHOSTTY_KEY_NUMPAD_5: i32 = 85;
pub const GHOSTTY_KEY_NUMPAD_6: i32 = 86;
pub const GHOSTTY_KEY_NUMPAD_7: i32 = 87;
pub const GHOSTTY_KEY_NUMPAD_8: i32 = 88;
pub const GHOSTTY_KEY_NUMPAD_9: i32 = 89;
pub const GHOSTTY_KEY_NUMPAD_ADD: i32 = 90;
pub const GHOSTTY_KEY_NUMPAD_BACKSPACE: i32 = 91;
pub const GHOSTTY_KEY_NUMPAD_CLEAR: i32 = 92;
pub const GHOSTTY_KEY_NUMPAD_CLEAR_ENTRY: i32 = 93;
pub const GHOSTTY_KEY_NUMPAD_COMMA: i32 = 94;
pub const GHOSTTY_KEY_NUMPAD_DECIMAL: i32 = 95;
pub const GHOSTTY_KEY_NUMPAD_DIVIDE: i32 = 96;
pub const GHOSTTY_KEY_NUMPAD_ENTER: i32 = 97;
pub const GHOSTTY_KEY_NUMPAD_EQUAL: i32 = 98;
pub const GHOSTTY_KEY_NUMPAD_MEMORY_ADD: i32 = 99;
pub const GHOSTTY_KEY_NUMPAD_MEMORY_CLEAR: i32 = 100;
pub const GHOSTTY_KEY_NUMPAD_MEMORY_RECALL: i32 = 101;
pub const GHOSTTY_KEY_NUMPAD_MEMORY_STORE: i32 = 102;
pub const GHOSTTY_KEY_NUMPAD_MEMORY_SUBTRACT: i32 = 103;
pub const GHOSTTY_KEY_NUMPAD_MULTIPLY: i32 = 104;
pub const GHOSTTY_KEY_NUMPAD_PAREN_LEFT: i32 = 105;
pub const GHOSTTY_KEY_NUMPAD_PAREN_RIGHT: i32 = 106;
pub const GHOSTTY_KEY_NUMPAD_SUBTRACT: i32 = 107;
pub const GHOSTTY_KEY_NUMPAD_SEPARATOR: i32 = 108;
pub const GHOSTTY_KEY_NUMPAD_UP: i32 = 109;
pub const GHOSTTY_KEY_NUMPAD_DOWN: i32 = 110;
pub const GHOSTTY_KEY_NUMPAD_RIGHT: i32 = 111;
pub const GHOSTTY_KEY_NUMPAD_LEFT: i32 = 112;
pub const GHOSTTY_KEY_NUMPAD_BEGIN: i32 = 113;
pub const GHOSTTY_KEY_NUMPAD_HOME: i32 = 114;
pub const GHOSTTY_KEY_NUMPAD_END: i32 = 115;
pub const GHOSTTY_KEY_NUMPAD_INSERT: i32 = 116;
pub const GHOSTTY_KEY_NUMPAD_DELETE: i32 = 117;
pub const GHOSTTY_KEY_NUMPAD_PAGE_UP: i32 = 118;
pub const GHOSTTY_KEY_NUMPAD_PAGE_DOWN: i32 = 119;
pub const GHOSTTY_KEY_ESCAPE: i32 = 120;
pub const GHOSTTY_KEY_F1: i32 = 121;
pub const GHOSTTY_KEY_F2: i32 = 122;
pub const GHOSTTY_KEY_F3: i32 = 123;
pub const GHOSTTY_KEY_F4: i32 = 124;
pub const GHOSTTY_KEY_F5: i32 = 125;
pub const GHOSTTY_KEY_F6: i32 = 126;
pub const GHOSTTY_KEY_F7: i32 = 127;
pub const GHOSTTY_KEY_F8: i32 = 128;
pub const GHOSTTY_KEY_F9: i32 = 129;
pub const GHOSTTY_KEY_F10: i32 = 130;
pub const GHOSTTY_KEY_F11: i32 = 131;
pub const GHOSTTY_KEY_F12: i32 = 132;
pub const GHOSTTY_KEY_F13: i32 = 133;
pub const GHOSTTY_KEY_F14: i32 = 134;
pub const GHOSTTY_KEY_F15: i32 = 135;
pub const GHOSTTY_KEY_F16: i32 = 136;
pub const GHOSTTY_KEY_F17: i32 = 137;
pub const GHOSTTY_KEY_F18: i32 = 138;
pub const GHOSTTY_KEY_F19: i32 = 139;
pub const GHOSTTY_KEY_F20: i32 = 140;
pub const GHOSTTY_KEY_F21: i32 = 141;
pub const GHOSTTY_KEY_F22: i32 = 142;
pub const GHOSTTY_KEY_F23: i32 = 143;
pub const GHOSTTY_KEY_F24: i32 = 144;
pub const GHOSTTY_KEY_F25: i32 = 145;
pub const GHOSTTY_KEY_FN: i32 = 146;
pub const GHOSTTY_KEY_FN_LOCK: i32 = 147;
pub const GHOSTTY_KEY_PRINT_SCREEN: i32 = 148;
pub const GHOSTTY_KEY_SCROLL_LOCK: i32 = 149;
pub const GHOSTTY_KEY_PAUSE: i32 = 150;
/// The last `GhosttyKey` value (`GHOSTTY_KEY_PASTE`); keys are contiguous from
/// `GHOSTTY_KEY_UNIDENTIFIED` (0) to here.
pub const GHOSTTY_KEY_LAST: i32 = 175;

// ---------------------------------------------------------------------------
// Kitty graphics types
// ---------------------------------------------------------------------------

/// Opaque handle to Kitty graphics image storage.
#[repr(C)]
pub struct GhosttyKittyGraphicsOpaque {
    _private: [u8; 0],
}
/// Kitty graphics storage handle pointer.
pub type GhosttyKittyGraphics = *mut GhosttyKittyGraphicsOpaque;

/// Opaque handle to a Kitty graphics image.
#[repr(C)]
pub struct GhosttyKittyGraphicsImageOpaque {
    _private: [u8; 0],
}
/// Kitty graphics image handle pointer (const — borrowed from storage).
pub type GhosttyKittyGraphicsImage = *const GhosttyKittyGraphicsImageOpaque;

// Render-state image list (render.h, types.h).
pub const GHOSTTY_RENDER_STATE_DATA_IMAGE_ITERATOR: i32 = 22;
pub const GHOSTTY_RENDER_STATE_DATA_IMAGE_PLACEMENTS_GENERATION: i32 = 23;
pub const GHOSTTY_IMAGE_PROTOCOL_KITTY: i32 = 0;
pub const GHOSTTY_RENDER_STATE_KITTY_PLACEMENT_KIND_VIRTUAL: i32 = 0;
pub const GHOSTTY_RENDER_STATE_KITTY_PLACEMENT_KIND_RELATIVE: i32 = 1;
pub const GHOSTTY_RENDER_STATE_KITTY_PLACEMENT_KIND_FIXED: i32 = 2;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_PROTOCOL: i32 = 1;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_IMAGE_ID: i32 = 2;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_IMAGE_GENERATION: i32 = 3;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_LAYER: i32 = 4;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_Z: i32 = 5;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_VIEWPORT_COL: i32 = 6;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_VIEWPORT_ROW: i32 = 7;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_GRID_COLS: i32 = 8;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_GRID_ROWS: i32 = 9;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_CELL_OFFSET_X: i32 = 10;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_CELL_OFFSET_Y: i32 = 11;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_PIXEL_WIDTH: i32 = 12;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_PIXEL_HEIGHT: i32 = 13;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_X: i32 = 14;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_Y: i32 = 15;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_WIDTH: i32 = 16;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_HEIGHT: i32 = 17;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_KITTY_PLACEMENT_ID: i32 = 18;
pub const GHOSTTY_RENDER_STATE_IMAGE_DATA_KITTY_KIND: i32 = 19;

// Image layers (`GhosttyImageLayer`) and the filter masks built from them.
pub const GHOSTTY_IMAGE_LAYER_BELOW_BACKGROUND: i32 = 0;
pub const GHOSTTY_IMAGE_LAYER_BELOW_TEXT: i32 = 1;
pub const GHOSTTY_IMAGE_LAYER_ABOVE_TEXT: i32 = 2;
pub const GHOSTTY_IMAGE_LAYER_MASK_BELOW_BACKGROUND: u32 =
    1 << GHOSTTY_IMAGE_LAYER_BELOW_BACKGROUND;
pub const GHOSTTY_IMAGE_LAYER_MASK_BELOW_TEXT: u32 = 1 << GHOSTTY_IMAGE_LAYER_BELOW_TEXT;
pub const GHOSTTY_IMAGE_LAYER_MASK_ABOVE_TEXT: u32 = 1 << GHOSTTY_IMAGE_LAYER_ABOVE_TEXT;

/// `GhosttyKittyGraphicsData`: the storage's generation (`uint64_t`); moves on
/// send, place, delete and every animation frame change.
pub const GHOSTTY_KITTY_GRAPHICS_DATA_GENERATION: i32 = 2;

// Image data kinds.
pub const GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_WIDTH: i32 = 3;
pub const GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_HEIGHT: i32 = 4;
pub const GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_FORMAT: i32 = 5;
/// Tightly packed row-major pixels (`GhosttyString`), valid until the next
/// mutating terminal call; `GHOSTTY_NO_VALUE` while the image is pending.
pub const GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_PIXELS: i32 = 7;
pub const GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_EXPECTED_LEN: i32 = 8;
/// Per-image generation stamp (`uint64_t`); never 0 for a stored image.
pub const GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_GENERATION: i32 = 9;

// Image format values.
pub const GHOSTTY_KITTY_IMAGE_FORMAT_RGB: i32 = 0;
pub const GHOSTTY_KITTY_IMAGE_FORMAT_RGBA: i32 = 1;
pub const GHOSTTY_KITTY_IMAGE_FORMAT_PNG: i32 = 2;
pub const GHOSTTY_KITTY_IMAGE_FORMAT_GRAY_ALPHA: i32 = 3;
pub const GHOSTTY_KITTY_IMAGE_FORMAT_GRAY: i32 = 4;

// Terminal data for kitty graphics.
pub const GHOSTTY_TERMINAL_DATA_KITTY_IMAGE_STORAGE_LIMIT: i32 = 26;
pub const GHOSTTY_TERMINAL_DATA_KITTY_IMAGE_MEDIUM_FILE: i32 = 27;
pub const GHOSTTY_TERMINAL_DATA_KITTY_IMAGE_MEDIUM_TEMP_FILE: i32 = 28;
pub const GHOSTTY_TERMINAL_DATA_KITTY_IMAGE_MEDIUM_SHARED_MEM: i32 = 29;
pub const GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS: i32 = 30;

// Terminal options for kitty graphics.
pub const GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT: i32 = 16;
pub const GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_FILE: i32 = 17;
pub const GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_TEMP_FILE: i32 = 18;
pub const GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_SHARED_MEM: i32 = 19;

// Sys option for PNG decoder.
pub const GHOSTTY_SYS_OPT_DECODE_PNG: i32 = 2;
// Sys option for the log callback.
pub const GHOSTTY_SYS_OPT_LOG: i32 = 3;

/// Allocator vtable for libghostty-vt.
#[repr(C)]
pub struct GhosttyAllocatorVtable {
    pub alloc: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            len: usize,
            alignment: u8,
            ret_addr: usize,
        ) -> *mut c_void,
    >,
    pub resize: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            memory: *mut c_void,
            memory_len: usize,
            alignment: u8,
            new_len: usize,
            ret_addr: usize,
        ) -> bool,
    >,
    pub remap: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            memory: *mut c_void,
            memory_len: usize,
            alignment: u8,
            new_len: usize,
            ret_addr: usize,
        ) -> *mut c_void,
    >,
    pub free: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            memory: *mut c_void,
            memory_len: usize,
            alignment: u8,
            ret_addr: usize,
        ),
    >,
    /// Reserved for future entries; must be null.
    pub reserved: [*mut c_void; 4],
}

/// Custom memory allocator.
#[repr(C)]
pub struct GhosttyAllocator {
    pub ctx: *mut c_void,
    pub vtable: *const GhosttyAllocatorVtable,
}

/// Decoded image output from the PNG decoder callback.
#[repr(C)]
pub struct GhosttySysImage {
    pub width: u32,
    pub height: u32,
    pub data: *mut u8,
    pub data_len: usize,
}

/// PNG decoder callback signature.
pub type GhosttySysDecodePngFn = unsafe extern "C" fn(
    userdata: *mut c_void,
    allocator: *const GhosttyAllocator,
    data: *const u8,
    data_len: usize,
    out: *mut GhosttySysImage,
) -> bool;

/// Log callback signature (`GHOSTTY_SYS_OPT_LOG`); `level` is a `GhosttySysLogLevel`.
pub type GhosttySysLogFn = unsafe extern "C" fn(
    userdata: *mut c_void,
    level: std::os::raw::c_int,
    scope: *const u8,
    scope_len: usize,
    message: *const u8,
    message_len: usize,
);

// ---------------------------------------------------------------------------
// Mouse encoder types
// ---------------------------------------------------------------------------

/// Opaque mouse encoder handle.
#[repr(C)]
pub struct GhosttyMouseEncoderOpaque {
    _private: [u8; 0],
}
/// Mouse encoder handle pointer.
pub type GhosttyMouseEncoder = *mut GhosttyMouseEncoderOpaque;

/// Opaque mouse event handle.
#[repr(C)]
pub struct GhosttyMouseEventOpaque {
    _private: [u8; 0],
}
/// Mouse event handle pointer.
pub type GhosttyMouseEvent = *mut GhosttyMouseEventOpaque;

/// Mouse action: press.
pub const GHOSTTY_MOUSE_ACTION_PRESS: i32 = 0;
/// Mouse action: release.
pub const GHOSTTY_MOUSE_ACTION_RELEASE: i32 = 1;
/// Mouse action: motion.
pub const GHOSTTY_MOUSE_ACTION_MOTION: i32 = 2;

/// Mouse button: unknown/none.
pub const GHOSTTY_MOUSE_BUTTON_UNKNOWN: i32 = 0;
/// Mouse button: left.
pub const GHOSTTY_MOUSE_BUTTON_LEFT: i32 = 1;
/// Mouse button: right.
pub const GHOSTTY_MOUSE_BUTTON_RIGHT: i32 = 2;
/// Mouse button: middle.
pub const GHOSTTY_MOUSE_BUTTON_MIDDLE: i32 = 3;
pub const GHOSTTY_MOUSE_BUTTON_FOUR: i32 = 4;
pub const GHOSTTY_MOUSE_BUTTON_FIVE: i32 = 5;
pub const GHOSTTY_MOUSE_BUTTON_SIX: i32 = 6;
pub const GHOSTTY_MOUSE_BUTTON_SEVEN: i32 = 7;
pub const GHOSTTY_MOUSE_BUTTON_EIGHT: i32 = 8;
pub const GHOSTTY_MOUSE_BUTTON_NINE: i32 = 9;
pub const GHOSTTY_MOUSE_BUTTON_TEN: i32 = 10;
pub const GHOSTTY_MOUSE_BUTTON_ELEVEN: i32 = 11;

/// Mouse position in surface-space pixels.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyMousePosition {
    /// X position in pixels.
    pub x: f32,
    /// Y position in pixels.
    pub y: f32,
}

/// Mouse encoder size/geometry context.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyMouseEncoderSize {
    /// Size of this struct in bytes.
    pub size: usize,
    /// Full screen width in pixels.
    pub screen_width: u32,
    /// Full screen height in pixels.
    pub screen_height: u32,
    /// Cell width in pixels.
    pub cell_width: u32,
    /// Cell height in pixels.
    pub cell_height: u32,
    /// Top padding in pixels.
    pub padding_top: u32,
    /// Bottom padding in pixels.
    pub padding_bottom: u32,
    /// Right padding in pixels.
    pub padding_right: u32,
    /// Left padding in pixels.
    pub padding_left: u32,
}

impl GhosttyMouseEncoderSize {
    /// Create a zeroed size struct with the `size` field set.
    pub fn init_sized() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.size = std::mem::size_of::<Self>();
        s
    }
}

// Mouse encoder options.
pub const GHOSTTY_MOUSE_ENCODER_OPT_SIZE: i32 = 3;
pub const GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED: i32 = 4;
pub const GHOSTTY_MOUSE_ENCODER_OPT_TRACK_LAST_CELL: i32 = 5;

// ---------------------------------------------------------------------------
// Callback types for terminal effects
// ---------------------------------------------------------------------------

/// Write-PTY callback: response data from the terminal.
pub type GhosttyTerminalWritePtyFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
);

/// Size callback: responds to XTWINOPS queries.
pub type GhosttyTerminalSizeFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    out_size: *mut GhosttySizeReportSize,
) -> bool;

/// Device attributes callback: responds to DA queries.
pub type GhosttyTerminalDeviceAttributesFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    out_attrs: *mut GhosttyDeviceAttributes,
) -> bool;

/// XTVERSION callback: returns terminal version string.
pub type GhosttyTerminalXtversionFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void) -> GhosttyString;

/// Bell callback: triggered on BEL character.
pub type GhosttyTerminalBellFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void);

/// Title-changed callback: triggered on OSC 0/2.
pub type GhosttyTerminalTitleChangedFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void);

/// OSC 9 / OSC 777 notification request. Both strings are borrowed for the
/// duration of the callback only; `title` is empty for OSC 9.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyTerminalDesktopNotification {
    pub title: GhosttyString,
    pub body: GhosttyString,
}

/// Desktop-notification callback (`GHOSTTY_TERMINAL_OPT_DESKTOP_NOTIFICATION`).
pub type GhosttyTerminalDesktopNotificationFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    notification: *const GhosttyTerminalDesktopNotification,
);

pub const GHOSTTY_TERMINAL_PROGRESS_STATE_REMOVE: i32 = 0;
pub const GHOSTTY_TERMINAL_PROGRESS_STATE_SET: i32 = 1;
pub const GHOSTTY_TERMINAL_PROGRESS_STATE_ERROR: i32 = 2;
pub const GHOSTTY_TERMINAL_PROGRESS_STATE_INDETERMINATE: i32 = 3;
pub const GHOSTTY_TERMINAL_PROGRESS_STATE_PAUSE: i32 = 4;

/// OSC 9;4 progress report. `progress` is 0..=100, or -1 when the program
/// omitted it.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyTerminalProgressReport {
    pub state: i32,
    pub progress: i8,
}

/// Progress-report callback (`GHOSTTY_TERMINAL_OPT_PROGRESS_REPORT`).
pub type GhosttyTerminalProgressReportFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    report: *const GhosttyTerminalProgressReport,
);

pub const GHOSTTY_TERMINAL_OPT_PWD_CHANGED: i32 = 26;

/// Pwd-changed callback (`GHOSTTY_TERMINAL_OPT_PWD_CHANGED`): OSC 7 or
/// OSC 9;9 stored a new raw value, readable with `GHOSTTY_TERMINAL_DATA_PWD`.
pub type GhosttyTerminalPwdChangedFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void);

/// One MIME representation of a clipboard write; both strings are borrowed
/// for the callback only. Frozen layout.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyClipboardContent {
    pub mime: GhosttyString,
    pub data: GhosttyString,
}

/// The answer to a clipboard write (sized struct).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyClipboardWriteReply {
    pub size: usize,
    /// A `GHOSTTY_CLIPBOARD_WRITE_RESULT_*` value.
    pub result: i32,
    /// OSC 5522 session grants; Tililix never asks for one.
    pub remember: bool,
}

/// Answers a write; libghostty's, valid only during the write callback.
pub type GhosttyClipboardWriteReplyFn = unsafe extern "C" fn(
    write: *const GhosttyClipboardWrite,
    reply: *const GhosttyClipboardWriteReply,
);

/// A clipboard write request, borrowed for the callback only.
/// `contents_len == 0` asks for a clear.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyClipboardWrite {
    /// A `GHOSTTY_CLIPBOARD_LOCATION_*` value.
    pub location: i32,
    pub contents: *const GhosttyClipboardContent,
    pub contents_len: usize,
    /// OSC 5522 program name; ignored.
    pub name: GhosttyString,
    /// OSC 5522 session grant; ignored.
    pub granted: bool,
    /// OSC 5522 password present; ignored.
    pub can_remember: bool,
    /// libghostty's reply state; never touched.
    pub ctx: *const c_void,
    pub reply: Option<GhosttyClipboardWriteReplyFn>,
}

/// Clipboard write callback (`GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE`).
pub type GhosttyTerminalClipboardWriteFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    write: *const GhosttyClipboardWrite,
);

/// A clipboard read request, borrowed for the callback only. It carries no
/// terminator and no protocol (OSC 52 or OSC 5522).
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct GhosttyClipboardRead {
    /// A `GHOSTTY_CLIPBOARD_LOCATION_*` value.
    pub location: i32,
    pub mimes: *const GhosttyString,
    pub mimes_len: usize,
    pub list: bool,
    pub name: GhosttyString,
    pub granted: bool,
    pub can_remember: bool,
    /// libghostty's reply state; never touched.
    pub ctx: *const c_void,
    /// Never called: reads are answered later, as input (see
    /// `crate::clipboard`).
    pub reply: *const c_void,
}

/// Clipboard read callback (`GHOSTTY_TERMINAL_OPT_CLIPBOARD_READ`).
pub type GhosttyTerminalClipboardReadFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    read: *const GhosttyClipboardRead,
);

// ---------------------------------------------------------------------------
// Extern declarations
// ---------------------------------------------------------------------------

extern "C" {
    // Type manifest
    pub(crate) fn ghostty_type_json() -> *const c_char;

    // Terminal lifecycle
    /// `cols` and `rows` must be non-zero; scrollback is set afterwards
    /// with `GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_{BYTES,LINES}` (default
    /// 10 000 bytes, no line limit).
    pub(crate) fn ghostty_terminal_new(
        allocator: *const GhosttyAllocator,
        terminal: *mut GhosttyTerminal,
        cols: u16,
        rows: u16,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_free(terminal: GhosttyTerminal);

    pub(crate) fn ghostty_terminal_reset(terminal: GhosttyTerminal);

    pub(crate) fn ghostty_terminal_vt_write(terminal: GhosttyTerminal, data: *const u8, len: usize);

    pub(crate) fn ghostty_terminal_resize(
        terminal: GhosttyTerminal,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_get(
        terminal: GhosttyTerminal,
        data: i32,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_set(
        terminal: GhosttyTerminal,
        option: i32,
        value: *const c_void,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_grid_ref(
        terminal: GhosttyTerminal,
        point: GhosttyPoint,
        out_ref: *mut GhosttyGridRef,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_point_from_grid_ref(
        terminal: GhosttyTerminal,
        grid_ref: *const GhosttyGridRef,
        tag: i32,
        out: *mut GhosttyPointCoordinate,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_selection_equal(
        terminal: GhosttyTerminal,
        a: *const GhosttySelection,
        b: *const GhosttySelection,
        out_equal: *mut bool,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_scroll_viewport(
        terminal: GhosttyTerminal,
        behavior: GhosttyTerminalScrollViewport,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_compression_activity(
        terminal: GhosttyTerminal,
        out_activity: *mut u64,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_compress(
        terminal: GhosttyTerminal,
        mode: i32,
        out_result: *mut i32,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_reflow_step(
        terminal: GhosttyTerminal,
        max_rows: usize,
        max_pages: usize,
        out_result: *mut GhosttyTerminalReflowResult,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_line_edits(
        terminal: GhosttyTerminal,
        since_seq: u64,
        out: *mut GhosttyLineEdit,
        cap: usize,
        out_n: *mut usize,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_row_line(
        terminal: GhosttyTerminal,
        row: u64,
        out: *mut u64,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_lines_rows(
        terminal: GhosttyTerminal,
        lines: *const u64,
        n: usize,
        out_start_rows: *mut u64,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_read_lines(
        terminal: GhosttyTerminal,
        first_line: u64,
        resume: *const GhosttyLineResume,
        max_lines: usize,
        max_bytes: usize,
        writer: GhosttyWriter,
        out_read: *mut GhosttyLineRead,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_locate_bytes(
        terminal: GhosttyTerminal,
        line: u64,
        byte_offsets: *const u64,
        n: usize,
        resume: *const GhosttyLocateResume,
        max_rows: usize,
        out_cells: *mut GhosttyLineCell,
        out_result: *mut GhosttyLocateResult,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_grid_ref_rows_wrapped_preserving(
        terminal: GhosttyTerminal,
        start: *const GhosttyGridRef,
        count: usize,
        out_wrapped: *mut u8,
    ) -> GhosttyResult;

    // Grid reference
    pub(crate) fn ghostty_grid_ref_down(
        ref_: *const GhosttyGridRef,
        rows: usize,
        out_ref: *mut GhosttyGridRef,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_grid_ref_cell(
        grid_ref: *const GhosttyGridRef,
        out_cell: *mut GhosttyCell,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_grid_ref_style(
        grid_ref: *const GhosttyGridRef,
        out_style: *mut GhosttyStyle,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_grid_ref_graphemes(
        grid_ref: *const GhosttyGridRef,
        buf: *mut u32,
        buf_len: usize,
        out_len: *mut usize,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_grid_ref_hyperlink_uri(
        grid_ref: *const GhosttyGridRef,
        buf: *mut u8,
        buf_len: usize,
        out_len: *mut usize,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_grid_ref_row(
        grid_ref: *const GhosttyGridRef,
        out_row: *mut GhosttyRow,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_terminal_grid_ref_track(
        terminal: GhosttyTerminal,
        point: GhosttyPoint,
        out_ref: *mut GhosttyTrackedGridRef,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_tracked_grid_ref_free(tracked: GhosttyTrackedGridRef);

    pub(crate) fn ghostty_tracked_grid_ref_snapshot(
        tracked: GhosttyTrackedGridRef,
        out_ref: *mut GhosttyGridRef,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_formatter_terminal_new(
        allocator: *const GhosttyAllocator,
        formatter: *mut GhosttyFormatter,
        terminal: GhosttyTerminal,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_formatter_set(
        formatter: GhosttyFormatter,
        option: i32,
        value: *const c_void,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_formatter_format_alloc(
        formatter: GhosttyFormatter,
        allocator: *const GhosttyAllocator,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_formatter_format(
        formatter: GhosttyFormatter,
        writer: GhosttyWriter,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_formatter_free(formatter: GhosttyFormatter);

    // Cell/row data
    pub(crate) fn ghostty_cell_get(cell: GhosttyCell, data: i32, out: *mut c_void)
        -> GhosttyResult;

    pub(crate) fn ghostty_row_get(row: GhosttyRow, data: i32, out: *mut c_void) -> GhosttyResult;

    // Render state
    pub(crate) fn ghostty_render_state_new(
        allocator: *const GhosttyAllocator,
        state: *mut GhosttyRenderState,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_render_state_free(state: GhosttyRenderState);

    pub(crate) fn ghostty_render_state_update(
        state: GhosttyRenderState,
        terminal: GhosttyTerminal,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_render_state_get(
        state: GhosttyRenderState,
        data: i32,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_render_state_set(
        state: GhosttyRenderState,
        option: i32,
        value: *const c_void,
    ) -> GhosttyResult;

    // Row iterator
    pub(crate) fn ghostty_render_state_row_iterator_new(
        allocator: *const GhosttyAllocator,
        out_iterator: *mut GhosttyRenderStateRowIterator,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_render_state_row_iterator_free(iterator: GhosttyRenderStateRowIterator);

    pub(crate) fn ghostty_render_state_row_iterator_next(
        iterator: GhosttyRenderStateRowIterator,
    ) -> bool;

    pub(crate) fn ghostty_render_state_row_get(
        iterator: GhosttyRenderStateRowIterator,
        data: i32,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_render_state_row_set(
        iterator: GhosttyRenderStateRowIterator,
        option: i32,
        value: *const c_void,
    ) -> GhosttyResult;

    // Row cells
    pub(crate) fn ghostty_render_state_row_cells_new(
        allocator: *const GhosttyAllocator,
        out_cells: *mut GhosttyRenderStateRowCells,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_render_state_row_cells_next(cells: GhosttyRenderStateRowCells) -> bool;

    pub(crate) fn ghostty_render_state_row_cells_get(
        cells: GhosttyRenderStateRowCells,
        data: i32,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_render_state_row_cells_free(cells: GhosttyRenderStateRowCells);

    // Render-state image list
    pub(crate) fn ghostty_render_state_image_iterator_new(
        allocator: *const GhosttyAllocator,
        out_iterator: *mut GhosttyRenderStateImageIterator,
    ) -> GhosttyResult;
    pub(crate) fn ghostty_render_state_image_iterator_free(
        iterator: GhosttyRenderStateImageIterator,
    );
    pub(crate) fn ghostty_render_state_image_iterator_next(
        iterator: GhosttyRenderStateImageIterator,
    ) -> bool;
    pub(crate) fn ghostty_render_state_image_get(
        iterator: GhosttyRenderStateImageIterator,
        data: i32,
        out: *mut c_void,
    ) -> GhosttyResult;

    // Key encoder
    pub(crate) fn ghostty_key_encoder_new(
        allocator: *const GhosttyAllocator,
        encoder: *mut GhosttyKeyEncoder,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_key_encoder_free(encoder: GhosttyKeyEncoder);

    pub(crate) fn ghostty_key_encoder_set_from_terminal(
        encoder: GhosttyKeyEncoder,
        terminal: GhosttyTerminal,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_key_encoder_encode(
        encoder: GhosttyKeyEncoder,
        event: GhosttyKeyEvent,
        out_buf: *mut u8,
        out_buf_size: usize,
        out_len: *mut usize,
    ) -> GhosttyResult;

    // Key event
    pub(crate) fn ghostty_key_event_new(
        allocator: *const GhosttyAllocator,
        event: *mut GhosttyKeyEvent,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_key_event_free(event: GhosttyKeyEvent);

    pub(crate) fn ghostty_key_event_set_action(
        event: GhosttyKeyEvent,
        action: i32,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_key_event_set_key(event: GhosttyKeyEvent, key: i32) -> GhosttyResult;

    pub(crate) fn ghostty_key_event_set_mods(
        event: GhosttyKeyEvent,
        mods: GhosttyMods,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_key_event_set_utf8(
        event: GhosttyKeyEvent,
        utf8: GhosttyString,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_key_event_set_unshifted_codepoint(
        event: GhosttyKeyEvent,
        codepoint: u32,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_key_event_set_consumed_mods(
        event: GhosttyKeyEvent,
        consumed_mods: GhosttyMods,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_key_event_set_composing(
        event: GhosttyKeyEvent,
        composing: bool,
    ) -> GhosttyResult;

    // Mouse encoder
    pub(crate) fn ghostty_mouse_encoder_new(
        allocator: *const GhosttyAllocator,
        encoder: *mut GhosttyMouseEncoder,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_encoder_free(encoder: GhosttyMouseEncoder);

    pub(crate) fn ghostty_mouse_encoder_set(
        encoder: GhosttyMouseEncoder,
        option: i32,
        value: *const c_void,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_encoder_set_from_terminal(
        encoder: GhosttyMouseEncoder,
        terminal: GhosttyTerminal,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_encoder_encode(
        encoder: GhosttyMouseEncoder,
        event: GhosttyMouseEvent,
        out_buf: *mut u8,
        out_buf_size: usize,
        out_len: *mut usize,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_encoder_reset(encoder: GhosttyMouseEncoder) -> GhosttyResult;

    // Mouse event
    pub(crate) fn ghostty_mouse_event_new(
        allocator: *const GhosttyAllocator,
        event: *mut GhosttyMouseEvent,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_event_free(event: GhosttyMouseEvent);

    pub(crate) fn ghostty_mouse_event_set_action(
        event: GhosttyMouseEvent,
        action: i32,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_event_set_button(
        event: GhosttyMouseEvent,
        button: i32,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_event_clear_button(event: GhosttyMouseEvent) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_event_set_mods(
        event: GhosttyMouseEvent,
        mods: GhosttyMods,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_mouse_event_set_position(
        event: GhosttyMouseEvent,
        position: GhosttyMousePosition,
    ) -> GhosttyResult;

    // Focus encoding
    pub(crate) fn ghostty_focus_encode(
        event: i32,
        buf: *mut u8,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;

    // System-level configuration
    pub(crate) fn ghostty_sys_set(option: i32, value: *const c_void) -> GhosttyResult;

    // Allocator helpers
    pub(crate) fn ghostty_alloc(allocator: *const GhosttyAllocator, len: usize) -> *mut u8;
    pub(crate) fn ghostty_free(allocator: *const GhosttyAllocator, ptr: *mut u8, len: usize);

    // Kitty graphics storage.
    pub(crate) fn ghostty_kitty_graphics_get(
        graphics: GhosttyKittyGraphics,
        data: i32,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_kitty_graphics_animation_tick(
        graphics: GhosttyKittyGraphics,
        now_ms: u64,
        next_ms: *mut u64,
    ) -> GhosttyResult;

    pub(crate) fn ghostty_kitty_graphics_image(
        graphics: GhosttyKittyGraphics,
        image_id: u32,
    ) -> GhosttyKittyGraphicsImage;

    pub(crate) fn ghostty_kitty_graphics_image_get(
        image: GhosttyKittyGraphicsImage,
        data: i32,
        out: *mut c_void,
    ) -> GhosttyResult;

    // Paste utilities
    pub(crate) fn ghostty_paste_is_safe(data: *const c_char, len: usize) -> bool;

    pub(crate) fn ghostty_paste_encode(
        data: *mut c_char,
        data_len: usize,
        bracketed: bool,
        buf: *mut u8,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;
}

// ---------------------------------------------------------------------------
// Typed keys
// ---------------------------------------------------------------------------
//
// Every `*_get` / `*_set` takes a `void*`, so a wrong type compiles and then
// reads or writes the wrong bytes. These two macros are the only place such
// a call is written. Each invocation is one row: helper name, library
// function, key constant and value type. `tests/abi_source.rs` parses the
// rows and checks every one against the key's type and direction in
// upstream's manifest, and refuses any other use of those functions.
//
//   typed_get!(fn name(Handle) = ext, KEY -> T);                // zeroed start
//   typed_get!(fn name(Handle, seed: T) = ext, KEY);            // caller's start
//   typed_get!(fn name(Handle, seed: T) = ext, KEY, raw);       // also on failure
//   typed_set!(fn name(Handle, &T) = ext, KEY);                 // pointer to value
//   typed_set!(fn name(Handle, Option<&T>) = ext, KEY);         // NULL restores
//   typed_set!(fn name(Handle, ptr T) = ext, KEY);              // value is the pointer
//   typed_set!(fn name(ptr T) = ext, KEY);                      // same, no handle

/// Plain C data for which all-zero bytes are a valid value, so a getter may
/// start from zeroed memory. Implemented only for what the helpers read.
///
/// # Safety
/// Implement it only for types whose all-zero bit pattern is a valid value.
pub(crate) unsafe trait CZeroable {}

macro_rules! c_zeroable {
    ($($t:ty),* $(,)?) => { $(
        // SAFETY: integers, `bool`, and `repr(C)` aggregates of them are valid all-zero.
        unsafe impl CZeroable for $t {}
    )* };
}
c_zeroable!(
    bool,
    u8,
    u16,
    u32,
    u64,
    usize,
    i8,
    i32,
    i64,
    f32,
    f64,
    GhosttyString,
    GhosttyColorRgb,
    GhosttyStyle,
    GhosttyTerminalScrollbar,
    GhosttySelection,
    GhosttyTerminalModeConfig,
    GhosttyCodepointBuffer,
    GhosttyRenderStateRowId
);
// SAFETY: a null pointer is a valid all-zero raw pointer.
unsafe impl<T> CZeroable for *const T {}
// SAFETY: as above.
unsafe impl<T> CZeroable for *mut T {}
// SAFETY: an array of valid all-zero elements is valid all-zero.
unsafe impl<T: CZeroable, const N: usize> CZeroable for [T; N] {}

/// All-zero `T`, the starting value of a getter.
fn zeroed_c<T: CZeroable>() -> T {
    // SAFETY: `CZeroable` promises all-zero is a valid `T`.
    unsafe { std::mem::zeroed() }
}

macro_rules! typed_get {
    ($(#[$meta:meta])* fn $name:ident($handle:ty, seed: $ty:ty) = $ext:ident, $key:ident, raw) => {
        #[doc = concat!("Typed `", stringify!($ext), "` read of `", stringify!($key), "`; also returns the value on failure.")]
        $(#[$meta])*
        pub(crate) fn $name(handle: $handle, seed: $ty) -> (GhosttyResult, $ty) {
            let mut out: $ty = seed;
            // SAFETY: `$ext` is the getter of `$key`'s enum and `$ty` is the type the
            // manifest says `$key` writes (checked by `tests/abi_source.rs`); `handle`
            // is live per the caller's contract.
            let rc = unsafe { $ext(handle, $key, (&mut out as *mut $ty).cast()) };
            (rc, out)
        }
    };
    ($(#[$meta:meta])* fn $name:ident($handle:ty, seed: $ty:ty) = $ext:ident, $key:ident) => {
        #[doc = concat!("Typed `", stringify!($ext), "` read of `", stringify!($key), "`, starting from `seed`.")]
        $(#[$meta])*
        pub(crate) fn $name(handle: $handle, seed: $ty) -> Result<$ty, GhosttyResult> {
            let mut out: $ty = seed;
            // SAFETY: as in the `raw` form.
            let rc = unsafe { $ext(handle, $key, (&mut out as *mut $ty).cast()) };
            if rc == GHOSTTY_SUCCESS { Ok(out) } else { Err(rc) }
        }
    };
    ($(#[$meta:meta])* fn $name:ident($handle:ty) = $ext:ident, $key:ident -> $ty:ty) => {
        #[doc = concat!("Typed `", stringify!($ext), "` read of `", stringify!($key), "`.")]
        $(#[$meta])*
        pub(crate) fn $name(handle: $handle) -> Result<$ty, GhosttyResult> {
            let mut out: $ty = zeroed_c();
            // SAFETY: as in the `raw` form.
            let rc = unsafe { $ext(handle, $key, (&mut out as *mut $ty).cast()) };
            if rc == GHOSTTY_SUCCESS { Ok(out) } else { Err(rc) }
        }
    };
}

macro_rules! typed_set {
    ($(#[$meta:meta])* fn $name:ident($handle:ty, &$ty:ty) = $ext:ident, $key:ident) => {
        #[doc = concat!("Typed `", stringify!($ext), "` write of `", stringify!($key), "` through a pointer to the value.")]
        $(#[$meta])*
        pub(crate) fn $name(handle: $handle, value: &$ty) -> GhosttyResult {
            // SAFETY: `$ext` is the setter of `$key`'s enum, which reads one `$ty`
            // (checked by `tests/abi_source.rs`) through the pointer during the call.
            unsafe { $ext(handle, $key, (value as *const $ty).cast()) }
        }
    };
    ($(#[$meta:meta])* fn $name:ident($handle:ty, Option<&$ty:ty>) = $ext:ident, $key:ident) => {
        #[doc = concat!("Typed `", stringify!($ext), "` write of `", stringify!($key), "`; `None` (NULL) restores the default.")]
        $(#[$meta])*
        pub(crate) fn $name(handle: $handle, value: Option<&$ty>) -> GhosttyResult {
            // SAFETY: as above; NULL restores the option's default.
            unsafe {
                $ext(
                    handle,
                    $key,
                    value.map_or(std::ptr::null(), |v| (v as *const $ty).cast()),
                )
            }
        }
    };
    ($(#[$meta:meta])* fn $name:ident($handle:ty, ptr $ty:ty) = $ext:ident, $key:ident) => {
        #[doc = concat!("Typed `", stringify!($ext), "` write of `", stringify!($key), "`: the value is itself the pointer.")]
        $(#[$meta])*
        pub(crate) fn $name(handle: $handle, value: $ty) -> GhosttyResult {
            // SAFETY: the option takes the callback or userdata pointer itself, and
            // `$ty` is the type the manifest names for it.
            unsafe { $ext(handle, $key, value as *const c_void) }
        }
    };
    ($(#[$meta:meta])* fn $name:ident(ptr $ty:ty) = $ext:ident, $key:ident) => {
        #[doc = concat!("Typed `", stringify!($ext), "` write of `", stringify!($key), "`: the value is itself the pointer.")]
        $(#[$meta])*
        pub(crate) fn $name(value: $ty) -> GhosttyResult {
            // SAFETY: as above.
            unsafe { $ext($key, value as *const c_void) }
        }
    };
}

// -- terminal data
typed_get!(fn terminal_data_pwd(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_PWD -> GhosttyString);
typed_get!(fn terminal_data_title(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_TITLE -> GhosttyString);
typed_get!(
    /// In/out: set `mode` in the seed first; the library fills `value`.
    fn terminal_data_mode(GhosttyTerminal, seed: GhosttyTerminalModeConfig) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_MODE
);
typed_get!(fn terminal_data_scrollbar(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_SCROLLBAR -> GhosttyTerminalScrollbar);
typed_get!(fn terminal_data_memory_usage(GhosttyTerminal, seed: GhosttyTerminalMemoryUsage) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_MEMORY_USAGE);
typed_get!(fn terminal_data_line_state(GhosttyTerminal, seed: GhosttyTerminalLineState) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_LINE_STATE);
typed_get!(fn terminal_data_reflow_state(GhosttyTerminal, seed: GhosttyTerminalReflowState) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_REFLOW_STATE);
typed_get!(fn terminal_data_cursor_pending_wrap(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_CURSOR_PENDING_WRAP -> bool);
typed_get!(fn terminal_data_width_px(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_WIDTH_PX -> u32);
typed_get!(fn terminal_data_height_px(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_HEIGHT_PX -> u32);
typed_get!(fn terminal_data_scrollback_rows(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_SCROLLBACK_ROWS -> usize);
typed_get!(fn terminal_data_total_rows(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_TOTAL_ROWS -> usize);
typed_get!(fn terminal_data_mouse_tracking(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING -> bool);
typed_get!(fn terminal_data_active_screen(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN -> i32);
typed_get!(fn terminal_data_kitty_keyboard_flags(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_KITTY_KEYBOARD_FLAGS -> u8);
typed_get!(fn terminal_data_kitty_graphics(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS -> GhosttyKittyGraphics);
typed_get!(fn terminal_data_selection(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_SELECTION -> GhosttySelection);
typed_get!(fn terminal_data_color_foreground(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND -> GhosttyColorRgb);
typed_get!(fn terminal_data_color_background(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND -> GhosttyColorRgb);
typed_get!(fn terminal_data_color_cursor(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_COLOR_CURSOR -> GhosttyColorRgb);
typed_get!(fn terminal_data_color_palette(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_COLOR_PALETTE -> [GhosttyColorRgb; 256]);
typed_get!(fn terminal_data_color_palette_default(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT -> [GhosttyColorRgb; 256]);
typed_get!(#[cfg(test)] fn terminal_data_color_foreground_default(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND_DEFAULT -> GhosttyColorRgb);
typed_get!(#[cfg(test)] fn terminal_data_color_background_default(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND_DEFAULT -> GhosttyColorRgb);
typed_get!(#[cfg(test)] fn terminal_data_cols(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_COLS -> u16);
typed_get!(#[cfg(test)] fn terminal_data_rows(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_ROWS -> u16);
typed_get!(#[cfg(test)] fn terminal_data_scrollback_max_lines(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_SCROLLBACK_MAX_LINES -> usize);
typed_get!(fn terminal_data_scrollback_stored_bytes(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_SCROLLBACK_STORED_BYTES -> usize);
typed_get!(#[cfg(test)] fn terminal_data_scrollback_max_bytes(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_SCROLLBACK_MAX_BYTES -> usize);
typed_get!(#[cfg(test)] fn terminal_data_clipboard_write_max_bytes(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_CLIPBOARD_WRITE_MAX_BYTES -> usize);
typed_get!(fn terminal_data_kitty_image_storage_limit(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_KITTY_IMAGE_STORAGE_LIMIT -> u64);
typed_get!(#[cfg(test)] fn terminal_data_kitty_image_medium_file(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_KITTY_IMAGE_MEDIUM_FILE -> bool);
typed_get!(#[cfg(test)] fn terminal_data_kitty_image_medium_temp_file(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_KITTY_IMAGE_MEDIUM_TEMP_FILE -> GhosttyString);
typed_get!(#[cfg(test)] fn terminal_data_kitty_image_medium_shared_mem(GhosttyTerminal) = ghostty_terminal_get, GHOSTTY_TERMINAL_DATA_KITTY_IMAGE_MEDIUM_SHARED_MEM -> bool);

// -- terminal options
typed_set!(fn terminal_opt_userdata(GhosttyTerminal, ptr *const c_void) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_USERDATA);
typed_set!(fn terminal_opt_write_pty(GhosttyTerminal, ptr GhosttyTerminalWritePtyFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_WRITE_PTY);
typed_set!(fn terminal_opt_size(GhosttyTerminal, ptr GhosttyTerminalSizeFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_SIZE);
typed_set!(fn terminal_opt_device_attributes(GhosttyTerminal, ptr GhosttyTerminalDeviceAttributesFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_DEVICE_ATTRIBUTES);
typed_set!(fn terminal_opt_xtversion(GhosttyTerminal, ptr GhosttyTerminalXtversionFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_XTVERSION);
typed_set!(fn terminal_opt_title_changed(GhosttyTerminal, ptr GhosttyTerminalTitleChangedFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_TITLE_CHANGED);
typed_set!(fn terminal_opt_bell(GhosttyTerminal, ptr GhosttyTerminalBellFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_BELL);
typed_set!(fn terminal_opt_desktop_notification(GhosttyTerminal, ptr GhosttyTerminalDesktopNotificationFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_DESKTOP_NOTIFICATION);
typed_set!(fn terminal_opt_progress_report(GhosttyTerminal, ptr GhosttyTerminalProgressReportFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_PROGRESS_REPORT);
typed_set!(fn terminal_opt_pwd_changed(GhosttyTerminal, ptr GhosttyTerminalPwdChangedFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_PWD_CHANGED);
typed_set!(fn terminal_opt_render_hold(GhosttyTerminal, ptr GhosttyTerminalRenderHoldFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_RENDER_HOLD);
typed_set!(fn terminal_opt_clipboard_write(GhosttyTerminal, ptr GhosttyTerminalClipboardWriteFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE);
typed_set!(fn terminal_opt_clipboard_read(GhosttyTerminal, ptr GhosttyTerminalClipboardReadFn) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_CLIPBOARD_READ);
typed_set!(fn terminal_opt_scrollback_max_bytes(GhosttyTerminal, Option<&usize>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES);
typed_set!(fn terminal_opt_scrollback_bytes_mode(GhosttyTerminal, Option<&i32>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_SCROLLBACK_BYTES_MODE);
typed_set!(fn terminal_opt_scrollback_resident_budget(GhosttyTerminal, Option<&usize>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_SCROLLBACK_RESIDENT_BUDGET);
typed_set!(fn terminal_opt_lazy_reflow(GhosttyTerminal, Option<&bool>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_LAZY_REFLOW);
typed_set!(fn terminal_opt_scrollback_max_lines(GhosttyTerminal, Option<&usize>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES);
typed_set!(fn terminal_opt_clipboard_write_max_bytes(GhosttyTerminal, &usize) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE_MAX_BYTES);
typed_set!(fn terminal_opt_color_foreground(GhosttyTerminal, Option<&GhosttyColorRgb>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND);
typed_set!(fn terminal_opt_color_background(GhosttyTerminal, Option<&GhosttyColorRgb>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND);
typed_set!(fn terminal_opt_color_cursor(GhosttyTerminal, Option<&GhosttyColorRgb>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_COLOR_CURSOR);
typed_set!(fn terminal_opt_color_palette(GhosttyTerminal, Option<&[GhosttyColorRgb; 256]>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_COLOR_PALETTE);
typed_set!(fn terminal_opt_kitty_image_storage_limit(GhosttyTerminal, &u64) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT);
typed_set!(fn terminal_opt_kitty_image_medium_file(GhosttyTerminal, &bool) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_FILE);
typed_set!(fn terminal_opt_kitty_image_medium_temp_file(GhosttyTerminal, &GhosttyString) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_TEMP_FILE);
typed_set!(fn terminal_opt_kitty_image_medium_shared_mem(GhosttyTerminal, &bool) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_SHARED_MEM);
typed_set!(fn terminal_opt_mode(GhosttyTerminal, &GhosttyTerminalModeConfig) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_MODE);
typed_set!(fn terminal_opt_mode_default(GhosttyTerminal, &GhosttyTerminalModeConfig) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_MODE_DEFAULT);
typed_set!(fn terminal_opt_selection(GhosttyTerminal, Option<&GhosttySelection>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_SELECTION);
typed_set!(fn terminal_opt_terminfo_name(GhosttyTerminal, &GhosttyString) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_TERMINFO_NAME);
typed_set!(fn terminal_opt_default_cursor_style(GhosttyTerminal, Option<&i32>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_DEFAULT_CURSOR_STYLE);
typed_set!(fn terminal_opt_default_cursor_blink(GhosttyTerminal, Option<&bool>) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_DEFAULT_CURSOR_BLINK);
typed_set!(#[cfg(feature = "oracle-checksum")] fn terminal_opt_xt_checksum_report(GhosttyTerminal, &bool) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_XT_CHECKSUM_REPORT);
typed_set!(#[cfg(feature = "oracle-checksum")] fn terminal_opt_xt_checksum_extension(GhosttyTerminal, &u8) = ghostty_terminal_set, GHOSTTY_TERMINAL_OPT_XT_CHECKSUM_EXTENSION);

// -- render state, rows, cells
typed_get!(fn render_data_dirty(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_DIRTY -> i32);
typed_get!(fn render_data_rows(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_ROWS -> u16);
typed_get!(fn render_data_cols(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_COLS -> u16);
typed_get!(fn render_data_cursor_viewport_has_value(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_HAS_VALUE -> bool);
typed_get!(fn render_data_cursor_viewport_x(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_X -> u16);
typed_get!(fn render_data_cursor_viewport_y(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_Y -> u16);
typed_get!(fn render_data_cursor_visible(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_CURSOR_VISIBLE -> bool);
typed_get!(fn render_data_cursor_blinking(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_CURSOR_BLINKING -> bool);
typed_get!(fn render_data_cursor_visual_style(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_CURSOR_VISUAL_STYLE -> i32);
typed_get!(fn render_data_colors(GhosttyRenderState, seed: GhosttyRenderStateColors) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_COLORS);
typed_get!(fn render_data_row_iterator(GhosttyRenderState, seed: GhosttyRenderStateRowIterator) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR);
typed_get!(fn render_data_image_placements_generation(GhosttyRenderState) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_IMAGE_PLACEMENTS_GENERATION -> u64);
typed_get!(fn render_data_image_iterator(GhosttyRenderState, seed: GhosttyRenderStateImageIterator) = ghostty_render_state_get, GHOSTTY_RENDER_STATE_DATA_IMAGE_ITERATOR);
typed_get!(fn image_data_protocol(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_PROTOCOL -> i32);
typed_get!(fn image_data_image_id(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_IMAGE_ID -> u32);
typed_get!(fn image_data_generation(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_IMAGE_GENERATION -> u64);
typed_get!(fn image_data_layer(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_LAYER -> i32);
typed_get!(fn image_data_z(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_Z -> i32);
typed_get!(fn image_data_col(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_VIEWPORT_COL -> i32);
typed_get!(fn image_data_row(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_VIEWPORT_ROW -> i32);
typed_get!(fn image_data_grid_cols(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_GRID_COLS -> u32);
typed_get!(fn image_data_grid_rows(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_GRID_ROWS -> u32);
typed_get!(fn image_data_offset_x(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_CELL_OFFSET_X -> u32);
typed_get!(fn image_data_offset_y(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_CELL_OFFSET_Y -> u32);
typed_get!(fn image_data_pixel_width(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_PIXEL_WIDTH -> u32);
typed_get!(fn image_data_pixel_height(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_PIXEL_HEIGHT -> u32);
typed_get!(fn image_data_source_x(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_X -> u32);
typed_get!(fn image_data_source_y(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_Y -> u32);
typed_get!(fn image_data_source_width(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_WIDTH -> u32);
typed_get!(fn image_data_source_height(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_HEIGHT -> u32);
typed_get!(fn image_data_placement_id(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_KITTY_PLACEMENT_ID -> u32);
typed_get!(fn image_data_kind(GhosttyRenderStateImageIterator) = ghostty_render_state_image_get, GHOSTTY_RENDER_STATE_IMAGE_DATA_KITTY_KIND -> i32);
typed_get!(fn row_data_dirty(GhosttyRenderStateRowIterator) = ghostty_render_state_row_get, GHOSTTY_RENDER_STATE_ROW_DATA_DIRTY -> bool);
typed_get!(fn row_data_raw(GhosttyRenderStateRowIterator) = ghostty_render_state_row_get, GHOSTTY_RENDER_STATE_ROW_DATA_RAW -> GhosttyRow);
typed_get!(fn row_data_id(GhosttyRenderStateRowIterator) = ghostty_render_state_row_get, GHOSTTY_RENDER_STATE_ROW_DATA_ID -> GhosttyRenderStateRowId);
typed_get!(fn row_data_selection(GhosttyRenderStateRowIterator, seed: GhosttyRenderStateRowSelection) = ghostty_render_state_row_get, GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION);
typed_get!(fn row_data_cells(GhosttyRenderStateRowIterator, seed: GhosttyRenderStateRowCells) = ghostty_render_state_row_get, GHOSTTY_RENDER_STATE_ROW_DATA_CELLS);
typed_get!(fn cells_data_raw(GhosttyRenderStateRowCells) = ghostty_render_state_row_cells_get, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW -> GhosttyCell);
typed_get!(fn cells_data_style(GhosttyRenderStateRowCells) = ghostty_render_state_row_cells_get, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE -> GhosttyStyle);
typed_get!(fn cells_data_graphemes_buf(GhosttyRenderStateRowCells, seed: GhosttyCodepointBuffer) = ghostty_render_state_row_cells_get, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF, raw);
typed_get!(fn cell_data_wide(GhosttyCell) = ghostty_cell_get, GHOSTTY_CELL_DATA_WIDE -> i32);
typed_get!(fn cell_data_has_hyperlink(GhosttyCell) = ghostty_cell_get, GHOSTTY_CELL_DATA_HAS_HYPERLINK -> bool);
typed_get!(fn cell_data_codepoint(GhosttyCell) = ghostty_cell_get, GHOSTTY_CELL_DATA_CODEPOINT -> u32);
typed_get!(fn row_value_wrap(GhosttyRow) = ghostty_row_get, GHOSTTY_ROW_DATA_WRAP -> bool);

// -- Kitty graphics
typed_get!(fn kitty_data_generation(GhosttyKittyGraphics) = ghostty_kitty_graphics_get, GHOSTTY_KITTY_GRAPHICS_DATA_GENERATION -> u64);
typed_get!(fn kitty_image_data_width(GhosttyKittyGraphicsImage) = ghostty_kitty_graphics_image_get, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_WIDTH -> u32);
typed_get!(fn kitty_image_data_height(GhosttyKittyGraphicsImage) = ghostty_kitty_graphics_image_get, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_HEIGHT -> u32);
typed_get!(fn kitty_image_data_format(GhosttyKittyGraphicsImage) = ghostty_kitty_graphics_image_get, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_FORMAT -> i32);
typed_get!(fn kitty_image_data_pixels(GhosttyKittyGraphicsImage) = ghostty_kitty_graphics_image_get, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_PIXELS -> GhosttyString);
typed_get!(fn kitty_image_data_generation(GhosttyKittyGraphicsImage) = ghostty_kitty_graphics_image_get, GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_GENERATION -> u64);

// -- Kitty graphics

// -- encoders, formatter, system
typed_set!(fn sys_opt_decode_png(ptr GhosttySysDecodePngFn) = ghostty_sys_set, GHOSTTY_SYS_OPT_DECODE_PNG);
typed_set!(fn sys_opt_log(ptr GhosttySysLogFn) = ghostty_sys_set, GHOSTTY_SYS_OPT_LOG);
typed_set!(fn mouse_encoder_opt_size(GhosttyMouseEncoder, &GhosttyMouseEncoderSize) = ghostty_mouse_encoder_set, GHOSTTY_MOUSE_ENCODER_OPT_SIZE);
typed_set!(fn mouse_encoder_opt_any_button_pressed(GhosttyMouseEncoder, &bool) = ghostty_mouse_encoder_set, GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED);
typed_set!(fn mouse_encoder_opt_track_last_cell(GhosttyMouseEncoder, &bool) = ghostty_mouse_encoder_set, GHOSTTY_MOUSE_ENCODER_OPT_TRACK_LAST_CELL);
typed_set!(fn formatter_opt_emit(GhosttyFormatter, &i32) = ghostty_formatter_set, GHOSTTY_FORMATTER_OPT_EMIT);
typed_set!(fn formatter_opt_unwrap(GhosttyFormatter, &bool) = ghostty_formatter_set, GHOSTTY_FORMATTER_OPT_UNWRAP);
typed_set!(fn formatter_opt_trim(GhosttyFormatter, &bool) = ghostty_formatter_set, GHOSTTY_FORMATTER_OPT_TRIM);
typed_set!(fn formatter_opt_selection(GhosttyFormatter, Option<&GhosttySelection>) = ghostty_formatter_set, GHOSTTY_FORMATTER_OPT_SELECTION);
typed_set!(fn formatter_opt_extras(GhosttyFormatter, &u32) = ghostty_formatter_set, GHOSTTY_FORMATTER_OPT_EXTRAS);

/// Logs a result the wrapper cannot act on.
fn log_refused(step: &str, rc: GhosttyResult) {
    if rc != GHOSTTY_SUCCESS {
        log::debug!("libghostty-vt refused {step}: code {rc}");
    }
}
/// Route libghostty-vt's internal logs to [`crate::log_bridge::forward`].
///
/// libghostty-vt keeps the callback in an unsynchronised global, so call
/// this once, before any `Terminal` exists. Returns `false` if the library
/// refused the callback.
pub fn install_log_callback() -> bool {
    sys_opt_log(log_trampoline) == GHOSTTY_SUCCESS
}

unsafe extern "C" fn log_trampoline(
    _userdata: *mut c_void,
    level: std::os::raw::c_int,
    scope: *const u8,
    scope_len: usize,
    message: *const u8,
    message_len: usize,
) {
    // SAFETY: the library guarantees both buffers are valid for the call.
    let (scope, message) =
        unsafe { (raw_slice(scope, scope_len), raw_slice(message, message_len)) };
    crate::log_bridge::forward(level, scope, message);
}

/// A borrowed byte slice from a C pointer, empty for null or zero length.
///
/// # Safety
/// A non-null `ptr` must point to `len` readable bytes for `'a`.
unsafe fn raw_slice<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: upheld by the caller.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// libghostty-vt's raw working directory (an unvalidated OSC 7 / OSC 9;9
/// payload), copied out; empty when unset.
///
/// `terminal` must be a live handle from `ghostty_terminal_new`; the
/// [`crate::Terminal`] owning it guarantees that.
pub(crate) fn terminal_pwd(terminal: GhosttyTerminal) -> Vec<u8> {
    match terminal_data_pwd(terminal) {
        // SAFETY: the library returns a borrowed buffer valid until the next
        // write or reset; it is copied before this function returns.
        Ok(gs) => unsafe { raw_slice(gs.ptr, gs.len) }.to_vec(),
        Err(_) => Vec::new(),
    }
}

/// Current value of `mode`, or `None` if libghostty-vt does not know the mode.
///
/// `terminal` must be a live handle from `ghostty_terminal_new`; the
/// [`crate::Terminal`] owning it guarantees that.
pub(crate) fn terminal_mode(terminal: GhosttyTerminal, mode: GhosttyMode) -> Option<bool> {
    let seed = GhosttyTerminalModeConfig { mode, value: false };
    terminal_data_mode(terminal, seed)
        .ok()
        .map(|config| config.value)
}

/// Sets the primary screen's scrollback limits; `None` lifts a limit.
///
/// `terminal` must be live. Bytes are set first: `Some(0)` bytes is
/// upstream's "no scrollback" switch and erases history. Both limits prune
/// whole pages only. "No byte limit" is sent as `usize::MAX`: NULL would
/// restore the 10 000-byte default, which prunes almost at once.
pub(crate) fn terminal_set_scrollback_limits(
    terminal: GhosttyTerminal,
    max_bytes: Option<usize>,
    max_lines: Option<usize>,
) -> Result<(), (&'static str, GhosttyResult)> {
    let bytes = max_bytes.unwrap_or(usize::MAX);
    let rc = terminal_opt_scrollback_max_bytes(terminal, Some(&bytes));
    if rc != GHOSTTY_SUCCESS {
        return Err(("scrollback_max_bytes", rc));
    }
    let rc = terminal_opt_scrollback_max_lines(terminal, max_lines.as_ref());
    if rc != GHOSTTY_SUCCESS {
        return Err(("scrollback_max_lines", rc));
    }
    Ok(())
}

/// Sets the primary screen's byte-cap mode (`GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_*`).
///
/// `terminal` must be live. The cap is the one set by [`terminal_set_scrollback_limits`].
pub(crate) fn terminal_set_scrollback_bytes_mode(
    terminal: GhosttyTerminal,
    mode: i32,
) -> Result<(), (&'static str, GhosttyResult)> {
    match terminal_opt_scrollback_bytes_mode(terminal, Some(&mode)) {
        GHOSTTY_SUCCESS => Ok(()),
        rc => Err(("scrollback_bytes_mode", rc)),
    }
}

/// Sets the resident bytes above which a new history page compresses an old one;
/// `None` turns it off. `terminal` must be live.
pub(crate) fn terminal_set_scrollback_resident_budget(
    terminal: GhosttyTerminal,
    budget: Option<usize>,
) -> Result<(), (&'static str, GhosttyResult)> {
    match terminal_opt_scrollback_resident_budget(terminal, budget.as_ref()) {
        GHOSTTY_SUCCESS => Ok(()),
        rc => Err(("scrollback_resident_budget", rc)),
    }
}

/// Bytes the primary screen's pages count against a `stored` cap; O(1).
/// `terminal` must be live.
pub(crate) fn terminal_scrollback_stored_bytes(terminal: GhosttyTerminal) -> usize {
    terminal_data_scrollback_stored_bytes(terminal).unwrap_or(0)
}

/// Caps OSC 5522 write transactions at `bytes` decoded bytes; false when
/// libghostty refuses. `terminal` must be live.
pub(crate) fn terminal_set_clipboard_write_max_bytes(
    terminal: GhosttyTerminal,
    bytes: usize,
) -> bool {
    terminal_opt_clipboard_write_max_bytes(terminal, &bytes) == GHOSTTY_SUCCESS
}

/// Sets one default dynamic colour (`option` is `OPT_COLOR_FOREGROUND`,
/// `_BACKGROUND` or `_CURSOR`); `None` clears it. False when libghostty
/// refuses (or `option` is none of the three). `terminal` must be live.
pub(crate) fn terminal_set_default_color(
    terminal: GhosttyTerminal,
    option: i32,
    color: Option<GhosttyColorRgb>,
) -> bool {
    let color = color.as_ref();
    let rc = match option {
        GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND => terminal_opt_color_foreground(terminal, color),
        GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND => terminal_opt_color_background(terminal, color),
        GHOSTTY_TERMINAL_OPT_COLOR_CURSOR => terminal_opt_color_cursor(terminal, color),
        _ => GHOSTTY_INVALID_VALUE,
    };
    rc == GHOSTTY_SUCCESS
}

/// Sets the default 256-colour palette; `None` restores libghostty's stock
/// xterm palette. Program-set (OSC 4) entries stay set. False when libghostty
/// refuses. `terminal` must be live.
pub(crate) fn terminal_set_default_palette(
    terminal: GhosttyTerminal,
    palette: Option<&[GhosttyColorRgb; 256]>,
) -> bool {
    terminal_opt_color_palette(terminal, palette) == GHOSTTY_SUCCESS
}

/// A colour of a live `terminal` (`data` is one of the `DATA_COLOR_*`
/// foreground/background/cursor kinds); `None` when unset or `data` is another kind.
pub(crate) fn terminal_color(terminal: GhosttyTerminal, data: i32) -> Option<GhosttyColorRgb> {
    match data {
        GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND => terminal_data_color_foreground(terminal),
        GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND => terminal_data_color_background(terminal),
        GHOSTTY_TERMINAL_DATA_COLOR_CURSOR => terminal_data_color_cursor(terminal),
        #[cfg(test)]
        GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND_DEFAULT => {
            terminal_data_color_foreground_default(terminal)
        }
        #[cfg(test)]
        GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND_DEFAULT => {
            terminal_data_color_background_default(terminal)
        }
        _ => Err(GHOSTTY_INVALID_VALUE),
    }
    .ok()
}

/// A palette of a live `terminal` (`DATA_COLOR_PALETTE` or `_PALETTE_DEFAULT`).
pub(crate) fn terminal_palette(
    terminal: GhosttyTerminal,
    data: i32,
) -> Option<[GhosttyColorRgb; 256]> {
    match data {
        GHOSTTY_TERMINAL_DATA_COLOR_PALETTE => terminal_data_color_palette(terminal),
        GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT => {
            terminal_data_color_palette_default(terminal)
        }
        _ => Err(GHOSTTY_INVALID_VALUE),
    }
    .ok()
}

/// The OSC 5522 write cap in force on a live `terminal`.
#[cfg(test)]
pub(crate) fn terminal_clipboard_write_max_bytes(terminal: GhosttyTerminal) -> usize {
    terminal_data_clipboard_write_max_bytes(terminal).unwrap_or(0)
}

/// Creates a terminal with the given scrollback limits (see
/// [`terminal_set_scrollback_limits`]); the caller owns the handle and frees
/// it with `ghostty_terminal_free` (see `Drop for crate::Terminal`).
///
/// `cols` and `rows` must be non-zero. On failure, returns the failing step
/// and its result code; nothing leaks.
pub(crate) fn terminal_new(
    cols: u16,
    rows: u16,
    max_bytes: Option<usize>,
    max_lines: Option<usize>,
) -> Result<GhosttyTerminal, (&'static str, GhosttyResult)> {
    let mut handle: GhosttyTerminal = std::ptr::null_mut();
    // SAFETY: a null allocator selects the default; `handle` is a valid out
    // pointer.
    let rc = unsafe { ghostty_terminal_new(std::ptr::null(), &mut handle, cols, rows) };
    if rc != GHOSTTY_SUCCESS {
        return Err(("ghostty_terminal_new", rc));
    }
    if let Err(e) = terminal_set_scrollback_limits(handle, max_bytes, max_lines) {
        // SAFETY: `handle` came from `ghostty_terminal_new` and is not used again.
        unsafe { ghostty_terminal_free(handle) };
        return Err(e);
    }
    Ok(handle)
}

/// Sets the Kitty image storage limit and enables the file, temporary-file
/// and shared-memory transmission mediums.
///
/// `terminal` must be live. `temp_dir` is the directory temporary-file
/// transmissions must live in (libghostty-vt copies it, and also always
/// accepts `/tmp` and `/dev/shm`).
pub(crate) fn terminal_enable_kitty_graphics(
    terminal: GhosttyTerminal,
    storage_limit_bytes: u64,
    temp_dir: &[u8],
) -> Result<(), (&'static str, GhosttyResult)> {
    let enabled = true;
    let temp_dir = GhosttyString {
        ptr: temp_dir.as_ptr(),
        len: temp_dir.len(),
    };
    let check = |step: &'static str, rc: GhosttyResult| {
        if rc == GHOSTTY_SUCCESS {
            Ok(())
        } else {
            Err((step, rc))
        }
    };
    check(
        "kitty_image_storage_limit",
        terminal_opt_kitty_image_storage_limit(terminal, &storage_limit_bytes),
    )?;
    check(
        "kitty_image_medium_file",
        terminal_opt_kitty_image_medium_file(terminal, &enabled),
    )?;
    // The temp-dir bytes are borrowed and copied by the library before it returns.
    check(
        "kitty_image_medium_temp_file",
        terminal_opt_kitty_image_medium_temp_file(terminal, &temp_dir),
    )?;
    check(
        "kitty_image_medium_shared_mem",
        terminal_opt_kitty_image_medium_shared_mem(terminal, &enabled),
    )
}

/// The Kitty image storage of `terminal`, or `None` when it is unavailable.
///
/// `terminal` must be live. The handle points into the terminal and is valid
/// only until the terminal is next mutated; [`crate::KittyGraphics`] ties it
/// to a shared borrow.
pub(crate) fn terminal_kitty_graphics(terminal: GhosttyTerminal) -> Option<GhosttyKittyGraphics> {
    terminal_data_kitty_graphics(terminal)
        .ok()
        .filter(|handle| !handle.is_null())
}

/// Whether the render-state row `iterator` is on is soft-wrapped.
///
/// `iterator` must be live and positioned on a row (its last `next`
/// returned true). On error, returns the failing step and its code.
pub(crate) fn render_row_wrap(
    iterator: GhosttyRenderStateRowIterator,
) -> Result<bool, (&'static str, GhosttyResult)> {
    let row = row_data_raw(iterator).map_err(|rc| ("render_state_row_get(RAW)", rc))?;
    row_value_wrap(row).map_err(|rc| ("row_get(WRAP)", rc))
}

/// Sets `event`'s text and the unshifted codepoint taken from its first
/// character; `None` or `""` clears both.
///
/// `event` must be live. The library keeps the text pointer without copying,
/// so `text` must outlive the next encode of `event`. Clearing on every call
/// stops a later event from reusing an earlier, possibly freed, string.
pub(crate) fn key_event_set_text(event: GhosttyKeyEvent, text: Option<&str>) {
    let text = text.unwrap_or("");
    let (ptr, codepoint) = match text.chars().next() {
        Some(ch) => (text.as_ptr(), u32::from(ch)),
        None => (std::ptr::null(), 0),
    };
    // SAFETY: `event` is live (caller contract); `ptr` is null with length
    // 0, or points at `text.len()` bytes that outlive the encode.
    let rc = unsafe {
        ghostty_key_event_set_utf8(
            event,
            GhosttyString {
                ptr,
                len: text.len(),
            },
        )
    };
    log_refused("key_event_set_utf8", rc);
    key_event_set_unshifted_codepoint(event, codepoint);
}

/// A new key event from the default allocator; free it with [`key_event_free`].
pub(crate) fn key_event_new() -> Result<GhosttyKeyEvent, GhosttyResult> {
    let mut event: GhosttyKeyEvent = std::ptr::null_mut();
    // SAFETY: a null allocator selects the default one; `event` is written
    // on success only.
    let rc = unsafe { ghostty_key_event_new(std::ptr::null(), &mut event) };
    if rc == GHOSTTY_SUCCESS {
        Ok(event)
    } else {
        Err(rc)
    }
}

/// Frees `event`, which must be live and is never used again.
pub(crate) fn key_event_free(event: GhosttyKeyEvent) {
    // SAFETY: `event` is live and dropped by its only owner (caller contract).
    unsafe { ghostty_key_event_free(event) }
}

/// Marks `event` as typed during an input-method composition; the encoder
/// then encodes only modifier keys. `event` must be live.
pub(crate) fn key_event_set_composing(event: GhosttyKeyEvent, composing: bool) {
    // SAFETY: `event` is live (caller contract).
    log_refused("key_event_set_composing", unsafe {
        ghostty_key_event_set_composing(event, composing)
    });
}

/// Sets `event`'s UTF-8 text without touching its unshifted codepoint; `""`
/// clears it.
///
/// `event` must be live. The library keeps the pointer without copying, so
/// `text` must stay unchanged until the next encode of `event`.
pub(crate) fn key_event_set_utf8(event: GhosttyKeyEvent, text: &str) {
    let ptr = if text.is_empty() {
        std::ptr::null()
    } else {
        text.as_ptr()
    };
    // SAFETY: `event` is live; `ptr` is null with length 0, or points at
    // `text.len()` bytes that outlive the encode (caller contract).
    let rc = unsafe {
        ghostty_key_event_set_utf8(
            event,
            GhosttyString {
                ptr,
                len: text.len(),
            },
        )
    };
    log_refused("key_event_set_utf8", rc);
}

/// A zero-filled buffer from libghostty-vt's allocator, freed on drop
/// unless handed to the library with [`GhosttyBuffer::into_raw`].
///
/// Zero-filled so pixels a decoder does not write are transparent black,
/// never uninitialised memory exposed as `&mut [u8]`.
pub(crate) struct GhosttyBuffer {
    allocator: *const GhosttyAllocator,
    ptr: std::ptr::NonNull<u8>,
    len: usize,
}

impl GhosttyBuffer {
    /// Allocates `len` zeroed bytes, or `None` if `len` is 0 or allocation
    /// fails.
    ///
    /// `allocator` must be null (the default allocator) or the allocator
    /// libghostty-vt passed to the running callback, valid for the buffer's
    /// whole life.
    pub(crate) fn new_zeroed(allocator: *const GhosttyAllocator, len: usize) -> Option<Self> {
        // SAFETY: `allocator` is null or valid (caller contract); the call
        // returns null for a zero length or a failed allocation.
        let ptr = std::ptr::NonNull::new(unsafe { ghostty_alloc(allocator, len) })?;
        // SAFETY: `ptr` points at `len` freshly allocated writable bytes.
        unsafe { std::ptr::write_bytes(ptr.as_ptr(), 0, len) };
        Some(Self {
            allocator,
            ptr,
            len,
        })
    }

    /// The whole buffer, zeroed until written; the decoder fills it in place.
    pub(crate) fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `ptr` owns `len` initialised bytes (zeroed in
        // `new_zeroed`); `&mut self` makes this the only borrow.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }

    /// Gives up ownership as `(data, data_len)` for a `GhosttySysImage`;
    /// libghostty-vt frees it with the same allocator.
    pub(crate) fn into_raw(self) -> (*mut u8, usize) {
        let buf = std::mem::ManuallyDrop::new(self);
        (buf.ptr.as_ptr(), buf.len)
    }
}

impl Drop for GhosttyBuffer {
    fn drop(&mut self) {
        // SAFETY: `ptr`/`len` came from `ghostty_alloc` with this allocator
        // and are freed once; `into_raw` skips this drop.
        unsafe { ghostty_free(self.allocator, self.ptr.as_ptr(), self.len) };
    }
}

/// Owner of a terminal's [`CallbackState`], whose address is the terminal's
/// `OPT_USERDATA`.
///
/// Created with `Box::leak` and freed only on drop: a `Box` field would
/// be retagged as unique each time the `Terminal` moves, invalidating the
/// pointer libghostty-vt holds. Every access, from Rust or a trampoline,
/// goes through `&CallbackState` (its fields are `Cell`s), so no `&mut`
/// ever aliases it.
///
/// Drop it only after the terminal it is registered with is freed.
pub(crate) struct CallbackUserdata(std::ptr::NonNull<CallbackState>);

impl CallbackUserdata {
    pub(crate) fn new(state: CallbackState) -> Self {
        Self(std::ptr::NonNull::from(Box::leak(Box::new(state))))
    }
}

impl std::ops::Deref for CallbackUserdata {
    type Target = CallbackState;

    fn deref(&self) -> &CallbackState {
        // SAFETY: the pointer comes from `Box::leak` and stays valid until
        // `drop`; only shared references are ever created from it.
        unsafe { self.0.as_ref() }
    }
}

impl Drop for CallbackUserdata {
    fn drop(&mut self) {
        // SAFETY: the pointer comes from `Box::leak` and is reclaimed once;
        // the owner guarantees no live terminal still points at it.
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

/// Points `terminal`'s userdata at `state` and registers every effect
/// callback; returns the options the library refused.
///
/// `terminal` must be live, and `state` must outlive it (see
/// [`CallbackUserdata`]).
pub(crate) fn register_callbacks(terminal: GhosttyTerminal, state: &CallbackUserdata) -> Vec<i32> {
    let results = [
        (
            GHOSTTY_TERMINAL_OPT_USERDATA,
            terminal_opt_userdata(terminal, state.0.as_ptr() as *const c_void),
        ),
        (
            GHOSTTY_TERMINAL_OPT_WRITE_PTY,
            terminal_opt_write_pty(terminal, write_pty_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_SIZE,
            terminal_opt_size(terminal, size_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_DEVICE_ATTRIBUTES,
            terminal_opt_device_attributes(terminal, device_attributes_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_XTVERSION,
            terminal_opt_xtversion(terminal, xtversion_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_TITLE_CHANGED,
            terminal_opt_title_changed(terminal, title_changed_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_BELL,
            terminal_opt_bell(terminal, bell_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_DESKTOP_NOTIFICATION,
            terminal_opt_desktop_notification(terminal, desktop_notification_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_PROGRESS_REPORT,
            terminal_opt_progress_report(terminal, progress_report_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_PWD_CHANGED,
            terminal_opt_pwd_changed(terminal, pwd_changed_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_RENDER_HOLD,
            terminal_opt_render_hold(terminal, render_hold_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE,
            terminal_opt_clipboard_write(terminal, clipboard_write_trampoline),
        ),
        (
            GHOSTTY_TERMINAL_OPT_CLIPBOARD_READ,
            terminal_opt_clipboard_read(terminal, clipboard_read_trampoline),
        ),
    ];
    results
        .into_iter()
        .filter(|&(_, rc)| rc != GHOSTTY_SUCCESS)
        .map(|(option, _)| option)
        .collect()
}

/// The title stored in `terminal`, copied out; empty when unset.
///
/// `terminal` must be live.
pub(crate) fn terminal_title(terminal: GhosttyTerminal) -> Vec<u8> {
    match terminal_data_title(terminal) {
        // SAFETY: the buffer is borrowed until the next write; copied here.
        Ok(gs) => unsafe { raw_slice(gs.ptr, gs.len) }.to_vec(),
        Err(_) => Vec::new(),
    }
}

// The trampolines below run synchronously inside a libghostty-vt call made
// by the `crate::Terminal` that owns `userdata`. They and the handlers they
// call do not panic: no unwrap, `Cell` not `RefCell`, and no indexing apart
// from constant in-bounds indices (DA1's `features[0..=3]` of 64). The
// clipboard ones allocate (the entry list, the copied text), and allocation
// failure aborts. So nothing unwinds into C.

/// The [`CallbackState`] behind `userdata`, or `None` for null.
///
/// # Safety
/// A non-null `userdata` must be the pointer [`register_callbacks`] set,
/// whose [`CallbackUserdata`] is still alive.
unsafe fn callback_state<'a>(userdata: *mut c_void) -> Option<&'a CallbackState> {
    // SAFETY: upheld by the caller; only shared references are created.
    unsafe { (userdata as *const CallbackState).as_ref() }
}

/// Queues the reply bytes (DA, DSR, size reports, …) for the PTY.
unsafe extern "C" fn write_pty_trampoline(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
) {
    // SAFETY: userdata per `callback_state`; `data` holds `len` bytes for
    // this call and is copied before it returns.
    let (state, data) = unsafe { (callback_state(userdata), raw_slice(data, len)) };
    if let Some(state) = state.filter(|_| !data.is_empty()) {
        state.on_write_pty(data);
    }
}

/// Answers XTWINOPS size queries from the dimensions [`crate::Terminal`]
/// last stored.
unsafe extern "C" fn size_trampoline(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    out_size: *mut GhosttySizeReportSize,
) -> bool {
    // SAFETY: userdata per `callback_state`.
    let Some(state) = (unsafe { callback_state(userdata) }) else {
        return false;
    };
    if out_size.is_null() {
        return false;
    }
    let (rows, columns, cell_width, cell_height) = state.size();
    // SAFETY: non-null `out_size` is writable for this call.
    unsafe {
        out_size.write(GhosttySizeReportSize {
            rows,
            columns,
            cell_width,
            cell_height,
        });
    }
    true
}

/// Answers DA1/DA2/DA3 as a VT220 with 132 columns, selective erase and
/// ANSI colour, plus clipboard support (feature 52) while writes are allowed.
unsafe extern "C" fn device_attributes_trampoline(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    out_attrs: *mut GhosttyDeviceAttributes,
) -> bool {
    if out_attrs.is_null() {
        return false;
    }
    // SAFETY: userdata per `callback_state`.
    let clipboard =
        unsafe { callback_state(userdata) }.is_some_and(|state| !state.clipboard.writes_denied());
    // SAFETY: non-null `out_attrs` is writable for this call.
    let attrs = unsafe { &mut *out_attrs };
    attrs.primary.conformance_level = GHOSTTY_DA_CONFORMANCE_VT220;
    attrs.primary.features[0] = GHOSTTY_DA_FEATURE_COLUMNS_132;
    attrs.primary.features[1] = GHOSTTY_DA_FEATURE_SELECTIVE_ERASE;
    attrs.primary.features[2] = GHOSTTY_DA_FEATURE_ANSI_COLOR;
    attrs.primary.num_features = 3;
    if clipboard {
        attrs.primary.features[3] = GHOSTTY_DA_FEATURE_CLIPBOARD;
        attrs.primary.num_features = 4;
    }
    attrs.secondary.device_type = GHOSTTY_DA_DEVICE_TYPE_VT220;
    attrs.secondary.firmware_version = 1;
    attrs.secondary.rom_cartridge = 0;
    attrs.tertiary.unit_id = 0;
    true
}

/// XTVERSION reply set by [`set_xtversion`]; `tililix` until then.
static XTVERSION: OnceLock<&'static str> = OnceLock::new();

/// Sets the XTVERSION reply for every terminal; the first call wins.
pub fn set_xtversion(version: &'static str) {
    let _ = XTVERSION.set(version);
}

/// Reports the XTVERSION reply, from static memory.
unsafe extern "C" fn xtversion_trampoline(
    _terminal: GhosttyTerminal,
    _userdata: *mut c_void,
) -> GhosttyString {
    let version = XTVERSION.get().copied().unwrap_or("tililix");
    GhosttyString {
        ptr: version.as_ptr(),
        len: version.len(),
    }
}

/// Queues the title OSC 0/2 just stored in `terminal`.
unsafe extern "C" fn title_changed_trampoline(terminal: GhosttyTerminal, userdata: *mut c_void) {
    // SAFETY: userdata per `callback_state`.
    if let Some(state) = unsafe { callback_state(userdata) } {
        state.on_title_changed(&terminal_title(terminal));
    }
}

/// Queues a BEL.
unsafe extern "C" fn bell_trampoline(_terminal: GhosttyTerminal, userdata: *mut c_void) {
    // SAFETY: userdata per `callback_state`.
    if let Some(state) = unsafe { callback_state(userdata) } {
        state.on_bell();
    }
}

/// Queues an OSC 9/777 notification.
unsafe extern "C" fn desktop_notification_trampoline(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    notification: *const GhosttyTerminalDesktopNotification,
) {
    // SAFETY: userdata per `callback_state`.
    let Some(state) = (unsafe { callback_state(userdata) }) else {
        return;
    };
    // SAFETY: a non-null `notification` is valid for this call.
    let Some(n) = (unsafe { notification.as_ref() }) else {
        return;
    };
    // SAFETY: the strings are borrowed for this call and copied before it returns.
    let (title, body) = unsafe {
        (
            raw_slice(n.title.ptr, n.title.len),
            raw_slice(n.body.ptr, n.body.len),
        )
    };
    state.on_desktop_notification(title, body);
}

/// Queues an OSC 9;4 progress report.
unsafe extern "C" fn progress_report_trampoline(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    report: *const GhosttyTerminalProgressReport,
) {
    // SAFETY: userdata per `callback_state`.
    let Some(state) = (unsafe { callback_state(userdata) }) else {
        return;
    };
    // SAFETY: a non-null `report` is valid for this call.
    let Some(report) = (unsafe { report.as_ref() }) else {
        return;
    };
    state.on_progress_report(report.state, report.progress);
}

/// Queues the raw OSC 7 / OSC 9;9 payload just stored in `terminal`.
unsafe extern "C" fn pwd_changed_trampoline(terminal: GhosttyTerminal, userdata: *mut c_void) {
    // SAFETY: userdata per `callback_state`.
    if let Some(state) = unsafe { callback_state(userdata) } {
        state.on_pwd_reported(terminal_pwd(terminal));
    }
}

/// Answers a clipboard write (OSC 52, OSC 1337 Copy, OSC 5522) and queues
/// its event. Without an answer libghostty takes the write as denied.
unsafe extern "C" fn clipboard_write_trampoline(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    write: *const GhosttyClipboardWrite,
) {
    // SAFETY: userdata per `callback_state`.
    let Some(state) = (unsafe { callback_state(userdata) }) else {
        return;
    };
    // SAFETY: a non-null `write` is valid for this call.
    let Some(request) = (unsafe { write.as_ref() }) else {
        return;
    };
    let contents: &[GhosttyClipboardContent] =
        if request.contents.is_null() || request.contents_len == 0 {
            &[]
        } else {
            // SAFETY: a non-null `contents` holds `contents_len` entries for
            // this call.
            unsafe { std::slice::from_raw_parts(request.contents, request.contents_len) }
        };
    let entries: Vec<(&[u8], &[u8])> = contents
        .iter()
        .map(|content| {
            // SAFETY: both strings are borrowed for this call; the handler
            // copies the text before it returns.
            unsafe {
                (
                    raw_slice(content.mime.ptr, content.mime.len),
                    raw_slice(content.data.ptr, content.data.len),
                )
            }
        })
        .collect();
    let location = crate::clipboard::ClipboardLocation::from_ghostty(request.location);
    let result = match state.on_clipboard_write(location, &entries) {
        crate::clipboard::WriteResult::Success => GHOSTTY_CLIPBOARD_WRITE_RESULT_SUCCESS,
        crate::clipboard::WriteResult::Denied => GHOSTTY_CLIPBOARD_WRITE_RESULT_DENIED,
        crate::clipboard::WriteResult::InvalidData => GHOSTTY_CLIPBOARD_WRITE_RESULT_INVALID_DATA,
    };
    let reply = GhosttyClipboardWriteReply {
        size: std::mem::size_of::<GhosttyClipboardWriteReply>(),
        result,
        remember: false,
    };
    if let Some(reply_fn) = request.reply {
        // SAFETY: libghostty's reply function, called during the callback
        // with the request it came with; `reply` outlives the call.
        unsafe { reply_fn(write, &reply) };
    }
}

/// Notes a read without answering it: libghostty then writes its empty
/// OSC 52 answer (dropped by `CallbackState::on_write_pty`) or OSC 5522's
/// EPERM (passed through).
unsafe extern "C" fn clipboard_read_trampoline(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    read: *const GhosttyClipboardRead,
) {
    // SAFETY: userdata per `callback_state`.
    let Some(state) = (unsafe { callback_state(userdata) }) else {
        return;
    };
    // SAFETY: a non-null `read` is valid for this call.
    let Some(request) = (unsafe { read.as_ref() }) else {
        return;
    };
    state.on_clipboard_read(crate::clipboard::ClipboardLocation::from_ghostty(
        request.location,
    ));
}

// == render two-phase ==

/// Some rows changed; each row's own dirty flag says which.
pub const GHOSTTY_RENDER_STATE_DIRTY_PARTIAL: i32 = 1;
/// Everything changed (resize, screen switch, viewport jump): re-read every row.
pub const GHOSTTY_RENDER_STATE_DIRTY_FULL: i32 = 2;

extern "C" {
    /// Phase 1 of a two-phase update; needs exclusive access to `terminal`.
    pub(crate) fn ghostty_render_state_begin_update(
        state: GhosttyRenderState,
        terminal: GhosttyTerminal,
    ) -> GhosttyResult;
    /// Phase 2; touches only render-state memory. A no-op without a begin.
    pub(crate) fn ghostty_render_state_end_update(state: GhosttyRenderState) -> GhosttyResult;
    /// Clears the global and every per-row dirty flag.
    pub(crate) fn ghostty_render_state_clean(state: GhosttyRenderState) -> GhosttyResult;
}

/// A render state with its row iterator and row-cells handle, created and
/// freed together.
///
/// The three handles point only at memory libghostty-vt allocated for them,
/// never into a terminal, so the value may outlive the terminal it was last
/// updated from and may move between threads. Callers serialise every use
/// (the render mutex in `crate::snapshot`).
pub(crate) struct RenderStateHandles {
    state: GhosttyRenderState,
    rows: GhosttyRenderStateRowIterator,
    cells: GhosttyRenderStateRowCells,
    images: GhosttyRenderStateImageIterator,
}

// SAFETY: the handles are owned by this value alone, libghostty-vt ties
// them to no thread, and `&mut self` plus the render mutex serialise use.
unsafe impl Send for RenderStateHandles {}

impl RenderStateHandles {
    /// Allocates the four handles; on failure frees what was made and
    /// returns the failing step and its code.
    pub(crate) fn new() -> Result<Self, (&'static str, GhosttyResult)> {
        let mut state: GhosttyRenderState = std::ptr::null_mut();
        // SAFETY: a null allocator selects the default one; `state` receives the handle.
        let rc = unsafe { ghostty_render_state_new(std::ptr::null(), &mut state) };
        if rc != GHOSTTY_SUCCESS {
            return Err(("ghostty_render_state_new", rc));
        }
        let mut rows: GhosttyRenderStateRowIterator = std::ptr::null_mut();
        // SAFETY: as above.
        let rc = unsafe { ghostty_render_state_row_iterator_new(std::ptr::null(), &mut rows) };
        if rc != GHOSTTY_SUCCESS {
            // SAFETY: `state` was created above and is freed once.
            unsafe { ghostty_render_state_free(state) };
            return Err(("ghostty_render_state_row_iterator_new", rc));
        }
        let mut cells: GhosttyRenderStateRowCells = std::ptr::null_mut();
        // SAFETY: as above.
        let rc = unsafe { ghostty_render_state_row_cells_new(std::ptr::null(), &mut cells) };
        if rc != GHOSTTY_SUCCESS {
            // SAFETY: both were created above and are freed once.
            unsafe {
                ghostty_render_state_row_iterator_free(rows);
                ghostty_render_state_free(state);
            }
            return Err(("ghostty_render_state_row_cells_new", rc));
        }
        let mut images: GhosttyRenderStateImageIterator = std::ptr::null_mut();
        // SAFETY: as above.
        let rc = unsafe { ghostty_render_state_image_iterator_new(std::ptr::null(), &mut images) };
        if rc != GHOSTTY_SUCCESS {
            // SAFETY: all three were created above and are freed once.
            unsafe {
                ghostty_render_state_row_cells_free(cells);
                ghostty_render_state_row_iterator_free(rows);
                ghostty_render_state_free(state);
            }
            return Err(("ghostty_render_state_image_iterator_new", rc));
        }
        Ok(Self {
            state,
            rows,
            cells,
            images,
        })
    }

    /// Phase 1: captures `terminal` into the render state.
    ///
    /// `terminal` must be live and unmutated for the call: the caller holds
    /// `&mut Terminal`, i.e. the terminal lock.
    pub(crate) fn begin_update(&mut self, terminal: GhosttyTerminal) -> GhosttyResult {
        // SAFETY: `state` is live; `terminal` per the caller contract.
        unsafe { ghostty_render_state_begin_update(self.state, terminal) }
    }

    /// Phase 2: finishes the deferred work with no terminal access.
    pub(crate) fn end_update(&mut self) -> GhosttyResult {
        // SAFETY: `state` is live for as long as `self`.
        unsafe { ghostty_render_state_end_update(self.state) }
    }

    /// One-phase update (begin then end); same contract as `begin_update`.
    pub(crate) fn update(&mut self, terminal: GhosttyTerminal) -> GhosttyResult {
        // SAFETY: as in `begin_update`.
        unsafe { ghostty_render_state_update(self.state, terminal) }
    }

    /// Marks every dirty flag consumed; call after a complete copy.
    pub(crate) fn clean(&mut self) -> GhosttyResult {
        // SAFETY: `state` is live.
        unsafe { ghostty_render_state_clean(self.state) }
    }

    /// Global dirty state; an error reads as fully dirty.
    pub(crate) fn dirty(&self) -> i32 {
        render_data_dirty(self.state).unwrap_or(GHOSTTY_RENDER_STATE_DIRTY_FULL)
    }

    /// `(rows, cols)` captured by the last update.
    pub(crate) fn size(&self) -> (usize, usize) {
        let rows = render_data_rows(self.state).unwrap_or(0);
        let cols = render_data_cols(self.state).unwrap_or(0);
        (usize::from(rows), usize::from(cols))
    }
}

impl Drop for RenderStateHandles {
    fn drop(&mut self) {
        // SAFETY: each handle was created in `new` and is freed exactly once.
        unsafe {
            ghostty_render_state_image_iterator_free(self.images);
            ghostty_render_state_row_cells_free(self.cells);
            ghostty_render_state_row_iterator_free(self.rows);
            ghostty_render_state_free(self.state);
        }
    }
}

/// One placement of the render-state image list, as libghostty-vt reports it.
pub(crate) struct RawImageEntry {
    pub(crate) image_id: u32,
    pub(crate) generation: u64,
    pub(crate) layer: i32,
    pub(crate) z: i32,
    pub(crate) kind: i32,
    pub(crate) placement_id: u32,
    pub(crate) col: i32,
    pub(crate) row: i32,
    pub(crate) grid_cols: u32,
    pub(crate) grid_rows: u32,
    pub(crate) offset_x: u32,
    pub(crate) offset_y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) source_x: u32,
    pub(crate) source_y: u32,
    pub(crate) source_width: u32,
    pub(crate) source_height: u32,
}

impl RenderStateHandles {
    /// Opaque change counter of the image list; equality only. 0 when Kitty is off.
    pub(crate) fn image_placements_generation(&self) -> u64 {
        render_data_image_placements_generation(self.state).unwrap_or(0)
    }

    /// Points the image iterator at the list the last `begin_update` captured; false on error.
    pub(crate) fn fill_image_iterator(&mut self) -> bool {
        // The seed form returns the (filled) handle; it is the same iterator.
        render_data_image_iterator(self.state, self.images).is_ok()
    }

    /// Moves to the next placement; false past the last.
    pub(crate) fn next_image(&mut self) -> bool {
        // SAFETY: `images` is live and was filled from the current render state.
        unsafe { ghostty_render_state_image_iterator_next(self.images) }
    }

    /// The current placement, or `None` for another protocol or on any read error.
    pub(crate) fn read_image(&self) -> Option<RawImageEntry> {
        let it = self.images;
        if image_data_protocol(it).ok()? != GHOSTTY_IMAGE_PROTOCOL_KITTY {
            return None;
        }
        Some(RawImageEntry {
            image_id: image_data_image_id(it).ok()?,
            generation: image_data_generation(it).ok()?,
            layer: image_data_layer(it).ok()?,
            z: image_data_z(it).ok()?,
            kind: image_data_kind(it).ok()?,
            placement_id: image_data_placement_id(it).ok()?,
            col: image_data_col(it).ok()?,
            row: image_data_row(it).ok()?,
            grid_cols: image_data_grid_cols(it).ok()?,
            grid_rows: image_data_grid_rows(it).ok()?,
            offset_x: image_data_offset_x(it).ok()?,
            offset_y: image_data_offset_y(it).ok()?,
            width: image_data_pixel_width(it).ok()?,
            height: image_data_pixel_height(it).ok()?,
            source_x: image_data_source_x(it).ok()?,
            source_y: image_data_source_y(it).ok()?,
            source_width: image_data_source_width(it).ok()?,
            source_height: image_data_source_height(it).ok()?,
        })
    }
}

/// One render-state cell as [`RenderStateHandles::cell`] reads it.
pub(crate) struct RawCell {
    /// Codepoints written to the caller's buffer; 0 for an empty cell.
    pub(crate) len: usize,
    /// `GHOSTTY_CELL_WIDE_*`; narrow when the library gives no raw cell.
    pub(crate) wide: i32,
    /// The cell carries an OSC 8 link; false when the library gives no raw cell.
    pub(crate) hyperlink: bool,
    pub(crate) style: GhosttyStyle,
}

/// The cursor as the last update captured it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RenderCursor {
    /// `(row, col)` in the viewport; `None` when scrolled out of it.
    pub(crate) viewport: Option<(u16, u16)>,
    pub(crate) visible: bool,
    pub(crate) blinking: bool,
    /// `GHOSTTY_CURSOR_STYLE_*`.
    pub(crate) style: i32,
}

impl RenderStateHandles {
    /// Cursor position, visibility, blink and DECSCUSR style.
    pub(crate) fn cursor(&self) -> RenderCursor {
        let has_value = render_data_cursor_viewport_has_value(self.state).unwrap_or(false);
        let x = render_data_cursor_viewport_x(self.state).unwrap_or(0);
        let y = render_data_cursor_viewport_y(self.state).unwrap_or(0);
        RenderCursor {
            viewport: has_value.then_some((y, x)),
            visible: render_data_cursor_visible(self.state).unwrap_or(true),
            blinking: render_data_cursor_blinking(self.state).unwrap_or(false),
            style: render_data_cursor_visual_style(self.state)
                .unwrap_or(GHOSTTY_CURSOR_STYLE_BLOCK),
        }
    }

    /// Default colours and the 256-colour palette, or `None` on error.
    pub(crate) fn colors(&self) -> Option<GhosttyRenderStateColors> {
        render_data_colors(self.state, GhosttyRenderStateColors::init_sized()).ok()
    }

    /// Points the row iterator at the captured rows; false on error.
    pub(crate) fn load_rows(&mut self) -> bool {
        render_data_row_iterator(self.state, self.rows).is_ok()
    }

    /// Advances to the next row; false past the last one.
    pub(crate) fn next_row(&mut self) -> bool {
        // SAFETY: `rows` is live and was loaded by `load_rows`.
        unsafe { ghostty_render_state_row_iterator_next(self.rows) }
    }

    /// Whether the current row changed since the last clean; an error reads as dirty.
    pub(crate) fn row_dirty(&self) -> bool {
        row_data_dirty(self.rows).unwrap_or(true)
    }

    /// The current row's id, compared for equality only: it stays with the row while the
    /// screen scrolls, but is no unique name. The primary and alternate screens can hold the
    /// same ids, and a scroll region (DECSTBM) gives the rows it moves new ids. `[0, 0]`
    /// (never a valid id) on error.
    pub(crate) fn row_id(&self) -> [u64; 2] {
        row_data_id(self.rows).map_or([0, 0], |id| id.bits)
    }

    /// The current row's selected columns `(start, end)`, inclusive; `None` when none of its
    /// cells is selected, or on error.
    pub(crate) fn row_selection(&self) -> Option<(u16, u16)> {
        let seed = GhosttyRenderStateRowSelection {
            size: std::mem::size_of::<GhosttyRenderStateRowSelection>(),
            start_x: 0,
            end_x: 0,
        };
        row_data_selection(self.rows, seed)
            .ok()
            .map(|selection| (selection.start_x, selection.end_x))
    }

    /// Soft-wrap flag of the current row; an error reads as not wrapped.
    pub(crate) fn row_wrap(&self) -> bool {
        render_row_wrap(self.rows).unwrap_or_else(|(step, rc)| {
            log::debug!("{step} failed with code {rc}; row read as not wrapped");
            false
        })
    }

    /// Points the cell iterator at the current row's cells; false on error.
    pub(crate) fn load_cells(&mut self) -> bool {
        row_data_cells(self.rows, self.cells).is_ok()
    }

    /// Advances to the next cell of the current row; false past the last one.
    pub(crate) fn next_cell(&mut self) -> bool {
        // SAFETY: `cells` is live and was loaded by `load_cells`.
        unsafe { ghostty_render_state_row_cells_next(self.cells) }
    }

    /// Reads the current cell; its codepoints replace `codepoints`' contents.
    ///
    /// The library is asked for the cell's codepoints with the vector's
    /// capacity (at least 8) as the buffer size; a cell with more of them (a
    /// long combining or ZWJ sequence) is asked for again once, with the
    /// total the library reported. A cell that still fails reads as empty.
    pub(crate) fn cell(&self, codepoints: &mut Vec<u32>) -> RawCell {
        const FIRST_TRY: usize = 8;
        codepoints.clear();
        codepoints.resize(codepoints.capacity().max(FIRST_TRY), 0);
        let mut total = 0;
        for attempt in 0..2 {
            let seed = GhosttyCodepointBuffer {
                ptr: codepoints.as_mut_ptr(),
                cap: codepoints.len(),
                len: 0,
            };
            let (rc, buffer) = cells_data_graphemes_buf(self.cells, seed);
            match rc {
                GHOSTTY_SUCCESS => {
                    total = buffer.len;
                    break;
                }
                GHOSTTY_OUT_OF_SPACE if attempt == 0 => codepoints.resize(buffer.len, 0),
                _ => break,
            }
        }
        codepoints.truncate(total);
        let (mut wide, mut hyperlink) = (GHOSTTY_CELL_WIDE_NARROW, false);
        if let Ok(raw) = cells_data_raw(self.cells) {
            if raw != 0 {
                wide = cell_data_wide(raw).unwrap_or(GHOSTTY_CELL_WIDE_NARROW);
                hyperlink = cell_data_has_hyperlink(raw).unwrap_or(false);
            }
        }
        let style = cells_data_style(self.cells).unwrap_or_default();
        RawCell {
            len: total,
            wide,
            hyperlink,
            style,
        }
    }
}

/// Reverse video (DECSCNM, DEC private mode 5).
pub const GHOSTTY_MODE_REVERSE_COLORS: GhosttyMode = ghostty_mode_new(5, false);

impl GhosttyStyleColor {
    /// A palette colour; writing a union field is safe.
    pub fn from_palette(index: u8) -> Self {
        Self {
            tag: GHOSTTY_STYLE_COLOR_PALETTE,
            // All three bytes written: the palette index is the union's first byte.
            value: GhosttyStyleColorValue {
                rgb: GhosttyColorRgb {
                    r: index,
                    g: 0,
                    b: 0,
                },
            },
        }
    }

    /// The palette index, when the tag says palette.
    pub fn palette_index(&self) -> Option<u8> {
        if self.tag != GHOSTTY_STYLE_COLOR_PALETTE {
            return None;
        }
        // SAFETY: the tag names `palette` as the active field.
        Some(unsafe { self.value.palette })
    }

    /// The direct colour, when the tag says RGB.
    pub fn rgb(&self) -> Option<GhosttyColorRgb> {
        if self.tag != GHOSTTY_STYLE_COLOR_RGB {
            return None;
        }
        // SAFETY: the tag names `rgb` as the active field.
        Some(unsafe { self.value.rgb })
    }
}

/// Generation stamp of `image`, which changes on every add, replace or
/// animation frame; 0 on error.
///
/// `image` must be borrowed from storage of a terminal not mutated since.
pub(crate) fn kitty_image_generation(image: GhosttyKittyGraphicsImage) -> u64 {
    kitty_image_data_generation(image).unwrap_or(0)
}

/// Advances the playing animations of `graphics` to `now_ms` and returns the
/// absolute time of the next frame change; `None` when nothing is playing.
///
/// `graphics` must be a live storage handle of a terminal the caller holds
/// exclusively (the tick mutates storage and invalidates image handles).
pub(crate) fn kitty_animation_tick(graphics: GhosttyKittyGraphics, now_ms: u64) -> Option<u64> {
    let mut next_ms: u64 = 0;
    // SAFETY: `graphics` is live and exclusively held (caller contract);
    // `next_ms` is a valid out pointer, written only on GHOSTTY_SUCCESS.
    let rc = unsafe { ghostty_kitty_graphics_animation_tick(graphics, now_ms, &mut next_ms) };
    match rc {
        GHOSTTY_SUCCESS => Some(next_ms),
        GHOSTTY_NO_VALUE => None,
        other => {
            log::warn!("ghostty_kitty_graphics_animation_tick failed with code {other}");
            None
        }
    }
}

// == render hold / mode ==

/// `GHOSTTY_TERMINAL_OPT_MODE`: sets a mode's current value; never invokes
/// the render-hold callback (terminal.h, "Changing the mode yourself").
pub const GHOSTTY_TERMINAL_OPT_MODE: i32 = 35;
/// DEC private mode 2026, synchronized output.
pub const GHOSTTY_MODE_SYNC_OUTPUT: GhosttyMode = ghostty_mode_new(2026, false);
/// `GHOSTTY_TERMINAL_OPT_RENDER_HOLD`: callback fired when synchronized output begins or ends.
pub const GHOSTTY_TERMINAL_OPT_RENDER_HOLD: i32 = 42;

/// Render-hold callback: `held` is true when a hold begins, false when it
/// ends (mode reset, RIS, resize). Runs on the feeding thread.
pub type GhosttyTerminalRenderHoldFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, held: bool);

/// Hold begin/end, on the feeding thread inside a vt_write (terminal locked).
unsafe extern "C" fn render_hold_trampoline(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    held: bool,
) {
    // SAFETY: userdata per `callback_state`.
    if let Some(state) = unsafe { callback_state(userdata) } {
        state.on_render_hold(terminal, held);
    }
}

/// `GHOSTTY_TERMINAL_OPT_MODE_DEFAULT`: sets a mode's current value and the
/// value a full reset (RIS) restores.
pub const GHOSTTY_TERMINAL_OPT_MODE_DEFAULT: i32 = 34;
/// DEC private mode 2027, grapheme clustering: a cluster takes its Unicode
/// width, so an emoji made wide by VS16 (`⚠️`) gets two cells.
pub const GHOSTTY_MODE_GRAPHEME_CLUSTER: GhosttyMode = ghostty_mode_new(2027, false);

/// Sets `mode` on a live `terminal` and makes it the value RIS restores;
/// false when libghostty refuses it as a reset default.
pub(crate) fn terminal_set_mode_default(
    terminal: GhosttyTerminal,
    mode: GhosttyMode,
    value: bool,
) -> bool {
    let config = GhosttyTerminalModeConfig { mode, value };
    terminal_opt_mode_default(terminal, &config) == GHOSTTY_SUCCESS
}

/// Sets `mode` on a live `terminal`; false when libghostty refuses it.
pub(crate) fn terminal_set_mode(terminal: GhosttyTerminal, mode: GhosttyMode, value: bool) -> bool {
    let config = GhosttyTerminalModeConfig { mode, value };
    terminal_opt_mode(terminal, &config) == GHOSTTY_SUCCESS
}

// == terminal ==

/// Frees `terminal`, which must be live and is never used again.
pub(crate) fn terminal_free(terminal: GhosttyTerminal) {
    // SAFETY: `terminal` came from `ghostty_terminal_new` and is dropped by
    // its only owner (caller contract).
    unsafe { ghostty_terminal_free(terminal) }
}

/// Full reset (RIS) of a live `terminal`.
pub(crate) fn terminal_reset(terminal: GhosttyTerminal) {
    // SAFETY: `terminal` is live (caller contract).
    unsafe { ghostty_terminal_reset(terminal) }
}

/// Feeds `bytes` to a live `terminal`'s parser.
pub(crate) fn terminal_vt_write(terminal: GhosttyTerminal, bytes: &[u8]) {
    // SAFETY: `terminal` is live (caller contract); `bytes` is readable for
    // its length during the call.
    unsafe { ghostty_terminal_vt_write(terminal, bytes.as_ptr(), bytes.len()) }
}

/// Resizes a live `terminal` to `cols x rows` cells of the given pixel size.
/// The result code is ignored: a refused size keeps the old grid.
pub(crate) fn terminal_resize(
    terminal: GhosttyTerminal,
    cols: u16,
    rows: u16,
    cell_width_px: u32,
    cell_height_px: u32,
) {
    // SAFETY: `terminal` is live (caller contract); the call takes no pointers.
    unsafe {
        ghostty_terminal_resize(terminal, cols, rows, cell_width_px, cell_height_px);
    }
}

/// Whether a live `terminal`'s cursor has a pending wrap: the last print filled the last
/// column and the next one soft-wraps first. False when the library refuses.
pub(crate) fn terminal_cursor_pending_wrap(terminal: GhosttyTerminal) -> bool {
    terminal_data_cursor_pending_wrap(terminal).unwrap_or(false)
}

/// A live `terminal`'s size in pixels, `(width, height)`; 0 when unknown.
pub(crate) fn terminal_pixel_size(terminal: GhosttyTerminal) -> (u32, u32) {
    (
        terminal_data_width_px(terminal).unwrap_or(0),
        terminal_data_height_px(terminal).unwrap_or(0),
    )
}

/// Rows of scrollback a live `terminal` stores.
pub(crate) fn terminal_scrollback_rows(terminal: GhosttyTerminal) -> usize {
    terminal_data_scrollback_rows(terminal).unwrap_or(0)
}

/// Whether any mouse tracking mode is on in a live `terminal`.
pub(crate) fn terminal_mouse_tracking(terminal: GhosttyTerminal) -> bool {
    terminal_data_mouse_tracking(terminal).unwrap_or(false)
}

/// Whether a live `terminal` shows its alternate screen; a refused read counts as primary.
pub(crate) fn terminal_alternate_screen(terminal: GhosttyTerminal) -> bool {
    terminal_data_active_screen(terminal)
        .is_ok_and(|screen| screen == GHOSTTY_TERMINAL_SCREEN_ALTERNATE)
}

/// The active screen's Kitty keyboard flags of a live `terminal`; zero when the read is refused.
pub(crate) fn terminal_kitty_keyboard_flags(terminal: GhosttyTerminal) -> u8 {
    terminal_data_kitty_keyboard_flags(terminal).unwrap_or(0)
}

/// A live `terminal`'s scrollbar `(total, offset, len)`; zeros when the
/// library refuses.
pub(crate) fn terminal_scrollbar(terminal: GhosttyTerminal) -> (u64, u64, u64) {
    terminal_data_scrollbar(terminal).map_or((0, 0, 0), |sb| (sb.total, sb.offset, sb.len))
}

/// Scrolls a live `terminal`'s viewport.
pub(crate) fn terminal_scroll_viewport(
    terminal: GhosttyTerminal,
    behavior: GhosttyTerminalScrollViewport,
) {
    // SAFETY: `terminal` is live (caller contract); `behavior` is passed by value.
    let rc = unsafe { ghostty_terminal_scroll_viewport(terminal, behavior) };
    if rc != GHOSTTY_SUCCESS {
        log::warn!("libghostty-vt refused a viewport scroll: code {rc}");
    }
}

/// A live `terminal`'s compression activity token; `None` when the library refuses.
pub(crate) fn terminal_compression_activity(terminal: GhosttyTerminal) -> Option<u64> {
    let mut token: u64 = 0;
    // SAFETY: `terminal` is live (caller contract); `token` is a valid out pointer,
    // written only on GHOSTTY_SUCCESS.
    let rc = unsafe { ghostty_terminal_compression_activity(terminal, &mut token) };
    (rc == GHOSTTY_SUCCESS).then_some(token)
}

/// Runs one compression step of `mode` on a live `terminal` the caller holds
/// exclusively (the library is not thread-safe here); the raw
/// `GHOSTTY_TERMINAL_COMPRESSION_RESULT_*` value, `None` when the library refuses.
pub(crate) fn terminal_compress(terminal: GhosttyTerminal, mode: i32) -> Option<i32> {
    let mut result: i32 = GHOSTTY_TERMINAL_COMPRESSION_RESULT_UNSUPPORTED;
    // SAFETY: `terminal` is live and exclusively held (caller contract); `result` is a
    // valid out pointer, written only on GHOSTTY_SUCCESS; `mode` is passed by value.
    let rc = unsafe { ghostty_terminal_compress(terminal, mode, &mut result) };
    if rc == GHOSTTY_SUCCESS {
        Some(result)
    } else {
        log::warn!("ghostty_terminal_compress failed with code {rc}");
        None
    }
}

/// Runs one lazy reflow step of at most `max_rows` rows and `max_pages` pages on a live
/// `terminal` the caller holds exclusively (the library is not thread-safe here).
pub(crate) fn terminal_reflow_step(
    terminal: GhosttyTerminal,
    max_rows: usize,
    max_pages: usize,
) -> Result<GhosttyTerminalReflowResult, GhosttyResult> {
    let mut result = GhosttyTerminalReflowResult::init_sized();
    // SAFETY: `terminal` is live and exclusively held (caller contract); `result` is a
    // sized struct the library fills only on GHOSTTY_SUCCESS.
    let rc = unsafe { ghostty_terminal_reflow_step(terminal, max_rows, max_pages, &mut result) };
    if rc == GHOSTTY_SUCCESS {
        Ok(result)
    } else {
        Err(rc)
    }
}

/// Copies the edits newer than `since_seq` into `out` (oldest first) and returns
/// how many. `terminal` must be live (caller contract).
pub(crate) fn terminal_line_edits(
    terminal: GhosttyTerminal,
    since_seq: u64,
    out: &mut [GhosttyLineEdit],
) -> Result<usize, GhosttyResult> {
    let mut n = 0usize;
    // SAFETY: `out` is valid for `out.len()` elements (a dangling non-null
    // pointer with cap 0 is accepted); `n` is a writable out value.
    let rc = unsafe {
        ghostty_terminal_line_edits(terminal, since_seq, out.as_mut_ptr(), out.len(), &mut n)
    };
    if rc == GHOSTTY_SUCCESS {
        Ok(n.min(out.len()))
    } else {
        Err(rc)
    }
}

/// The line holding absolute `row`; `Ok(None)` when pruned, past the end, or
/// not indexed yet.
pub(crate) fn terminal_row_line(
    terminal: GhosttyTerminal,
    row: u64,
) -> Result<Option<u64>, GhosttyResult> {
    let mut out = 0u64;
    // SAFETY: `terminal` is live (caller contract); `out` is a writable out value.
    match unsafe { ghostty_terminal_row_line(terminal, row, &mut out) } {
        GHOSTTY_SUCCESS => Ok(Some(out)),
        GHOSTTY_NO_VALUE => Ok(None),
        rc => Err(rc),
    }
}

/// Writes the first absolute row of each of `lines` into `out` (one entry per
/// line, `GHOSTTY_ROW_PRUNED` for a line that cannot be located).
/// The caller guarantees `out.len() == lines.len()`.
pub(crate) fn terminal_lines_rows(
    terminal: GhosttyTerminal,
    lines: &[u64],
    out: &mut [u64],
) -> Result<(), GhosttyResult> {
    debug_assert_eq!(lines.len(), out.len());
    // SAFETY: both arrays are valid for `lines.len()` elements (the caller
    // guarantees equal lengths) and do not overlap.
    let rc = unsafe {
        ghostty_terminal_lines_rows(terminal, lines.as_ptr(), lines.len(), out.as_mut_ptr())
    };
    if rc == GHOSTTY_SUCCESS {
        Ok(())
    } else {
        Err(rc)
    }
}

/// Appends lines from `first_line` as plain text to `out`, within the budgets.
/// On error `out` is cut back to its length on entry.
pub(crate) fn terminal_read_lines(
    terminal: GhosttyTerminal,
    first_line: u64,
    resume: Option<&GhosttyLineResume>,
    max_lines: usize,
    max_bytes: usize,
    out: &mut Vec<u8>,
) -> Result<GhosttyLineRead, GhosttyResult> {
    let before = out.len();
    let mut read = GhosttyLineRead {
        lines: 0,
        bytes: 0,
        next_line: 0,
        rows_formatted: 0,
        next: GhosttyLineResume::default(),
        reached_end: false,
        page_boundary: false,
    };
    let writer = GhosttyWriter {
        write: append_to_vec,
        userdata: out as *mut Vec<u8> as *mut c_void,
    };
    // SAFETY: `terminal` is live (caller contract); `resume` is null or a valid
    // reference; the writer's userdata is `out`, exclusively borrowed for this
    // call, and `append_to_vec` calls no libghostty function; `read` is a
    // writable out value.
    let rc = unsafe {
        ghostty_terminal_read_lines(
            terminal,
            first_line,
            resume.map_or(std::ptr::null(), std::ptr::from_ref),
            max_lines,
            max_bytes,
            writer,
            &mut read,
        )
    };
    if rc == GHOSTTY_SUCCESS {
        Ok(read)
    } else {
        out.truncate(before);
        Err(rc)
    }
}

/// Finds the cells of ascending `offsets` in the text of `line`, filling the
/// first `located` entries of `cells` (`cells.len() >= offsets.len()`).
/// `Ok(None)` when the line does not exist or is not indexed yet.
pub(crate) fn terminal_locate_bytes(
    terminal: GhosttyTerminal,
    line: u64,
    offsets: &[u64],
    resume: Option<&GhosttyLocateResume>,
    max_rows: usize,
    cells: &mut [GhosttyLineCell],
) -> Result<Option<GhosttyLocateResult>, GhosttyResult> {
    debug_assert!(cells.len() >= offsets.len());
    let mut result = GhosttyLocateResult::default();
    // SAFETY: `terminal` is live (caller contract); `offsets` and `cells` are
    // valid for `offsets.len()` elements; `resume` is null or a valid
    // reference; `result` is a writable out value.
    let rc = unsafe {
        ghostty_terminal_locate_bytes(
            terminal,
            line,
            offsets.as_ptr(),
            offsets.len(),
            resume.map_or(std::ptr::null(), std::ptr::from_ref),
            max_rows,
            cells.as_mut_ptr(),
            &mut result,
        )
    };
    match rc {
        GHOSTTY_SUCCESS => Ok(Some(result)),
        GHOSTTY_NO_VALUE => Ok(None),
        rc => Err(rc),
    }
}

/// Writes the OSC 8 URI of viewport cell `(x, y)` of a live `terminal` into
/// `buf` (cleared first, its allocation reused) and returns true; false for no
/// link, a point off the viewport or past a stale page's width, an error, or a
/// URI over `max` bytes. The
/// grid ref is resolved and read in this one call, so it never outlives a
/// terminal change.
pub(crate) fn terminal_cell_hyperlink(
    terminal: GhosttyTerminal,
    x: u16,
    y: u32,
    buf: &mut Vec<u8>,
    max: usize,
) -> bool {
    debug_assert!(max <= crate::terminal::MAX_HYPERLINK_URI_BYTES);
    buf.clear();
    let point = GhosttyPoint {
        tag: GHOSTTY_POINT_TAG_VIEWPORT,
        value: GhosttyPointValue {
            coordinate: GhosttyPointCoordinate { x, y },
        },
    };
    let mut grid_ref = GhosttyGridRef::empty();
    // SAFETY: `terminal` is live (caller contract); `grid_ref` is a sized
    // struct the library writes on success only.
    if unsafe { ghostty_terminal_grid_ref(terminal, point, &mut grid_ref) } != GHOSTTY_SUCCESS {
        return false;
    }
    if !grid_ref_in_page(&grid_ref) {
        return false;
    }
    buf.reserve(max);
    let mut len = 0usize;
    // SAFETY: `grid_ref` was resolved just above and `terminal` has not changed
    // since; `buf` has at least `max` bytes of spare capacity and the library
    // writes at most `buf_len = max` bytes.
    let rc = unsafe { ghostty_grid_ref_hyperlink_uri(&grid_ref, buf.as_mut_ptr(), max, &mut len) };
    if rc != GHOSTTY_SUCCESS || len == 0 || len > max {
        return false;
    }
    // SAFETY: on success the library initialised the first `len` bytes, and
    // `len <= max <= capacity`.
    unsafe { buf.set_len(len) };
    true
}

// == key encoding ==

/// A new key encoder from the default allocator; free it with [`key_encoder_free`].
pub(crate) fn key_encoder_new() -> Result<GhosttyKeyEncoder, GhosttyResult> {
    let mut encoder: GhosttyKeyEncoder = std::ptr::null_mut();
    // SAFETY: a null allocator selects the default one; `encoder` is a valid
    // out pointer, written on success.
    let rc = unsafe { ghostty_key_encoder_new(std::ptr::null(), &mut encoder) };
    if rc == GHOSTTY_SUCCESS {
        Ok(encoder)
    } else {
        Err(rc)
    }
}

/// Frees `encoder`, which must be live and is never used again.
pub(crate) fn key_encoder_free(encoder: GhosttyKeyEncoder) {
    // SAFETY: `encoder` is live and dropped by its only owner (caller contract).
    unsafe { ghostty_key_encoder_free(encoder) }
}

/// Copies a live `terminal`'s keyboard modes into a live `encoder`. A refusal
/// leaves the encoder on stale modes, so it is logged as a warning.
pub(crate) fn key_encoder_set_from_terminal(encoder: GhosttyKeyEncoder, terminal: GhosttyTerminal) {
    // SAFETY: both handles are live (caller contract); the terminal is only read.
    let rc = unsafe { ghostty_key_encoder_set_from_terminal(encoder, terminal) };
    if rc != GHOSTTY_SUCCESS {
        log::warn!("libghostty-vt refused key_encoder_set_from_terminal: code {rc}");
    }
}

/// Encodes `event` into `buf`; returns the result code and the length
/// written (the length needed on `GHOSTTY_OUT_OF_SPACE`). Both handles must
/// be live, and any text set on `event` still alive.
pub(crate) fn key_encoder_encode(
    encoder: GhosttyKeyEncoder,
    event: GhosttyKeyEvent,
    buf: &mut [u8],
) -> (GhosttyResult, usize) {
    let mut written: usize = 0;
    // SAFETY: the handles are live and the event's text outlives the call
    // (caller contract); `buf` is writable for its length, `written` is a
    // valid out pointer.
    let rc = unsafe {
        ghostty_key_encoder_encode(encoder, event, buf.as_mut_ptr(), buf.len(), &mut written)
    };
    (rc, written)
}

/// Sets a live `event`'s action (`GHOSTTY_KEY_ACTION_*`); any other value
/// leaves the action unchanged.
pub(crate) fn key_event_set_action(event: GhosttyKeyEvent, action: i32) {
    if !(GHOSTTY_KEY_ACTION_RELEASE..=GHOSTTY_KEY_ACTION_REPEAT).contains(&action) {
        return;
    }
    // SAFETY: `event` is live (caller contract); `action` is a valid
    // `GhosttyKeyAction` (an out-of-range enum is UB in the release build).
    log_refused("key_event_set_action", unsafe {
        ghostty_key_event_set_action(event, action)
    });
}

/// Sets a live `event`'s key (`GHOSTTY_KEY_*`); a value outside the enum
/// becomes `GHOSTTY_KEY_UNIDENTIFIED`.
pub(crate) fn key_event_set_key(event: GhosttyKeyEvent, key: i32) {
    let key = if (GHOSTTY_KEY_UNIDENTIFIED..=GHOSTTY_KEY_LAST).contains(&key) {
        key
    } else {
        GHOSTTY_KEY_UNIDENTIFIED
    };
    // SAFETY: `event` is live (caller contract); `key` is a valid
    // `GhosttyKey` (an out-of-range enum is UB in the release build).
    log_refused("key_event_set_key", unsafe {
        ghostty_key_event_set_key(event, key)
    });
}

/// Sets a live `event`'s modifiers (`GHOSTTY_MODS_*` bits).
pub(crate) fn key_event_set_mods(event: GhosttyKeyEvent, mods: GhosttyMods) {
    // SAFETY: `event` is live (caller contract).
    log_refused("key_event_set_mods", unsafe {
        ghostty_key_event_set_mods(event, mods)
    });
}

/// Sets a live `event`'s unshifted codepoint (0 for none).
pub(crate) fn key_event_set_unshifted_codepoint(event: GhosttyKeyEvent, codepoint: u32) {
    // SAFETY: `event` is live (caller contract).
    log_refused("key_event_set_unshifted_codepoint", unsafe {
        ghostty_key_event_set_unshifted_codepoint(event, codepoint)
    });
}

/// Sets the modifiers a live `event`'s text already accounts for.
pub(crate) fn key_event_set_consumed_mods(event: GhosttyKeyEvent, mods: GhosttyMods) {
    // SAFETY: `event` is live (caller contract).
    log_refused("key_event_set_consumed_mods", unsafe {
        ghostty_key_event_set_consumed_mods(event, mods)
    });
}

// == mouse and focus encoding ==

/// A new mouse encoder from the default allocator; free it with [`mouse_encoder_free`].
pub(crate) fn mouse_encoder_new() -> Result<GhosttyMouseEncoder, GhosttyResult> {
    let mut encoder: GhosttyMouseEncoder = std::ptr::null_mut();
    // SAFETY: a null allocator selects the default one; `encoder` is a valid
    // out pointer, written on success.
    let rc = unsafe { ghostty_mouse_encoder_new(std::ptr::null(), &mut encoder) };
    if rc == GHOSTTY_SUCCESS {
        Ok(encoder)
    } else {
        Err(rc)
    }
}

/// Frees `encoder`, which must be live and is never used again.
pub(crate) fn mouse_encoder_free(encoder: GhosttyMouseEncoder) {
    // SAFETY: `encoder` is live and dropped by its only owner (caller contract).
    unsafe { ghostty_mouse_encoder_free(encoder) }
}

/// Copies a live `terminal`'s mouse modes into a live `encoder`. A refusal
/// leaves the encoder on stale modes, so it is logged as a warning.
pub(crate) fn mouse_encoder_set_from_terminal(
    encoder: GhosttyMouseEncoder,
    terminal: GhosttyTerminal,
) {
    // SAFETY: both handles are live (caller contract); the terminal is only read.
    let rc = unsafe { ghostty_mouse_encoder_set_from_terminal(encoder, terminal) };
    if rc != GHOSTTY_SUCCESS {
        log::warn!("libghostty-vt refused mouse_encoder_set_from_terminal: code {rc}");
    }
}

/// Sets a live `encoder`'s screen and cell geometry.
pub(crate) fn mouse_encoder_set_size(encoder: GhosttyMouseEncoder, size: &GhosttyMouseEncoderSize) {
    log_refused(
        "mouse_encoder_set(SIZE)",
        mouse_encoder_opt_size(encoder, size),
    );
}

/// Tells a live `encoder` whether a mouse button is held, which lets it
/// report motion outside the screen.
pub(crate) fn mouse_encoder_set_any_button_pressed(encoder: GhosttyMouseEncoder, pressed: bool) {
    log_refused(
        "mouse_encoder_set(ANY_BUTTON_PRESSED)",
        mouse_encoder_opt_any_button_pressed(encoder, &pressed),
    );
}

/// Turns motion deduplication by cell on or off for a live `encoder`.
pub(crate) fn mouse_encoder_set_track_last_cell(encoder: GhosttyMouseEncoder, enabled: bool) {
    log_refused(
        "mouse_encoder_set(TRACK_LAST_CELL)",
        mouse_encoder_opt_track_last_cell(encoder, &enabled),
    );
}

/// Encodes `event` into `buf`; returns the result code and the length
/// written. Both handles must be live.
pub(crate) fn mouse_encoder_encode(
    encoder: GhosttyMouseEncoder,
    event: GhosttyMouseEvent,
    buf: &mut [u8],
) -> (GhosttyResult, usize) {
    let mut written: usize = 0;
    // SAFETY: the handles are live (caller contract); `buf` is writable for
    // its length, `written` is a valid out pointer.
    let rc = unsafe {
        ghostty_mouse_encoder_encode(encoder, event, buf.as_mut_ptr(), buf.len(), &mut written)
    };
    (rc, written)
}

/// Clears a live `encoder`'s motion deduplication state.
pub(crate) fn mouse_encoder_reset(encoder: GhosttyMouseEncoder) {
    // SAFETY: `encoder` is live (caller contract).
    log_refused("mouse_encoder_reset", unsafe {
        ghostty_mouse_encoder_reset(encoder)
    });
}

/// A new mouse event from the default allocator; free it with [`mouse_event_free`].
pub(crate) fn mouse_event_new() -> Result<GhosttyMouseEvent, GhosttyResult> {
    let mut event: GhosttyMouseEvent = std::ptr::null_mut();
    // SAFETY: a null allocator selects the default one; `event` is a valid
    // out pointer, written on success.
    let rc = unsafe { ghostty_mouse_event_new(std::ptr::null(), &mut event) };
    if rc == GHOSTTY_SUCCESS {
        Ok(event)
    } else {
        Err(rc)
    }
}

/// Frees `event`, which must be live and is never used again.
pub(crate) fn mouse_event_free(event: GhosttyMouseEvent) {
    // SAFETY: `event` is live and dropped by its only owner (caller contract).
    unsafe { ghostty_mouse_event_free(event) }
}

/// Sets a live `event`'s action (`GHOSTTY_MOUSE_ACTION_*`); any other value
/// leaves the action unchanged.
pub(crate) fn mouse_event_set_action(event: GhosttyMouseEvent, action: i32) {
    if !(GHOSTTY_MOUSE_ACTION_PRESS..=GHOSTTY_MOUSE_ACTION_MOTION).contains(&action) {
        return;
    }
    // SAFETY: `event` is live (caller contract); `action` is a valid
    // `GhosttyMouseAction` (an out-of-range enum is UB in the release build).
    log_refused("mouse_event_set_action", unsafe {
        ghostty_mouse_event_set_action(event, action)
    });
}

/// Sets a live `event`'s button (`GHOSTTY_MOUSE_BUTTON_*`); `None` clears it,
/// and a value outside the enum becomes `GHOSTTY_MOUSE_BUTTON_UNKNOWN`.
pub(crate) fn mouse_event_set_button(event: GhosttyMouseEvent, button: Option<i32>) {
    let button = button.map(|b| {
        if (GHOSTTY_MOUSE_BUTTON_UNKNOWN..=GHOSTTY_MOUSE_BUTTON_ELEVEN).contains(&b) {
            b
        } else {
            GHOSTTY_MOUSE_BUTTON_UNKNOWN
        }
    });
    // SAFETY: `event` is live (caller contract); `button` is a valid
    // `GhosttyMouseButton` (an out-of-range enum is UB in the release build).
    let rc = unsafe {
        match button {
            Some(button) => ghostty_mouse_event_set_button(event, button),
            None => ghostty_mouse_event_clear_button(event),
        }
    };
    log_refused("mouse_event_set_button", rc);
}

/// Sets a live `event`'s modifiers (`GHOSTTY_MODS_*` bits).
pub(crate) fn mouse_event_set_mods(event: GhosttyMouseEvent, mods: GhosttyMods) {
    // SAFETY: `event` is live (caller contract).
    log_refused("mouse_event_set_mods", unsafe {
        ghostty_mouse_event_set_mods(event, mods)
    });
}

/// Sets a live `event`'s position, in surface pixels.
pub(crate) fn mouse_event_set_position(event: GhosttyMouseEvent, x: f32, y: f32) {
    // SAFETY: `event` is live (caller contract); the position is passed by value.
    log_refused("mouse_event_set_position", unsafe {
        ghostty_mouse_event_set_position(event, GhosttyMousePosition { x, y })
    });
}

/// Encodes focus `event` (`GHOSTTY_FOCUS_*`) into `buf`; returns the result
/// code and the length written.
pub(crate) fn focus_encode(event: i32, buf: &mut [u8]) -> (GhosttyResult, usize) {
    let mut written: usize = 0;
    // SAFETY: `buf` is writable for its length; `written` is a valid out pointer.
    let rc = unsafe { ghostty_focus_encode(event, buf.as_mut_ptr(), buf.len(), &mut written) };
    (rc, written)
}

// == paste ==

/// libghostty-vt's verdict on `data`: no newline, no bracketed-paste end marker.
pub(crate) fn paste_is_safe(data: &[u8]) -> bool {
    // SAFETY: `data` is readable for its length during the call.
    unsafe { ghostty_paste_is_safe(data.as_ptr() as *const c_char, data.len()) }
}

/// Sanitises `data` in place and encodes it into `out`; returns the result
/// code and the length written (the length needed on `GHOSTTY_OUT_OF_SPACE`).
/// An empty `out` is passed as NULL, the library's size query.
pub(crate) fn paste_encode(
    data: &mut [u8],
    bracketed: bool,
    out: &mut [u8],
) -> (GhosttyResult, usize) {
    let out_ptr = if out.is_empty() {
        std::ptr::null_mut()
    } else {
        out.as_mut_ptr()
    };
    let mut written: usize = 0;
    // SAFETY: `data` is writable for its length, `out_ptr` is NULL with
    // length 0 or writable for `out.len()` bytes, `written` is a valid out
    // pointer; nothing is kept past the call.
    let rc = unsafe {
        ghostty_paste_encode(
            data.as_mut_ptr() as *mut c_char,
            data.len(),
            bracketed,
            out_ptr,
            out.len(),
            &mut written,
        )
    };
    (rc, written)
}

// == kitty graphics ==

/// The image `image_id` in `graphics`, or `None` when it is not stored.
///
/// `graphics` must be borrowed from a terminal not mutated since.
pub(crate) fn kitty_graphics_image(
    graphics: GhosttyKittyGraphics,
    image_id: u32,
) -> Option<GhosttyKittyGraphicsImage> {
    // SAFETY: `graphics` is live (caller contract); the call returns null
    // for an unknown id.
    let image = unsafe { ghostty_kitty_graphics_image(graphics, image_id) };
    (!image.is_null()).then_some(image)
}

/// An image's size, pixel format and pixels, as libghostty-vt stores them.
pub(crate) struct KittyImageRaw<'t> {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// `GHOSTTY_KITTY_IMAGE_FORMAT_*`.
    pub(crate) format: i32,
    pub(crate) data: &'t [u8],
}

/// Reads `image`'s size, format and pixels; `None` while the pixels are still arriving or
/// when the size or format cannot be read.
///
/// `image` must come from the Kitty storage of `_terminal`: the shared
/// borrow keeps the terminal, and so the pixels, unmutated for `'t`.
pub(crate) fn kitty_image_raw<'t>(
    image: GhosttyKittyGraphicsImage,
    _terminal: &'t crate::Terminal,
) -> Option<KittyImageRaw<'t>> {
    // `NO_VALUE` while the image is pending.
    let pixels = kitty_image_data_pixels(image).ok()?;
    Some(KittyImageRaw {
        width: kitty_image_data_width(image).ok()?,
        height: kitty_image_data_height(image).ok()?,
        format: kitty_image_data_format(image).ok()?,
        // SAFETY: the library reports `pixels.len` readable bytes at
        // `pixels.ptr`, owned by the storage the `'t` borrow keeps unmutated.
        data: unsafe { raw_slice(pixels.ptr, pixels.len) },
    })
}

/// Installs `decode` as libghostty-vt's process-global PNG decoder.
pub(crate) fn sys_set_decode_png(decode: GhosttySysDecodePngFn) {
    log_refused("sys_set(DECODE_PNG)", sys_opt_decode_png(decode));
}

/// The PNG decoder libghostty-vt calls from the feed path; decodes with
/// [`crate::kitty_graphics::decode_png_into`].
pub(crate) unsafe extern "C" fn decode_png_trampoline(
    _userdata: *mut c_void,
    allocator: *const GhosttyAllocator,
    data: *const u8,
    data_len: usize,
    out: *mut GhosttySysImage,
) -> bool {
    if data.is_null() || data_len == 0 || out.is_null() {
        return false;
    }
    // SAFETY: the library passes `data_len` readable bytes at `data` and a
    // writable `out`, both valid for the call.
    let (png_bytes, out) = unsafe { (raw_slice(data, data_len), &mut *out) };
    crate::kitty_graphics::decode_png_into(allocator, png_bytes, out)
}

// == selection ==

/// An untracked grid ref for `(x, y)` in `tag` coordinates
/// (`GHOSTTY_POINT_TAG_*`) of a live `terminal`'s active screen; `None` off
/// the grid. Valid only until the terminal next changes.
pub(crate) fn terminal_grid_ref(
    terminal: GhosttyTerminal,
    tag: i32,
    x: u16,
    y: u32,
) -> Option<GhosttyGridRef> {
    let point = GhosttyPoint {
        tag,
        value: GhosttyPointValue {
            coordinate: GhosttyPointCoordinate { x, y },
        },
    };
    let mut grid_ref = GhosttyGridRef::empty();
    // SAFETY: `terminal` is live (caller contract); `grid_ref` is a sized
    // struct the library writes on success only.
    let rc = unsafe { ghostty_terminal_grid_ref(terminal, point, &mut grid_ref) };
    (rc == GHOSTTY_SUCCESS).then_some(grid_ref)
}

/// Where `grid_ref` sits in `tag` coordinates; `None` outside them (a history
/// row has no ACTIVE point). `grid_ref` must come from this live `terminal`
/// with no terminal change since.
pub(crate) fn terminal_point_from_grid_ref(
    terminal: GhosttyTerminal,
    grid_ref: &GhosttyGridRef,
    tag: i32,
) -> Option<GhosttyPointCoordinate> {
    let mut at = GhosttyPointCoordinate { x: 0, y: 0 };
    // SAFETY: `terminal` is live and `grid_ref` still valid for it (caller
    // contract); `at` is a writable out value.
    let rc = unsafe { ghostty_terminal_point_from_grid_ref(terminal, grid_ref, tag, &mut at) };
    (rc == GHOSTTY_SUCCESS).then_some(at)
}

/// Installs `selection` on a live `terminal`'s active screen, or clears it
/// with `None`; false when refused. libghostty copies the ends into tracked
/// pins, so `selection` need not outlive the call.
pub(crate) fn terminal_set_selection(
    terminal: GhosttyTerminal,
    selection: Option<&GhosttySelection>,
) -> bool {
    terminal_opt_selection(terminal, selection) == GHOSTTY_SUCCESS
}

/// An untracked copy of a live `terminal`'s active-screen selection, ends in
/// the order they were installed; `None` without one. Valid only until the
/// terminal next changes.
pub(crate) fn terminal_selection(terminal: GhosttyTerminal) -> Option<GhosttySelection> {
    terminal_data_selection(terminal).ok()
}

/// The base codepoint (0 when empty or a wide character's second half) and the
/// `GHOSTTY_CELL_WIDE_*` kind of the cell `grid_ref` names; `(0, NARROW)` on error
/// and for a column past a stale page's width (see [`grid_ref_in_page`]).
/// `grid_ref` must be valid: its terminal unchanged since it was made.
pub(crate) fn grid_ref_cell(grid_ref: &GhosttyGridRef) -> (u32, i32) {
    if !grid_ref_in_page(grid_ref) {
        return (0, GHOSTTY_CELL_WIDE_NARROW);
    }
    let mut cell: GhosttyCell = 0;
    // SAFETY: `grid_ref` is valid (caller contract); `cell` is a writable out value.
    if unsafe { ghostty_grid_ref_cell(grid_ref, &mut cell) } != GHOSTTY_SUCCESS {
        return (0, GHOSTTY_CELL_WIDE_NARROW);
    }
    (
        cell_data_codepoint(cell).unwrap_or(0),
        cell_data_wide(cell).unwrap_or(GHOSTTY_CELL_WIDE_NARROW),
    )
}

/// Whether the row of the cell `grid_ref` names soft-wraps onto the next one; false on error.
/// `grid_ref` must be valid: its terminal unchanged since it was made.
pub(crate) fn grid_ref_row_wraps(grid_ref: &GhosttyGridRef) -> bool {
    let mut row: GhosttyRow = 0;
    // SAFETY: `grid_ref` is valid (caller contract); `row` is a writable out value.
    let read = unsafe { ghostty_grid_ref_row(grid_ref, &mut row) };
    read == GHOSTTY_SUCCESS && row_value_wrap(row).unwrap_or(false)
}

/// `GhosttyFormatterFormat`: plain text, no styling.
pub const GHOSTTY_FORMATTER_FORMAT_PLAIN: i32 = 0;

// `GhosttyFormatterOption` keys.
pub const GHOSTTY_FORMATTER_OPT_EMIT: i32 = 1;
pub const GHOSTTY_FORMATTER_OPT_UNWRAP: i32 = 2;
pub const GHOSTTY_FORMATTER_OPT_TRIM: i32 = 3;
pub const GHOSTTY_FORMATTER_OPT_SELECTION: i32 = 4;
pub const GHOSTTY_FORMATTER_OPT_EXTRAS: i32 = 5;
/// `GhosttyFormatterExtras` with no extra: plain output has none to give.
pub const GHOSTTY_FORMATTER_EXTRAS_NONE: u32 = 0;

/// Whether two selections hold the same pins (libghostty's equality); false on error. Both
/// must be valid for a live `terminal`'s active screen, unchanged since.
pub(crate) fn terminal_selection_equal(
    terminal: GhosttyTerminal,
    a: &GhosttySelection,
    b: &GhosttySelection,
) -> bool {
    let mut equal = false;
    // SAFETY: `terminal` is live and both selections are valid for its active screen (caller
    // contract); `equal` is a writable out value.
    let rc = unsafe { ghostty_terminal_selection_equal(terminal, a, b, &mut equal) };
    rc == GHOSTTY_SUCCESS && equal
}

/// A live `terminal`'s active selection as Ghostty copies it: plain text, soft-wrapped rows
/// joined, trailing blanks trimmed, any length. `None` with no selection or on error.
pub(crate) fn terminal_selection_text(terminal: GhosttyTerminal) -> Option<Vec<u8>> {
    let selection = terminal_data_selection(terminal).ok()?;
    let formatter = Formatter::plain(terminal, true, true, Some(&selection)).ok()?;
    let (mut ptr, mut len) = (std::ptr::null_mut::<u8>(), 0usize);
    // SAFETY: `formatter` is live for its terminal; a null allocator selects the default
    // one; `ptr` and `len` are writable out values.
    let rc = unsafe {
        ghostty_formatter_format_alloc(formatter.raw, std::ptr::null(), &mut ptr, &mut len)
    };
    if rc != GHOSTTY_SUCCESS {
        return None;
    }
    if ptr.is_null() {
        return Some(Vec::new());
    }
    // SAFETY: on success the library returned `len` initialised bytes at `ptr`, ours until
    // the free below.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
    // SAFETY: `ptr`/`len` came from the default allocator above and are freed once.
    unsafe { ghostty_free(std::ptr::null(), ptr, len) };
    Some(bytes)
}
// == scrollback reader ==

/// `GhosttyTerminalScreen`: the primary screen.
pub const GHOSTTY_TERMINAL_SCREEN_PRIMARY: i32 = 0;
/// `GhosttyTerminalScreen`: the alternate screen.
pub const GHOSTTY_TERMINAL_SCREEN_ALTERNATE: i32 = 1;

/// Opaque formatter handle.
#[repr(C)]
pub struct GhosttyFormatterOpaque {
    _private: [u8; 0],
}
/// Formatter handle pointer; it borrows its terminal and must not outlive it.
pub type GhosttyFormatter = *mut GhosttyFormatterOpaque;

/// Opaque tracked grid reference.
#[repr(C)]
pub struct GhosttyTrackedGridRefOpaque {
    _private: [u8; 0],
}
/// Tracked grid reference pointer; owned, freed with `ghostty_tracked_grid_ref_free`,
/// which may run before or after its terminal is freed.
pub type GhosttyTrackedGridRef = *mut GhosttyTrackedGridRefOpaque;

/// An owned tracked grid ref, freed on drop. Freeing changes its terminal (unless that is
/// already freed), so it lives only inside the `Terminal` it tracks.
pub(crate) struct TrackedRef(std::ptr::NonNull<GhosttyTrackedGridRefOpaque>);

impl TrackedRef {
    /// Tracks SCREEN point `(x, y)` of a live `terminal`'s active screen; `None` when the point
    /// is outside it or allocation fails.
    pub(crate) fn new(terminal: GhosttyTerminal, x: u16, y: u32) -> Option<Self> {
        let point = GhosttyPoint {
            tag: GHOSTTY_POINT_TAG_SCREEN,
            value: GhosttyPointValue {
                coordinate: GhosttyPointCoordinate { x, y },
            },
        };
        let mut raw: GhosttyTrackedGridRef = std::ptr::null_mut();
        // SAFETY: `terminal` is live (caller contract); `raw` is a writable out pointer the
        // library sets to null on failure.
        let rc = unsafe { ghostty_terminal_grid_ref_track(terminal, point, &mut raw) };
        std::ptr::NonNull::new(raw)
            .filter(|_| rc == GHOSTTY_SUCCESS)
            .map(Self)
    }

    /// An untracked ref to the cell followed now, valid until the terminal next changes; `None`
    /// once that cell was discarded or its screen reinitialised.
    pub(crate) fn snapshot(&self) -> Option<GhosttyGridRef> {
        let mut out = GhosttyGridRef::empty();
        // SAFETY: `self.0` is live until drop; `out` is a sized, writable out value.
        let rc = unsafe { ghostty_tracked_grid_ref_snapshot(self.0.as_ptr(), &mut out) };
        (rc == GHOSTTY_SUCCESS).then_some(out)
    }
}

impl Drop for TrackedRef {
    fn drop(&mut self) {
        // SAFETY: made by `ghostty_terminal_grid_ref_track` and freed once; libghostty allows
        // this before or after its terminal is freed.
        unsafe { ghostty_tracked_grid_ref_free(self.0.as_ptr()) }
    }
}

/// A render-state row's selected columns, inclusive. Sized struct.
#[repr(C)]
pub struct GhosttyRenderStateRowSelection {
    pub size: usize,
    pub start_x: u16,
    pub end_x: u16,
}

/// `GhosttyWriterFn`: must accept all `len` bytes (true) or fail; must not
/// call into the formatter or its terminal.
pub type GhosttyWriterFn =
    unsafe extern "C" fn(userdata: *mut c_void, data: *const u8, len: usize) -> bool;

/// A byte destination and its context, passed by value.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct GhosttyWriter {
    pub write: GhosttyWriterFn,
    pub userdata: *mut c_void,
}

/// The writer callback of [`ScreenRows::format`]: appends every byte to the
/// `Vec<u8>` behind `userdata`.
unsafe extern "C" fn append_to_vec(userdata: *mut c_void, data: *const u8, len: usize) -> bool {
    // SAFETY: `userdata` is the `&mut Vec<u8>` that `ScreenRows::format`
    // lends for the duration of one format call, with no other borrow alive;
    // the library passes `len` (> 0) readable bytes at `data`.
    let (out, bytes) = unsafe {
        (
            &mut *(userdata as *mut Vec<u8>),
            std::slice::from_raw_parts(data, len),
        )
    };
    out.extend_from_slice(bytes);
    true
}

/// A plain-text formatter of a live terminal, freed on drop. It borrows its terminal, so it
/// must not outlive the call that made it.
struct Formatter {
    raw: GhosttyFormatter,
}

impl Formatter {
    /// A formatter with every option our callers rely on set explicitly (a new one defaults
    /// to `trim` on and `unwrap` off): plain output, no extras, `unwrap` and `trim` as given,
    /// and `selection` or, with `None`, the whole screen. `terminal` must be live and
    /// unchanged while the formatter is used; the library copies `selection`.
    fn plain(
        terminal: GhosttyTerminal,
        unwrap: bool,
        trim: bool,
        selection: Option<&GhosttySelection>,
    ) -> Result<Self, (&'static str, GhosttyResult)> {
        let mut raw: GhosttyFormatter = std::ptr::null_mut();
        // SAFETY: `terminal` is live (caller contract); `raw` is a writable out pointer.
        let rc = unsafe { ghostty_formatter_terminal_new(std::ptr::null(), &mut raw, terminal) };
        if rc != GHOSTTY_SUCCESS {
            return Err(("formatter_terminal_new", rc));
        }
        let formatter = Self { raw };
        for (step, rc) in [
            (
                "formatter_set(EMIT)",
                formatter_opt_emit(raw, &GHOSTTY_FORMATTER_FORMAT_PLAIN),
            ),
            (
                "formatter_set(EXTRAS)",
                formatter_opt_extras(raw, &GHOSTTY_FORMATTER_EXTRAS_NONE),
            ),
            ("formatter_set(UNWRAP)", formatter_opt_unwrap(raw, &unwrap)),
            ("formatter_set(TRIM)", formatter_opt_trim(raw, &trim)),
            (
                "formatter_set(SELECTION)",
                formatter_opt_selection(raw, selection),
            ),
        ] {
            if rc != GHOSTTY_SUCCESS {
                return Err((step, rc));
            }
        }
        Ok(formatter)
    }
}

impl Drop for Formatter {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `ghostty_formatter_terminal_new` and is freed once.
        unsafe { ghostty_formatter_free(self.raw) };
    }
}

/// An untracked grid ref to SCREEN point `(x, y)` of a live `terminal`; valid
/// only until the terminal next changes, so it never leaves this module.
fn screen_grid_ref(
    terminal: GhosttyTerminal,
    x: u16,
    y: u32,
) -> Result<GhosttyGridRef, GhosttyResult> {
    let mut grid_ref = GhosttyGridRef::empty();
    // SAFETY: `terminal` is live (caller contract); `grid_ref` is a sized,
    // writable out value.
    let rc = unsafe { ghostty_terminal_grid_ref(terminal, screen_point(x, y), &mut grid_ref) };
    if rc == GHOSTTY_SUCCESS {
        Ok(grid_ref)
    } else {
        Err(rc)
    }
}

/// How [`ScreenRows::format`] lays rows out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowLayout {
    /// Join soft-wrapped rows (no `\n` after a row whose `WRAP` is set).
    pub unwrap: bool,
    /// Drop trailing spaces of each output line.
    pub trim: bool,
}

/// Whether column `grid_ref.x` exists in its row's page: a stale page of a lazy reflow can be
/// narrower than the terminal, and a cell read past its width reads the next row's cells.
pub(crate) fn grid_ref_in_page(grid_ref: &GhosttyGridRef) -> bool {
    // Moving by zero rows clamps the column to the page's last one.
    grid_ref_down(grid_ref, 0).is_ok_and(|clamped| clamped.x == grid_ref.x)
}

/// `grid_ref` moved `rows` rows down, its column clamped to the page it lands
/// on; `Err` past the last row of the screen. Costs `rows`, not the position.
fn grid_ref_down(grid_ref: &GhosttyGridRef, rows: usize) -> Result<GhosttyGridRef, GhosttyResult> {
    let mut moved = GhosttyGridRef::empty();
    // SAFETY: `grid_ref` is a live ref of an unchanged terminal (caller
    // contract); `moved` is a sized, writable out value.
    let rc = unsafe { ghostty_grid_ref_down(grid_ref, rows, &mut moved) };
    if rc == GHOSTTY_SUCCESS {
        Ok(moved)
    } else {
        Err(rc)
    }
}

/// SCREEN rows `y0..=y1` (full width) of a `Terminal`'s active screen,
/// ready to format several times with the same two grid refs. The refs stay
/// valid while the borrow lasts, because every call that changes the
/// terminal takes it by `&mut`.
pub(crate) struct ScreenRows<'t> {
    terminal: &'t crate::Terminal,
    selection: GhosttySelection,
}

impl<'t> ScreenRows<'t> {
    /// Resolves the two endpoints. The start is one SCREEN lookup, a
    /// page-list walk; the end is the start moved down, which costs the rows
    /// between them.
    pub(crate) fn new(
        terminal: &'t crate::Terminal,
        y0: u32,
        y1: u32,
    ) -> Result<Self, (&'static str, GhosttyResult)> {
        let handle = terminal.raw_handle();
        let cols = u16::try_from(terminal.cols()).unwrap_or(u16::MAX);
        let start = screen_grid_ref(handle, 0, y0).map_err(|rc| ("grid_ref(start)", rc))?;
        let below = usize::try_from(y1 - y0).unwrap_or(usize::MAX);
        let last_column = GhosttyGridRef {
            x: cols.saturating_sub(1),
            ..start
        };
        let end = grid_ref_down(&last_column, below).map_err(|rc| ("grid_ref_down(end)", rc))?;
        Ok(Self {
            terminal,
            selection: GhosttySelection {
                start,
                end,
                rectangle: false,
            },
        })
    }

    /// Fills `out` with the rows' wrap flags: one call that never restores a
    /// compressed page, starting at the start ref, so it walks nothing.
    pub(crate) fn wrapped(&self, out: &mut [bool]) -> Result<(), (&'static str, GhosttyResult)> {
        // SAFETY: the terminal is live and unchanged since the start ref was
        // made (`self` borrows it); the library writes at most `out.len`
        // bytes, each 0 or 1 (valid `bool`s), to `out`.
        let rc = unsafe {
            ghostty_terminal_grid_ref_rows_wrapped_preserving(
                self.terminal.raw_handle(),
                &self.selection.start,
                out.len(),
                out.as_mut_ptr().cast::<u8>(),
            )
        };
        if rc == GHOSTTY_SUCCESS {
            Ok(())
        } else {
            Err(("grid_ref_rows_wrapped_preserving", rc))
        }
    }

    /// Appends the rows to `out` as plain text (every extra off, `layout` as
    /// given). The formatter lives only inside this call. On error `out` may
    /// hold a partial prefix.
    pub(crate) fn format(
        &self,
        layout: RowLayout,
        out: &mut Vec<u8>,
    ) -> Result<(), (&'static str, GhosttyResult)> {
        let terminal = self.terminal.raw_handle();
        // `terminal` is unchanged since the grid refs were made (`self` borrows the
        // `Terminal`, whose mutators take `&mut`), and the formatter copies the selection.
        let formatter =
            Formatter::plain(terminal, layout.unwrap, layout.trim, Some(&self.selection))?;
        let writer = GhosttyWriter {
            write: append_to_vec,
            userdata: out as *mut Vec<u8> as *mut c_void,
        };
        // SAFETY: `formatter` was created just above for this unchanged terminal; the writer's
        // userdata is `out`, exclusively borrowed for this call, and `append_to_vec` calls no
        // libghostty function.
        let rc = unsafe { ghostty_formatter_format(formatter.raw, writer) };
        if rc == GHOSTTY_SUCCESS {
            Ok(())
        } else {
            Err(("formatter_format", rc))
        }
    }
}

/// Whether SCREEN row `y` of a live `terminal` continues on the next row
/// (`GHOSTTY_ROW_DATA_WRAP`), read through an untracked grid ref that lives
/// only inside this call. Restores a compressed page: the test oracle for
/// [`ScreenRows::wrapped`].
#[cfg(test)]
pub(crate) fn screen_row_wrapped(
    terminal: GhosttyTerminal,
    y: u32,
) -> Result<bool, (&'static str, GhosttyResult)> {
    let grid_ref = screen_grid_ref(terminal, 0, y).map_err(|rc| ("grid_ref(row)", rc))?;
    let mut row: GhosttyRow = 0;
    // SAFETY: `grid_ref` was resolved just above and the terminal has not
    // changed; `row` is a writable out value.
    let rc = unsafe { ghostty_grid_ref_row(&grid_ref, &mut row) };
    if rc != GHOSTTY_SUCCESS {
        return Err(("grid_ref_row", rc));
    }
    row_value_wrap(row).map_err(|rc| ("row_get(WRAP)", rc))
}

/// Rows of a live `terminal`'s active screen, scrollback included.
pub(crate) fn terminal_total_rows(terminal: GhosttyTerminal) -> usize {
    terminal_data_total_rows(terminal).unwrap_or(0)
}

/// SCREEN point `(x, y)`.
fn screen_point(x: u16, y: u32) -> GhosttyPoint {
    GhosttyPoint {
        tag: GHOSTTY_POINT_TAG_SCREEN,
        value: GhosttyPointValue {
            coordinate: GhosttyPointCoordinate { x, y },
        },
    }
}

// == thread safety ==

// SAFETY: a `Terminal` exclusively owns its libghostty handles, its callback
// userdata and its selection anchor tracked refs, so moving it to another
// thread moves all access with it. It stays `!Sync`: libghostty-vt calls on one
// handle (the tracked refs included) must not overlap, which the terminal lock ensures.
unsafe impl Send for crate::Terminal {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Buffers come back zero-filled, and a zero-length request is refused
    /// rather than handed out.
    #[test]
    fn ghostty_buffer_is_zero_filled() {
        assert!(GhosttyBuffer::new_zeroed(std::ptr::null(), 0).is_none());
        let mut buf = GhosttyBuffer::new_zeroed(std::ptr::null(), 4096).expect("allocation");
        assert!(buf.as_mut_slice().iter().all(|&b| b == 0));
    }

    /// A selection set from SCREEN grid refs reads back at the same cells in
    /// the order it was given, and `None` clears it. A layout drift in
    /// `GhosttySelection` would move the end or the rectangle flag.
    #[test]
    fn ffi_selection_round_trips_through_screen_points() {
        let term = crate::Terminal::new(4, 10, 100).expect("terminal");
        let handle = term.raw_handle();
        assert!(terminal_selection(handle).is_none());

        let at = |x, y| {
            terminal_grid_ref(handle, GHOSTTY_POINT_TAG_SCREEN, x, y).expect("cell on the grid")
        };
        let selection = GhosttySelection {
            start: at(7, 3),
            end: at(2, 1),
            rectangle: false,
        };
        assert!(terminal_set_selection(handle, Some(&selection)));

        let got = terminal_selection(handle).expect("selection installed");
        let point = |r: &GhosttyGridRef| {
            terminal_point_from_grid_ref(handle, r, GHOSTTY_POINT_TAG_SCREEN).map(|c| (c.x, c.y))
        };
        assert_eq!(point(&got.start), Some((7, 3)));
        assert_eq!(point(&got.end), Some((2, 1)));
        assert!(!got.rectangle);

        assert!(
            terminal_grid_ref(handle, GHOSTTY_POINT_TAG_SCREEN, 10, 0).is_none(),
            "column past the grid"
        );
        assert!(terminal_set_selection(handle, None));
        assert!(terminal_selection(handle).is_none());
    }

    /// `ghostty_terminal_new` takes cols and rows by value, and scrollback
    /// is an option set afterwards. A stale binding still links but sizes
    /// the grid from whatever lands in the registers and loses the limit.
    #[test]
    fn ffi_terminal_new_uses_requested_grid_and_scrollback() {
        let handle = terminal_new(80, 24, None, Some(100_000)).expect("terminal creation");
        let cols = terminal_data_cols(handle);
        let rows = terminal_data_rows(handle);
        let max_lines = terminal_data_scrollback_max_lines(handle);
        let max_bytes = terminal_data_scrollback_max_bytes(handle);
        terminal_free(handle);
        assert_eq!((cols, rows, max_lines), (Ok(80), Ok(24), Ok(100_000)));
        // The byte cap is lifted (sent as `usize::MAX`), so it reads back as "no value"; a NULL would
        // have restored the 10 000-byte default and read back as `Ok(10_000)`.
        assert_eq!(max_bytes, Err(GHOSTTY_NO_VALUE));
    }

    /// Every Kitty graphics option must reach libghostty-vt with its own
    /// value type. The temporary-file medium takes a `GhosttyString*`; a
    /// `bool*` made the library copy from a pointer and length scraped
    /// off the stack, which crashed release builds at startup.
    #[test]
    fn ffi_enable_kitty_graphics_round_trips_every_option() {
        use std::os::unix::ffi::OsStrExt;
        let handle = terminal_new(80, 24, None, Some(1_000)).expect("terminal creation");
        let temp_dir_bytes = std::env::temp_dir().as_os_str().as_bytes().to_vec();
        let result = terminal_enable_kitty_graphics(handle, 64 * 1024 * 1024, &temp_dir_bytes);
        let limit = terminal_data_kitty_image_storage_limit(handle);
        let file = terminal_data_kitty_image_medium_file(handle);
        let shm = terminal_data_kitty_image_medium_shared_mem(handle);
        let temp = terminal_data_kitty_image_medium_temp_file(handle);
        // SAFETY: the string is borrowed from the live terminal and copied out
        // before the free.
        let temp_dir = temp.map(|t| unsafe { raw_slice(t.ptr, t.len) }.to_vec());
        terminal_free(handle);
        result.expect("every kitty graphics option accepted");
        assert_eq!(
            (limit, file, shm),
            (Ok(64 * 1024 * 1024), Ok(true), Ok(true))
        );
        assert_eq!(
            temp_dir.as_deref(),
            Ok(std::env::temp_dir().as_os_str().as_bytes()),
            "temporary-file medium must be restricted to the temp dir"
        );
    }

    /// Both phases leave the state dirty until `clean`; output written after
    /// a clean shows up as dirty on the next update; `end` alone is a no-op.
    #[test]
    fn render_two_phase_update_and_clean() {
        let term = terminal_new(10, 4, None, Some(100)).expect("terminal creation");
        let mut rs = RenderStateHandles::new().expect("render state");
        assert_eq!(rs.begin_update(term), GHOSTTY_SUCCESS);
        assert_eq!(rs.end_update(), GHOSTTY_SUCCESS);
        assert_ne!(
            rs.dirty(),
            GHOSTTY_RENDER_STATE_DIRTY_FALSE,
            "first update is dirty"
        );
        assert_eq!(rs.size(), (4, 10));
        assert_eq!(rs.clean(), GHOSTTY_SUCCESS);
        assert_eq!(rs.dirty(), GHOSTTY_RENDER_STATE_DIRTY_FALSE);
        // SAFETY: `term` is live until the free below.
        unsafe { ghostty_terminal_vt_write(term, b"x".as_ptr(), 1) };
        assert_eq!(rs.begin_update(term), GHOSTTY_SUCCESS);
        assert_eq!(rs.end_update(), GHOSTTY_SUCCESS);
        assert_ne!(
            rs.dirty(),
            GHOSTTY_RENDER_STATE_DIRTY_FALSE,
            "output marks the state dirty"
        );
        assert_eq!(
            rs.end_update(),
            GHOSTTY_SUCCESS,
            "end without begin is a no-op"
        );
        drop(rs);
        // SAFETY: freed once; the render state never pointed into it.
        unsafe { ghostty_terminal_free(term) };
    }

    /// Cells, wide flags, cursor and colours read back through the owning
    /// handles; `clean` clears the per-row flags.
    #[test]
    fn render_rows_and_cells_read_back_content() {
        let term = terminal_new(10, 3, None, Some(100)).expect("terminal creation");
        let text = "H中";
        // SAFETY: `term` is live until the free below.
        unsafe { ghostty_terminal_vt_write(term, text.as_ptr(), text.len()) };
        let mut rs = RenderStateHandles::new().expect("render state");
        assert_eq!(rs.update(term), GHOSTTY_SUCCESS);
        assert!(rs.load_rows());
        assert!(rs.next_row(), "first row");
        assert!(rs.row_dirty());
        assert!(!rs.row_wrap());
        assert!(rs.load_cells());
        let mut cps = Vec::new();
        assert!(rs.next_cell());
        let h = rs.cell(&mut cps);
        assert_eq!(h.len, 1);
        assert_eq!(cps, [u32::from('H')]);
        assert_eq!(h.wide, GHOSTTY_CELL_WIDE_NARROW);
        assert!(rs.next_cell());
        let wide = rs.cell(&mut cps);
        assert_eq!(cps, [u32::from('中')]);
        assert_eq!(wide.wide, GHOSTTY_CELL_WIDE_WIDE);
        assert!(rs.next_cell());
        assert_eq!(rs.cell(&mut cps).wide, GHOSTTY_CELL_WIDE_SPACER_TAIL);
        assert!(cps.is_empty(), "a spacer has no codepoints");
        let cursor = rs.cursor();
        assert_eq!(cursor.viewport, Some((0, 3)));
        assert!(cursor.visible);
        assert!(rs.colors().is_some());
        assert_eq!(rs.clean(), GHOSTTY_SUCCESS);
        assert!(rs.load_rows() && rs.next_row());
        assert!(!rs.row_dirty(), "clean clears per-row flags");
        drop(rs);
        // SAFETY: freed once.
        unsafe { ghostty_terminal_free(term) };
    }

    /// A cell holding more codepoints than the first buffer (8) is read again
    /// with the reported total, so the whole cluster reaches the caller.
    #[test]
    fn a_cluster_longer_than_the_first_buffer_is_read_whole() {
        let term = terminal_new(20, 3, None, Some(100)).expect("terminal creation");
        let mut text = String::from("a");
        text.extend(std::iter::repeat_n('\u{0301}', 20));
        // SAFETY: `term` is live until the free below.
        unsafe { ghostty_terminal_vt_write(term, text.as_ptr(), text.len()) };
        let mut rs = RenderStateHandles::new().expect("render state");
        assert_eq!(rs.update(term), GHOSTTY_SUCCESS);
        assert!(rs.load_rows() && rs.next_row() && rs.load_cells() && rs.next_cell());
        let mut codepoints = Vec::new();
        let cell = rs.cell(&mut codepoints);
        let expected: Vec<u32> = text.chars().map(u32::from).collect();
        assert_eq!(codepoints, expected);
        assert_eq!(cell.len, 21);
        drop(rs);
        terminal_free(term);
    }

    /// The styles of the first `count` cells of the top row after `text` is fed.
    fn first_row_styles(text: &str, count: usize) -> Vec<GhosttyStyle> {
        let term = terminal_new(40, 3, None, Some(100)).expect("terminal creation");
        // SAFETY: `term` is live until the free below.
        unsafe { ghostty_terminal_vt_write(term, text.as_ptr(), text.len()) };
        let mut rs = RenderStateHandles::new().expect("render state");
        assert_eq!(rs.update(term), GHOSTTY_SUCCESS);
        assert!(rs.load_rows() && rs.next_row() && rs.load_cells());
        let mut codepoints = Vec::new();
        let styles = (0..count)
            .map(|_| {
                assert!(rs.next_cell());
                rs.cell(&mut codepoints).style
            })
            .collect();
        drop(rs);
        terminal_free(term);
        styles
    }

    /// Each SGR attribute sets its own bit of the style's flag word, and no other.
    #[test]
    fn sgr_attributes_reach_the_style_flags() {
        let cases = [
            ("1", GHOSTTY_STYLE_FLAG_BOLD),
            ("3", GHOSTTY_STYLE_FLAG_ITALIC),
            ("2", GHOSTTY_STYLE_FLAG_FAINT),
            ("5", GHOSTTY_STYLE_FLAG_BLINK),
            ("7", GHOSTTY_STYLE_FLAG_INVERSE),
            ("8", GHOSTTY_STYLE_FLAG_INVISIBLE),
            ("9", GHOSTTY_STYLE_FLAG_STRIKETHROUGH),
            ("53", GHOSTTY_STYLE_FLAG_OVERLINE),
        ];
        let text: String = cases
            .iter()
            .map(|(sgr, _)| format!("\x1b[{sgr}mx\x1b[0m"))
            .collect();
        let styles = first_row_styles(&text, cases.len());
        for ((sgr, flag), style) in cases.iter().zip(&styles) {
            assert_eq!(style.flags, *flag, "SGR {sgr}");
            assert_eq!(style.underline(), GHOSTTY_SGR_UNDERLINE_NONE, "SGR {sgr}");
        }
    }

    /// Every underline kind, and palette, RGB and no colour, reach the style.
    #[test]
    fn underline_kinds_and_colours_reach_the_style() {
        let kinds = [
            ("4", GHOSTTY_SGR_UNDERLINE_SINGLE),
            ("4:2", GHOSTTY_SGR_UNDERLINE_DOUBLE),
            ("4:3", GHOSTTY_SGR_UNDERLINE_CURLY),
            ("4:4", GHOSTTY_SGR_UNDERLINE_DOTTED),
            ("4:5", GHOSTTY_SGR_UNDERLINE_DASHED),
        ];
        let text: String = kinds
            .iter()
            .map(|(sgr, _)| format!("\x1b[{sgr}mx\x1b[0m"))
            .collect();
        for ((sgr, kind), style) in kinds.iter().zip(first_row_styles(&text, kinds.len())) {
            assert_eq!(style.underline(), *kind, "SGR {sgr}");
            assert_eq!(style.flags & !GHOSTTY_STYLE_UNDERLINE_MASK, 0, "SGR {sgr}");
        }

        let styles = first_row_styles("\x1b[31;48;2;1;2;3mx\x1b[0my", 2);
        assert_eq!(styles[0].fg_color.palette_index(), Some(1));
        assert_eq!(
            styles[0].bg_color.rgb(),
            Some(GhosttyColorRgb { r: 1, g: 2, b: 3 })
        );
        assert!(!styles[0].underline_color.is_set());
        assert!(!styles[1].fg_color.is_set() && !styles[1].bg_color.is_set());
    }

    /// A rectangular selection copies its block, one line per row.
    #[test]
    fn a_rectangular_selection_copies_its_block() {
        let term = terminal_new(10, 5, None, Some(100)).expect("terminal creation");
        let text = "abcd\r\nefgh\r\nijkl";
        // SAFETY: `term` is live until the free below.
        unsafe { ghostty_terminal_vt_write(term, text.as_ptr(), text.len()) };
        let at = |x, y| {
            terminal_grid_ref(term, GHOSTTY_POINT_TAG_SCREEN, x, y).expect("cell on the grid")
        };
        let selection = GhosttySelection {
            start: at(1, 0),
            end: at(2, 2),
            rectangle: true,
        };
        assert!(terminal_set_selection(term, Some(&selection)));
        let copied = terminal_selection_text(term);
        terminal_free(term);
        assert_eq!(copied.as_deref(), Some(&b"bc\nfg\njk"[..]));
    }

    /// The union is read only through the field its tag names; an unknown
    /// tag (a newer library) reads as neither palette nor RGB.
    #[test]
    fn style_colour_accessors_follow_the_tag() {
        let palette = GhosttyStyleColor::from_palette(9);
        assert_eq!(palette.palette_index(), Some(9));
        assert_eq!(palette.rgb(), None);
        let direct = GhosttyStyleColor {
            tag: GHOSTTY_STYLE_COLOR_RGB,
            value: GhosttyStyleColorValue {
                rgb: GhosttyColorRgb { r: 1, g: 2, b: 3 },
            },
        };
        assert_eq!(direct.rgb(), Some(GhosttyColorRgb { r: 1, g: 2, b: 3 }));
        assert_eq!(direct.palette_index(), None);
        let unknown = GhosttyStyleColor {
            tag: 3,
            value: GhosttyStyleColorValue { palette: 0 },
        };
        assert_eq!((unknown.palette_index(), unknown.rgb()), (None, None));
        assert_eq!(GHOSTTY_MODE_REVERSE_COLORS, 5);
    }

    // The layout, constant, key and prototype checks live in `tests/abi_layout.rs`
    // and `tests/abi_source.rs`; they read upstream's manifest and headers.
}
