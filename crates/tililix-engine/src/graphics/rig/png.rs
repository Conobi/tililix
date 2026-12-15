//! Hand-built PNG files: chunks with real CRCs, every colour type and depth, Adam7, and the
//! malformed shapes a decoder must refuse. `png`'s encoder writes only the plain rows.

use std::io::Write;

use miniz_oxide::deflate::compress_to_vec_zlib;

/// The 8-byte PNG signature.
pub const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// CRC-32 of the PNG spec (bitwise: test code, speed is irrelevant).
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// One chunk: length, type, data, CRC.
pub fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
    out
}

/// The header fields and the optional palette and transparency chunks of a file.
#[derive(Clone, Debug)]
pub struct Spec {
    pub width: u32,
    pub height: u32,
    pub depth: u8,
    /// 0 gray, 2 RGB, 3 palette, 4 gray + alpha, 6 RGBA.
    pub color: u8,
    pub interlaced: bool,
    pub palette: Vec<u8>,
    pub trns: Vec<u8>,
}

impl Spec {
    pub fn new(width: u32, height: u32, depth: u8, color: u8) -> Spec {
        Spec {
            width,
            height,
            depth,
            color,
            interlaced: false,
            palette: Vec::new(),
            trns: Vec::new(),
        }
    }

    /// Bits per pixel of this colour type and depth.
    pub fn bits_per_pixel(&self) -> usize {
        let channels = match self.color {
            0 | 3 => 1,
            4 => 2,
            2 => 3,
            _ => 4,
        };
        channels * usize::from(self.depth)
    }
}

/// A whole file whose IDAT is `compress(stream)`; `stream` already holds the filter bytes.
pub fn file_from_stream(spec: &Spec, stream: &[u8], extra: &[Vec<u8>]) -> Vec<u8> {
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&spec.width.to_be_bytes());
    ihdr.extend_from_slice(&spec.height.to_be_bytes());
    ihdr.extend_from_slice(&[spec.depth, spec.color, 0, 0, u8::from(spec.interlaced)]);
    let mut out = SIGNATURE.to_vec();
    out.extend(chunk(b"IHDR", &ihdr));
    if !spec.palette.is_empty() {
        out.extend(chunk(b"PLTE", &spec.palette));
    }
    if !spec.trns.is_empty() {
        out.extend(chunk(b"tRNS", &spec.trns));
    }
    for c in extra {
        out.extend_from_slice(c);
    }
    out.extend(chunk(b"IDAT", &compress_to_vec_zlib(stream, 6)));
    out.extend(chunk(b"IEND", &[]));
    out
}

/// A non-interlaced file from packed scanlines (no filter byte; `rows` is `height` rows of
/// `ceil(width * bits / 8)` bytes).
pub fn file(spec: &Spec, rows: &[u8], extra: &[Vec<u8>]) -> Vec<u8> {
    let row_len = (spec.width as usize * spec.bits_per_pixel()).div_ceil(8);
    let mut stream = Vec::with_capacity(rows.len() + spec.height as usize);
    for row in rows.chunks(row_len.max(1)) {
        stream.push(0);
        stream.extend_from_slice(row);
    }
    file_from_stream(spec, &stream, extra)
}

/// Packs `values` (one per pixel, each below `2^depth`) MSB first into bytes, padding the row.
pub fn pack(values: &[u8], depth: u8) -> Vec<u8> {
    let per_byte = 8 / usize::from(depth);
    values
        .chunks(per_byte)
        .map(|group| {
            let mut byte = 0_u8;
            for (i, v) in group.iter().enumerate() {
                byte |= v << (8 - usize::from(depth) * (i + 1));
            }
            byte
        })
        .collect()
}

/// The Adam7 scanline stream (with filter bytes) of a whole image of `bytes_per_pixel` bytes per
/// pixel, `pixels` row-major.
pub fn adam7_stream(width: u32, height: u32, bytes_per_pixel: usize, pixels: &[u8]) -> Vec<u8> {
    const PASSES: [(u32, u32, u32, u32); 7] = [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ];
    let mut stream = Vec::new();
    for (x0, y0, dx, dy) in PASSES {
        for y in (y0..height).step_by(dy as usize) {
            if x0 >= width {
                continue;
            }
            stream.push(0);
            for x in (x0..width).step_by(dx as usize) {
                let at = (y as usize * width as usize + x as usize) * bytes_per_pixel;
                stream.extend_from_slice(&pixels[at..at + bytes_per_pixel]);
            }
        }
    }
    stream
}

/// A deterministic RGB gradient, `width * height * 3` bytes.
pub fn gradient_rgb(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..height {
        for x in 0..width {
            out.extend_from_slice(&[
                (x * 40 + 3) as u8,
                (y * 50 + 5) as u8,
                (x * 7 + y * 11) as u8,
            ]);
        }
    }
    out
}

/// A big solid-colour RGBA file written row by row, so the test itself holds almost nothing.
pub fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        let mut stream = writer.stream_writer().expect("stream");
        let row: Vec<u8> = rgba
            .iter()
            .copied()
            .cycle()
            .take(width as usize * 4)
            .collect();
        for _ in 0..height {
            stream.write_all(&row).expect("row");
        }
        stream.finish().expect("finish");
    }
    out
}
