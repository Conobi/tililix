//! Rasteriser on the bundled fonts: bitmap geometry, caps, colour handling and PNG goldens.

mod font_common;
mod golden_common;

use pango::prelude::*;
use tililix_render::font::fonts::FaceSet;
use tililix_render::font::raster::rasterize;
use tililix_render::types::{
    AtlasFormat, CellMetrics, FontId, FontRenderOptions, FontSpec, FontStyle, GlyphBitmap,
    GlyphFlags, GlyphKey, HintStyle,
};

/// A bundled face at 11 pt, 96 dpi, scale 1, with the cell metrics of `cell_family`.
struct Face {
    ctx: pango::Context,
    desc: pango::FontDescription,
    font: pango::Font,
    metrics: CellMetrics,
}

fn spec(family: &str) -> FontSpec {
    FontSpec::new(
        family,
        11.0,
        96.0,
        1.0,
        FontRenderOptions {
            hint_style: HintStyle::Slight,
        },
    )
}

fn face(family: &str, cell_family: &str) -> Face {
    font_common::init();
    let ctx = font_common::context(1.0);
    let desc = FaceSet::new(&spec(family))
        .description(FontStyle::Regular)
        .clone();
    let font = ctx.load_font(&desc).expect("bundled font loads");
    let metrics = CellMetrics::measure(&ctx, &spec(cell_family)).expect("bundled font measures");
    Face {
        ctx,
        desc,
        font,
        metrics,
    }
}

/// Glyph ids Pango gives `text` in `face` with default features (calt and liga on).
fn glyph_ids(face: &Face, text: &str) -> Vec<u32> {
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrFontDesc::new(&face.desc));
    let len = i32::try_from(text.len()).expect("short text");
    let mut ids = Vec::new();
    for item in pango::itemize(&face.ctx, text, 0, len, &attrs, None) {
        let start = usize::try_from(item.offset()).expect("offset");
        let end = start + usize::try_from(item.length()).expect("length");
        let mut glyphs = pango::GlyphString::new();
        pango::shape(&text[start..end], item.analysis(), &mut glyphs);
        ids.extend(glyphs.glyph_info().iter().map(|g| g.glyph()));
    }
    ids
}

fn only(ids: Vec<u32>) -> u32 {
    assert_eq!(ids.len(), 1, "{ids:?}");
    ids[0]
}

fn key(glyph: u32, flags: GlyphFlags) -> GlyphKey {
    GlyphKey {
        font: FontId(0),
        glyph,
        flags,
        constraint: 0,
    }
}

#[test]
fn a_text_glyph_is_padded_coverage_around_its_ink() {
    let face = face("Fira Mono", "Fira Mono");
    let m = only(glyph_ids(&face, "M"));
    let b =
        rasterize(&face.font, key(m, GlyphFlags::empty()), &face.metrics, 4096).expect("M has ink");
    let cw = face.metrics.width as i32;
    assert_eq!(b.format, AtlasFormat::R8);
    assert_eq!(b.pixels.len(), (b.width * b.height) as usize);
    assert!(b.width >= 3 && b.height >= 3, "{}x{}", b.width, b.height);
    assert!(b.top < 0, "the ink sits above the baseline");
    assert!(
        b.left <= 0 && b.left + b.width as i32 <= cw + 1,
        "M stays in its cell"
    );
    let w = b.width as usize;
    assert!(
        b.pixels[..w].iter().all(|&p| p == 0),
        "top pad row is transparent"
    );
    assert!(
        b.pixels.chunks(w).all(|row| row[0] == 0),
        "left pad column is transparent"
    );
    assert!(b.pixels.iter().any(|&p| p > 200), "solid stems");
}

#[test]
fn a_space_has_no_ink() {
    let face = face("Fira Mono", "Fira Mono");
    let space = only(glyph_ids(&face, " "));
    assert_eq!(
        rasterize(
            &face.font,
            key(space, GlyphFlags::empty()),
            &face.metrics,
            4096
        ),
        None
    );
}

#[test]
fn a_glyph_larger_than_the_cap_is_skipped() {
    let face = face("Fira Mono", "Fira Mono");
    let m = only(glyph_ids(&face, "M"));
    assert_eq!(
        rasterize(&face.font, key(m, GlyphFlags::empty()), &face.metrics, 4),
        None
    );
}

/// Every pixel of the 1 px border is fully transparent: no ink was clipped at the edge.
fn assert_clean_pad(b: &GlyphBitmap) {
    let bpp = b.format.bytes_per_pixel();
    let (w, h) = (b.width as usize, b.height as usize);
    let alpha = |x: usize, y: usize| b.pixels[(y * w + x) * bpp + bpp - 1];
    let border = (0..w)
        .flat_map(|x| [(x, 0), (x, h - 1)])
        .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]));
    for (x, y) in border {
        assert_eq!(alpha(x, y), 0, "pad pixel ({x}, {y}) of {w}x{h} is inked");
    }
}

fn golden(name: &str, bitmap: &GlyphBitmap) {
    let image = golden_common::Image {
        width: bitmap.width,
        height: bitmap.height,
        channels: bitmap.format.bytes_per_pixel() as u8,
        pixels: bitmap.pixels.clone(),
    };
    golden_common::assert_golden("raster", name, &image, golden_common::RASTER);
}

#[test]
fn ligature_golden() {
    let face = face("Fira Code", "Fira Code");
    let ids = glyph_ids(&face, "->");
    assert_eq!(ids.len(), 2, "Fira Code keeps one glyph per cell: {ids:?}");
    let plain = [only(glyph_ids(&face, "-")), only(glyph_ids(&face, ">"))];
    assert_ne!(ids[0], plain[0], "contextual alternates replaced the stem");
    assert_ne!(
        ids[1], plain[1],
        "contextual alternates replaced the arrowhead"
    );
    let head = rasterize(
        &face.font,
        key(ids[1], GlyphFlags::empty()),
        &face.metrics,
        4096,
    )
    .expect("the arrowhead has ink");
    assert!(
        head.left + 1 < 0,
        "the arrowhead reaches back into the stem's cell"
    );
    assert_clean_pad(&head);
    golden("fira_code_arrow", &head);
}

#[test]
fn emoji_cover_fit_golden() {
    let face = face("Noto Color Emoji", "Fira Mono");
    let emoji = '\u{1F600}';
    assert!(
        face.font.has_char(emoji),
        "U+1F600 is in the bundled emoji subset"
    );
    let id = only(glyph_ids(&face, &emoji.to_string()));
    let flags = GlyphFlags::COLOR | GlyphFlags::WIDE;
    let b = rasterize(&face.font, key(id, flags), &face.metrics, 2048).expect("emoji has ink");
    let (cw, ch, base) = (
        face.metrics.width as i32,
        face.metrics.height as i32,
        face.metrics.baseline as i32,
    );
    let (w, h) = (b.width as i32, b.height as i32);
    assert_eq!(b.format, AtlasFormat::Rgba8);
    assert!(
        b.left >= -1 && b.left + w <= 2 * cw + 2,
        "inside two cells: {} {w}",
        b.left
    );
    assert!(
        b.top >= -base - 1 && b.top + h <= ch - base + 2,
        "inside the cell: {} {h}",
        b.top
    );
    assert!(
        w - 2 >= 2 * cw - cw / 10 - 1 || h - 2 >= ch - 1,
        "cover: one side meets the box: {w}x{h}"
    );
    assert_clean_pad(&b);
    golden("emoji_cover_wide", &b);
}

#[test]
fn gray_white_colour_golden() {
    let face = face("Fira Mono", "Fira Mono");
    let m = only(glyph_ids(&face, "M"));
    let b =
        rasterize(&face.font, key(m, GlyphFlags::COLOR), &face.metrics, 2048).expect("M has ink");
    assert_eq!(
        b.format,
        AtlasFormat::R8,
        "an outline glyph drawn in white needs no colour atlas"
    );
    assert_eq!(b.pixels.len(), (b.width * b.height) as usize);
    assert_clean_pad(&b);
    golden("gray_white_as_r8", &b);
}

/// Horizontal ink centroid of the top and bottom thirds of a coverage bitmap, px.
fn third_centroids(b: &GlyphBitmap) -> (f64, f64) {
    let (w, h) = (b.width as usize, b.height as usize);
    let centroid = |rows: std::ops::Range<usize>| {
        let (mut sum, mut total) = (0.0, 0.0);
        for y in rows {
            for x in 0..w {
                let a = f64::from(b.pixels[y * w + x]);
                sum += a * x as f64;
                total += a;
            }
        }
        sum / total.max(1.0)
    };
    (centroid(0..h / 3), centroid(h - h / 3..h))
}

/// The bundle has no italic face: fontconfig synthesises an oblique, and the rasterised
/// glyph must lean right (its top third sits right of its bottom third).
#[test]
fn a_synthetic_italic_glyph_leans_right() {
    let upright = face("Fira Code", "Fira Code");
    let desc = FaceSet::new(&spec("Fira Code"))
        .description(FontStyle::Italic)
        .clone();
    let italic_font = upright.ctx.load_font(&desc).expect("italic font loads");
    let italic = Face {
        desc,
        font: italic_font,
        ..upright
    };
    let upright = face("Fira Code", "Fira Code");
    let draw = |f: &Face| {
        let glyph = only(glyph_ids(f, "|"));
        rasterize(&f.font, key(glyph, GlyphFlags::empty()), &f.metrics, 4096).expect("ink")
    };
    let (top, bottom) = third_centroids(&draw(&upright));
    assert!(
        (top - bottom).abs() < 1.0,
        "upright bar stands straight: {top} vs {bottom}"
    );
    let (top, bottom) = third_centroids(&draw(&italic));
    assert!(
        top - bottom > 1.5,
        "italic bar leans right: top {top} vs bottom {bottom}"
    );
}
