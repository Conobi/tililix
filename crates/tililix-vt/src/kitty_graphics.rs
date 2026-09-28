//! Safe wrappers for the libghostty-vt Kitty graphics protocol API.
//!
//! Provides placement iteration, image pixel data access, and rendering
//! geometry queries — all backed by libghostty-vt's native Kitty graphics
//! storage rather than a custom parser/decoder.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::os::raw::c_void;

use crate::ffi;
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

/// Borrowed handle to the Kitty graphics storage of a terminal.
///
/// Valid only until the next mutating terminal call.
pub struct KittyGraphics {
    handle: ffi::GhosttyKittyGraphics,
    terminal: ffi::GhosttyTerminal,
}

impl KittyGraphics {
    /// Obtain the Kitty graphics storage from a terminal.
    ///
    /// Returns `None` if Kitty graphics is not enabled or has no images.
    pub fn from_terminal(terminal: ffi::GhosttyTerminal) -> Option<Self> {
        let mut handle: ffi::GhosttyKittyGraphics = std::ptr::null_mut();
        let rc = unsafe {
            ffi::ghostty_terminal_get(
                terminal,
                ffi::GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS,
                &mut handle as *mut ffi::GhosttyKittyGraphics as *mut c_void,
            )
        };
        if rc != ffi::GHOSTTY_SUCCESS || handle.is_null() {
            return None;
        }
        Some(Self { handle, terminal })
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

            // Get render info in one call.
            let mut info = ffi::GhosttyKittyGraphicsPlacementRenderInfo::init_sized();
            let rc = unsafe {
                ffi::ghostty_kitty_graphics_placement_render_info(
                    iterator.handle,
                    image,
                    self.terminal,
                    &mut info,
                )
            };
            if rc != ffi::GHOSTTY_SUCCESS || !info.viewport_visible {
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

            // Validate data length based on format.
            let pixel_count = (img_w as usize) * (img_h as usize);
            let (rgba_pixels, _rgba_buf);
            match fmt {
                ffi::GHOSTTY_KITTY_IMAGE_FORMAT_RGBA => {
                    let expected_len = pixel_count * 4;
                    if data_len < expected_len {
                        continue;
                    }
                    let raw = unsafe { std::slice::from_raw_parts(data_ptr, expected_len) };
                    _rgba_buf = Vec::new();
                    rgba_pixels = raw;
                }
                ffi::GHOSTTY_KITTY_IMAGE_FORMAT_RGB => {
                    let expected_len = pixel_count * 3;
                    if data_len < expected_len {
                        continue;
                    }
                    let raw = unsafe { std::slice::from_raw_parts(data_ptr, expected_len) };
                    // Convert RGB → RGBA (alpha = 255).
                    _rgba_buf = rgb_to_rgba(raw);
                    rgba_pixels = &_rgba_buf;
                }
                _ => {
                    continue;
                }
            }

            let render_info = PlacementRenderInfo {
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
            };

            let image_data = ImageData {
                width: img_w,
                height: img_h,
                pixels: rgba_pixels,
            };

            callback(&render_info, &image_data);
        }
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

/// Decode PNG bytes into RGBA pixels, writing into a ghostty-allocated buffer.
///
/// Returns `true` on success, `false` on any error. On failure, any
/// allocated buffer is freed before returning.
fn decode_png_into(
    allocator: *const ffi::GhosttyAllocator,
    png_bytes: &[u8],
    out: &mut ffi::GhosttySysImage,
) -> bool {
    let mut decoder = png::Decoder::new(png_bytes);
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    let Ok(mut reader) = decoder.read_info() else {
        return false;
    };

    let info = reader.info();
    let width = info.width;
    let height = info.height;

    let Some(output_size) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return false;
    };

    let pixels = unsafe { ffi::ghostty_alloc(allocator, output_size) };
    if pixels.is_null() {
        return false;
    }

    let output_buf = unsafe { std::slice::from_raw_parts_mut(pixels, output_size) };

    let mut frame_buf = vec![0u8; reader.output_buffer_size()];
    let Ok(frame_info) = reader.next_frame(&mut frame_buf) else {
        unsafe { ffi::ghostty_free(allocator, pixels, output_size) };
        return false;
    };
    let frame_data = &frame_buf[..frame_info.buffer_size()];

    let out_color = reader.output_color_type();
    match out_color {
        (png::ColorType::Rgba, png::BitDepth::Eight) => {
            let copy_len = frame_data.len().min(output_size);
            output_buf[..copy_len].copy_from_slice(&frame_data[..copy_len]);
        }
        (png::ColorType::Rgb, png::BitDepth::Eight) => {
            let pixel_count = (width as usize) * (height as usize);
            for i in 0..pixel_count {
                let src = i * 3;
                let dst = i * 4;
                if src + 2 >= frame_data.len() || dst + 3 >= output_size {
                    break;
                }
                output_buf[dst] = frame_data[src];
                output_buf[dst + 1] = frame_data[src + 1];
                output_buf[dst + 2] = frame_data[src + 2];
                output_buf[dst + 3] = 255;
            }
        }
        _ => {
            unsafe { ffi::ghostty_free(allocator, pixels, output_size) };
            return false;
        }
    }

    out.width = width;
    out.height = height;
    out.data = pixels;
    out.data_len = output_size;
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

/// Enable Kitty graphics on a terminal by setting a storage limit and
/// allowing file/temp-file/shared-memory transmission mediums.
pub fn enable_kitty_graphics(terminal: ffi::GhosttyTerminal, storage_limit_bytes: u64) {
    unsafe {
        ffi::ghostty_terminal_set(
            terminal,
            ffi::GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT,
            &storage_limit_bytes as *const u64 as *const c_void,
        );

        let enabled: bool = true;
        ffi::ghostty_terminal_set(
            terminal,
            ffi::GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_FILE,
            &enabled as *const bool as *const c_void,
        );
        ffi::ghostty_terminal_set(
            terminal,
            ffi::GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_TEMP_FILE,
            &enabled as *const bool as *const c_void,
        );
        ffi::ghostty_terminal_set(
            terminal,
            ffi::GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_SHARED_MEM,
            &enabled as *const bool as *const c_void,
        );
    }
}
