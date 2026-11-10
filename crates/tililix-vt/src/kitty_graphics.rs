//! Kitty graphics glue for libghostty-vt: pixel access for the image list, the PNG decoder
//! callback and the terminal-level switches. What to draw comes from the render-state image
//! list (`crate::kitty_list`), never from walking the storage: doing both draws images twice.

use std::sync::Arc;

use crate::ffi;
use crate::kitty_list::{
    to_rgba, ImageEntry, PixelFormat, PlacementKind, PlacementLayer, MAX_READ_ENTRIES,
};
use crate::snapshot::ImagePixels;
use crate::terminal::Terminal;
use crate::VtError;

fn layer_from_raw(raw: i32) -> Option<PlacementLayer> {
    match raw {
        ffi::GHOSTTY_IMAGE_LAYER_BELOW_BACKGROUND => Some(PlacementLayer::BelowBackground),
        ffi::GHOSTTY_IMAGE_LAYER_BELOW_TEXT => Some(PlacementLayer::BelowText),
        ffi::GHOSTTY_IMAGE_LAYER_ABOVE_TEXT => Some(PlacementLayer::AboveText),
        _ => None,
    }
}

fn kind_from_raw(raw: i32) -> Option<PlacementKind> {
    match raw {
        ffi::GHOSTTY_RENDER_STATE_KITTY_PLACEMENT_KIND_VIRTUAL => Some(PlacementKind::Virtual),
        ffi::GHOSTTY_RENDER_STATE_KITTY_PLACEMENT_KIND_RELATIVE => Some(PlacementKind::Relative),
        ffi::GHOSTTY_RENDER_STATE_KITTY_PLACEMENT_KIND_FIXED => Some(PlacementKind::Fixed),
        _ => None,
    }
}

fn format_from_raw(raw: i32) -> Option<PixelFormat> {
    match raw {
        ffi::GHOSTTY_KITTY_IMAGE_FORMAT_RGB => Some(PixelFormat::Rgb),
        ffi::GHOSTTY_KITTY_IMAGE_FORMAT_RGBA => Some(PixelFormat::Rgba),
        ffi::GHOSTTY_KITTY_IMAGE_FORMAT_GRAY_ALPHA => Some(PixelFormat::GrayAlpha),
        ffi::GHOSTTY_KITTY_IMAGE_FORMAT_GRAY => Some(PixelFormat::Gray),
        _ => None,
    }
}

/// `None` for a layer or kind a newer libghostty-vt added: such entries are skipped, not drawn wrong.
fn entry_from_raw(raw: &ffi::RawImageEntry) -> Option<ImageEntry> {
    Some(ImageEntry {
        image_id: raw.image_id,
        generation: raw.generation,
        layer: layer_from_raw(raw.layer)?,
        z: raw.z,
        kind: kind_from_raw(raw.kind)?,
        placement_id: raw.placement_id,
        viewport_col: raw.col,
        viewport_row: raw.row,
        grid_cols: raw.grid_cols,
        grid_rows: raw.grid_rows,
        cell_offset_x: raw.offset_x,
        cell_offset_y: raw.offset_y,
        pixel_width: raw.width,
        pixel_height: raw.height,
        source_x: raw.source_x,
        source_y: raw.source_y,
        source_width: raw.source_width,
        source_height: raw.source_height,
    })
}

/// Replaces `out` with the placements of the list the last `begin_update` captured, in
/// libghostty's order (not draw order), stopping at [`MAX_READ_ENTRIES`] so a hostile list
/// costs a bounded number of FFI calls (and a bounded `out`). Needs the render mutex.
pub(crate) fn read_entries(handles: &mut ffi::RenderStateHandles, out: &mut Vec<ImageEntry>) {
    out.clear();
    if !handles.fill_image_iterator() {
        return;
    }
    while out.len() < MAX_READ_ENTRIES && handles.next_image() {
        if let Some(entry) = handles.read_image().as_ref().and_then(entry_from_raw) {
            out.push(entry);
        }
    }
}

/// Kitty graphics storage of a terminal, borrowed for one frame, used only to read pixels.
///
/// The shared borrow of the [`Terminal`] keeps the storage handle valid: every call that
/// could free or move the storage (`feed`, `resize`, `reset`, an animation tick) takes
/// `&mut Terminal`.
pub(crate) struct KittyGraphics<'t> {
    handle: ffi::GhosttyKittyGraphics,
    terminal: &'t Terminal,
}

impl<'t> KittyGraphics<'t> {
    /// `None` when Kitty graphics is not available on `terminal`.
    pub(crate) fn from_terminal(terminal: &'t Terminal) -> Option<Self> {
        let handle = ffi::terminal_kitty_graphics(terminal.raw_handle())?;
        Some(Self { handle, terminal })
    }

    /// RGBA pixels of image `id`. The generation is read right before the pixels, in the same
    /// lock hold; `kept` is returned as is when it carries that generation. `None` for an
    /// unknown image, pixels still arriving, an unknown format or a size mismatch.
    pub(crate) fn pixels(
        &self,
        id: u32,
        kept: Option<&Arc<ImagePixels>>,
    ) -> Option<Arc<ImagePixels>> {
        let image = ffi::kitty_graphics_image(self.handle, id)?;
        let generation = ffi::kitty_image_generation(image);
        if generation == 0 {
            return None;
        }
        if let Some(kept) = kept.filter(|k| k.fingerprint == generation) {
            return Some(Arc::clone(kept));
        }
        let raw = ffi::kitty_image_raw(image, self.terminal)?;
        let rgba = to_rgba(
            format_from_raw(raw.format)?,
            raw.width,
            raw.height,
            raw.data,
        )?;
        Some(Arc::new(ImagePixels {
            id,
            fingerprint: generation,
            width: raw.width,
            height: raw.height,
            rgba,
        }))
    }
}

/// Register the PNG decoder callback with libghostty-vt.
///
/// Must be called once before any terminal with Kitty graphics is created.
/// The callback uses the provided allocator to allocate the output pixel buffer.
/// Crate-private: libghostty-vt trusts whatever the decoder writes, so only
/// this crate's own decoder may be installed.
pub(crate) fn register_png_decoder(decode_fn: ffi::GhosttySysDecodePngFn) {
    ffi::sys_set_decode_png(decode_fn);
}

/// Largest image side, in pixels, that libghostty-vt accepts.
///
/// Mirrors `max_dimension` in libghostty-vt's `graphics_image.zig`. It only
/// checks our decoded result, so the decoder must enforce it on the PNG
/// header itself: a few-byte PNG can declare 40000x40000, and allocating
/// for that aborts the process.
const MAX_IMAGE_DIMENSION: u32 = 10_000;

/// Largest decoded image, in bytes, that libghostty-vt accepts.
///
/// Mirrors `max_size` in libghostty-vt's `graphics_image.zig`; enforced
/// before allocating for the same reason as [`MAX_IMAGE_DIMENSION`].
const MAX_DECODED_BYTES: usize = 400 * 1024 * 1024;

/// Decode any PNG (grey at every depth, grey+alpha, RGB, RGBA, palette)
/// into RGBA8 pixels in a ghostty-allocated buffer.
///
/// Returns `true` on success, `false` on any error; on failure the buffer is
/// freed. Headers beyond libghostty-vt's image limits are refused before
/// anything is allocated. The buffer is zero-filled first, so a frame
/// shorter than `width * height * 4` leaves transparent black padding.
pub(crate) fn decode_png_into(
    allocator: *const ffi::GhosttyAllocator,
    png_bytes: &[u8],
    out: &mut ffi::GhosttySysImage,
) -> bool {
    let mut decoder = png::Decoder::new(png_bytes);
    // EXPAND unpacks 1/2/4-bit grey and palettes, ALPHA adds an alpha channel
    // to everything (honouring tRNS) and STRIP_16 drops to 8 bits, so every
    // PNG comes out as RGBA8 or grey+alpha 8. png 0.17 has no grey-to-RGB
    // transformation, so grey is widened below.
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    let Ok(mut reader) = decoder.read_info() else {
        return false;
    };

    let info = reader.info();
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return false;
    }

    let Some(output_size) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n <= MAX_DECODED_BYTES)
    else {
        return false;
    };

    let Some(mut pixels) = ffi::GhosttyBuffer::new_zeroed(allocator, output_size) else {
        return false;
    };
    let output_buf = pixels.as_mut_slice();

    let mut frame_buf = vec![0u8; reader.output_buffer_size()];
    let Ok(frame_info) = reader.next_frame(&mut frame_buf) else {
        return false;
    };
    let frame_data = &frame_buf[..frame_info.buffer_size()];

    match reader.output_color_type() {
        (png::ColorType::Rgba, png::BitDepth::Eight) => {
            let copy_len = frame_data.len().min(output_size);
            output_buf[..copy_len].copy_from_slice(&frame_data[..copy_len]);
        }
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => {
            for (dst, ga) in output_buf
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(frame_data.as_chunks::<2>().0)
            {
                *dst = [ga[0], ga[0], ga[0], ga[1]];
            }
        }
        _ => return false,
    }

    (out.data, out.data_len) = pixels.into_raw();
    out.width = width;
    out.height = height;
    true
}

/// Install the built-in PNG decoder with libghostty-vt.
///
/// Must be called once before creating any terminal with Kitty graphics.
/// This is process-global — call it at application startup.
pub fn install_png_decoder() {
    register_png_decoder(ffi::decode_png_trampoline);
}

/// What one [`Terminal::kitty_animation_tick`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickOutcome {
    /// A frame changed: the active screen's storage generation moved during the tick.
    pub advanced: bool,
    /// Absolute time of the next frame change on the caller's clock; `None`
    /// when nothing is playing (also when Kitty graphics are off).
    pub next_ms: Option<u64>,
    /// The storage generation after the tick, 0 without storage.
    pub generation: u64,
    /// The screen whose storage was ticked. Generations are per screen, so a
    /// generation is only comparable with one from the same screen.
    pub screen: crate::snapshot::ScreenKey,
}

/// The Kitty storage generation a snapshot refresh saw, with its screen.
///
/// Not part of the snapshot's change key: an off-screen animation's tick moves
/// it without anything visible changing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageStamp {
    pub screen: crate::snapshot::ScreenKey,
    pub generation: u64,
}

/// Enable Kitty graphics on a terminal: set a storage limit and allow the
/// file, shared-memory and temporary-file mediums, the latter restricted
/// to the process temp directory (`$TMPDIR`, else `/tmp`) like Ghostty.
///
/// Takes `&mut`: a lower storage limit evicts images, which must not happen
/// while a [`KittyGraphics`] borrow hands out their pixels.
pub fn enable_kitty_graphics(
    terminal: &mut Terminal,
    storage_limit_bytes: u64,
) -> Result<(), VtError> {
    use std::os::unix::ffi::OsStrExt;
    let temp_dir = std::env::temp_dir();
    ffi::terminal_enable_kitty_graphics(
        terminal.raw_handle_mut(),
        storage_limit_bytes,
        temp_dir.as_os_str().as_bytes(),
    )
    .map_err(|(step, rc)| VtError::InitFailed(step, rc))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes a fully valid, transparent `width` x `height` RGBA8 PNG.
    fn rgba_png(width: u32, height: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("PNG header");
            let pixels = vec![0u8; width as usize * height as usize * 4];
            writer.write_image_data(&pixels).expect("PNG data");
        }
        buf
    }

    /// Decodes with the default allocator. A successful result's buffer
    /// (at most 40 KB here) is leaked rather than freed.
    fn decodes(png_bytes: &[u8]) -> bool {
        let mut out = ffi::GhosttySysImage {
            width: 0,
            height: 0,
            data: std::ptr::null_mut(),
            data_len: 0,
        };
        decode_png_into(std::ptr::null(), png_bytes, &mut out)
    }

    /// Decodes and returns `(width, height, data_len)`; the buffer is leaked as in `decodes`.
    fn decoded_size(png_bytes: &[u8]) -> Option<(u32, u32, usize)> {
        let mut out = ffi::GhosttySysImage {
            width: 0,
            height: 0,
            data: std::ptr::null_mut(),
            data_len: 0,
        };
        decode_png_into(std::ptr::null(), png_bytes, &mut out).then_some((
            out.width,
            out.height,
            out.data_len,
        ))
    }

    /// Parse threads decode at once: the decoder keeps no shared state (a fresh
    /// decoder and frame buffer per call, the caller's allocator), so two threads
    /// decoding different images each get their own size back, every time.
    #[test]
    fn two_threads_decode_at_once() {
        let wide = rgba_png(64, 8);
        let tall = rgba_png(8, 64);
        std::thread::scope(|s| {
            let a = s.spawn(|| (0..200).all(|_| decoded_size(&wide) == Some((64, 8, 64 * 8 * 4))));
            let b = s.spawn(|| (0..200).all(|_| decoded_size(&tall) == Some((8, 64, 8 * 64 * 4))));
            assert!(
                a.join().expect("thread a"),
                "thread a got another image's size"
            );
            assert!(
                b.join().expect("thread b"),
                "thread b got another image's size"
            );
        });
    }

    /// The side limit holds in the decoder itself, not only in
    /// libghostty-vt's check of the decoded result: a valid image one pixel
    /// too wide or too tall is refused, the largest legal side is not.
    #[test]
    fn decoder_enforces_dimension_limit() {
        assert!(decodes(&rgba_png(MAX_IMAGE_DIMENSION, 1)));
        assert!(!decodes(&rgba_png(MAX_IMAGE_DIMENSION + 1, 1)));
        assert!(!decodes(&rgba_png(1, MAX_IMAGE_DIMENSION + 1)));
    }

    #[test]
    fn raw_layers_kinds_and_formats_map_and_unknown_ones_do_not() {
        assert_eq!(
            layer_from_raw(ffi::GHOSTTY_IMAGE_LAYER_ABOVE_TEXT),
            Some(PlacementLayer::AboveText)
        );
        assert_eq!(layer_from_raw(99), None);
        assert_eq!(
            kind_from_raw(ffi::GHOSTTY_RENDER_STATE_KITTY_PLACEMENT_KIND_RELATIVE),
            Some(PlacementKind::Relative)
        );
        assert_eq!(kind_from_raw(-1), None);
        assert_eq!(
            format_from_raw(ffi::GHOSTTY_KITTY_IMAGE_FORMAT_GRAY),
            Some(PixelFormat::Gray)
        );
        // PNG (2) is decoded before storage and never reported.
        assert_eq!(format_from_raw(2), None);
    }
}
