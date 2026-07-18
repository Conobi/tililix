//! Kitty graphics protocol command parsing and data types.
//!
//! Defines the type hierarchy for fully-parsed Kitty graphics commands.
//! These types are produced by the parser (see [`crate::intercept`]) and
//! consumed by the executor (see [`crate::exec`]).

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;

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

/// Errors during command parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The payload contained invalid base64 data.
    InvalidBase64,
    /// A key-value pair contained an invalid or unrecognized value.
    InvalidValue(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::InvalidBase64 => write!(f, "invalid base64 payload"),
            ParseError::InvalidValue(msg) => write!(f, "invalid value: {msg}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Parses a raw APC graphics payload into a [`Command`].
///
/// The input `raw` is everything between the APC introducer and the string
/// terminator (ST). The format is:
///
/// ```text
/// key=value,key=value,...;base64_payload
/// ```
///
/// Control data (before the semicolon) consists of comma-separated `key=value`
/// pairs where keys are single ASCII characters. The payload (after the
/// semicolon) is base64-encoded binary data.
///
/// # Errors
///
/// Returns [`ParseError::InvalidBase64`] if the payload portion is not valid
/// base64. Returns [`ParseError::InvalidValue`] if a key-value pair contains
/// an unrecognized or unparseable value.
pub fn parse_command(raw: &[u8]) -> Result<Command, ParseError> {
    let raw_str = std::str::from_utf8(raw)
        .map_err(|_| ParseError::InvalidValue("non-UTF8 input".to_string()))?;

    // Split at the first semicolon: control_data ; payload
    let (control_str, payload_str) = match raw_str.find(';') {
        Some(idx) => (&raw_str[..idx], &raw_str[idx + 1..]),
        None => (raw_str, ""),
    };

    // Decode base64 payload
    let data = if payload_str.is_empty() {
        Vec::new()
    } else {
        BASE64
            .decode(payload_str)
            .map_err(|_| ParseError::InvalidBase64)?
    };

    // Parse control data into key-value pairs
    let mut action = Action::TransmitAndDisplay;
    let mut quiet = Quiet::No;
    let mut image_id: u32 = 0;
    let mut image_number: u32 = 0;
    let mut placement_id: u32 = 0;
    let mut format = ImageFormat::Rgba32;
    let mut medium = Medium::Direct;
    let mut compression = Compression::None;
    let mut width: u32 = 0;
    let mut height: u32 = 0;
    let mut size: u32 = 0;
    let mut offset: u32 = 0;
    let mut more = false;
    let mut columns: u32 = 0;
    let mut rows: u32 = 0;
    let mut x_offset: u32 = 0;
    let mut y_offset: u32 = 0;
    let mut display_width: u32 = 0;
    let mut display_height: u32 = 0;
    let mut cell_x_offset: u32 = 0;
    let mut cell_y_offset: u32 = 0;
    let mut z_index: i32 = 0;
    let mut cursor_movement = CursorMovement::Move;
    let mut delete_target = DeleteTarget::AllVisible;

    if !control_str.is_empty() {
        for pair in control_str.split(',') {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| ParseError::InvalidValue(format!("missing '=' in: {pair}")))?;

            match key {
                "a" => {
                    action = match value {
                        "T" => Action::TransmitAndDisplay,
                        "t" => Action::Transmit,
                        "p" => Action::Display,
                        "d" => Action::Delete,
                        "q" => Action::Query,
                        _ => {
                            return Err(ParseError::InvalidValue(format!(
                                "unknown action: {value}"
                            )))
                        }
                    };
                }
                "q" => {
                    quiet = match value {
                        "1" => Quiet::SuppressOk,
                        "2" => Quiet::SuppressAll,
                        _ => {
                            return Err(ParseError::InvalidValue(format!(
                                "unknown quiet mode: {value}"
                            )))
                        }
                    };
                }
                "i" => {
                    image_id = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid image_id: {value}"))
                    })?;
                }
                "I" => {
                    image_number = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid image_number: {value}"))
                    })?;
                }
                "p" => {
                    placement_id = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid placement_id: {value}"))
                    })?;
                }
                "f" => {
                    format = match value {
                        "24" => ImageFormat::Rgb24,
                        "32" => ImageFormat::Rgba32,
                        "100" => ImageFormat::Png,
                        _ => {
                            return Err(ParseError::InvalidValue(format!(
                                "unknown format: {value}"
                            )))
                        }
                    };
                }
                "t" => {
                    medium = match value {
                        "d" => Medium::Direct,
                        _ => {
                            return Err(ParseError::InvalidValue(format!(
                                "unknown medium: {value}"
                            )))
                        }
                    };
                }
                "o" => {
                    compression = match value {
                        "z" => Compression::Zlib,
                        _ => {
                            return Err(ParseError::InvalidValue(format!(
                                "unknown compression: {value}"
                            )))
                        }
                    };
                }
                "s" => {
                    width = value
                        .parse()
                        .map_err(|_| ParseError::InvalidValue(format!("invalid width: {value}")))?;
                }
                "v" => {
                    height = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid height: {value}"))
                    })?;
                }
                "S" => {
                    size = value
                        .parse()
                        .map_err(|_| ParseError::InvalidValue(format!("invalid size: {value}")))?;
                }
                "O" => {
                    offset = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid offset: {value}"))
                    })?;
                }
                "m" => {
                    more = match value {
                        "1" => true,
                        "0" => false,
                        _ => {
                            return Err(ParseError::InvalidValue(format!(
                                "invalid more flag: {value}"
                            )))
                        }
                    };
                }
                "c" => {
                    columns = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid columns: {value}"))
                    })?;
                }
                "r" => {
                    rows = value
                        .parse()
                        .map_err(|_| ParseError::InvalidValue(format!("invalid rows: {value}")))?;
                }
                "x" => {
                    x_offset = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid x_offset: {value}"))
                    })?;
                }
                "y" => {
                    y_offset = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid y_offset: {value}"))
                    })?;
                }
                "w" => {
                    display_width = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid display width: {value}"))
                    })?;
                }
                "h" => {
                    display_height = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid display height: {value}"))
                    })?;
                }
                "X" => {
                    cell_x_offset = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid cell_x_offset: {value}"))
                    })?;
                }
                "Y" => {
                    cell_y_offset = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid cell_y_offset: {value}"))
                    })?;
                }
                "z" => {
                    z_index = value.parse().map_err(|_| {
                        ParseError::InvalidValue(format!("invalid z_index: {value}"))
                    })?;
                }
                "C" => {
                    cursor_movement = match value {
                        "1" => CursorMovement::DoNotMove,
                        "0" => CursorMovement::Move,
                        _ => {
                            return Err(ParseError::InvalidValue(format!(
                                "unknown cursor_movement: {value}"
                            )))
                        }
                    };
                }
                "d" => {
                    delete_target = match value {
                        "a" => DeleteTarget::AllVisible,
                        "A" => DeleteTarget::All,
                        "i" => DeleteTarget::ById,
                        "I" => DeleteTarget::ByIdFreeData,
                        "c" => DeleteTarget::AtCursor,
                        "C" => DeleteTarget::AtCursorFreeData,
                        "p" => DeleteTarget::ByPosition,
                        "P" => DeleteTarget::ByPositionFreeData,
                        "z" => DeleteTarget::ByZIndex,
                        "Z" => DeleteTarget::ByZIndexFreeData,
                        _ => {
                            return Err(ParseError::InvalidValue(format!(
                                "unknown delete target: {value}"
                            )))
                        }
                    };
                }
                // Unknown keys are silently ignored per the Kitty protocol spec
                _ => {}
            }
        }
    }

    // Build optional sub-structs based on the action
    let transmission = match action {
        Action::Transmit | Action::TransmitAndDisplay | Action::Query => Some(Transmission {
            format,
            medium,
            compression,
            width,
            height,
            size,
            offset,
            more,
        }),
        _ => None,
    };

    let display = match action {
        Action::TransmitAndDisplay | Action::Display => Some(Display {
            columns,
            rows,
            x_offset,
            y_offset,
            width: display_width,
            height: display_height,
            cell_x_offset,
            cell_y_offset,
            z_index,
            cursor_movement,
        }),
        _ => None,
    };

    let delete = match action {
        Action::Delete => Some(Delete {
            target: delete_target,
            image_id,
            placement_id,
            z_index,
        }),
        _ => None,
    };

    Ok(Command {
        action,
        quiet,
        image_id,
        image_number,
        placement_id,
        transmission,
        display,
        delete,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_transmit_and_display_png() {
        let raw = b"a=T,f=100,s=800,v=600,i=1,q=2;iVBORw0KGgo=";
        let cmd = parse_command(raw).unwrap();
        assert_eq!(cmd.action, Action::TransmitAndDisplay);
        assert_eq!(cmd.quiet, Quiet::SuppressAll);
        assert_eq!(cmd.image_id, 1);
        let t = cmd.transmission.unwrap();
        assert_eq!(t.format, ImageFormat::Png);
        assert_eq!(t.width, 800);
        assert_eq!(t.height, 600);
        assert!(!t.more);
        assert_eq!(
            cmd.data,
            vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        );
    }

    #[test]
    fn parse_display_only() {
        let raw = b"a=p,i=5,p=2,c=40,r=20,z=-1";
        let cmd = parse_command(raw).unwrap();
        assert_eq!(cmd.action, Action::Display);
        assert_eq!(cmd.image_id, 5);
        assert_eq!(cmd.placement_id, 2);
        let d = cmd.display.unwrap();
        assert_eq!(d.columns, 40);
        assert_eq!(d.rows, 20);
        assert_eq!(d.z_index, -1);
    }

    #[test]
    fn parse_delete_all() {
        let raw = b"a=d,d=A";
        let cmd = parse_command(raw).unwrap();
        assert_eq!(cmd.action, Action::Delete);
        let del = cmd.delete.unwrap();
        assert_eq!(del.target, DeleteTarget::All);
    }

    #[test]
    fn parse_query() {
        let raw = b"a=q,i=99;AAAA";
        let cmd = parse_command(raw).unwrap();
        assert_eq!(cmd.action, Action::Query);
        assert_eq!(cmd.image_id, 99);
    }

    #[test]
    fn parse_chunked_continuation() {
        let raw = b"m=1;bW9yZQ==";
        let cmd = parse_command(raw).unwrap();
        assert_eq!(cmd.action, Action::TransmitAndDisplay);
        assert!(cmd.transmission.as_ref().unwrap().more);
        assert_eq!(cmd.data, b"more");
    }

    #[test]
    fn parse_transmit_only() {
        let raw = b"a=t,f=32,s=2,v=2,i=10;AQIDBAECBAE=";
        let cmd = parse_command(raw).unwrap();
        assert_eq!(cmd.action, Action::Transmit);
        let t = cmd.transmission.unwrap();
        assert_eq!(t.format, ImageFormat::Rgba32);
        assert_eq!(t.width, 2);
        assert_eq!(t.height, 2);
    }

    #[test]
    fn parse_invalid_base64() {
        let raw = b"a=T,f=100,i=1;!!!invalid!!!";
        let result = parse_command(raw);
        assert!(result.is_err());
    }

    #[test]
    fn parse_no_payload() {
        let raw = b"a=d,d=a,i=5";
        let cmd = parse_command(raw).unwrap();
        assert_eq!(cmd.action, Action::Delete);
        assert!(cmd.data.is_empty());
    }
}
