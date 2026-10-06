//! The colour of Tililix's own UI text (menus, dialogs, popovers) in a
//! scheme, and the surfaces that text is painted on.
//!
//! A scheme's foreground is tuned for its terminal, not for chrome: some are
//! strongly tinted (gruvbox's beige), some are faint (solarized's grey-teal).
//! UI text keeps the foreground's hue as a subtle tint but is held to fixed
//! contrast targets. GTK-free; terminal text never goes through here.

use crate::accent::{composite, in_gamut, oklab, reach_contrast, unit, Rgb};
use crate::color::{contrast_ratio, is_dark_background};

/// OKLCH chroma UI text keeps at most: enough to tint it, not to colour it.
pub const UI_TEXT_MAX_CHROMA: f64 = 0.03;

/// WCAG contrast primary UI text keeps on every surface it sits on (AAA).
pub const UI_TEXT_MIN_CONTRAST: f64 = 7.0;

/// WCAG contrast dimmed UI text keeps once composited at its opacity (AA).
pub const UI_DIM_MIN_CONTRAST: f64 = 4.5;

/// libadwaita's own `--dim-opacity`; dimmed text is never fainter.
pub const UI_DIM_MIN_OPACITY: f64 = 0.55;

/// How far popovers and dialogs move from the scheme background, away from
/// black on a dark scheme and toward it on a light one.
pub const RAISED_SHIFT: f64 = 0.06;

/// How far a dialog's header bar moves from the scheme background, like
/// [`RAISED_SHIFT`].
pub const HEADER_SHIFT: f64 = 0.03;

/// How far list views move from the scheme background, the opposite way to
/// [`RAISED_SHIFT`].
pub const VIEW_SHIFT: f64 = 0.02;

/// Opacity of the white card fill on a dark scheme.
pub const CARD_ALPHA_DARK: f64 = 0.08;

/// Opacity of the white card fill on a light scheme.
pub const CARD_ALPHA_LIGHT: f64 = 0.8;

/// UI text for one scheme: `fg` for labels, and the `--dim-opacity` at which
/// `fg` still reads as secondary text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiText {
    pub fg: Rgb,
    /// In `UI_DIM_MIN_OPACITY..=1.0`, a whole hundredth.
    pub dim_opacity: f64,
}

/// The opaque colours popovers and dialogs paint under text, derived from a
/// scheme background exactly as the stylesheet writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiSurfaces {
    pub dark: bool,
    /// The scheme background (`--window-bg-color`).
    pub window: Rgb,
    /// Popover and dialog sheets.
    pub raised: Rgb,
    /// A dialog's header bar.
    pub header: Rgb,
    /// List views.
    pub view: Rgb,
    /// The translucent card fill over [`UiSurfaces::raised`].
    pub card: Rgb,
}

impl UiSurfaces {
    /// Every surface, for [`ui_text`].
    pub fn all(&self) -> [Rgb; 5] {
        [self.window, self.raised, self.header, self.view, self.card]
    }

    /// The card fill's opacity over white, as the stylesheet writes it.
    pub fn card_alpha(&self) -> f64 {
        if self.dark {
            CARD_ALPHA_DARK
        } else {
            CARD_ALPHA_LIGHT
        }
    }
}

/// The surfaces of a scheme whose background is `background`.
pub fn ui_surfaces(background: Rgb) -> UiSurfaces {
    let (r, g, b) = unit(background);
    let dark = is_dark_background(r, g, b);
    // Truncated to bytes, as the stylesheet writes them.
    let shifted = |lighten: bool, amount: f64| {
        let shift = |c: f64| {
            let c = if lighten { c + amount } else { c - amount };
            (c.clamp(0.0, 1.0) * 255.0) as u8
        };
        (shift(r), shift(g), shift(b))
    };
    let raised = shifted(dark, RAISED_SHIFT);
    let card_alpha = if dark {
        CARD_ALPHA_DARK
    } else {
        CARD_ALPHA_LIGHT
    };
    let (cr, cg, cb) = composite((255, 255, 255), raised, card_alpha);
    let byte = |c: f64| (c * 255.0).round() as u8;
    UiSurfaces {
        dark,
        window: background,
        raised,
        header: shifted(dark, HEADER_SHIFT),
        view: shifted(!dark, VIEW_SHIFT),
        card: (byte(cr), byte(cg), byte(cb)),
    }
}

/// UI text for a scheme `foreground` over `surfaces`: the foreground with its
/// OKLCH chroma capped at [`UI_TEXT_MAX_CHROMA`] (hue and lightness kept),
/// then moved in lightness toward black or white, no further than needed,
/// until it has [`UI_TEXT_MIN_CONTRAST`] on every surface. The dim opacity is
/// the lowest hundredth from [`UI_DIM_MIN_OPACITY`] up at which `fg` over each
/// surface keeps [`UI_DIM_MIN_CONTRAST`]; 1.0 when none does.
pub fn ui_text(foreground: Rgb, surfaces: &[Rgb]) -> UiText {
    let (l, a, b) = oklab(foreground);
    let chroma = a.hypot(b);
    let tinted = if chroma <= UI_TEXT_MAX_CHROMA {
        foreground
    } else {
        let k = UI_TEXT_MAX_CHROMA / chroma;
        in_gamut(l, a * k, b * k)
    };
    let fg = reach_contrast(tinted, surfaces, UI_TEXT_MIN_CONTRAST);
    let holds = |alpha: f64| {
        surfaces
            .iter()
            .all(|s| contrast_ratio(composite(fg, *s, alpha), unit(*s)) >= UI_DIM_MIN_CONTRAST)
    };
    let floor = (UI_DIM_MIN_OPACITY * 100.0).round() as u32;
    let dim_opacity = (floor..=100)
        .map(|hundredths| f64::from(hundredths) / 100.0)
        .find(|&alpha| holds(alpha))
        .unwrap_or(1.0);
    UiText { fg, dim_opacity }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accent::{chroma, tests::bundled};

    fn hex(c: crate::HexColor) -> Rgb {
        (c.r, c.g, c.b)
    }

    fn contrast(a: Rgb, b: Rgb) -> f64 {
        contrast_ratio(unit(a), unit(b))
    }

    fn of(slug: &str) -> (Rgb, UiText, UiSurfaces) {
        let s = &crate::color_scheme::bundled_color_schemes()[slug];
        let surfaces = ui_surfaces(hex(s.background));
        (
            hex(s.foreground),
            ui_text(hex(s.foreground), &surfaces.all()),
            surfaces,
        )
    }

    #[test]
    fn surfaces_match_the_stylesheet_bytes() {
        // A dark background lifts popovers by 0.06 (16 → 31, truncated as
        // the stylesheet does), drops views by 0.02, and the card is 8 %
        // white over the popover.
        let dark = ui_surfaces((16, 16, 16));
        assert!(dark.dark);
        assert_eq!(dark.window, (16, 16, 16));
        assert_eq!(dark.raised, (31, 31, 31));
        assert_eq!(dark.header, (23, 23, 23));
        assert_eq!(dark.view, (10, 10, 10));
        assert_eq!(dark.card, (49, 49, 49));
        let light = ui_surfaces((250, 250, 250));
        assert!(!light.dark);
        assert_eq!(light.raised, (234, 234, 234));
        assert_eq!(light.view, (255, 255, 255));
        assert_eq!(light.card_alpha(), CARD_ALPHA_LIGHT);
    }

    #[test]
    fn every_bundled_theme_gets_legible_lightly_tinted_text() {
        for (slug, s) in bundled() {
            let surfaces = ui_surfaces(hex(s.background));
            let text = ui_text(hex(s.foreground), &surfaces.all());
            assert!(
                chroma(text.fg) <= UI_TEXT_MAX_CHROMA + 0.003,
                "{slug}: chroma {}",
                chroma(text.fg)
            );
            assert!(
                (UI_DIM_MIN_OPACITY..=1.0).contains(&text.dim_opacity),
                "{slug}: {}",
                text.dim_opacity
            );
            for surface in surfaces.all() {
                let c = contrast(text.fg, surface);
                assert!(c >= UI_TEXT_MIN_CONTRAST, "{slug} on {surface:?}: {c}");
                let dim =
                    contrast_ratio(composite(text.fg, surface, text.dim_opacity), unit(surface));
                assert!(
                    dim >= UI_DIM_MIN_CONTRAST,
                    "{slug} dim on {surface:?}: {dim}"
                );
            }
        }
    }

    #[test]
    fn the_dim_opacity_is_the_lowest_that_holds() {
        for (slug, s) in bundled() {
            let surfaces = ui_surfaces(hex(s.background)).all();
            let text = ui_text(hex(s.foreground), &surfaces);
            assert_eq!(
                (text.dim_opacity * 100.0).round() / 100.0,
                text.dim_opacity,
                "{slug}: a whole hundredth"
            );
            if text.dim_opacity > UI_DIM_MIN_OPACITY {
                let lower = text.dim_opacity - 0.01;
                assert!(
                    surfaces
                        .iter()
                        .any(|s| contrast_ratio(composite(text.fg, *s, lower), unit(*s))
                            < UI_DIM_MIN_CONTRAST),
                    "{slug}: {lower} would do"
                );
            }
        }
    }

    #[test]
    fn gruvbox_dark_loses_its_beige() {
        let (raw, text, _) = of("gruvbox-dark");
        assert!(chroma(raw) > 0.04, "{}", chroma(raw));
        assert!(chroma(text.fg) <= UI_TEXT_MAX_CHROMA + 0.003);
        let hue = |c: Rgb| {
            let (_, a, b) = oklab(c);
            b.atan2(a).to_degrees()
        };
        assert!((hue(text.fg) - hue(raw)).abs() < 5.0, "hue kept");
    }

    #[test]
    fn solarized_dark_is_lightened() {
        let (raw, text, surfaces) = of("solarized-dark");
        assert!(contrast(raw, surfaces.raised) < UI_TEXT_MIN_CONTRAST);
        assert!(oklab(text.fg).0 > oklab(raw).0);
        assert!(
            text.dim_opacity > UI_DIM_MIN_OPACITY,
            "{}",
            text.dim_opacity
        );
    }

    #[test]
    fn a_neutral_legible_foreground_is_kept() {
        let (raw, text, _) = of("dracula");
        assert!(chroma(raw) <= UI_TEXT_MAX_CHROMA);
        assert_eq!(text.fg, raw);
        let white = ui_text((255, 255, 255), &ui_surfaces((0, 0, 0)).all());
        assert_eq!(white.fg, (255, 255, 255));
        assert_eq!(white.dim_opacity, UI_DIM_MIN_OPACITY);
    }
}
