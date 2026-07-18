//! Kitty graphics protocol command parsing and data types.
//!
//! Defines the type hierarchy for fully-parsed Kitty graphics commands.
//! These types are produced by the parser (see [`crate::intercept`]) and
//! consumed by the executor (see [`crate::exec`]).

/// Action type for the graphics command.
///
/// Determines what the terminal should do with the accompanying data:
/// transmit image data, display a previously transmitted image, or delete
/// placements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Transmit image data without displaying it.
    Transmit,
    /// Transmit image data and immediately display it.
    TransmitAndDisplay,
    /// Display a previously transmitted image.
    Display,
    /// Delete one or more image placements.
    Delete,
    /// Query whether the terminal supports the graphics protocol.
    Query,
}

/// Quiet mode — controls which responses are suppressed.
///
/// The Kitty graphics protocol allows clients to suppress OK or all
/// responses, reducing round-trip overhead for bulk operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quiet {
    /// Send all responses.
    No,
    /// Suppress OK responses, send errors only.
    SuppressOk,
    /// Suppress all responses.
    SuppressAll,
}

/// Image pixel format.
///
/// Specifies how pixel data in the payload should be interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// 32-bit RGBA (4 bytes per pixel).
    Rgba32,
    /// 24-bit RGB (3 bytes per pixel).
    Rgb24,
    /// PNG-encoded data.
    Png,
}

/// Transmission medium.
///
/// Specifies how the image data is delivered to the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Medium {
    /// Payload data is base64-encoded directly in the APC sequence.
    Direct,
}

/// Compression scheme applied to the payload before base64 encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// No compression.
    None,
    /// Zlib (deflate) compression.
    Zlib,
}

/// Cursor movement after image placement.
///
/// Controls whether the text cursor advances past the image or stays
/// at its current position after a display operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorMovement {
    /// Move cursor past the image (default).
    Move,
    /// Do not move cursor.
    DoNotMove,
}

/// Delete target specifier.
///
/// Determines which image placements or image data should be removed
/// when a delete command is processed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteTarget {
    /// Delete all visible placements.
    AllVisible,
    /// Delete all placements and free data.
    All,
    /// Delete placements by image ID (keep image data).
    ById,
    /// Delete placements by image ID and free image data.
    ByIdFreeData,
    /// Delete placement at cursor position.
    AtCursor,
    /// Delete at cursor and free data.
    AtCursorFreeData,
    /// Delete by cell position.
    ByPosition,
    /// Delete by cell position and free data.
    ByPositionFreeData,
    /// Delete by z-index.
    ByZIndex,
    /// Delete by z-index and free data.
    ByZIndexFreeData,
}

/// Transmission metadata (present when the action involves image data transfer).
///
/// Contains format, compression, dimensions, and chunking information
/// needed to reassemble and decode image data from one or more APC sequences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transmission {
    /// Pixel format of the image data.
    pub format: ImageFormat,
    /// Medium used to deliver the data.
    pub medium: Medium,
    /// Compression applied to the payload.
    pub compression: Compression,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Total payload size in bytes (before base64 encoding).
    pub size: u32,
    /// Byte offset for file transmission. Only meaningful for file medium;
    /// ignored for direct.
    pub offset: u32,
    /// Whether more data chunks follow (`m=1` in the protocol).
    pub more: bool,
}

/// Display/placement metadata.
///
/// Specifies how and where an image should be rendered within the
/// terminal grid, including source-region cropping and cell-level offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    /// Number of terminal columns the image should span.
    pub columns: u32,
    /// Number of terminal rows the image should span.
    pub rows: u32,
    /// Pixel x-offset into the source image (crop region).
    pub x_offset: u32,
    /// Pixel y-offset into the source image (crop region).
    pub y_offset: u32,
    /// Width of the source region in pixels.
    pub width: u32,
    /// Height of the source region in pixels.
    pub height: u32,
    /// Horizontal pixel offset within the first cell.
    pub cell_x_offset: u32,
    /// Vertical pixel offset within the first cell.
    pub cell_y_offset: u32,
    /// Z-layer index; images with higher z-index render on top.
    pub z_index: i32,
    /// Whether the cursor should move past the image after placement.
    pub cursor_movement: CursorMovement,
}

/// Delete command metadata.
///
/// Identifies which placements or images to remove, filtered by
/// image ID, placement ID, or z-index depending on the [`DeleteTarget`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delete {
    /// Specifies which class of placements to delete.
    pub target: DeleteTarget,
    /// Image ID filter (0 = not specified).
    pub image_id: u32,
    /// Placement ID filter (0 = not specified).
    pub placement_id: u32,
    /// Z-index filter for z-index-based deletion.
    pub z_index: i32,
}

/// A fully parsed Kitty graphics command.
///
/// Represents one complete APC graphics sequence after parsing. The
/// optional `transmission`, `display`, and `delete` fields are populated
/// depending on the [`Action`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// The action this command requests.
    pub action: Action,
    /// Response suppression mode.
    pub quiet: Quiet,
    /// Client-assigned image identifier (0 = not specified).
    pub image_id: u32,
    /// Client-assigned image number for numbered references (0 = not specified).
    pub image_number: u32,
    /// Client-assigned placement identifier (0 = not specified).
    pub placement_id: u32,
    /// Transmission parameters, present for transmit/query actions.
    pub transmission: Option<Transmission>,
    /// Display/placement parameters, present for display actions.
    pub display: Option<Display>,
    /// Delete parameters, present for delete actions.
    pub delete: Option<Delete>,
    /// Decoded payload data (raw bytes, after base64 decoding).
    pub data: Vec<u8>,
}
