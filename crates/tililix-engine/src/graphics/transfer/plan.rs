//! What a first chunk declares: the validated keys, the expected size, the payload cap and
//! what to answer when a payload crosses it. Everything here is decided before a byte is staged.

use crate::graphics::command::{
    Command, Compression, Control, Display, Format, FrameLoad, Identifiers, Medium, Quiet,
    Transmission,
};
use crate::graphics::kernels::expected_len;
use crate::graphics::limits::GraphicsLimits;
use crate::graphics::request::FileMediums;
use crate::graphics::response::{InvalWhat, KittyMessage, KittyResponse};

/// Longest path a file medium may carry, in decoded bytes.
pub const PATH_MAX: u64 = 4_096;

/// What the transmitted pixels are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// `a=q`: decoded, checked and thrown away.
    Query,
    /// `a=t`: stored.
    Image,
    /// `a=T`: stored, then placed by the store.
    ImageAndDisplay(Display),
    /// `a=f`: a frame of an existing image (the animation plan applies it).
    Frame(FrameLoad),
}

/// The first chunk's declaration, kept for the whole transfer.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// The transmission keys.
    pub t: Transmission,
    /// What the pixels are for.
    pub purpose: Purpose,
    /// The ids as the program wrote them.
    pub ids: Identifiers,
    /// Decoded length of a raw format; 0 for PNG.
    pub expected: u64,
    /// Largest payload a direct transfer of this format may carry, and the largest file read.
    pub data_cap: u64,
    /// What staging enforces now: `data_cap`, or the path length for a file medium.
    pub declared_cap: u64,
    /// What to answer when staging crosses `declared_cap`.
    pub over: KittyMessage,
}

fn slack(n: u64) -> u64 {
    n.saturating_add(n / 16).saturating_add(4_096)
}

impl Plan {
    /// Validates what can be validated from the control keys alone. `Err` is the reply for the
    /// program; nothing has been charged.
    pub fn new(
        command: &Command,
        limits: &GraphicsLimits,
        mediums: FileMediums,
    ) -> Result<Plan, KittyMessage> {
        let (t, purpose) = match command.control {
            Control::Query(t) => (t, Purpose::Query),
            Control::Transmit(t) => (t, Purpose::Image),
            Control::TransmitDisplay {
                transmission,
                display,
            } => (transmission, Purpose::ImageAndDisplay(display)),
            Control::Frame(f) => (f.transmission, Purpose::Frame(f)),
            _ => return Err(KittyMessage::Inval(InvalWhat::InvalidData)),
        };
        if t.image_id != 0 && t.image_number != 0 {
            return Err(KittyMessage::Inval(InvalWhat::IdAndNumber));
        }
        if t.format == Format::Unknown {
            return Err(KittyMessage::Inval(InvalWhat::UnsupportedFormat));
        }
        if t.compression == Compression::Unknown {
            return Err(KittyMessage::Inval(InvalWhat::UnsupportedCompression));
        }
        let files = matches!(t.medium, Medium::File | Medium::TempFile);
        if t.medium == Medium::SharedMemory || (files && mediums == FileMediums::Off) {
            return Err(KittyMessage::Inval(InvalWhat::UnsupportedMedium));
        }
        let zlib = t.compression == Compression::Zlib;
        let expected = match t.format {
            Format::Rgb | Format::Rgba => {
                if t.width == 0 || t.height == 0 {
                    return Err(KittyMessage::Inval(InvalWhat::DimensionsRequired));
                }
                let bpp = if t.format == Format::Rgb { 3 } else { 4 };
                expected_len(
                    t.width,
                    t.height,
                    bpp,
                    limits.image_side(),
                    limits.image_pixels(),
                )
                .ok_or(KittyMessage::Inval(InvalWhat::DimensionsTooLarge))?
            }
            _ => 0,
        };
        let data_cap = match (t.format, zlib) {
            (Format::Png, false) => limits.png_bytes(),
            (Format::Png, true) => slack(limits.png_bytes()),
            (_, false) => expected,
            (_, true) => slack(expected),
        };
        let (declared_cap, over) = if files {
            (PATH_MAX, KittyMessage::Inval(InvalWhat::PathTooLong))
        } else if t.format == Format::Png && !zlib {
            (data_cap, KittyMessage::TooBig)
        } else {
            (data_cap, KittyMessage::Inval(InvalWhat::InvalidData))
        };
        Ok(Plan {
            t,
            purpose,
            ids: command.identifiers(),
            expected,
            data_cap,
            declared_cap,
            over,
        })
    }
}

/// Width and height from the first 33 bytes of a PNG (signature, then an `IHDR` chunk), or
/// `None` when they are not a PNG header. Constant work: the engine uses it for the size and
/// budget checks before it asks a worker to decode.
pub fn png_header(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.get(..8)? != SIGNATURE.as_slice()
        || bytes.get(8..12)? != [0, 0, 0, 13].as_slice()
        || bytes.get(12..16)? != b"IHDR".as_slice()
    {
        return None;
    }
    bytes.get(29..33)?;
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

/// The reply for a command, or `None` when `quiet` hides it or there is no id or number to name.
pub fn reply_for(ids: &Identifiers, message: KittyMessage, quiet: Quiet) -> Option<KittyResponse> {
    reply_for_frame(ids, 0, message, quiet)
}

/// `reply_for` naming a frame (`r=`); 0 omits it.
pub fn reply_for_frame(
    ids: &Identifiers,
    frame: u32,
    message: KittyMessage,
    quiet: Quiet,
) -> Option<KittyResponse> {
    let response = KittyResponse::new(
        ids.image_id,
        ids.image_number,
        ids.placement_id,
        frame,
        message,
    );
    let names_something = response.id.is_some() || response.number.is_some();
    (names_something && response.visible(quiet)).then_some(response)
}
