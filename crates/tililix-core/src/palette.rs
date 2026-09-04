//! 256-color palette generation from base16 color schemes.
//!
//! Generates the full 256-color palette by trilinear interpolation in
//! CIELAB colorspace, following the approach adopted by Ghostty, kitty,
//! iTerm2, and others. See:
//! <https://gist.github.com/jake-stewart/0a8ea46159a7da2c808e5be2177e1783>

use crate::color_scheme::ColorScheme;

/// D65 reference white point for CIELAB conversion.
const XN: f64 = 0.950_47;
const YN: f64 = 1.0;
const ZN: f64 = 1.088_83;

/// CIELAB color components (L*, a*, b*).
#[derive(Debug, Clone, Copy)]
struct Lab {
    l: f64,
    a: f64,
    b: f64,
}

/// Linearize an sRGB component (0.0--1.0) to linear RGB.
fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Apply sRGB gamma to a linear RGB component.
fn linear_to_srgb(c: f64) -> f64 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Convert sRGB (u8 triplet) to CIELAB.
fn rgb_to_lab(r: u8, g: u8, b: u8) -> Lab {
    let lr = srgb_to_linear(r as f64 / 255.0);
    let lg = srgb_to_linear(g as f64 / 255.0);
    let lb = srgb_to_linear(b as f64 / 255.0);

    // sRGB to XYZ (D65) via the standard 3x3 matrix.
    let x = 0.412_456_4 * lr + 0.357_576_1 * lg + 0.180_437_5 * lb;
    let y = 0.212_672_9 * lr + 0.715_152_2 * lg + 0.072_175_0 * lb;
    let z = 0.019_333_9 * lr + 0.119_192_0 * lg + 0.950_304_1 * lb;

    let fx = lab_f(x / XN);
    let fy = lab_f(y / YN);
    let fz = lab_f(z / ZN);

    Lab {
        l: 116.0 * fy - 16.0,
        a: 500.0 * (fx - fy),
        b: 200.0 * (fy - fz),
    }
}

/// CIELAB f() helper: cube root above threshold, linear below.
fn lab_f(t: f64) -> f64 {
    const DELTA: f64 = 6.0 / 29.0;
    if t > DELTA * DELTA * DELTA {
        t.cbrt()
    } else {
        t / (3.0 * DELTA * DELTA) + 4.0 / 29.0
    }
}

/// Inverse of the CIELAB f() helper.
fn lab_f_inv(t: f64) -> f64 {
    const DELTA: f64 = 6.0 / 29.0;
    if t > DELTA {
        t * t * t
    } else {
        3.0 * DELTA * DELTA * (t - 4.0 / 29.0)
    }
}

/// Convert CIELAB to sRGB (u8 triplet), clamping out-of-gamut values.
fn lab_to_rgb(lab: Lab) -> (u8, u8, u8) {
    let fy = (lab.l + 16.0) / 116.0;
    let fx = lab.a / 500.0 + fy;
    let fz = fy - lab.b / 200.0;

    let x = XN * lab_f_inv(fx);
    let y = YN * lab_f_inv(fy);
    let z = ZN * lab_f_inv(fz);

    // XYZ to linear sRGB via the inverse 3x3 matrix.
    let lr = 3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z;
    let lg = -0.969_266_0 * x + 1.876_010_8 * y + 0.041_556_0 * z;
    let lb = 0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z;

    let r = (linear_to_srgb(lr.clamp(0.0, 1.0)) * 255.0).round() as u8;
    let g = (linear_to_srgb(lg.clamp(0.0, 1.0)) * 255.0).round() as u8;
    let b = (linear_to_srgb(lb.clamp(0.0, 1.0)) * 255.0).round() as u8;

    (r, g, b)
}

/// Linear interpolation in CIELAB space.
fn lerp_lab(t: f64, a: Lab, b: Lab) -> Lab {
    Lab {
        l: a.l + t * (b.l - a.l),
        a: a.a + t * (b.a - a.a),
        b: a.b + t * (b.b - a.b),
    }
}

/// Generates a full 256-color palette from a color scheme.
///
/// - Indices 0--15: the scheme's base16 palette colors
/// - Indices 16--231: 6x6x6 color cube via trilinear CIELAB interpolation
///   from the 8 base colors (bg, red, green, yellow, blue, magenta, cyan, fg)
/// - Indices 232--255: 24-step grayscale ramp from bg to fg
///
/// For light themes (fg darker than bg in CIELAB L*), the cube corners
/// are swapped so index 16 remains dark and 231 remains light, matching
/// the default palette's semantics.
pub(crate) fn generate_256_palette(scheme: &ColorScheme) -> [(u8, u8, u8); 256] {
    let mut palette = [(0u8, 0u8, 0u8); 256];

    // Indices 0--15: base16 colors.
    for (i, hex) in scheme.palette.iter().enumerate() {
        palette[i] = (hex.r, hex.g, hex.b);
    }

    // The 8 cube corners in LAB space:
    // [0]=bg, [1]=red, [2]=green, [3]=yellow,
    // [4]=blue, [5]=magenta, [6]=cyan, [7]=fg
    let mut base8 = [
        rgb_to_lab(
            scheme.background.r,
            scheme.background.g,
            scheme.background.b,
        ),
        rgb_to_lab(
            scheme.palette[1].r,
            scheme.palette[1].g,
            scheme.palette[1].b,
        ),
        rgb_to_lab(
            scheme.palette[2].r,
            scheme.palette[2].g,
            scheme.palette[2].b,
        ),
        rgb_to_lab(
            scheme.palette[3].r,
            scheme.palette[3].g,
            scheme.palette[3].b,
        ),
        rgb_to_lab(
            scheme.palette[4].r,
            scheme.palette[4].g,
            scheme.palette[4].b,
        ),
        rgb_to_lab(
            scheme.palette[5].r,
            scheme.palette[5].g,
            scheme.palette[5].b,
        ),
        rgb_to_lab(
            scheme.palette[6].r,
            scheme.palette[6].g,
            scheme.palette[6].b,
        ),
        rgb_to_lab(
            scheme.foreground.r,
            scheme.foreground.g,
            scheme.foreground.b,
        ),
    ];

    // Light theme detection: if fg is darker than bg in LAB L*, swap
    // cube corners so index 16 stays dark and 231 stays light (compatible mode).
    let is_light = base8[7].l < base8[0].l;
    if is_light {
        base8.swap(0, 7);
    }

    // Indices 16--231: 6x6x6 color cube via trilinear interpolation.
    for r in 0..6u8 {
        let rt = r as f64 / 5.0;
        let c0 = lerp_lab(rt, base8[0], base8[1]);
        let c1 = lerp_lab(rt, base8[2], base8[3]);
        let c2 = lerp_lab(rt, base8[4], base8[5]);
        let c3 = lerp_lab(rt, base8[6], base8[7]);
        for g in 0..6u8 {
            let gt = g as f64 / 5.0;
            let c4 = lerp_lab(gt, c0, c1);
            let c5 = lerp_lab(gt, c2, c3);
            for b in 0..6u8 {
                let bt = b as f64 / 5.0;
                let c6 = lerp_lab(bt, c4, c5);
                let idx = 16 + 36 * r as usize + 6 * g as usize + b as usize;
                palette[idx] = lab_to_rgb(c6);
            }
        }
    }

    // Indices 232--255: 24-step grayscale ramp from bg to fg.
    for i in 0..24u8 {
        let t = (i as f64 + 1.0) / 25.0;
        let lab = lerp_lab(t, base8[0], base8[7]);
        palette[232 + i as usize] = lab_to_rgb(lab);
    }

    palette
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color_scheme::bundled_color_schemes;

    #[test]
    fn srgb_lab_round_trip() {
        let cases: &[(u8, u8, u8)] = &[
            (0, 0, 0),
            (255, 255, 255),
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (128, 128, 128),
            (30, 30, 46),    // Catppuccin Mocha bg
            (205, 214, 244), // Catppuccin Mocha fg
        ];
        for &(r, g, b) in cases {
            let lab = rgb_to_lab(r, g, b);
            let (rr, gg, bb) = lab_to_rgb(lab);
            assert!(
                (r as i16 - rr as i16).unsigned_abs() <= 1
                    && (g as i16 - gg as i16).unsigned_abs() <= 1
                    && (b as i16 - bb as i16).unsigned_abs() <= 1,
                "round-trip failed for ({r},{g},{b}) -> ({rr},{gg},{bb})"
            );
        }
    }

    #[test]
    fn black_has_zero_lightness() {
        let lab = rgb_to_lab(0, 0, 0);
        assert!(lab.l.abs() < 0.01, "black L* should be ~0, got {}", lab.l);
    }

    #[test]
    fn white_has_full_lightness() {
        let lab = rgb_to_lab(255, 255, 255);
        assert!(
            (lab.l - 100.0).abs() < 0.1,
            "white L* should be ~100, got {}",
            lab.l
        );
    }

    #[test]
    fn palette_has_256_entries() {
        let mocha = bundled_color_schemes()
            .get("catppuccin-mocha")
            .expect("catppuccin-mocha should be bundled");
        let palette = generate_256_palette(mocha);
        assert_eq!(palette.len(), 256);
    }

    #[test]
    fn palette_base16_matches_scheme() {
        let mocha = bundled_color_schemes()
            .get("catppuccin-mocha")
            .expect("catppuccin-mocha should be bundled");
        let palette = generate_256_palette(mocha);
        for (i, hex) in mocha.palette.iter().enumerate() {
            assert_eq!(
                palette[i],
                (hex.r, hex.g, hex.b),
                "palette[{i}] should match scheme palette"
            );
        }
    }

    #[test]
    fn grayscale_ramp_monotonic_lightness() {
        let mocha = bundled_color_schemes()
            .get("catppuccin-mocha")
            .expect("catppuccin-mocha should be bundled");
        let palette = generate_256_palette(mocha);
        let mut prev_l = f64::NEG_INFINITY;
        for (i, &(r, g, b)) in palette.iter().enumerate().skip(232) {
            let lab = rgb_to_lab(r, g, b);
            assert!(
                lab.l >= prev_l - 0.01,
                "grayscale ramp not monotonic at index {i}: L*={} < prev L*={prev_l}",
                lab.l
            );
            prev_l = lab.l;
        }
    }

    #[test]
    fn cube_corners_are_base_colors() {
        let mocha = bundled_color_schemes()
            .get("catppuccin-mocha")
            .expect("catppuccin-mocha should be bundled");
        let palette = generate_256_palette(mocha);

        // Index 16 = (R=0, G=0, B=0) -> bg
        let bg = (mocha.background.r, mocha.background.g, mocha.background.b);
        assert_eq!(palette[16], bg, "cube corner (0,0,0) should be bg");

        // Index 231 = (R=5, G=5, B=5) -> fg
        let fg = (mocha.foreground.r, mocha.foreground.g, mocha.foreground.b);
        let (r231, g231, b231) = palette[231];
        assert!(
            (r231 as i16 - fg.0 as i16).unsigned_abs() <= 1
                && (g231 as i16 - fg.1 as i16).unsigned_abs() <= 1
                && (b231 as i16 - fg.2 as i16).unsigned_abs() <= 1,
            "cube corner (5,5,5) should be ~fg: got ({r231},{g231},{b231}), expected {fg:?}"
        );
    }

    #[test]
    fn light_theme_swaps_cube_corners() {
        let light = bundled_color_schemes()
            .get("catppuccin-latte")
            .expect("catppuccin-latte should be bundled");
        let palette = generate_256_palette(light);

        // For light themes, index 16 should be dark (fg-ish) and 231 light (bg-ish).
        let lab16 = rgb_to_lab(palette[16].0, palette[16].1, palette[16].2);
        let lab231 = rgb_to_lab(palette[231].0, palette[231].1, palette[231].2);
        assert!(
            lab16.l < lab231.l,
            "light theme: index 16 (L*={}) should be darker than 231 (L*={})",
            lab16.l,
            lab231.l
        );
    }

    #[test]
    fn all_bundled_schemes_generate_without_panic() {
        for (name, scheme) in bundled_color_schemes() {
            let palette = generate_256_palette(scheme);
            assert_eq!(
                palette.len(),
                256,
                "scheme {name} should produce 256 colors"
            );
        }
    }
}
