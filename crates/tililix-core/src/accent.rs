//! The accent colour of a colour scheme: one hue for attention marks, toasts,
//! the text selection and the window's libadwaita accent.
//!
//! GTK-free. The desktop's own accent ("System") has no scheme to derive
//! from, so callers handle it before reaching [`derive_accent`].

use crate::color::{
    contrast_ratio, is_dark_background, linear_to_srgb, oklab_to_linear_srgb, srgb_to_oklab,
};
use crate::color_scheme::ColorScheme;
use crate::HexColor;

/// An sRGB colour, 8 bits per channel.
pub type Rgb = (u8, u8, u8);

/// OKLCH chroma below which a cursor or blue reads as grey, so Auto skips it.
/// The value sits in the gap between the most colourful rejected bundled
/// cursor (rose-pine, 0.030) and the least colourful kept one
/// (everforest-dark, 0.0405).
pub const MIN_ACCENT_CHROMA: f64 = 0.035;

/// libadwaita's default blue, for schemes with no colourful candidate.
pub const FALLBACK_ACCENT: Rgb = (0x35, 0x84, 0xe4);

/// WCAG contrast a fill keeps against its scheme's background (the non-text
/// UI threshold). Black or white always reach it (≥ 4.58:1 on any colour).
pub const MIN_FILL_CONTRAST: f64 = 3.0;

/// OKLab lightness the standalone accent reaches on a dark background.
pub const STANDALONE_DARK_MIN_L: f64 = 0.85;

/// OKLab lightness the standalone accent stays under on a light background.
pub const STANDALONE_LIGHT_MAX_L: f64 = 0.5;

/// Bisection steps for lightness and chroma: 2^-24 of the range is far below
/// one 8-bit step.
const BISECT_STEPS: u32 = 24;

/// Slack on the sRGB gamut test, for the matrices' rounding.
const GAMUT_EPS: f64 = 1e-9;

/// Where an accent's hue comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccentSource {
    /// The scheme's cursor, else its blue (palette 4), else its bright blue
    /// (palette 12): the first with chroma ≥ [`MIN_ACCENT_CHROMA`]; else
    /// [`FALLBACK_ACCENT`].
    Auto,
    /// Palette entry `0..16`; an index past the palette yields [`FALLBACK_ACCENT`].
    Ansi(usize),
}

/// Text drawn on an accent fill (libadwaita's `--accent-fg-color`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnFill {
    White,
    /// 80 % black, as libadwaita writes it for light accents.
    DarkTranslucent,
}

impl OnFill {
    /// The CSS value.
    pub fn css(self) -> &'static str {
        match self {
            Self::White => "white",
            Self::DarkTranslucent => "rgba(0,0,0,0.8)",
        }
    }
}

/// One scheme's accent. `fill` keeps ≥ [`MIN_FILL_CONTRAST`] against the
/// scheme background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accent {
    /// Buttons, marks, tints and the selection (`--accent-bg-color`).
    pub fill: Rgb,
    pub on_fill: OnFill,
    /// The accent used as text or an outline on the scheme background
    /// (`--accent-color`).
    pub standalone: Rgb,
}

/// The accent `source` gives in `scheme`. The source colour is kept as is
/// unless it is under 3:1 against the background. Only then is its OKLab
/// lightness moved toward black or white (whichever contrasts more with the
/// background), keeping hue and losing chroma only where sRGB requires.
pub fn derive_accent(scheme: &ColorScheme, source: AccentSource) -> Accent {
    let background = hex(scheme.background);
    let raw = match source {
        AccentSource::Auto => auto_source(scheme),
        AccentSource::Ansi(i) => scheme.palette.get(i).map_or(FALLBACK_ACCENT, |c| hex(*c)),
    };
    let fill = with_contrast(raw, background);
    Accent {
        fill,
        on_fill: on_fill(fill),
        standalone: standalone(fill, background),
    }
}

/// Selection overlay opacity when the selected text stays legible under it.
pub const SELECTION_ALPHA: f64 = 0.3;

/// Lowest selection opacity: below it a selection is hard to see at all.
pub const SELECTION_ALPHA_FLOOR: f64 = 0.15;

/// WCAG AA text contrast; the target for themes that themselves exceed it.
pub const MIN_SELECTION_CONTRAST: f64 = 4.5;

/// Share of a theme's own fg/bg contrast that selected text must keep, so
/// low-contrast themes are held to their own design rather than to WCAG AA.
/// Every bundled theme and accent pick keeps at least this much at
/// [`SELECTION_ALPHA_FLOOR`].
pub const SELECTION_CONTRAST_SHARE: f64 = 0.7;

/// Contrast selected text must keep: WCAG AA, or 70 % of the theme's own
/// text contrast when that is lower.
pub fn selection_contrast_target(foreground: Rgb, background: Rgb) -> f64 {
    let own = contrast_ratio(unit(foreground), unit(background));
    MIN_SELECTION_CONTRAST.min(SELECTION_CONTRAST_SHARE * own)
}

/// Opacity of an `overlay` selection on `background`: the highest, in 0.01
/// steps from [`SELECTION_ALPHA`] down to [`SELECTION_ALPHA_FLOOR`], under
/// which `foreground` keeps [`selection_contrast_target`]; the floor when
/// none does. Works for any overlay, context and System colours included.
pub fn selection_alpha(foreground: Rgb, background: Rgb, overlay: Rgb) -> f64 {
    let fg = unit(foreground);
    let target = selection_contrast_target(foreground, background);
    let top = (SELECTION_ALPHA * 100.0).round() as u32;
    let floor = (SELECTION_ALPHA_FLOOR * 100.0).round() as u32;
    (floor..=top)
        .rev()
        .map(|hundredths| f64::from(hundredths) / 100.0)
        .find(|&alpha| contrast_ratio(fg, composite(overlay, background, alpha)) >= target)
        .unwrap_or(SELECTION_ALPHA_FLOOR)
}

/// `over` at `alpha` on opaque `under`, blended in gamma-encoded sRGB as
/// Cairo and CSS do. Channels in `0..=1`.
pub fn composite(over: Rgb, under: Rgb, alpha: f64) -> (f64, f64, f64) {
    let (o, u) = (unit(over), unit(under));
    let mix = |o: f64, u: f64| o * alpha + u * (1.0 - alpha);
    (mix(o.0, u.0), mix(o.1, u.1), mix(o.2, u.2))
}

fn hex(c: HexColor) -> Rgb {
    (c.r, c.g, c.b)
}

pub(crate) fn unit((r, g, b): Rgb) -> (f64, f64, f64) {
    (
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
    )
}

pub(crate) fn oklab(rgb: Rgb) -> (f64, f64, f64) {
    let (r, g, b) = unit(rgb);
    srgb_to_oklab(r, g, b)
}

pub(crate) fn chroma(rgb: Rgb) -> f64 {
    let (_, a, b) = oklab(rgb);
    a.hypot(b)
}

/// OKLCH `(lightness, hue in degrees 0..360, chroma)` of `rgb`.
pub(crate) fn oklch(rgb: Rgb) -> (f64, f64, f64) {
    let (l, a, b) = oklab(rgb);
    (l, b.atan2(a).to_degrees().rem_euclid(360.0), a.hypot(b))
}

/// The colour at OKLCH `(l, hue°, c)`, chroma reduced only as far as sRGB needs.
pub(crate) fn from_oklch(l: f64, hue: f64, c: f64) -> Rgb {
    let (sin, cos) = hue.to_radians().sin_cos();
    in_gamut(l, c * cos, c * sin)
}

fn auto_source(scheme: &ColorScheme) -> Rgb {
    [scheme.cursor, scheme.palette[4], scheme.palette[12]]
        .into_iter()
        .map(hex)
        .find(|c| chroma(*c) >= MIN_ACCENT_CHROMA)
        .unwrap_or(FALLBACK_ACCENT)
}

fn with_contrast(source: Rgb, background: Rgb) -> Rgb {
    let fill = reach_contrast(source, &[background], MIN_FILL_CONTRAST);
    debug_assert!(
        contrast_ratio(unit(fill), unit(background)) >= MIN_FILL_CONTRAST,
        "black or white always reach 3:1"
    );
    fill
}

/// `source` unchanged when it has `target` contrast against every surface;
/// else its OKLab lightness moved, no further than needed, toward black or
/// white (whichever contrasts more with the worst surface), keeping hue. When
/// even black or white falls short, that end is returned.
pub(crate) fn reach_contrast(source: Rgb, surfaces: &[Rgb], target: f64) -> Rgb {
    let worst = |c: (f64, f64, f64)| {
        surfaces
            .iter()
            .map(|s| contrast_ratio(c, unit(*s)))
            .fold(f64::INFINITY, f64::min)
    };
    let passes = |c: Rgb| worst(unit(c)) >= target;
    if passes(source) {
        return source;
    }
    let (l, a, b) = oklab(source);
    let toward_white = worst((1.0, 1.0, 1.0)) >= worst((0.0, 0.0, 0.0));
    let (mut fails, mut holds) = (l, if toward_white { 1.0 } else { 0.0 });
    for _ in 0..BISECT_STEPS {
        let mid = (fails + holds) / 2.0;
        if passes(in_gamut(mid, a, b)) {
            holds = mid;
        } else {
            fails = mid;
        }
    }
    in_gamut(holds, a, b)
}

/// The OKLab colour at lightness `l` with the hue of `(a, b)`, chroma scaled
/// down only as far as sRGB needs.
pub(crate) fn in_gamut(l: f64, a: f64, b: f64) -> Rgb {
    let l = l.clamp(0.0, 1.0);
    let fits = |k: f64| {
        let (r, g, bl) = oklab_to_linear_srgb(l, a * k, b * k);
        [r, g, bl]
            .iter()
            .all(|c| (-GAMUT_EPS..=1.0 + GAMUT_EPS).contains(c))
    };
    let k = if fits(1.0) {
        1.0
    } else {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..BISECT_STEPS {
            let mid = (lo + hi) / 2.0;
            if fits(mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    };
    let (r, g, bl) = oklab_to_linear_srgb(l, a * k, b * k);
    let byte = |c: f64| (linear_to_srgb(c.clamp(0.0, 1.0)) * 255.0).round() as u8;
    (byte(r), byte(g), byte(bl))
}

/// White unless 80 % black over `fill` contrasts more; a tie goes to white.
fn on_fill(fill: Rgb) -> OnFill {
    let f = unit(fill);
    let white = contrast_ratio((1.0, 1.0, 1.0), f);
    let dark = contrast_ratio(composite((0, 0, 0), fill, 0.8), f);
    if white >= dark {
        OnFill::White
    } else {
        OnFill::DarkTranslucent
    }
}

/// The fill with its lightness clamped for text on `background`: at least
/// [`STANDALONE_DARK_MIN_L`] on a dark one, at most
/// [`STANDALONE_LIGHT_MAX_L`] on a light one. Unchanged when already in range.
fn standalone(fill: Rgb, background: Rgb) -> Rgb {
    let (l, a, b) = oklab(fill);
    let (r, g, bl) = unit(background);
    let target = if is_dark_background(r, g, bl) {
        l.max(STANDALONE_DARK_MIN_L)
    } else {
        l.min(STANDALONE_LIGHT_MAX_L)
    };
    if target == l {
        fill
    } else {
        in_gamut(target, a, b)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::color::contrast_ratio;
    use crate::HexColor;

    pub(crate) fn bundled() -> Vec<(&'static String, &'static ColorScheme)> {
        let mut all: Vec<_> = crate::color_scheme::bundled_color_schemes()
            .iter()
            .collect();
        all.sort_by(|a, b| a.0.cmp(b.0));
        assert_eq!(
            all.len(),
            44,
            "the tables below were computed for 44 themes"
        );
        all
    }

    fn scheme(slug: &str) -> &'static ColorScheme {
        &crate::color_scheme::bundled_color_schemes()[slug]
    }

    /// Auto and every pick the setting offers.
    fn sources() -> Vec<AccentSource> {
        std::iter::once(AccentSource::Auto)
            .chain([1, 2, 3, 4, 5, 6, 9, 10, 11, 12, 13, 14].map(AccentSource::Ansi))
            .collect()
    }

    fn hue(rgb: Rgb) -> f64 {
        let (_, a, b) = oklab(rgb);
        b.atan2(a).to_degrees()
    }

    /// Bundled themes whose cursor is too grey, so Auto takes palette 4.
    const CURSOR_TOO_GREY: [&str; 27] = [
        "ayu-dark",
        "ayu-light",
        "ayu-mirage",
        "base16-twilight-dark",
        "dracula",
        "everforest-light-medium",
        "github-dark",
        "github-light",
        "gruvbox-light",
        "kanagawa-light",
        "linux",
        "material",
        "monokai-dark",
        "monokai-pro",
        "nord",
        "one-dark",
        "one-light",
        "orchis",
        "palenight",
        "paper",
        "rose-pine",
        "rose-pine-moon",
        "selenized-light",
        "solarized-dark",
        "solarized-light",
        "tango",
        "yaru",
    ];

    #[test]
    fn auto_keeps_a_colourful_cursor_and_skips_a_grey_one() {
        let mut grey = Vec::new();
        for (slug, s) in bundled() {
            let picked = auto_source(s);
            if picked == hex(s.cursor) {
                assert!(chroma(picked) >= MIN_ACCENT_CHROMA, "{slug}");
            } else {
                assert_eq!(picked, hex(s.palette[4]), "{slug}: palette 4 is colourful");
                grey.push(slug.as_str());
            }
        }
        assert_eq!(grey, CURSOR_TOO_GREY);
    }

    #[test]
    fn dracula_falls_back_to_its_blue() {
        let accent = derive_accent(scheme("dracula"), AccentSource::Auto);
        assert_eq!(accent.fill, (0xbd, 0x93, 0xf9));
        assert_eq!(accent.on_fill, OnFill::DarkTranslucent);
    }

    #[test]
    fn a_monochrome_scheme_falls_back_to_libadwaita_blue() {
        let grey = |v| HexColor { r: v, g: v, b: v };
        let mono = ColorScheme {
            name: "mono".into(),
            display_name: "mono".into(),

            foreground: grey(255),
            background: grey(0),
            cursor: grey(200),
            palette: [grey(128); 16],
        };
        assert_eq!(
            derive_accent(&mono, AccentSource::Auto).fill,
            FALLBACK_ACCENT
        );
        assert_eq!(FALLBACK_ACCENT, (0x35, 0x84, 0xe4));
    }

    #[test]
    fn a_vivid_legible_cursor_is_returned_unchanged() {
        assert_eq!(
            derive_accent(scheme("synthwave-84"), AccentSource::Auto).fill,
            (0x03, 0xed, 0xf9)
        );
        assert_eq!(
            derive_accent(scheme("tokyo-night-day"), AccentSource::Auto).fill,
            (0x37, 0x60, 0xbf)
        );
        assert_eq!(
            derive_accent(scheme("tililix"), AccentSource::Auto).fill,
            (0xb4, 0xe1, 0xfd)
        );
        assert_eq!(
            derive_accent(scheme("tililix"), AccentSource::Ansi(4)).fill,
            (0x08, 0x83, 0xff)
        );
    }

    #[test]
    fn every_fill_reaches_three_to_one_and_only_moves_when_it_must() {
        let mut adjusted = 0;
        for (slug, s) in bundled() {
            let bg = unit(hex(s.background));
            for source in sources() {
                let raw = match source {
                    AccentSource::Auto => auto_source(s),
                    AccentSource::Ansi(i) => hex(s.palette[i]),
                };
                let fill = derive_accent(s, source).fill;
                let c = contrast_ratio(unit(fill), bg);
                assert!(c >= MIN_FILL_CONTRAST, "{slug} {source:?}: {c}");
                if fill != raw {
                    adjusted += 1;
                    assert!(
                        contrast_ratio(unit(raw), bg) < MIN_FILL_CONTRAST,
                        "{slug} {source:?}"
                    );
                    assert!(
                        c < 3.1,
                        "{slug} {source:?}: moved no further than needed, {c}"
                    );
                    if chroma(raw) > 0.02 && chroma(fill) > 0.02 {
                        let drift = (hue(fill) - hue(raw) + 540.0) % 360.0 - 180.0;
                        assert!(drift.abs() < 2.0, "{slug} {source:?}: hue kept, {drift}");
                    }
                }
            }
        }
        // 3 Auto fills (linux, orchis, yaru) and 78 ANSI picks (tililix-light repeats the 8 of ura).
        assert_eq!(adjusted, 81);
    }

    #[test]
    fn out_of_range_ansi_index_is_the_fallback() {
        assert_eq!(
            derive_accent(scheme("dracula"), AccentSource::Ansi(16)).fill,
            FALLBACK_ACCENT
        );
    }

    #[test]
    fn on_fill_takes_the_more_legible_text() {
        assert_eq!(on_fill((255, 255, 255)), OnFill::DarkTranslucent);
        assert_eq!(on_fill((0, 0, 0)), OnFill::White);
        assert_eq!(
            derive_accent(scheme("catppuccin-latte"), AccentSource::Auto).on_fill,
            OnFill::White
        );
        assert_eq!(
            derive_accent(scheme("tililix"), AccentSource::Auto).on_fill,
            OnFill::DarkTranslucent
        );
        assert_eq!(OnFill::White.css(), "white");
        assert_eq!(OnFill::DarkTranslucent.css(), "rgba(0,0,0,0.8)");
    }

    #[test]
    fn standalone_is_light_on_dark_schemes_and_dark_on_light_ones() {
        for (slug, s) in bundled() {
            let (r, g, b) = unit(hex(s.background));
            let dark = crate::color::is_dark_background(r, g, b);
            for source in sources() {
                let accent = derive_accent(s, source);
                let (fill_l, _, _) = oklab(accent.fill);
                let (l, _, _) = oklab(accent.standalone);
                if dark {
                    assert!(l >= STANDALONE_DARK_MIN_L - 0.005, "{slug} {source:?}: {l}");
                } else {
                    assert!(
                        l <= STANDALONE_LIGHT_MAX_L + 0.005,
                        "{slug} {source:?}: {l}"
                    );
                }
                let in_range = if dark {
                    fill_l >= STANDALONE_DARK_MIN_L
                } else {
                    fill_l <= STANDALONE_LIGHT_MAX_L
                };
                if in_range {
                    assert_eq!(accent.standalone, accent.fill, "{slug} {source:?}");
                }
            }
        }
        // Dracula's #bd93f9 is lifted to about #d8c0ff.
        let (l, _, _) = oklab(derive_accent(scheme("dracula"), AccentSource::Auto).standalone);
        assert!((0.845..0.86).contains(&l), "{l}");
    }

    #[test]
    fn selection_keeps_text_legible_relative_to_the_theme() {
        for (slug, s) in bundled() {
            let (fg, bg) = (hex(s.foreground), hex(s.background));
            let target = selection_contrast_target(fg, bg);
            for source in sources() {
                let fill = derive_accent(s, source).fill;
                let alpha = selection_alpha(fg, bg, fill);
                assert!(
                    (SELECTION_ALPHA_FLOOR..=SELECTION_ALPHA).contains(&alpha),
                    "{slug} {source:?}: {alpha}"
                );
                let kept = contrast_ratio(unit(fg), composite(fill, bg, alpha));
                assert!(
                    kept >= target,
                    "{slug} {source:?}: kept {kept}, target {target}"
                );
            }
        }
    }

    #[test]
    fn a_legible_scheme_gets_the_full_selection() {
        let s = scheme("dracula");
        let fill = derive_accent(s, AccentSource::Auto).fill;
        assert_eq!(
            selection_alpha(hex(s.foreground), hex(s.background), fill),
            SELECTION_ALPHA
        );
    }

    #[test]
    fn contrast_target_is_relative_for_low_contrast_themes() {
        let s = scheme("one-dark");
        let (fg, bg) = (hex(s.foreground), hex(s.background));
        let own = contrast_ratio(unit(fg), unit(bg));
        assert!((selection_contrast_target(fg, bg) - SELECTION_CONTRAST_SHARE * own).abs() < 1e-9);
        let d = scheme("dracula");
        assert_eq!(
            selection_contrast_target(hex(d.foreground), hex(d.background)),
            MIN_SELECTION_CONTRAST
        );
    }
}
