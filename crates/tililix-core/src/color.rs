//! sRGB, OKLab and WCAG maths on colours whose channels are in `0.0..=1.0`.

/// One sRGB channel to linear light (IEC 61966-2-1).
pub fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// One linear-light channel to sRGB; not clamped.
pub fn linear_to_srgb(c: f64) -> f64 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB to OKLab `(L, a, b)` (Björn Ottosson's matrices).
pub fn srgb_to_oklab(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);

    let l_ = 0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb;
    let m_ = 0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb;
    let s_ = 0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb;

    let l_c = l_.cbrt();
    let m_c = m_.cbrt();
    let s_c = s_.cbrt();

    (
        0.2104542553 * l_c + 0.7936177850 * m_c - 0.0040720468 * s_c,
        1.9779984951 * l_c - 2.4285922050 * m_c + 0.4505937099 * s_c,
        0.0259040371 * l_c + 0.7827717662 * m_c - 0.8086757660 * s_c,
    )
}

/// OKLab to linear-light sRGB, unclamped: a channel outside `0..=1` means the
/// colour is out of gamut.
pub fn oklab_to_linear_srgb(l: f64, a: f64, ob: f64) -> (f64, f64, f64) {
    let l_c = l + 0.3963377774 * a + 0.2158037573 * ob;
    let m_c = l - 0.1055613458 * a - 0.0638541728 * ob;
    let s_c = l - 0.0894841775 * a - 1.2914855480 * ob;

    let l_ = l_c * l_c * l_c;
    let m_ = m_c * m_c * m_c;
    let s_ = s_c * s_c * s_c;

    (
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    )
}

/// OKLab to sRGB, each channel clamped to `0..=1` (no hue-preserving gamut
/// mapping; see `accent` for that).
pub fn oklab_to_srgb(l: f64, a: f64, ob: f64) -> (f64, f64, f64) {
    let (r, g, b) = oklab_to_linear_srgb(l, a, ob);
    (
        linear_to_srgb(r).clamp(0.0, 1.0),
        linear_to_srgb(g).clamp(0.0, 1.0),
        linear_to_srgb(b).clamp(0.0, 1.0),
    )
}

/// WCAG 2 relative luminance of an sRGB colour: 0 for black, 1 for white.
pub fn relative_luminance(r: f64, g: f64, b: f64) -> f64 {
    0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
}

/// Whether white text reads better than black on this background (luminance
/// below 0.179, the point where both reach the same WCAG contrast).
pub fn is_dark_background(r: f64, g: f64, b: f64) -> bool {
    relative_luminance(r, g, b) < 0.179
}

/// WCAG 2 contrast ratio, `1.0..=21.0`, independent of argument order.
pub fn contrast_ratio(a: (f64, f64, f64), b: (f64, f64, f64)) -> f64 {
    let la = relative_luminance(a.0, a.1, a.2);
    let lb = relative_luminance(b.0, b.1, b.2);
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn luminance_matches_wcag() {
        assert!(close(relative_luminance(1.0, 1.0, 1.0), 1.0));
        assert!(close(relative_luminance(0.0, 0.0, 0.0), 0.0));
        assert!(close(
            relative_luminance(0.5, 0.5, 0.5),
            0.214_041_140_482_232_55
        ));
    }

    #[test]
    fn darkness_threshold_is_unchanged() {
        // 0.179 luminance is the boundary the renderer always used.
        assert!(is_dark_background(0.0, 0.0, 0.0));
        assert!(is_dark_background(40.0 / 255.0, 42.0 / 255.0, 54.0 / 255.0)); // Dracula
        assert!(!is_dark_background(1.0, 1.0, 1.0));
        assert!(!is_dark_background(0.5, 0.5, 0.5)); // 0.214
    }

    #[test]
    fn contrast_is_symmetric_and_spans_one_to_twenty_one() {
        let (white, black) = ((1.0, 1.0, 1.0), (0.0, 0.0, 0.0));
        assert!(close(contrast_ratio(white, black), 21.0));
        assert!(close(contrast_ratio(black, white), 21.0));
        assert!(close(contrast_ratio(white, white), 1.0));
    }

    #[test]
    fn oklab_round_trips_and_clamps() {
        for (r, g, b) in [(0.2, 0.4, 0.6), (1.0, 0.0, 0.0), (0.9, 0.9, 0.1)] {
            let (l, a, ob) = srgb_to_oklab(r, g, b);
            let (r2, g2, b2) = oklab_to_srgb(l, a, ob);
            assert!(close(r, r2) && close(g, g2) && close(b, b2), "{r} {g} {b}");
        }
        let (l, _, _) = srgb_to_oklab(1.0, 1.0, 1.0);
        assert!((l - 1.0).abs() < 1e-4);
        // Far outside sRGB: the clamped form stays in range, the linear one does not.
        let (r, g, b) = oklab_to_srgb(0.7, 0.4, 0.0);
        assert!([r, g, b].iter().all(|c| (0.0..=1.0).contains(c)));
        let (lr, lg, lb) = oklab_to_linear_srgb(0.7, 0.4, 0.0);
        assert!([lr, lg, lb].iter().any(|c| !(0.0..=1.0).contains(c)));
    }
}
