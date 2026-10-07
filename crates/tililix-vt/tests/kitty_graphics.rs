//! Integration test for Kitty graphics protocol via libghostty-vt.
//!
//! Verifies the full pipeline: PNG decode callback registration → image
//! transmission via APC sequence → placement query via the C API.

use tililix_vt::{
    enable_kitty_graphics, install_png_decoder, KittyGraphics, PlacementIterator, PlacementLayer,
    Terminal,
};

/// Registers the PNG decoder once per test binary: libghostty-vt keeps it in
/// an unsynchronised global, and tests run on parallel threads.
fn install_decoder_once() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(install_png_decoder);
}

/// Create a minimal 2x2 red PNG image as raw bytes.
fn tiny_red_png() -> Vec<u8> {
    // 2x2 RGBA red pixels encoded as PNG using the `png` crate.
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        // 2x2 pixels, RGBA: red with full alpha
        let data: [u8; 16] = [
            255, 0, 0, 255, // pixel (0,0)
            255, 0, 0, 255, // pixel (1,0)
            255, 0, 0, 255, // pixel (0,1)
            255, 0, 0, 255, // pixel (1,1)
        ];
        writer.write_image_data(&data).unwrap();
    }
    buf
}

/// Build a Kitty graphics APC sequence for transmit+display with inline PNG.
fn kitty_transmit_display_png(png_data: &[u8]) -> Vec<u8> {
    use std::io::Write;

    let b64 = base64_encode(png_data);
    let mut seq = Vec::new();
    // APC = ESC _ , then 'G' for graphics
    write!(seq, "\x1b_G").unwrap();
    // a=T (transmit+display), f=100 (PNG format), t=d (direct/inline)
    write!(seq, "a=T,f=100,t=d;").unwrap();
    // Base64-encoded PNG data
    write!(seq, "{}", b64).unwrap();
    // ST = ESC backslash
    write!(seq, "\x1b\\").unwrap();
    seq
}

/// Simple base64 encoder (no padding needed for the protocol, but we include it).
fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut result = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;

        result.push(ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        result.push(ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            result.push(ALPHABET[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(ALPHABET[(triple & 0x3F) as usize] as char);
        } else {
            result.push('=');
        }
    }
    result
}

#[test]
fn kitty_graphics_transmit_and_query_placements() {
    // 1. Register the PNG decoder (process-global).
    install_decoder_once();

    // 2. Create a terminal with Kitty graphics enabled.
    let mut terminal = Terminal::new(24, 80, 10_000).expect("terminal creation");
    enable_kitty_graphics(&terminal, 64 * 1024 * 1024).expect("kitty graphics enabled");

    // Resize with pixel dimensions so placement geometry works.
    terminal.set_cell_size(8, 16);
    unsafe {
        tililix_vt::ffi::ghostty_terminal_resize(terminal.raw_handle(), 80, 24, 8, 16);
    }

    // 3. Feed a Kitty graphics transmit+display command.
    let png = tiny_red_png();
    let apc_seq = kitty_transmit_display_png(&png);
    terminal.feed(&apc_seq);

    // 4. Drain any write-PTY responses (graphics protocol may send OK response).
    let mut responses = tililix_vt::callbacks::Replies::default();
    terminal.drain_write_pty_into(&mut responses);
    for (i, resp) in responses.iter().enumerate() {
        let text = String::from_utf8_lossy(resp);
        eprintln!("Response {i}: {:?}", text);
    }

    // 5. Query Kitty graphics storage from the terminal.
    let gfx = KittyGraphics::from_terminal(&terminal);
    assert!(
        gfx.is_some(),
        "KittyGraphics should be available after transmitting an image"
    );
    let gfx = gfx.unwrap();

    // 6. Create an iterator and query placements.
    let iter = PlacementIterator::new().expect("placement iterator creation");
    let mut found_placements = 0;
    gfx.for_each_placement(&iter, PlacementLayer::All, |info, image| {
        found_placements += 1;
        eprintln!(
            "Placement: viewport=({}, {}), grid={}x{}, image={}x{}",
            info.viewport_col,
            info.viewport_row,
            info.grid_cols,
            info.grid_rows,
            image.width,
            image.height
        );
        // Verify image dimensions match our 2x2 PNG.
        assert_eq!(image.width, 2);
        assert_eq!(image.height, 2);
        // Verify pixel data is RGBA red.
        assert!(image.pixels.len() >= 16);
        assert_eq!(image.pixels[0], 255); // R
        assert_eq!(image.pixels[1], 0); // G
        assert_eq!(image.pixels[2], 0); // B
        assert_eq!(image.pixels[3], 255); // A
    });

    assert!(
        found_placements > 0,
        "expected at least one visible placement after transmit+display"
    );
    eprintln!(
        "Found {} placement(s) — Kitty graphics pipeline works!",
        found_placements
    );
}

/// One PNG colour type / depth and the RGBA8 it must decode to.
struct PngCase {
    name: &'static str,
    color: png::ColorType,
    depth: png::BitDepth,
    trns: Option<&'static [u8]>,
    samples: &'static [u8],
    rgba: [u8; 8],
}

/// Encodes a 2x1 PNG from raw samples, with an optional tRNS chunk.
fn png_2x1(case: &PngCase) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, 2, 1);
        encoder.set_color(case.color);
        encoder.set_depth(case.depth);
        if let Some(trns) = case.trns {
            encoder.set_trns(trns.to_vec());
        }
        let mut writer = encoder.write_header().expect("PNG header");
        writer.write_image_data(case.samples).expect("PNG data");
    }
    buf
}

/// Sends `png` through the Kitty pipeline and returns the RGBA pixels
/// libghostty-vt stored, or `None` when the decoder rejected it.
fn decode_through_kitty(png: &[u8]) -> Option<Vec<u8>> {
    install_decoder_once();
    let mut terminal = Terminal::new(24, 80, 1_000).expect("terminal creation");
    enable_kitty_graphics(&terminal, 64 * 1024 * 1024).expect("kitty graphics enabled");
    terminal.set_cell_size(8, 16);
    terminal.feed(&kitty_transmit_display_png(png));
    let gfx = KittyGraphics::from_terminal(&terminal)?;
    let iter = PlacementIterator::new().expect("placement iterator creation");
    let mut pixels = None;
    gfx.for_each_placement(&iter, PlacementLayer::All, |_, image| {
        pixels = Some(image.pixels.to_vec());
    });
    pixels
}

/// Every PNG colour type decodes to RGBA8: grey at any depth, with or
/// without alpha or tRNS, is widened to RGB; RGB gets opaque alpha.
#[test]
fn kitty_png_colour_types_decode_to_rgba8() {
    use png::{BitDepth, ColorType};
    let cases = [
        PngCase {
            name: "grey 1-bit",
            color: ColorType::Grayscale,
            depth: BitDepth::One,
            trns: None,
            samples: &[0b1000_0000],
            rgba: [255, 255, 255, 255, 0, 0, 0, 255],
        },
        PngCase {
            name: "grey 8-bit",
            color: ColorType::Grayscale,
            depth: BitDepth::Eight,
            trns: None,
            samples: &[0x40, 0xC0],
            rgba: [0x40, 0x40, 0x40, 255, 0xC0, 0xC0, 0xC0, 255],
        },
        PngCase {
            name: "grey 16-bit",
            color: ColorType::Grayscale,
            depth: BitDepth::Sixteen,
            trns: None,
            samples: &[0x40, 0x11, 0xC0, 0x22],
            rgba: [0x40, 0x40, 0x40, 255, 0xC0, 0xC0, 0xC0, 255],
        },
        PngCase {
            name: "grey with tRNS",
            color: ColorType::Grayscale,
            depth: BitDepth::Eight,
            trns: Some(&[0x00, 0x40]),
            samples: &[0x40, 0xC0],
            rgba: [0x40, 0x40, 0x40, 0, 0xC0, 0xC0, 0xC0, 255],
        },
        PngCase {
            name: "grey+alpha",
            color: ColorType::GrayscaleAlpha,
            depth: BitDepth::Eight,
            trns: None,
            samples: &[0x40, 0x80, 0xC0, 0xFF],
            rgba: [0x40, 0x40, 0x40, 0x80, 0xC0, 0xC0, 0xC0, 0xFF],
        },
        PngCase {
            name: "RGB",
            color: ColorType::Rgb,
            depth: BitDepth::Eight,
            trns: None,
            samples: &[1, 2, 3, 4, 5, 6],
            rgba: [1, 2, 3, 255, 4, 5, 6, 255],
        },
        PngCase {
            name: "RGBA",
            color: ColorType::Rgba,
            depth: BitDepth::Eight,
            trns: None,
            samples: &[1, 2, 3, 4, 5, 6, 7, 8],
            rgba: [1, 2, 3, 4, 5, 6, 7, 8],
        },
    ];
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let got = decode_through_kitty(&png_2x1(case));
            (got.as_deref() != Some(&case.rgba[..]))
                .then(|| format!("{}: got {got:?}, want {:?}", case.name, case.rgba))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A PNG whose IHDR declares `width` x `height` RGBA8 but carries only a
/// stub IDAT, so a huge declared size costs a few dozen bytes.
fn png_header_only(width: u32, height: u32) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("PNG header");
        writer
            .write_chunk(png::chunk::IDAT, &[0x78, 0x9C, 0x03, 0x00])
            .expect("stub IDAT");
    }
    buf
}

/// A hostile header declaring 40000x40000 (6.4 GB of RGBA) is refused
/// before anything that size is allocated, instead of aborting the process.
#[test]
fn kitty_png_with_huge_declared_size_is_rejected() {
    assert_eq!(decode_through_kitty(&png_header_only(40_000, 40_000)), None);
}

/// One pixel past libghostty-vt's 10000-pixel side limit is refused.
#[test]
fn kitty_png_wider_than_limit_is_rejected() {
    assert_eq!(decode_through_kitty(&png_header_only(10_001, 1)), None);
}
