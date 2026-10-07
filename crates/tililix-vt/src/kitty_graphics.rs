//! Safe wrappers for the libghostty-vt Kitty graphics protocol API.
//!
//! Provides placement iteration, image pixel data access, and rendering
//! geometry queries — all backed by libghostty-vt's native Kitty graphics
//! storage rather than a custom parser/decoder.

use std::borrow::Cow;
use std::os::raw::c_void;
use std::sync::Arc;

use crate::ffi;
use crate::snapshot::{ImagePixels, KittyFrame, KittyPlacement};
use crate::terminal::Terminal;
use crate::VtError;

/// Z-layer classification for placement rendering order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementLayer {
    /// All placements, no filtering.
    All,
    /// z < INT32_MIN/2 — below cell backgrounds.
    BelowBackground,
    /// INT32_MIN/2 <= z < 0 — above background, below text.
    BelowText,
    /// z >= 0 — above text.
    AboveText,
}

impl PlacementLayer {
    fn to_ffi(self) -> i32 {
        match self {
            Self::All => ffi::GHOSTTY_KITTY_PLACEMENT_LAYER_ALL,
            Self::BelowBackground => ffi::GHOSTTY_KITTY_PLACEMENT_LAYER_BELOW_BG,
            Self::BelowText => ffi::GHOSTTY_KITTY_PLACEMENT_LAYER_BELOW_TEXT,
            Self::AboveText => ffi::GHOSTTY_KITTY_PLACEMENT_LAYER_ABOVE_TEXT,
        }
    }

    /// The layer a placement with z-index `z` draws in (never `All`).
    pub(crate) fn of_z(z: i32) -> Self {
        if z < i32::MIN / 2 {
            Self::BelowBackground
        } else if z < 0 {
            Self::BelowText
        } else {
            Self::AboveText
        }
    }
}

/// Rendering geometry for a single placement.
#[derive(Debug, Clone, Copy)]
pub struct PlacementRenderInfo {
    /// Kitty graphics image ID for cache keying.
    pub image_id: u32,
    /// Viewport-relative column (may be negative for partially visible).
    pub viewport_col: i32,
    /// Viewport-relative row (may be negative for partially visible).
    pub viewport_row: i32,
    /// Whether the placement is at least partially visible.
    pub visible: bool,
    /// Rendered width in pixels.
    pub pixel_width: u32,
    /// Rendered height in pixels.
    pub pixel_height: u32,
    /// Number of grid columns occupied.
    pub grid_cols: u32,
    /// Number of grid rows occupied.
    pub grid_rows: u32,
    /// Source rectangle in the image (pixels).
    pub source_x: u32,
    /// Source rectangle y origin.
    pub source_y: u32,
    /// Source rectangle width.
    pub source_width: u32,
    /// Source rectangle height.
    pub source_height: u32,
    /// Sub-cell pixel offset from left edge.
    pub x_offset: u32,
    /// Sub-cell pixel offset from top edge.
    pub y_offset: u32,
}

/// Pixel data for a Kitty graphics image.
#[derive(Debug)]
pub struct ImageData<'a> {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Raw RGBA pixel data (4 bytes per pixel).
    pub pixels: &'a [u8],
}

/// One placement's pixels exactly as libghostty-vt stores them.
struct RawImage<'a> {
    width: u32,
    height: u32,
    rgb: bool,
    data: &'a [u8],
}

impl RawImage<'_> {
    /// RGBA8 pixels; RGB data is converted (alpha 255) into a new buffer.
    fn to_rgba(&self) -> Cow<'_, [u8]> {
        if self.rgb {
            Cow::Owned(rgb_to_rgba(self.data))
        } else {
            Cow::Borrowed(self.data)
        }
    }
}

/// A visible placement with what the snapshot needs beyond its geometry.
struct Visited<'a> {
    info: PlacementRenderInfo,
    z: i32,
    generation: u64,
    image: RawImage<'a>,
}

/// Owned placement iterator for Kitty graphics.
///
/// Created once and reused across frames. Must be populated from a
/// `KittyGraphics` handle each frame before iterating.
pub struct PlacementIterator {
    handle: ffi::GhosttyKittyGraphicsPlacementIterator,
}

impl PlacementIterator {
    /// Create a new placement iterator.
    pub fn new() -> Result<Self, VtError> {
        let mut handle: ffi::GhosttyKittyGraphicsPlacementIterator = std::ptr::null_mut();
        let rc = unsafe {
            ffi::ghostty_kitty_graphics_placement_iterator_new(std::ptr::null(), &mut handle)
        };
        if rc != ffi::GHOSTTY_SUCCESS {
            return Err(VtError::InitFailed(
                "ghostty_kitty_graphics_placement_iterator_new",
                rc,
            ));
        }
        Ok(Self { handle })
    }

    /// Get the raw handle for use in FFI calls.
    pub fn raw_handle(&self) -> ffi::GhosttyKittyGraphicsPlacementIterator {
        self.handle
    }
}

impl Drop for PlacementIterator {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                ffi::ghostty_kitty_graphics_placement_iterator_free(self.handle);
            }
        }
    }
}

/// Kitty graphics storage of a terminal, borrowed for one frame.
///
/// Create it inside the render scope and drop it before the frame ends;
/// never store it. The shared borrow of the [`Terminal`] is what keeps the
/// storage handle valid: every call that could free or move the storage
/// (`feed`, `resize`, `reset`) takes `&mut Terminal`, so none can run while
/// this value exists.
pub struct KittyGraphics<'t> {
    handle: ffi::GhosttyKittyGraphics,
    terminal: &'t Terminal,
}

impl<'t> KittyGraphics<'t> {
    /// Borrow the Kitty graphics storage of `terminal`.
    ///
    /// Returns `None` if Kitty graphics is not enabled or has no images.
    pub fn from_terminal(terminal: &'t Terminal) -> Option<Self> {
        let handle = ffi::terminal_kitty_graphics(terminal.raw_handle())?;
        Some(Self { handle, terminal })
    }

    /// Walks the visible placements of `layer` whose image has RGB or RGBA pixels.
    fn visit(
        &self,
        iterator: &PlacementIterator,
        layer: PlacementLayer,
        mut callback: impl FnMut(Visited<'_>),
    ) {
        let layer_val = layer.to_ffi();

        unsafe {
            ffi::ghostty_kitty_graphics_placement_iterator_set(
                iterator.handle,
                ffi::GHOSTTY_KITTY_GRAPHICS_PLACEMENT_ITERATOR_OPTION_LAYER,
                &layer_val as *const i32 as *const c_void,
            );
        }

        // Populate the iterator from storage.
        let mut iter_handle = iterator.handle;
        let rc = unsafe {
            ffi::ghostty_kitty_graphics_get(
                self.handle,
                ffi::GHOSTTY_KITTY_GRAPHICS_DATA_PLACEMENT_ITERATOR,
                &mut iter_handle as *mut ffi::GhosttyKittyGraphicsPlacementIterator as *mut c_void,
            )
        };
        if rc != ffi::GHOSTTY_SUCCESS {
            return;
        }

        while unsafe { ffi::ghostty_kitty_graphics_placement_next(iterator.handle) } {
            // Get image ID for this placement.
            let mut image_id: u32 = 0;
            unsafe {
                ffi::ghostty_kitty_graphics_placement_get(
                    iterator.handle,
                    ffi::GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_IMAGE_ID,
                    &mut image_id as *mut u32 as *mut c_void,
                );
            }

            let image = unsafe { ffi::ghostty_kitty_graphics_image(self.handle, image_id) };
            if image.is_null() {
                continue;
            }

            let Some(info) = ffi::kitty_placement_render_info(
                iterator.handle,
                image,
                self.terminal.raw_handle(),
            ) else {
                continue;
            };
            if !info.viewport_visible {
                continue;
            }

            // Get sub-cell offsets.
            let mut x_offset: u32 = 0;
            let mut y_offset: u32 = 0;
            unsafe {
                ffi::ghostty_kitty_graphics_placement_get(
                    iterator.handle,
                    ffi::GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_X_OFFSET,
                    &mut x_offset as *mut u32 as *mut c_void,
                );
                ffi::ghostty_kitty_graphics_placement_get(
                    iterator.handle,
                    ffi::GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_Y_OFFSET,
                    &mut y_offset as *mut u32 as *mut c_void,
                );
            }

            // Get image dimensions and pixel data.
            let mut img_w: u32 = 0;
            let mut img_h: u32 = 0;
            let mut fmt: i32 = ffi::GHOSTTY_KITTY_IMAGE_FORMAT_RGBA;
            let mut data_ptr: *const u8 = std::ptr::null();
            let mut data_len: usize = 0;

            unsafe {
                ffi::ghostty_kitty_graphics_image_get(
                    image,
                    ffi::GHOSTTY_KITTY_IMAGE_DATA_WIDTH,
                    &mut img_w as *mut u32 as *mut c_void,
                );
                ffi::ghostty_kitty_graphics_image_get(
                    image,
                    ffi::GHOSTTY_KITTY_IMAGE_DATA_HEIGHT,
                    &mut img_h as *mut u32 as *mut c_void,
                );
                ffi::ghostty_kitty_graphics_image_get(
                    image,
                    ffi::GHOSTTY_KITTY_IMAGE_DATA_FORMAT,
                    &mut fmt as *mut i32 as *mut c_void,
                );
                ffi::ghostty_kitty_graphics_image_get(
                    image,
                    ffi::GHOSTTY_KITTY_IMAGE_DATA_DATA_PTR,
                    &mut data_ptr as *mut *const u8 as *mut c_void,
                );
                ffi::ghostty_kitty_graphics_image_get(
                    image,
                    ffi::GHOSTTY_KITTY_IMAGE_DATA_DATA_LEN,
                    &mut data_len as *mut usize as *mut c_void,
                );
            }

            if img_w == 0 || img_h == 0 || data_ptr.is_null() {
                continue;
            }

            let (rgb, bytes_per_pixel) = match fmt {
                ffi::GHOSTTY_KITTY_IMAGE_FORMAT_RGBA => (false, 4),
                ffi::GHOSTTY_KITTY_IMAGE_FORMAT_RGB => (true, 3),
                _ => continue,
            };
            let expected_len = (img_w as usize) * (img_h as usize) * bytes_per_pixel;
            if data_len < expected_len {
                continue;
            }
            // SAFETY: `data_ptr` is non-null and the library reported at
            // least `expected_len` bytes; the slice lives only for this
            // iteration, during which the terminal is not mutated.
            let data = unsafe { std::slice::from_raw_parts(data_ptr, expected_len) };
            callback(Visited {
                info: PlacementRenderInfo {
                    image_id,
                    viewport_col: info.viewport_col,
                    viewport_row: info.viewport_row,
                    visible: info.viewport_visible,
                    pixel_width: info.pixel_width,
                    pixel_height: info.pixel_height,
                    grid_cols: info.grid_cols,
                    grid_rows: info.grid_rows,
                    source_x: info.source_x,
                    source_y: info.source_y,
                    source_width: info.source_width,
                    source_height: info.source_height,
                    x_offset,
                    y_offset,
                },
                z: ffi::kitty_placement_z(iterator.handle),
                generation: ffi::kitty_image_generation(image),
                image: RawImage {
                    width: img_w,
                    height: img_h,
                    rgb,
                    data,
                },
            });
        }
    }

    /// Iterate visible placements for a given z-layer.
    ///
    /// Calls `callback` for each visible placement with its render info
    /// and image pixel data.
    pub fn for_each_placement(
        &self,
        iterator: &PlacementIterator,
        layer: PlacementLayer,
        mut callback: impl FnMut(&PlacementRenderInfo, &ImageData),
    ) {
        self.visit(iterator, layer, |placement| {
            let pixels = placement.image.to_rgba();
            callback(
                &placement.info,
                &ImageData {
                    width: placement.image.width,
                    height: placement.image.height,
                    pixels: &pixels[..],
                },
            );
        });
    }

    /// Replaces `frame` with this frame's visible placements. An image's pixels
    /// are copied only when its generation differs from the one already in
    /// `frame`; otherwise its `Arc` is reused. Images no visible placement
    /// shows are dropped.
    pub(crate) fn collect_frame(&self, iterator: &PlacementIterator, frame: &mut KittyFrame) {
        let previous = std::mem::take(&mut frame.images);
        frame.placements.clear();
        self.visit(iterator, PlacementLayer::All, |placement| {
            let id = placement.info.image_id;
            frame.placements.push(KittyPlacement {
                layer: PlacementLayer::of_z(placement.z),
                info: placement.info,
            });
            if frame.images.contains_key(&id) {
                return;
            }
            let pixels = match previous.get(&id) {
                Some(kept) if kept.fingerprint == placement.generation => Arc::clone(kept),
                _ => Arc::new(ImagePixels {
                    id,
                    fingerprint: placement.generation,
                    width: placement.image.width,
                    height: placement.image.height,
                    rgba: placement.image.to_rgba().into_owned().into_boxed_slice(),
                }),
            };
            frame.images.insert(id, pixels);
        });
    }
}

/// Convert RGB pixel data (3 bytes/pixel) to RGBA (4 bytes/pixel, alpha=255).
fn rgb_to_rgba(rgb: &[u8]) -> Vec<u8> {
    let pixel_count = rgb.len() / 3;
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    for chunk in rgb.as_chunks::<3>().0 {
        rgba.push(chunk[0]);
        rgba.push(chunk[1]);
        rgba.push(chunk[2]);
        rgba.push(255);
    }
    rgba
}

/// Register the PNG decoder callback with libghostty-vt.
///
/// Must be called once before any terminal with Kitty graphics is created.
/// The callback uses the provided allocator to allocate the output pixel buffer.
///
/// # Safety
///
/// The callback function pointer must remain valid for the process lifetime.
pub fn register_png_decoder(decode_fn: ffi::GhosttySysDecodePngFn) {
    unsafe {
        ffi::ghostty_sys_set(ffi::GHOSTTY_SYS_OPT_DECODE_PNG, decode_fn as *const c_void);
    }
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
fn decode_png_into(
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

/// PNG decoder callback for libghostty-vt.
///
/// # Safety
///
/// Called by libghostty-vt from the terminal's feed path. All pointer
/// arguments are guaranteed valid by the caller.
unsafe extern "C" fn decode_png_callback(
    _userdata: *mut c_void,
    allocator: *const ffi::GhosttyAllocator,
    data: *const u8,
    data_len: usize,
    out: *mut ffi::GhosttySysImage,
) -> bool {
    if data.is_null() || data_len == 0 || out.is_null() {
        return false;
    }
    let png_bytes = unsafe { std::slice::from_raw_parts(data, data_len) };
    decode_png_into(allocator, png_bytes, unsafe { &mut *out })
}

/// Install the built-in PNG decoder with libghostty-vt.
///
/// Must be called once before creating any terminal with Kitty graphics.
/// This is process-global — call it at application startup.
pub fn install_png_decoder() {
    register_png_decoder(decode_png_callback);
}

/// Enable Kitty graphics on a terminal: set a storage limit and allow the
/// file, shared-memory and temporary-file mediums, the latter restricted
/// to the process temp directory (`$TMPDIR`, else `/tmp`) like Ghostty.
pub fn enable_kitty_graphics(terminal: &Terminal, storage_limit_bytes: u64) -> Result<(), VtError> {
    use std::os::unix::ffi::OsStrExt;
    let temp_dir = std::env::temp_dir();
    ffi::terminal_enable_kitty_graphics(
        terminal.raw_handle(),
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
    /// (at most 40 KB here) is leaked rather than freed through `unsafe`.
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

    /// Kitty protocol z thresholds: below backgrounds under i32::MIN / 2,
    /// below text under 0, above text otherwise.
    #[test]
    fn layer_follows_z() {
        assert_eq!(
            PlacementLayer::of_z(i32::MIN),
            PlacementLayer::BelowBackground
        );
        assert_eq!(
            PlacementLayer::of_z(i32::MIN / 2 - 1),
            PlacementLayer::BelowBackground
        );
        assert_eq!(
            PlacementLayer::of_z(i32::MIN / 2),
            PlacementLayer::BelowText
        );
        assert_eq!(PlacementLayer::of_z(-1), PlacementLayer::BelowText);
        assert_eq!(PlacementLayer::of_z(0), PlacementLayer::AboveText);
    }
}
