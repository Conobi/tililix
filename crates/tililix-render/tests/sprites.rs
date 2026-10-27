//! Procedural sprites: bitmap shape, geometry, seams across cells, goldens at four scales.

use std::ops::Range;

use tililix_render::font::sprite::{block_element_rect, is_sprite, rasterize_sprite};
use tililix_render::types::{AtlasFormat, CellMetrics, GlyphBitmap};

mod golden_common;

/// The single-rectangle block elements, origin at the cell's top-left, unsnapped.
#[test]
fn block_element_rect_geometry() {
    let (cw, ch) = (8.0, 16.0);
    let cases = [
        ('█', (0.0, 0.0, 8.0, 16.0)),
        ('▀', (0.0, 0.0, 8.0, 8.0)),
        ('▄', (0.0, 8.0, 8.0, 8.0)),
        ('▌', (0.0, 0.0, 4.0, 16.0)),
        ('▐', (4.0, 0.0, 4.0, 16.0)),
        ('▖', (0.0, 8.0, 4.0, 8.0)),
        ('▗', (4.0, 8.0, 4.0, 8.0)),
        ('▘', (0.0, 0.0, 4.0, 8.0)),
        ('▝', (4.0, 0.0, 4.0, 8.0)),
        ('▁', (0.0, 14.0, 8.0, 2.0)),
        ('▂', (0.0, 12.0, 8.0, 4.0)),
        ('▃', (0.0, 10.0, 8.0, 6.0)),
        ('▅', (0.0, 6.0, 8.0, 10.0)),
        ('▆', (0.0, 4.0, 8.0, 12.0)),
        ('▇', (0.0, 2.0, 8.0, 14.0)),
        ('▉', (0.0, 0.0, 7.0, 16.0)),
        ('▊', (0.0, 0.0, 6.0, 16.0)),
        ('▋', (0.0, 0.0, 5.0, 16.0)),
        ('▍', (0.0, 0.0, 3.0, 16.0)),
        ('▎', (0.0, 0.0, 2.0, 16.0)),
        ('▏', (0.0, 0.0, 1.0, 16.0)),
        ('▕', (7.0, 0.0, 1.0, 16.0)),
    ];
    for (c, rect) in cases {
        assert_eq!(block_element_rect(c, cw, ch), Some(rect), "{c}");
    }
    for c in ['░', '▒', '▓', '▔', '▙', '▚', '▛', '▜', '▞', '▟', '─', 'a'] {
        assert_eq!(block_element_rect(c, cw, ch), None, "{c}");
    }
}

/// Synthetic cells at scale 1, 1.25, 1.5 and 2: odd and even sizes, 1 and 2 px lines.
const SCALES: [(&str, CellMetrics); 4] = [
    ("s100", cell(9, 18, 14, 1)),
    ("s125", cell(11, 22, 17, 1)),
    ("s150", cell(13, 27, 21, 2)),
    ("s200", cell(18, 36, 28, 2)),
];

/// Cell metrics whose underline thickness sets every sprite line.
const fn cell(width: u32, height: u32, baseline: u32, line: u32) -> CellMetrics {
    CellMetrics {
        width,
        height,
        baseline,
        underline_position: baseline + 2,
        underline_thickness: line,
        strikethrough_position: baseline / 2,
        strikethrough_thickness: line,
    }
}

/// The characters of `lo..=hi`.
fn chars(lo: u32, hi: u32) -> impl Iterator<Item = char> {
    (lo..=hi).filter_map(char::from_u32)
}

/// One cell of sprite `c`; panics naming the codepoint when it is not drawn.
fn sprite(c: char, m: &CellMetrics) -> GlyphBitmap {
    rasterize_sprite(c, m, 1).unwrap_or_else(|| panic!("U+{:04X} not drawn", u32::from(c)))
}

/// Coverage at (x, y), rows top-down.
fn px(b: &GlyphBitmap, x: u32, y: u32) -> u8 {
    b.pixels[(y * b.width + x) as usize]
}

/// Smallest range holding every index; empty when there is none.
fn span_of(mut indices: impl Iterator<Item = u32>) -> Range<u32> {
    match indices.next() {
        Some(first) => first..indices.last().unwrap_or(first) + 1,
        None => 0..0,
    }
}

/// First to last row holding any ink.
fn ink_rows(b: &GlyphBitmap) -> Range<u32> {
    span_of((0..b.height).filter(|&y| (0..b.width).any(|x| px(b, x, y) > 0)))
}

/// First to last column holding any ink.
fn ink_cols(b: &GlyphBitmap) -> Range<u32> {
    span_of((0..b.width).filter(|&x| (0..b.height).any(|y| px(b, x, y) > 0)))
}

/// Every character of `lo..=hi`, at span 1 and 2 and every scale, is a sprite whose bitmap
/// is exactly its cells (R8, left 0, top on the cell top), so neighbours cannot overlap.
/// The characters in `blank` have no ink and draw nothing.
fn assert_cells(lo: u32, hi: u32, blank: &[char]) {
    for (scale, m) in &SCALES {
        let top = -i32::try_from(m.baseline).expect("baseline fits i32");
        for c in chars(lo, hi) {
            let cp = u32::from(c);
            assert!(is_sprite(c), "U+{cp:04X} is not a sprite");
            for span in [1u8, 2] {
                let drawn = rasterize_sprite(c, m, span);
                if blank.contains(&c) {
                    assert!(
                        drawn.is_none(),
                        "{scale} U+{cp:04X} has no ink but was drawn"
                    );
                    continue;
                }
                let b = drawn.unwrap_or_else(|| panic!("{scale} U+{cp:04X} span {span} not drawn"));
                assert_eq!(b.format, AtlasFormat::R8, "{scale} U+{cp:04X}");
                assert_eq!(
                    (b.width, b.height),
                    (m.width * u32::from(span), m.height),
                    "{scale} U+{cp:04X} span {span}"
                );
                assert_eq!((b.left, b.top), (0, top), "{scale} U+{cp:04X}");
                assert_eq!(
                    b.pixels.len(),
                    (b.width * b.height) as usize,
                    "{scale} U+{cp:04X}"
                );
            }
        }
    }
}

/// Non-sprites, spans other than 1–2 and degenerate or oversized cells draw nothing.
#[test]
fn non_sprites_and_degenerate_cells_are_refused() {
    let m = SCALES[0].1;
    for c in [
        'a', ' ', '\0', '\u{24FF}', '\u{25A0}', '\u{27FF}', '\u{2900}', '\u{E0AF}', '\u{E0C0}',
    ] {
        assert!(
            rasterize_sprite(c, &m, 1).is_none(),
            "U+{:04X}",
            u32::from(c)
        );
    }
    assert!(
        rasterize_sprite('█', &m, 1).is_some(),
        "the reference block draws"
    );
    assert!(rasterize_sprite('█', &m, 0).is_none(), "span 0");
    assert!(rasterize_sprite('█', &m, 3).is_none(), "span 3");
    assert!(
        rasterize_sprite('█', &CellMetrics { width: 0, ..m }, 1).is_none(),
        "no width"
    );
    assert!(
        rasterize_sprite('█', &CellMetrics { height: 0, ..m }, 1).is_none(),
        "no height"
    );
    assert!(
        rasterize_sprite('█', &CellMetrics { width: 4097, ..m }, 1).is_none(),
        "over the cap"
    );
    assert!(
        rasterize_sprite('█', &CellMetrics { height: 4097, ..m }, 1).is_none(),
        "over the cap"
    );
    assert!(
        rasterize_sprite('█', &CellMetrics { width: 2049, ..m }, 2).is_none(),
        "span over the cap"
    );
}

/// Blocks fill exactly their cells, are whole-pixel rectangles, and complementary pieces
/// leave no gap in the cell.
#[test]
fn blocks_snap_to_whole_pixels_and_cover_the_cell() {
    assert_cells(0x2580, 0x259F, &[]);
    for (scale, m) in &SCALES {
        let (w, h) = (m.width, m.height);
        let eighth = |n: u32| (f64::from(n) / 8.0).round() as u32;
        assert!(
            sprite('█', m).pixels.iter().all(|&p| p == 0xFF),
            "{scale} █"
        );
        let pairs = [
            ('▌', '▐'),
            ('▀', '▄'),
            ('▘', '▟'),
            ('▝', '▙'),
            ('▚', '▞'),
            ('▖', '▜'),
            ('▗', '▛'),
        ];
        for (a, b) in pairs {
            let (pa, pb) = (sprite(a, m), sprite(b, m));
            let covered = pa
                .pixels
                .iter()
                .zip(&pb.pixels)
                .all(|(&x, &y)| x.max(y) == 0xFF);
            assert!(covered, "{scale} {a}{b} leave a gap");
        }
        for c in chars(0x2580, 0x259F).filter(|c| !matches!(c, '░' | '▒' | '▓')) {
            let whole = sprite(c, m).pixels.iter().all(|&p| p == 0 || p == 0xFF);
            assert!(whole, "{scale} {c} has a partial pixel");
        }
        assert_eq!(ink_rows(&sprite('▁', m)), h - eighth(h)..h, "{scale} ▁");
        assert_eq!(ink_rows(&sprite('▔', m)), 0..eighth(h), "{scale} ▔");
        assert_eq!(ink_cols(&sprite('▏', m)), 0..eighth(w), "{scale} ▏");
        assert_eq!(ink_cols(&sprite('▕', m)), w - eighth(w)..w, "{scale} ▕");
        for (c, level) in [('░', 0x40u8), ('▒', 0x80), ('▓', 0xC0)] {
            let even = sprite(c, m).pixels.iter().all(|&p| p.abs_diff(level) <= 1);
            assert!(even, "{scale} {c} is not an even {level:#x}");
        }
    }
}

/// A cell edge, for seam checks.
#[derive(Debug, Clone, Copy)]
enum Edge {
    Top,
    Right,
    Bottom,
    Left,
}

/// Row `y` binarised at half coverage.
fn row(b: &GlyphBitmap, y: u32) -> Vec<bool> {
    (0..b.width).map(|x| px(b, x, y) >= 128).collect()
}

/// Column `x` binarised at half coverage.
fn column(b: &GlyphBitmap, x: u32) -> Vec<bool> {
    (0..b.height).map(|y| px(b, x, y) >= 128).collect()
}

/// The outermost pixels along edge `e`, binarised at half coverage.
fn edge(b: &GlyphBitmap, e: Edge) -> Vec<bool> {
    match e {
        Edge::Top => row(b, 0),
        Edge::Bottom => row(b, b.height - 1),
        Edge::Left => column(b, 0),
        Edge::Right => column(b, b.width - 1),
    }
}

/// `n` pixels, set inside the `(start, len)` bands.
fn band(n: u32, bands: &[(u32, u32)]) -> Vec<bool> {
    (0..n)
        .map(|i| bands.iter().any(|&(s, l)| (s..s + l).contains(&i)))
        .collect()
}

/// What edge `e` shows for arm style `style` ('.', 'L', 'H', 'D'): the straight line crossing it.
fn edge_style(m: &CellMetrics, e: Edge, style: char) -> Vec<bool> {
    let across = matches!(e, Edge::Left | Edge::Right);
    let reference = match (style, across) {
        ('.', true) => return vec![false; m.height as usize],
        ('.', false) => return vec![false; m.width as usize],
        ('L', true) => '─',
        ('H', true) => '━',
        ('D', true) => '═',
        ('L', false) => '│',
        ('H', false) => '┃',
        ('D', false) => '║',
        _ => panic!("unknown arm style {style}"),
    };
    edge(&sprite(reference, m), e)
}

/// Arm styles (up, right, down, left) of every straight-arm box character, from the Unicode names.
const ARMS: &str = "
    ─.L.L ━.H.H │L.L. ┃H.H.
    ┌.LL. ┍.HL. ┎.LH. ┏.HH. ┐..LL ┑..LH ┒..HL ┓..HH
    └LL.. ┕LH.. ┖HL.. ┗HH.. ┘L..L ┙L..H ┚H..L ┛H..H
    ├LLL. ┝LHL. ┞HLL. ┟LLH. ┠HLH. ┡HHL. ┢LHH. ┣HHH.
    ┤L.LL ┥L.LH ┦H.LL ┧L.HL ┨H.HL ┩H.LH ┪L.HH ┫H.HH
    ┬.LLL ┭.LLH ┮.HLL ┯.HLH ┰.LHL ┱.LHH ┲.HHL ┳.HHH
    ┴LL.L ┵LL.H ┶LH.L ┷LH.H ┸HL.L ┹HL.H ┺HH.L ┻HH.H
    ┼LLLL ┽LLLH ┾LHLL ┿LHLH ╀HLLL ╁LLHL ╂HLHL ╃HLLH
    ╄HHLL ╅LLHH ╆LHHL ╇HHLH ╈LHHH ╉HLHH ╊HHHL ╋HHHH
    ═.D.D ║D.D. ╒.DL. ╓.LD. ╔.DD. ╕..LD ╖..DL ╗..DD
    ╘LD.. ╙DL.. ╚DD.. ╛L..D ╜D..L ╝D..D ╞LDL. ╟DLD.
    ╠DDD. ╡L.LD ╢D.DL ╣D.DD ╤.DLD ╥.LDL ╦.DDD ╧LD.D
    ╨DL.L ╩DD.D ╪LDLD ╫DLDL ╬DDDD
    ╴...L ╵L... ╶.L.. ╷..L. ╸...H ╹H... ╺.H.. ╻..H.
    ╼.H.L ╽L.H. ╾.L.H ╿H.L.
";

/// Checks every entry of an arm table (`<char><up><right><down><left>`) at `m`.
fn assert_arms(scale: &str, m: &CellMetrics, table: &str) {
    for entry in table.split_whitespace() {
        let mut it = entry.chars();
        let c = it.next().expect("entry starts with its character");
        let styles: Vec<char> = it.collect();
        assert_eq!(styles.len(), 4, "malformed entry {entry}");
        let b = sprite(c, m);
        for (e, style) in [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left]
            .into_iter()
            .zip(styles)
        {
            assert_eq!(
                edge(&b, e),
                edge_style(m, e, style),
                "{scale} {c} {e:?} should be {style}"
            );
        }
    }
}

/// Light, heavy and double lines are centred whole-pixel bands; a zero thickness still
/// draws 1 px; a wide cell is unbroken.
#[test]
fn straight_lines_are_centred_whole_pixel_bands() {
    for (scale, m) in &SCALES {
        let (w, h, t) = (m.width, m.height, m.underline_thickness);
        let (ht, vl) = ((h - t) / 2, (w - t) / 2);
        assert_eq!(
            edge(&sprite('─', m), Edge::Left),
            band(h, &[(ht, t)]),
            "{scale} ─"
        );
        assert_eq!(
            edge(&sprite('━', m), Edge::Left),
            band(h, &[((h - 2 * t) / 2, 2 * t)]),
            "{scale} ━"
        );
        assert_eq!(
            edge(&sprite('═', m), Edge::Left),
            band(h, &[(ht - t, t), (ht + t, t)]),
            "{scale} ═"
        );
        assert_eq!(
            edge(&sprite('│', m), Edge::Top),
            band(w, &[(vl, t)]),
            "{scale} │"
        );
        assert_eq!(
            edge(&sprite('┃', m), Edge::Top),
            band(w, &[((w - 2 * t) / 2, 2 * t)]),
            "{scale} ┃"
        );
        assert_eq!(
            edge(&sprite('║', m), Edge::Top),
            band(w, &[(vl - t, t), (vl + t, t)]),
            "{scale} ║"
        );
        let thin = sprite(
            '─',
            &CellMetrics {
                underline_thickness: 0,
                ..*m
            },
        );
        assert_eq!(
            edge(&thin, Edge::Left),
            band(h, &[((h - 1) / 2, 1)]),
            "{scale} zero thickness"
        );
        let wide = rasterize_sprite('─', m, 2).expect("wide ─");
        assert!(
            row(&wide, ht).iter().all(|&on| on),
            "{scale} wide ─ is broken"
        );
    }
}

/// Every arm reaches its edge exactly like the straight line of its style, so any two
/// neighbours with facing arms of one style join with no gap or step.
#[test]
fn box_arms_meet_their_neighbours_exactly() {
    assert_eq!(ARMS.split_whitespace().count(), 109);
    for (scale, m) in &SCALES {
        assert_arms(scale, m, ARMS);
        for entry in ARMS.split_whitespace() {
            let c = entry
                .chars()
                .next()
                .expect("entry starts with its character");
            let whole = sprite(c, m).pixels.iter().all(|&p| p == 0 || p == 0xFF);
            assert!(whole, "{scale} {c} has a partial pixel");
        }
    }
}

/// Runs of set pixels along `line`: (start, length).
fn runs(line: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, &on) in line.iter().chain(std::iter::once(&false)).enumerate() {
        match (on, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, i - s));
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// A dashed line repeated over two cells keeps one gap size, the seam included, and dash
/// lengths differ by at most 1 px.
#[test]
fn dashes_tile_with_even_gaps_across_cells() {
    let dashes = [
        ('┄', 3, true),
        ('┅', 3, true),
        ('┆', 3, false),
        ('┇', 3, false),
        ('┈', 4, true),
        ('┉', 4, true),
        ('┊', 4, false),
        ('┋', 4, false),
        ('╌', 2, true),
        ('╍', 2, true),
        ('╎', 2, false),
        ('╏', 2, false),
    ];
    for (scale, m) in &SCALES {
        let t = m.underline_thickness;
        for (c, count, horizontal) in dashes {
            let b = sprite(c, m);
            let line = if horizontal {
                row(&b, (m.height - t) / 2)
            } else {
                column(&b, (m.width - t) / 2)
            };
            let twice: Vec<bool> = line.iter().chain(&line).copied().collect();
            let r = runs(&twice);
            assert_eq!(
                r.len(),
                2 * count,
                "{scale} {c} dashes over two cells: {r:?}"
            );
            let gaps: Vec<usize> = r.windows(2).map(|p| p[1].0 - (p[0].0 + p[0].1)).collect();
            assert!(
                gaps.iter().all(|&g| g >= 1 && g == gaps[0]),
                "{scale} {c} gaps {gaps:?}"
            );
            let lengths: Vec<usize> = r.iter().map(|d| d.1).collect();
            let (lo, hi) = (lengths.iter().min(), lengths.iter().max());
            assert!(
                lo.zip(hi).is_some_and(|(lo, hi)| hi - lo <= 1),
                "{scale} {c} dash lengths {lengths:?}"
            );
        }
    }
}

/// Rounded corners, in the `ARMS` format.
const ARCS: &str = "╭.LL. ╮..LL ╯L..L ╰LL..";

/// Every box character is drawn and fills exactly its cells.
#[test]
fn box_sprites_fill_exactly_their_cells() {
    assert_cells(0x2500, 0x257F, &[]);
}

/// Arc ends meet straight light arms on the same rows and columns (at half coverage).
#[test]
fn arcs_join_straight_arms() {
    for (scale, m) in &SCALES {
        assert_arms(scale, m, ARCS);
    }
}

/// Diagonals reach the two corners they join and stay off the other two; ╳ holds both.
#[test]
fn diagonals_reach_the_corners_they_join() {
    for (scale, m) in &SCALES {
        let (r, b) = (m.width - 1, m.height - 1);
        let back = sprite('╲', m);
        let fwd = sprite('╱', m);
        assert!(
            px(&back, 0, 0) > 0 && px(&back, r, b) > 0,
            "{scale} ╲ misses a corner"
        );
        assert_eq!(
            (px(&back, r, 0), px(&back, 0, b)),
            (0, 0),
            "{scale} ╲ off-corners"
        );
        assert!(
            px(&fwd, r, 0) > 0 && px(&fwd, 0, b) > 0,
            "{scale} ╱ misses a corner"
        );
        assert_eq!(
            (px(&fwd, 0, 0), px(&fwd, r, b)),
            (0, 0),
            "{scale} ╱ off-corners"
        );
        let seam = u32::from(px(&back, r, b)) + u32::from(px(&back, 0, 0));
        assert!(
            seam >= 128,
            "{scale} ╲ thins out across the shared corner: {seam}"
        );
        let cross = sprite('╳', m);
        let holds = cross
            .pixels
            .iter()
            .zip(back.pixels.iter().zip(&fwd.pixels))
            .all(|(&x, (&p, &q))| x.saturating_add(1) >= p.max(q));
        assert!(holds, "{scale} ╳ drops ink of ╲ or ╱");
    }
}

/// Each braille bit is one solid square at its Unicode position; dots never touch; the
/// blank pattern has no ink and draws nothing.
#[test]
fn braille_dots_are_equal_squares_in_two_columns_of_four() {
    assert_cells(0x2800, 0x28FF, &['\u{2800}']);
    // Unicode dot order: bits 0–2 left column top-down, 3–5 right column, 6–7 bottom row.
    let place: [(u32, u32); 8] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (1, 0),
        (1, 1),
        (1, 2),
        (0, 3),
        (1, 3),
    ];
    for (scale, m) in &SCALES {
        let mut dots = Vec::new();
        for (bit, &(col, line)) in place.iter().enumerate() {
            let c = char::from_u32(0x2800 + (1u32 << bit)).expect("braille codepoint");
            let b = sprite(c, m);
            let (xs, ys) = (ink_cols(&b), ink_rows(&b));
            assert!(
                !xs.is_empty() && xs.len() == ys.len(),
                "{scale} dot {bit} is not a square: {xs:?} {ys:?}"
            );
            let solid = b.pixels.iter().filter(|&&p| p == 0xFF).count();
            assert_eq!(solid, xs.len() * ys.len(), "{scale} dot {bit} is not solid");
            dots.push((col, line, xs, ys));
        }
        for (c1, l1, x1, y1) in &dots {
            for (c2, l2, x2, y2) in &dots {
                if c1 == c2 {
                    assert_eq!(x1, x2, "{scale} column {c1} is ragged");
                } else if c1 < c2 {
                    assert!(x1.end < x2.start, "{scale} columns touch or swap");
                }
                if l1 == l2 {
                    assert_eq!(y1, y2, "{scale} row {l1} is ragged");
                } else if l1 < l2 {
                    assert!(y1.end < y2.start, "{scale} rows touch or swap");
                }
            }
        }
        let dot = dots[0].2.len();
        let full = sprite('⣿', m).pixels.iter().filter(|&&p| p == 0xFF).count();
        assert_eq!(full, 8 * dot * dot, "{scale} ⣿ is not the eight dots");
    }
}

/// Solid separators fill half the cell from a flat edge (joining the neighbour's block),
/// outlines touch their three points, and the left- and right-pointing pairs mirror.
#[test]
fn powerline_triangles_fill_from_their_flat_side() {
    assert_cells(0xE0B0, 0xE0B3, &[]);
    for (scale, m) in &SCALES {
        let (w, h) = (m.width, m.height);
        let right = sprite('\u{E0B0}', m);
        let left = sprite('\u{E0B2}', m);
        for y in 1..h - 1 {
            assert!(px(&right, 0, y) >= 128, "{scale} U+E0B0 flat side row {y}");
            assert!(
                px(&left, w - 1, y) >= 128,
                "{scale} U+E0B2 flat side row {y}"
            );
        }
        let ink = |b: &GlyphBitmap| b.pixels.iter().map(|&p| u32::from(p)).sum::<u32>();
        assert!(
            ink(&right).abs_diff(w * h * 255 / 2) <= h * 255,
            "{scale} U+E0B0 is not half the cell"
        );
        let (chev_r, chev_l) = (sprite('\u{E0B1}', m), sprite('\u{E0B3}', m));
        assert!(
            px(&chev_r, 0, 0) > 0 && px(&chev_r, 0, h - 1) > 0 && px(&chev_r, w - 1, h / 2) > 0,
            "{scale} U+E0B1 misses a point"
        );
        assert!(
            ink(&chev_r) * 3 < ink(&right) * 2,
            "{scale} U+E0B1 is not an outline"
        );
        for (a, b) in [(&right, &left), (&chev_r, &chev_l)] {
            for y in 0..h {
                for x in 0..w {
                    let d = px(a, x, y).abs_diff(px(b, w - 1 - x, y));
                    assert!(d <= 8, "{scale} mirror pair differs by {d} at ({x},{y})");
                }
            }
        }
    }
}

/// Sum of a coverage bitmap's pixels.
fn ink(b: &GlyphBitmap) -> u32 {
    b.pixels.iter().map(|&p| u32::from(p)).sum()
}

/// One cell of `a` and of `b` mirror each other left to right, within antialiasing noise.
fn assert_mirrored(scale: &str, m: &CellMetrics, a: char, b: char) {
    let (left, right) = (sprite(a, m), sprite(b, m));
    let (w, h) = (m.width, m.height);
    for y in 0..h {
        for x in 0..w {
            let d = px(&left, x, y).abs_diff(px(&right, w - 1 - x, y));
            assert!(
                d <= 8,
                "{scale} U+{:04X}/U+{:04X} differ by {d} at ({x},{y})",
                u32::from(a),
                u32::from(b)
            );
        }
    }
}

/// Rounded caps fill or outline a half disc of radius min(width, height / 2) from a flat
/// edge, and the left- and right-facing pairs mirror.
#[test]
fn powerline_rounded_caps_grow_from_their_flat_side() {
    assert_cells(0xE0B4, 0xE0B7, &[]);
    for (scale, m) in &SCALES {
        let (w, h) = (m.width, m.height);
        let solid = sprite('\u{E0B4}', m);
        for y in 1..h - 1 {
            assert!(px(&solid, 0, y) >= 128, "{scale} U+E0B4 flat side row {y}");
        }
        assert!(
            px(&solid, w - 1, h / 2) >= 128,
            "{scale} U+E0B4 does not reach the far side mid-cell"
        );
        assert!(
            px(&solid, w - 1, 0) < 128 && px(&solid, w - 1, h - 1) < 128,
            "{scale} U+E0B4 corners are not rounded off"
        );
        let outline = sprite('\u{E0B5}', m);
        assert!(
            px(&outline, 0, 0) > 0 && px(&outline, 0, h - 1) > 0 && px(&outline, w - 1, h / 2) > 0,
            "{scale} U+E0B5 misses an end or the far side"
        );
        assert!(
            ink(&outline) * 3 < ink(&solid) * 2,
            "{scale} U+E0B5 is not an outline"
        );
        assert_mirrored(scale, m, '\u{E0B4}', '\u{E0B6}');
        assert_mirrored(scale, m, '\u{E0B5}', '\u{E0B7}');
    }
}

/// Corner triangles fill the cell on one side of a corner-to-corner diagonal; the slants are
/// exactly the box-drawing diagonals, so they join those across cells.
#[test]
fn powerline_corner_triangles_and_slants() {
    assert_cells(0xE0B8, 0xE0BF, &[]);
    for (scale, m) in &SCALES {
        let (w, h) = (m.width, m.height);
        for (c, inside, outside) in [
            ('\u{E0B8}', (0, h - 1), (w - 1, 0)),
            ('\u{E0BA}', (w - 1, h - 1), (0, 0)),
            ('\u{E0BC}', (0, 0), (w - 1, h - 1)),
            ('\u{E0BE}', (w - 1, 0), (0, h - 1)),
        ] {
            let name = format!("{scale} U+{:04X}", u32::from(c));
            let b = sprite(c, m);
            assert!(px(&b, inside.0, inside.1) >= 128, "{name} inner corner");
            assert_eq!(px(&b, outside.0, outside.1), 0, "{name} outer corner");
            assert!(
                ink(&b).abs_diff(w * h * 255 / 2) <= h * 255,
                "{name} is not half the cell"
            );
        }
        assert_mirrored(scale, m, '\u{E0B8}', '\u{E0BA}');
        assert_mirrored(scale, m, '\u{E0BC}', '\u{E0BE}');
        for (c, diagonal) in [
            ('\u{E0B9}', '╲'),
            ('\u{E0BB}', '╱'),
            ('\u{E0BD}', '╱'),
            ('\u{E0BF}', '╲'),
        ] {
            for span in [1u8, 2] {
                assert_eq!(
                    rasterize_sprite(c, m, span),
                    rasterize_sprite(diagonal, m, span),
                    "{scale} U+{:04X} span {span}",
                    u32::from(c)
                );
            }
        }
    }
}

/// Every sprite range: (golden name, first, last, tolerance). Box drawing and powerline hold
/// antialiased arcs, diagonals and edges whose coverage varies with the Cairo/pixman version;
/// blocks and braille are whole-pixel fills and must match exactly.
const RANGES: [(&str, u32, u32, golden_common::Tolerance); 4] = [
    ("box", 0x2500, 0x257F, golden_common::RASTER),
    ("blocks", 0x2580, 0x259F, golden_common::EXACT),
    ("braille", 0x2800, 0x28FF, golden_common::EXACT),
    ("powerline", 0xE0B0, 0xE0BF, golden_common::RASTER),
];

/// Gray8 sheet of `lo..=hi`: up to 16 cells per row with no gap, so seams show as in a grid.
/// Characters with no ink leave their cell blank.
fn sheet(lo: u32, hi: u32, m: &CellMetrics) -> golden_common::Image {
    let n = hi - lo + 1;
    let cols = n.min(16);
    let rows = n.div_ceil(cols);
    let (w, h) = (m.width, m.height);
    let stride = cols * w;
    let mut pixels = vec![0u8; (stride * rows * h) as usize];
    for (i, c) in (0u32..).zip(chars(lo, hi)) {
        let Some(b) = rasterize_sprite(c, m, 1) else {
            continue;
        };
        let (ox, oy) = ((i % cols) * w, (i / cols) * h);
        for y in 0..h {
            for x in 0..w {
                pixels[((oy + y) * stride + ox + x) as usize] = px(&b, x, y);
            }
        }
    }
    golden_common::Image {
        width: stride,
        height: rows * h,
        channels: 1,
        pixels,
    }
}

/// Every sprite range at scale 1, 1.25, 1.5 and 2 matches its golden.
#[test]
fn sprite_sheets_match_goldens() {
    for (scale, m) in &SCALES {
        for &(name, lo, hi, tolerance) in &RANGES {
            golden_common::assert_golden(
                "sprites",
                &format!("{name}_{scale}"),
                &sheet(lo, hi, m),
                tolerance,
            );
        }
    }
}
