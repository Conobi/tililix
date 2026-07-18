//! Image decoding, decompression, and pixel data management.
//!
//! Provides functions to convert source pixel data (RGBA, RGB) into Cairo's
//! pre-multiplied ARGB32 format suitable for rendering with Cairo surfaces.

use flate2::read::ZlibDecoder;
use std::fmt;
use std::io::Read;

/// Maximum dimension (width or height) allowed for a decoded image.
pub const MAX_DIMENSION: u32 = 10_000;

/// Maximum total bytes allowed for decoded image pixel data (400 MB).
pub const MAX_IMAGE_BYTES: usize = 400 * 1024 * 1024;

/// Errors during image decode.
#[derive(Debug, Clone, PartialEq)]
pub enum ImageError {
    /// Pixel data length does not match the expected size for the given dimensions.
    SizeMismatch { expected: usize, actual: usize },
    /// Image dimensions exceed [`MAX_DIMENSION`].
    DimensionsTooLarge { width: u32, height: u32 },
    /// PNG decoding failed.
    PngDecode(String),
    /// Zlib decompression failed.
    DecompressFailed(String),
    /// Decompressed data exceeds [`MAX_IMAGE_BYTES`], indicating a potential decompression bomb.
    DecompressionBomb { expected: usize, actual: usize },
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageError::SizeMismatch { expected, actual } => {
                write!(
                    f,
                    "pixel data size mismatch: expected {} bytes, got {}",
                    expected, actual
                )
            }
            ImageError::DimensionsTooLarge { width, height } => {
                write!(
                    f,
                    "image dimensions {}x{} exceed maximum {}",
                    width, height, MAX_DIMENSION
                )
            }
            ImageError::PngDecode(msg) => write!(f, "PNG decode error: {}", msg),
            ImageError::DecompressFailed(msg) => write!(f, "decompression failed: {}", msg),
            ImageError::DecompressionBomb { expected, actual } => {
                write!(
                    f,
                    "decompression bomb detected: expected at most {} bytes, got {}",
                    expected, actual
                )
            }
        }
    }
}

impl std::error::Error for ImageError {}

/// Validates that image dimensions are within acceptable bounds.
///
/// Returns `Ok(())` if both `width` and `height` are non-zero and do not
/// exceed [`MAX_DIMENSION`]. Also checks that the total decoded pixel size
/// (width * height * 4) does not exceed [`MAX_IMAGE_BYTES`].
///
/// # Errors
///
/// Returns [`ImageError::DimensionsTooLarge`] if either dimension is zero or
/// exceeds [`MAX_DIMENSION`], or if the total pixel buffer size would exceed
/// the maximum allowed bytes.
pub fn validate_dimensions(width: u32, height: u32) -> Result<(), ImageError> {
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(ImageError::DimensionsTooLarge { width, height });
    }

    let total_bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .unwrap_or(usize::MAX);

    if total_bytes > MAX_IMAGE_BYTES {
        return Err(ImageError::DimensionsTooLarge { width, height });
    }

    Ok(())
}

/// Converts RGBA pixel data to Cairo ARGB32 format (pre-multiplied, little-endian).
///
/// On little-endian systems (x86_64), Cairo ARGB32 is stored as `[B, G, R, A]`
/// per pixel in memory, with each color channel pre-multiplied by alpha:
/// `channel = channel * alpha / 255`.
///
/// # Arguments
///
/// * `data` - Source pixel data in RGBA format (4 bytes per pixel).
/// * `width` - Image width in pixels.
/// * `height` - Image height in pixels.
///
/// # Errors
///
/// Returns [`ImageError::DimensionsTooLarge`] if dimensions are invalid, or
/// [`ImageError::SizeMismatch`] if `data.len()` does not equal `width * height * 4`.
pub fn rgba_to_cairo_argb32(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>, ImageError> {
    validate_dimensions(width, height)?;

    let expected = (width as usize) * (height as usize) * 4;
    if data.len() != expected {
        return Err(ImageError::SizeMismatch {
            expected,
            actual: data.len(),
        });
    }

    let mut output = vec![0u8; expected];

    for (src_pixel, dst_pixel) in data.chunks_exact(4).zip(output.chunks_exact_mut(4)) {
        let r = src_pixel[0] as u16;
        let g = src_pixel[1] as u16;
        let b = src_pixel[2] as u16;
        let a = src_pixel[3] as u16;

        // Pre-multiply each channel by alpha.
        dst_pixel[0] = ((b * a) / 255) as u8; // B
        dst_pixel[1] = ((g * a) / 255) as u8; // G
        dst_pixel[2] = ((r * a) / 255) as u8; // R
        dst_pixel[3] = a as u8; // A
    }

    Ok(output)
}

/// Converts RGB pixel data to Cairo ARGB32 format (fully opaque).
///
/// Each RGB pixel is expanded to ARGB32 with alpha = 255 (fully opaque).
/// Since alpha is 255, no pre-multiplication is needed — the color channels
/// are simply reordered from `[R, G, B]` to `[B, G, R, 255]`.
///
/// # Arguments
///
/// * `data` - Source pixel data in RGB format (3 bytes per pixel).
/// * `width` - Image width in pixels.
/// * `height` - Image height in pixels.
///
/// # Errors
///
/// Returns [`ImageError::DimensionsTooLarge`] if dimensions are invalid, or
/// [`ImageError::SizeMismatch`] if `data.len()` does not equal `width * height * 3`.
pub fn rgb24_to_cairo_argb32(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>, ImageError> {
    validate_dimensions(width, height)?;

    let expected = (width as usize) * (height as usize) * 3;
    if data.len() != expected {
        return Err(ImageError::SizeMismatch {
            expected,
            actual: data.len(),
        });
    }

    let pixel_count = (width as usize) * (height as usize);
    let mut output = vec![0u8; pixel_count * 4];

    for (src_pixel, dst_pixel) in data.chunks_exact(3).zip(output.chunks_exact_mut(4)) {
        let r = src_pixel[0];
        let g = src_pixel[1];
        let b = src_pixel[2];

        // Fully opaque — no pre-multiplication needed, just reorder.
        dst_pixel[0] = b; // B
        dst_pixel[1] = g; // G
        dst_pixel[2] = r; // R
        dst_pixel[3] = 255; // A
    }

    Ok(output)
}

/// Decodes PNG image data and returns the dimensions and Cairo ARGB32 pixel data.
///
/// Uses the `image` crate to decode the PNG, converts the resulting RGBA pixels
/// into Cairo's pre-multiplied ARGB32 format via [`rgba_to_cairo_argb32`].
///
/// # Arguments
///
/// * `data` - Raw PNG file bytes.
///
/// # Errors
///
/// Returns [`ImageError::PngDecode`] if the data is not valid PNG, or
/// [`ImageError::DimensionsTooLarge`] if the decoded image exceeds size limits.
pub fn decode_png(data: &[u8]) -> Result<(u32, u32, Vec<u8>), ImageError> {
    use image::ImageReader;
    use std::io::Cursor;

    let reader = ImageReader::with_format(Cursor::new(data), image::ImageFormat::Png);
    let img = reader
        .decode()
        .map_err(|e| ImageError::PngDecode(e.to_string()))?;

    let rgba_img = img.to_rgba8();
    let width = rgba_img.width();
    let height = rgba_img.height();
    let raw_pixels = rgba_img.into_raw();

    let argb_data = rgba_to_cairo_argb32(&raw_pixels, width, height)?;
    Ok((width, height, argb_data))
}

/// Decompresses zlib-compressed data with bomb protection.
///
/// Reads from the zlib stream incrementally, aborting if the output exceeds
/// the safety limit of `max(expected_size * 2, 1024)` bytes. This prevents
/// decompression bombs from consuming unbounded memory.
///
/// # Arguments
///
/// * `data` - Zlib-compressed bytes.
/// * `expected_size` - The expected decompressed size in bytes (used for bomb detection).
///
/// # Errors
///
/// Returns [`ImageError::DecompressionBomb`] if the decompressed output exceeds
/// the safety limit, or [`ImageError::DecompressFailed`] if decompression fails.
pub fn decompress_zlib(data: &[u8], expected_size: usize) -> Result<Vec<u8>, ImageError> {
    let limit = (expected_size.saturating_mul(2)).max(1024);

    let mut decoder = ZlibDecoder::new(data);
    let mut output = Vec::with_capacity(expected_size.min(limit));

    // Read in chunks to detect bombs early without allocating the full limit up front.
    let mut buf = [0u8; 8192];
    loop {
        let n = decoder
            .read(&mut buf)
            .map_err(|e| ImageError::DecompressFailed(e.to_string()))?;
        if n == 0 {
            break;
        }
        output.extend_from_slice(&buf[..n]);
        if output.len() > limit {
            return Err(ImageError::DecompressionBomb {
                expected: limit,
                actual: output.len(),
            });
        }
    }

    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_to_argb32_opaque() {
        let rgba = vec![255, 0, 0, 255];
        let argb = rgba_to_cairo_argb32(&rgba, 1, 1).unwrap();
        assert_eq!(argb[0], 0); // B
        assert_eq!(argb[1], 0); // G
        assert_eq!(argb[2], 255); // R
        assert_eq!(argb[3], 255); // A
    }

    #[test]
    fn rgba_to_argb32_semitransparent() {
        let rgba = vec![0, 200, 0, 128];
        let argb = rgba_to_cairo_argb32(&rgba, 1, 1).unwrap();
        assert_eq!(argb[0], 0); // B
                                // G: 200 * 128 / 255 ≈ 100
        assert!((argb[1] as i32 - 100).unsigned_abs() <= 1);
        assert_eq!(argb[2], 0); // R
        assert_eq!(argb[3], 128); // A
    }

    #[test]
    fn rgb24_to_argb32() {
        let rgb = vec![0, 0, 255];
        let argb = rgb24_to_cairo_argb32(&rgb, 1, 1).unwrap();
        assert_eq!(argb[0], 255); // B
        assert_eq!(argb[1], 0); // G
        assert_eq!(argb[2], 0); // R
        assert_eq!(argb[3], 255); // A
    }

    #[test]
    fn wrong_data_size_rejected() {
        let rgba = vec![0; 8];
        let result = rgba_to_cairo_argb32(&rgba, 2, 2);
        assert!(result.is_err());
    }

    #[test]
    fn dimensions_too_large() {
        let result = validate_dimensions(10_001, 100);
        assert!(result.is_err());
    }

    #[test]
    fn zero_dimensions_rejected() {
        let result = validate_dimensions(0, 100);
        assert!(result.is_err());
    }

    #[test]
    fn decode_png_1x1_red() {
        let png_data = create_test_png(1, 1, &[255, 0, 0, 255]);
        let (width, height, argb) = decode_png(&png_data).unwrap();
        assert_eq!(width, 1);
        assert_eq!(height, 1);
        assert_eq!(argb[0], 0); // B
        assert_eq!(argb[1], 0); // G
        assert_eq!(argb[2], 255); // R
        assert_eq!(argb[3], 255); // A
    }

    #[test]
    fn decode_png_2x2() {
        let pixels = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let png_data = create_test_png(2, 2, &pixels);
        let (width, height, argb) = decode_png(&png_data).unwrap();
        assert_eq!(width, 2);
        assert_eq!(height, 2);
        assert_eq!(argb.len(), 16); // 2*2*4
    }

    #[test]
    fn decode_png_invalid_data() {
        let result = decode_png(b"not a png");
        assert!(result.is_err());
    }

    #[test]
    fn decompress_zlib_roundtrip() {
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let original = b"hello world hello world";
        let mut encoder = ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        let decompressed = decompress_zlib(&compressed, original.len()).unwrap();
        assert_eq!(decompressed, original);
    }

    #[test]
    fn decompress_zlib_bomb_rejected() {
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        // Decompresses to 2000 bytes, exceeding the limit of max(10*2, 1024) = 1024.
        let original = vec![0u8; 2000];
        let mut encoder = ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&original).unwrap();
        let compressed = encoder.finish().unwrap();

        // Claim expected size is only 10 bytes — decompression produces 2000 > 1024
        let result = decompress_zlib(&compressed, 10);
        assert!(result.is_err());
    }

    /// Helper: create a minimal RGBA PNG for testing.
    fn create_test_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        use image::{ImageBuffer, RgbaImage};
        let img: RgbaImage =
            ImageBuffer::from_raw(width, height, rgba.to_vec()).expect("test image creation");
        let mut buf = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }
}
