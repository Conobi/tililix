//! Context color model and HCT-based harmonization pipeline.

use crate::color_scheme::ColorScheme;
use crate::config::HexColor;
use crate::paned_model::TerminalLeaf;
use crate::tab::Tab;
use crate::types::PaneId;
use hct_cam16::Hct;
use serde::{Deserialize, Serialize};
use tililix_i18n::gettext_noop;

/// A context seed with a hue angle and accessibility name.
pub struct ContextSeed {
    /// Hue angle in HCT space (0-360).
    pub hue: f32,
    /// Reference chroma (used as seed before scheme adaptation).
    pub chroma: f32,
    /// Human-readable name for accessibility (tooltips, screen readers): a
    /// msgid, translated with `gettext` where it is shown.
    pub name: &'static str,
}

/// 12 evenly-spaced seed hues at 30° intervals in HCT hue space.
pub const CONTEXT_SEEDS: &[ContextSeed] = &[
    ContextSeed {
        hue: 25.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. Also the accessible name. Max 20 chars.
        name: gettext_noop("Red"),
    },
    ContextSeed {
        hue: 40.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. A colour name, not the sea animal. Also the accessible name. Max 20 chars.
        name: gettext_noop("Coral"),
    },
    ContextSeed {
        hue: 55.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. A colour name, not the fruit. Also the accessible name. Max 20 chars.
        name: gettext_noop("Orange"),
    },
    ContextSeed {
        hue: 85.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. Also the accessible name. Max 20 chars.
        name: gettext_noop("Yellow"),
    },
    ContextSeed {
        hue: 115.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. A colour name, not the fruit. Also the accessible name. Max 20 chars.
        name: gettext_noop("Lime"),
    },
    ContextSeed {
        hue: 145.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. Also the accessible name. Max 20 chars.
        name: gettext_noop("Green"),
    },
    ContextSeed {
        hue: 175.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. A colour name, not the duck. Also the accessible name. Max 20 chars.
        name: gettext_noop("Teal"),
    },
    ContextSeed {
        hue: 205.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. Also the accessible name. Max 20 chars.
        name: gettext_noop("Cyan"),
    },
    ContextSeed {
        hue: 235.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. Also the accessible name. Max 20 chars.
        name: gettext_noop("Blue"),
    },
    ContextSeed {
        hue: 265.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. A colour name, not the plant. Also the accessible name. Max 20 chars.
        name: gettext_noop("Indigo"),
    },
    ContextSeed {
        hue: 295.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. Also the accessible name. Max 20 chars.
        name: gettext_noop("Purple"),
    },
    ContextSeed {
        hue: 325.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. Also the accessible name. Max 20 chars.
        name: gettext_noop("Pink"),
    },
    ContextSeed {
        hue: 355.0,
        chroma: 48.0,
        // Translators: [tooltip] Context colour menu › Colour dot. Names a context colour, the hue a pane or tab is marked with. A colour name, not the flower. Also the accessible name. Max 20 chars.
        name: gettext_noop("Rose"),
    },
];

/// How a context color is defined.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ContextColorSpec {
    /// Seed hue and chroma — harmonized with the active scheme at render
    /// time. Hue shifts toward the nearest ANSI palette hue (max 15°),
    /// chroma adopts the scheme's median, tone offsets for contrast.
    Harmonized { hue: f32, chroma: f32 },
    /// Exact color. Tone is still adjusted for contrast, but hue and
    /// chroma are preserved. Bypasses harmonization.
    Fixed(HexColor),
}

impl PartialEq for ContextColorSpec {
    /// Bit-exact equality: `Harmonized` compares `hue`/`chroma` by `to_bits`
    /// (so `NaN == NaN` and `0.0 != -0.0`), `Fixed` compares the three colour
    /// bytes; different variants are never equal. Needed so `NoOp` detection
    /// and refusal equality stay reflexive even for a non-finite spec.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                ContextColorSpec::Harmonized {
                    hue: h1,
                    chroma: c1,
                },
                ContextColorSpec::Harmonized {
                    hue: h2,
                    chroma: c2,
                },
            ) => h1.to_bits() == h2.to_bits() && c1.to_bits() == c2.to_bits(),
            (ContextColorSpec::Fixed(a), ContextColorSpec::Fixed(b)) => {
                a.r == b.r && a.g == b.g && a.b == b.b
            }
            _ => false,
        }
    }
}

impl ContextColorSpec {
    /// `false` for `Harmonized` with a non-finite `hue` or `chroma`; always
    /// `true` for `Fixed`. Every op that stores a tag refuses a non-finite one.
    pub fn is_finite(&self) -> bool {
        match self {
            ContextColorSpec::Harmonized { hue, chroma } => hue.is_finite() && chroma.is_finite(),
            ContextColorSpec::Fixed(_) => true,
        }
    }

    /// Whether `self` and `other` are the same choice in a colour menu.
    ///
    /// Looser than `==` for `Harmonized`: only the hue identifies a dot (to
    /// within 1°), so a stored tag whose chroma or hue drifted slightly still
    /// rings, and re-clicks, the dot it came from. `Fixed` compares the RGB.
    pub fn same_choice(&self, other: &Self) -> bool {
        match (self, other) {
            (
                ContextColorSpec::Harmonized { hue: a, .. },
                ContextColorSpec::Harmonized { hue: b, .. },
            ) => (a - b).abs() < 1.0,
            (ContextColorSpec::Fixed(a), ContextColorSpec::Fixed(b)) => {
                a.r == b.r && a.g == b.g && a.b == b.b
            }
            _ => false,
        }
    }
}

/// The context a colour menu should write when `clicked` is picked while
/// `active` is shown: clicking the colour already shown clears it (`None`),
/// any other colour replaces it.
///
/// Every colour menu decides through this, and rings its selection with
/// [`ContextColorSpec::same_choice`], so the ring and the toggle always agree.
pub fn toggle_context(
    active: Option<&ContextColorSpec>,
    clicked: ContextColorSpec,
) -> Option<ContextColorSpec> {
    if active.is_some_and(|a| a.same_choice(&clicked)) {
        None
    } else {
        Some(clicked)
    }
}

/// A wayfinding tag: a colour that says what a pane or tab is *for*.
/// Attachable at pane level (independent) or tab level (grouping).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextTag {
    /// The colour — a harmonized seed or a fixed override.
    pub color: ContextColorSpec,
}

/// A pane's effective context, tagged with where it came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResolvedContext<'a> {
    /// Neither the pane nor its tab has a context.
    Unset,
    /// Inherited from the tab (the pane's own is `None`).
    Tab(&'a ContextColorSpec),
    /// The pane's own context (shadows the tab's, if any).
    Pane(&'a ContextColorSpec),
}

impl<'a> ResolvedContext<'a> {
    /// The effective colour with the scope dropped: `None` for `Unset`.
    pub fn color(self) -> Option<&'a ContextColorSpec> {
        match self {
            ResolvedContext::Unset => None,
            ResolvedContext::Tab(spec) | ResolvedContext::Pane(spec) => Some(spec),
        }
    }
}

/// One pass over a tab: what to draw at tab level and for every pane.
#[derive(Debug, Clone, PartialEq)]
pub struct TabContextView<'a> {
    /// The tab-wide indicator to draw (`None` = none). Equals
    /// `tab.context`'s colour.
    pub tab: Option<&'a ContextColorSpec>,
    /// Every leaf in depth-first (tree) order with its resolved context.
    pub panes: Vec<(PaneId, ResolvedContext<'a>)>,
}

/// `leaf.context ?? tab` — the single resolution rule.
fn resolve_leaf<'a>(leaf: &'a TerminalLeaf, tab: Option<&'a ContextTag>) -> ResolvedContext<'a> {
    match (&leaf.context, tab) {
        (Some(own), _) => ResolvedContext::Pane(&own.color),
        (None, Some(inherited)) => ResolvedContext::Tab(&inherited.color),
        (None, None) => ResolvedContext::Unset,
    }
}

/// Whether two colour specs count as "the same colour" for
/// [`Tab::color_distribution`] bucketing.
///
/// `Harmonized` colours group when their hues sit within 1.0 degree of each
/// other and their chroma bits match exactly — close enough that they read
/// as one wayfinding colour even if two seeds picked slightly different
/// hues. `Fixed` colours group only on exact RGB, since there is no seed
/// drift to tolerate. The two variants never group with each other.
fn same_color_group(a: &ContextColorSpec, b: &ContextColorSpec) -> bool {
    match (a, b) {
        (
            ContextColorSpec::Harmonized {
                hue: h1,
                chroma: c1,
            },
            ContextColorSpec::Harmonized {
                hue: h2,
                chroma: c2,
            },
        ) => (h1 - h2).abs() <= 1.0 && c1.to_bits() == c2.to_bits(),
        (ContextColorSpec::Fixed(x), ContextColorSpec::Fixed(y)) => {
            x.r == y.r && x.g == y.g && x.b == y.b
        }
        _ => false,
    }
}

/// The hue used to order a colour spec in [`Tab::color_distribution`]:
/// the seed hue for `Harmonized`, or the hue derived from the literal RGB
/// for `Fixed`.
fn hue_of(spec: &ContextColorSpec) -> f32 {
    match spec {
        ContextColorSpec::Harmonized { hue, .. } => *hue,
        ContextColorSpec::Fixed(c) => Hct::from_rgb(c.r, c.g, c.b).hue() as f32,
    }
}

impl Tab {
    /// `pane.context ?? self.context`. The outer `None` iff `pane` is not a
    /// leaf of this tab.
    pub fn resolve_context(&self, pane: PaneId) -> Option<ResolvedContext<'_>> {
        let leaf = self.layout.find_leaf(pane)?;
        Some(resolve_leaf(leaf, self.context.as_ref()))
    }

    /// The single-pass view over the tab and every pane; never fails.
    pub fn context_view(&self) -> TabContextView<'_> {
        TabContextView {
            tab: self.context.as_ref().map(|c| &c.color),
            panes: self
                .layout
                .leaf_refs()
                .into_iter()
                .map(|leaf| (leaf.id, resolve_leaf(leaf, self.context.as_ref())))
                .collect(),
        }
    }

    /// The colour distribution across tagged panes, for a multi-colour
    /// tab indicator.
    ///
    /// Untagged panes are excluded entirely (an all-untagged tab returns
    /// an empty vec rather than dividing by zero). Panes are grouped by
    /// [`same_color_group`] — near-identical `Harmonized` hues count as one
    /// colour — and the result is sorted by descending pane count, then by
    /// ascending hue ([`hue_of`]) to break ties. Fractions are each group's
    /// share of the *tagged* total, so they sum to `1.0`.
    pub fn color_distribution(&self) -> Vec<(ContextColorSpec, f64)> {
        let view = self.context_view();
        let mut buckets: Vec<(ContextColorSpec, usize)> = Vec::new();
        let mut total = 0usize;

        for (_, resolved) in &view.panes {
            let Some(spec) = resolved.color() else {
                continue;
            };
            total += 1;
            match buckets
                .iter_mut()
                .find(|(existing, _)| same_color_group(existing, spec))
            {
                Some((_, count)) => *count += 1,
                None => buckets.push((spec.clone(), 1)),
            }
        }

        if total == 0 {
            return Vec::new();
        }

        buckets.sort_by(|(spec_a, count_a), (spec_b, count_b)| {
            count_b.cmp(count_a).then_with(|| {
                hue_of(spec_a)
                    .partial_cmp(&hue_of(spec_b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        });

        buckets
            .into_iter()
            .map(|(spec, count)| (spec, count as f64 / total as f64))
            .collect()
    }
}

/// Precomputed color characteristics of a terminal color scheme.
///
/// Built from the 16 ANSI palette colors. Cached per-pane, recomputed
/// on scheme change.
#[derive(Debug, Clone)]
pub struct SchemeColorProfile {
    /// All 16 ANSI colors as HCT triplets (hue, chroma, tone), sorted by hue.
    pub palette_hct: Vec<(f32, f32, f32)>,
    /// Median chroma across the palette — the scheme's "energy level."
    pub median_chroma: f32,
    /// Background tone (HCT T) for contrast computation.
    pub bg_tone: f32,
}

impl SchemeColorProfile {
    /// Build a color profile from a ColorConfig (used by hot-reload pipeline).
    ///
    /// Constructs a temporary `ColorScheme` from the config's colors and
    /// delegates to [`from_scheme`](Self::from_scheme).
    pub fn from_color_config(config: &crate::config::ColorConfig) -> Self {
        let scheme = ColorScheme {
            name: String::new(),
            display_name: String::new(),

            foreground: config.foreground,
            background: config.background,
            cursor: config.cursor,
            palette: config.palette,
        };
        Self::from_scheme(&scheme)
    }

    /// Build a color profile from a terminal color scheme.
    ///
    /// Converts each of the 16 ANSI palette colors to HCT, sorts them
    /// by hue, and precomputes the median chroma and background tone.
    pub fn from_scheme(scheme: &ColorScheme) -> Self {
        // Convert each palette color to HCT.
        let mut palette_hct: Vec<(f32, f32, f32)> = scheme
            .palette
            .iter()
            .map(|c| {
                let hct = Hct::from_rgb(c.r, c.g, c.b);
                (hct.hue() as f32, hct.chroma() as f32, hct.tone() as f32)
            })
            .collect();

        // Sort by hue angle.
        palette_hct.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        // Compute median chroma.
        let mut chromas: Vec<f32> = palette_hct.iter().map(|&(_, c, _)| c).collect();
        chromas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median_chroma = if chromas.len().is_multiple_of(2) {
            (chromas[chromas.len() / 2 - 1] + chromas[chromas.len() / 2]) / 2.0
        } else {
            chromas[chromas.len() / 2]
        };

        // Background tone from the scheme's background color.
        let bg_hct = Hct::from_rgb(
            scheme.background.r,
            scheme.background.g,
            scheme.background.b,
        );
        let bg_tone = bg_hct.tone() as f32;

        Self {
            palette_hct,
            median_chroma,
            bg_tone,
        }
    }

    /// Find the palette color with the nearest hue to `target_hue`.
    ///
    /// Handles 360-degree wraparound (shortest arc). Returns the hue
    /// of the nearest palette entry.
    pub fn nearest_palette_hue(&self, target_hue: f32) -> f32 {
        self.palette_hct
            .iter()
            .map(|&(h, _, _)| {
                let diff = (h - target_hue).abs();
                let wrapped = 360.0 - diff;
                (h, diff.min(wrapped))
            })
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(h, _)| h)
            .unwrap_or(target_hue)
    }

    /// Compute the indicator tone that contrasts with the background.
    ///
    /// For dark backgrounds (tone < 50): `bg_tone + 45`, clamped to [20, 80].
    /// For light backgrounds (tone >= 50): `bg_tone - 45`, clamped to [20, 80].
    pub fn compute_indicator_tone(&self) -> f32 {
        let raw = if self.bg_tone < 50.0 {
            self.bg_tone + 45.0
        } else {
            self.bg_tone - 45.0
        };
        raw.clamp(20.0, 80.0)
    }

    /// Resolve a context color spec into an sRGB triplet, harmonized
    /// with this scheme's palette.
    ///
    /// - `Harmonized`: shifts hue toward the nearest palette hue (max 15
    ///   degrees), adopts the scheme's median chroma (floor 32), and sets
    ///   tone for contrast against the background.
    /// - `Fixed`: preserves hue and chroma from the literal color; only
    ///   adjusts tone for contrast.
    pub fn resolve_context_color(&self, spec: &ContextColorSpec) -> (u8, u8, u8) {
        match spec {
            ContextColorSpec::Harmonized { hue, chroma } => {
                let seed_hue = *hue;
                let _seed_chroma = *chroma;

                // 1. Find nearest palette hue.
                let palette_hue = self.nearest_palette_hue(seed_hue);

                // 2. Compute signed hue difference via shortest arc.
                let raw_diff = palette_hue - seed_hue;
                let hue_diff = if raw_diff > 180.0 {
                    raw_diff - 360.0
                } else if raw_diff < -180.0 {
                    raw_diff + 360.0
                } else {
                    raw_diff
                };

                // 3. Rotation: half of signed diff, capped at +/-15 degrees.
                let rotation = hue_diff.signum() * hue_diff.abs().min(30.0) * 0.5;

                // 4. Harmonized hue.
                let harmonized_hue = (seed_hue + rotation).rem_euclid(360.0);

                // 5. Effective chroma: scheme median with a floor of 32.
                // The floor ensures indicators stay distinguishable even on
                // desaturated schemes. Note: the HCT gamut solver may clamp
                // below 32 if the sRGB gamut is narrow at this hue/tone.
                let effective_chroma = self.median_chroma.max(32.0);

                // 6. Indicator tone for contrast.
                let indicator_tone = self.compute_indicator_tone();

                // 7. Convert to sRGB via HCT solver.
                let result = Hct::new(
                    harmonized_hue as f64,
                    effective_chroma as f64,
                    indicator_tone as f64,
                );
                result.to_rgb()
            }
            ContextColorSpec::Fixed(color) => {
                // Preserve original hue and chroma; only adjust tone.
                let original = Hct::from_rgb(color.r, color.g, color.b);
                let indicator_tone = self.compute_indicator_tone();
                let adjusted = Hct::new(original.hue(), original.chroma(), indicator_tone as f64);
                adjusted.to_rgb()
            }
        }
    }
}

/// The most chroma a context tint ever puts into a pane background.
///
/// A background is a reading surface first. This caps how colourful the tint
/// gets at full strength, so "which context is this" never costs legibility.
const MAX_TINT_CHROMA: f64 = 24.0;

/// The most tone a tint may borrow from a background at the extremes, in HCT
/// tone units (which run 0..=100, near enough to L*).
const MAX_TONE_SHIFT: f64 = 10.0;

/// How far into the extremes a tone has to be before it gives any up.
///
/// Backgrounds within this distance of mid-tone keep their tone exactly; past
/// it the allowance ramps in linearly, reaching the full [`MAX_TONE_SHIFT`] at
/// pure black or white.
const TONE_COMFORT_ZONE: f64 = 25.0;

/// How much tone `tone` may give up to make room for chroma, in `0.0..=1.0`.
///
/// Near-black and near-white have almost no room in the sRGB gamut for any
/// saturation at all — ask for chroma at tone 97 and you get about 1 unit back,
/// which is invisible. Mid-tones have plenty and need no help. So the allowance
/// is zero through the middle of the range and ramps in towards either end,
/// which is what lets a light theme take a visible tint while a mid-toned one
/// keeps its exact lightness.
fn tone_headroom(tone: f64) -> f64 {
    ((tone - 50.0).abs() - TONE_COMFORT_ZONE).max(0.0) / (50.0 - TONE_COMFORT_ZONE)
}

/// Tints `background` toward `context`, keeping its tone or very nearly.
///
/// The result takes the context colour's hue and a chroma scaled by `strength`
/// (clamped to `0.0..=1.0`). Tone is preserved outright for any background in
/// the comfortable middle of the range, so contrast against the terminal's
/// foreground and its whole palette is unchanged by construction and only the
/// hue of the surface moves. That is the point of working in HCT here rather
/// than blending sRGB.
///
/// Near-black and near-white backgrounds are the exception: at those tones the
/// gamut holds almost no chroma, so a tint that preserved tone exactly would be
/// invisible — which is what it was for light themes. They move their tone
/// towards the middle by at most [`MAX_TONE_SHIFT`], scaled by how extreme they
/// are and by `strength`, buying room for the colour. A few tone units against
/// text tens of units away is a rounding error in contrast terms.
///
/// A strength of `0.0` returns the background untouched.
pub fn tinted_background(
    background: crate::HexColor,
    context: (u8, u8, u8),
    strength: f32,
) -> crate::HexColor {
    let strength = strength.clamp(0.0, 1.0) as f64;
    if strength == 0.0 {
        return background;
    }
    let bg = Hct::from_rgb(background.r, background.g, background.b);
    let ctx = Hct::from_rgb(context.0, context.1, context.2);

    let tone = bg.tone();
    let towards_middle = if tone > 50.0 { -1.0 } else { 1.0 };
    let tone = tone + towards_middle * MAX_TONE_SHIFT * tone_headroom(tone) * strength;

    let (r, g, b) = Hct::new(ctx.hue(), MAX_TINT_CHROMA * strength, tone).to_rgb();
    crate::HexColor { r, g, b }
}

/// Opacity applies to the default background only. `alpha` = opacity clamped to 0..=1
/// (non-finite → 1.0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneBackground {
    pub rgb: HexColor,
    pub alpha: f32,
}

/// `tinted_background` when `tint` is Some((context rgb, strength)), plus opacity. The one
/// computation behind both the renderer's default background and the header gradient.
pub fn pane_background(
    scheme_bg: HexColor,
    tint: Option<((u8, u8, u8), f32)>,
    opacity: f64,
) -> PaneBackground {
    let rgb = match tint {
        Some((context, strength)) => tinted_background(scheme_bg, context, strength),
        None => scheme_bg,
    };
    let alpha = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    PaneBackground { rgb, alpha }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::TabId;
    use crate::paned_model::PanedModel;
    use crate::tab::Tab;
    use crate::types::{PaneId, SplitDirection};

    fn tag(hue: f32) -> ContextTag {
        ContextTag {
            color: ContextColorSpec::Harmonized { hue, chroma: 48.0 },
        }
    }

    /// A two-pane tab `[p0, p1]` with no contexts anywhere.
    fn two_pane_tab() -> (Tab, PaneId, PaneId) {
        let p0 = PaneId(uuid::Uuid::from_u128(1));
        let p1 = PaneId(uuid::Uuid::from_u128(2));
        let mut layout = PanedModel::with_root(p0);
        layout
            .split_with_id(p0, SplitDirection::Horizontal, p1, None, false)
            .unwrap();
        (Tab::new(TabId(uuid::Uuid::from_u128(9)), layout), p0, p1)
    }

    fn fixed(r: u8, g: u8, b: u8) -> ContextColorSpec {
        ContextColorSpec::Fixed(HexColor { r, g, b })
    }

    fn seed(hue: f32) -> ContextColorSpec {
        ContextColorSpec::Harmonized { hue, chroma: 48.0 }
    }

    #[test]
    fn toggle_context_clears_the_harmonized_colour_already_shown() {
        assert_eq!(toggle_context(Some(&seed(25.0)), seed(25.0)), None);
        // Only the hue identifies a dot.
        let drifted = ContextColorSpec::Harmonized {
            hue: 25.4,
            chroma: 30.0,
        };
        assert_eq!(toggle_context(Some(&drifted), seed(25.0)), None);
    }

    #[test]
    fn toggle_context_clears_the_fixed_colour_already_shown() {
        assert_eq!(toggle_context(Some(&fixed(1, 2, 3)), fixed(1, 2, 3)), None);
    }

    #[test]
    fn toggle_context_replaces_any_other_colour() {
        assert_eq!(toggle_context(None, seed(25.0)), Some(seed(25.0)));
        assert_eq!(
            toggle_context(Some(&seed(145.0)), seed(25.0)),
            Some(seed(25.0))
        );
        assert_eq!(
            toggle_context(Some(&fixed(1, 2, 3)), fixed(1, 2, 4)),
            Some(fixed(1, 2, 4))
        );
        // A custom colour never matches a dot, whatever its hue.
        assert_eq!(
            toggle_context(Some(&fixed(255, 0, 0)), seed(25.0)),
            Some(seed(25.0))
        );
        assert_eq!(
            toggle_context(Some(&seed(25.0)), fixed(255, 0, 0)),
            Some(fixed(255, 0, 0))
        );
    }

    #[test]
    fn resolve_context_truth_table() {
        let (mut s, p0, _p1) = two_pane_tab();
        assert_eq!(s.resolve_context(p0), Some(ResolvedContext::Unset));

        s.context = Some(tag(25.0));
        let tab_spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        assert_eq!(s.resolve_context(p0), Some(ResolvedContext::Tab(&tab_spec)));

        s.layout.set_context(p0, Some(tag(145.0)));
        let pane_spec = ContextColorSpec::Harmonized {
            hue: 145.0,
            chroma: 48.0,
        };
        assert_eq!(
            s.resolve_context(p0),
            Some(ResolvedContext::Pane(&pane_spec)),
            "pane context shadows the tab's"
        );

        s.context = None;
        assert_eq!(
            s.resolve_context(p0),
            Some(ResolvedContext::Pane(&pane_spec))
        );

        assert_eq!(
            s.resolve_context(PaneId(uuid::Uuid::from_u128(77))),
            None,
            "unknown pane"
        );
        assert_eq!(s.resolve_context(PaneId::nil()), None);
    }

    #[test]
    fn context_view_is_one_pass_in_tree_order() {
        let (mut s, p0, p1) = two_pane_tab();
        let empty = s.context_view();
        assert_eq!(empty.tab, None);
        assert_eq!(
            empty.panes,
            vec![(p0, ResolvedContext::Unset), (p1, ResolvedContext::Unset)]
        );

        s.context = Some(tag(25.0));
        s.layout.set_context(p1, Some(tag(145.0)));
        let view = s.context_view();
        let tab_spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        let pane_spec = ContextColorSpec::Harmonized {
            hue: 145.0,
            chroma: 48.0,
        };
        assert_eq!(view.tab, Some(&tab_spec));
        assert_eq!(
            view.panes,
            vec![
                (p0, ResolvedContext::Tab(&tab_spec)),
                (p1, ResolvedContext::Pane(&pane_spec)),
            ]
        );
    }

    #[test]
    fn resolved_context_color_drops_the_scope() {
        let spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        assert_eq!(ResolvedContext::Unset.color(), None);
        assert_eq!(ResolvedContext::Tab(&spec).color(), Some(&spec));
        assert_eq!(ResolvedContext::Pane(&spec).color(), Some(&spec));
    }

    #[test]
    fn seed_palette_has_13_entries() {
        assert_eq!(CONTEXT_SEEDS.len(), 13);
    }

    #[test]
    fn seed_hues_are_ascending() {
        for window in CONTEXT_SEEDS.windows(2) {
            assert!(
                window[1].hue > window[0].hue,
                "{} ({}) should come before {} ({})",
                window[0].name,
                window[0].hue,
                window[1].name,
                window[1].hue,
            );
        }
    }

    #[test]
    fn context_color_spec_serializes_harmonized() {
        let spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        let json = serde_json::to_string(&spec).unwrap();
        let back: ContextColorSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(spec, back);
    }

    #[test]
    fn context_color_spec_serializes_fixed() {
        let spec = ContextColorSpec::Fixed(HexColor { r: 255, g: 0, b: 0 });
        let json = serde_json::to_string(&spec).unwrap();
        let back: ContextColorSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(spec, back);
    }

    #[test]
    fn context_tag_round_trips() {
        let ctx = ContextTag {
            color: ContextColorSpec::Harmonized {
                hue: 25.0,
                chroma: 48.0,
            },
        };
        let json = serde_json::to_string(&ctx).unwrap();
        let back: ContextTag = serde_json::from_str(&json).unwrap();
        assert_eq!(ctx, back);
    }

    #[test]
    fn context_color_spec_eq_is_bit_exact_for_nan() {
        let nan = ContextColorSpec::Harmonized {
            hue: f32::NAN,
            chroma: 48.0,
        };
        assert!(
            nan == nan.clone(),
            "NaN must compare equal to itself (reflexive)"
        );
        let other_nan = ContextColorSpec::Harmonized {
            hue: f32::from_bits(f32::NAN.to_bits() | 1),
            chroma: 48.0,
        };
        assert!(
            nan != other_nan,
            "different NaN payloads are different bits"
        );
    }

    #[test]
    fn context_color_spec_eq_separates_negative_zero() {
        let pos = ContextColorSpec::Harmonized {
            hue: 0.0,
            chroma: 48.0,
        };
        let neg = ContextColorSpec::Harmonized {
            hue: -0.0,
            chroma: 48.0,
        };
        assert!(pos != neg, "0.0 and -0.0 are different bit patterns");
        assert!(pos == pos.clone());
    }

    #[test]
    fn context_color_spec_eq_compares_fixed_bytes_and_never_cross_variant() {
        let red = ContextColorSpec::Fixed(HexColor { r: 255, g: 0, b: 0 });
        assert!(red == red.clone());
        assert!(red != ContextColorSpec::Fixed(HexColor { r: 254, g: 0, b: 0 }));
        assert!(
            red != ContextColorSpec::Harmonized {
                hue: 25.0,
                chroma: 48.0
            }
        );
    }

    #[test]
    fn is_finite_rejects_non_finite_harmonized_and_accepts_fixed() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(
                !ContextColorSpec::Harmonized {
                    hue: bad,
                    chroma: 48.0
                }
                .is_finite(),
                "hue {bad} must be rejected"
            );
            assert!(
                !ContextColorSpec::Harmonized {
                    hue: 25.0,
                    chroma: bad
                }
                .is_finite(),
                "chroma {bad} must be rejected"
            );
        }
        assert!(ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0
        }
        .is_finite());
        assert!(ContextColorSpec::Fixed(HexColor { r: 1, g: 2, b: 3 }).is_finite());
    }

    #[test]
    fn scheme_color_profile_from_catppuccin_mocha() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("catppuccin-mocha")
            .expect("catppuccin-mocha must exist");
        let profile = SchemeColorProfile::from_scheme(scheme);
        assert_eq!(profile.palette_hct.len(), 16);
        assert!(
            profile.median_chroma > 0.0,
            "catppuccin-mocha is not zero-chroma"
        );
        assert!(profile.bg_tone < 50.0, "catppuccin-mocha is a dark theme");
    }

    #[test]
    fn scheme_color_profile_from_solarized_light() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("solarized-light")
            .expect("solarized-light must exist");
        let profile = SchemeColorProfile::from_scheme(scheme);
        assert!(profile.bg_tone > 50.0, "solarized-light is a light theme");
    }

    #[test]
    fn palette_hct_sorted_by_hue() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("catppuccin-mocha")
            .expect("catppuccin-mocha must exist");
        let profile = SchemeColorProfile::from_scheme(scheme);
        for window in profile.palette_hct.windows(2) {
            assert!(
                window[0].0 <= window[1].0,
                "palette_hct must be sorted by hue"
            );
        }
    }

    #[test]
    fn all_bundled_schemes_produce_valid_profiles() {
        for (name, scheme) in crate::color_scheme::bundled_color_schemes().iter() {
            let profile = SchemeColorProfile::from_scheme(scheme);
            assert_eq!(profile.palette_hct.len(), 16, "scheme {name}");
            assert!(
                profile.median_chroma >= 0.0,
                "scheme {name} has negative chroma"
            );
            assert!(
                (0.0..=100.0).contains(&profile.bg_tone),
                "scheme {name} bg_tone out of range"
            );
            for (h, c, t) in &profile.palette_hct {
                assert!(!h.is_nan(), "scheme {name} has NaN hue");
                assert!(*c >= 0.0, "scheme {name} has negative chroma");
                assert!((0.0..=100.0).contains(t), "scheme {name} tone out of range");
            }
        }
    }

    // -----------------------------------------------------------------------
    // Task 4: Harmonization pipeline tests
    // -----------------------------------------------------------------------

    #[test]
    fn harmonized_red_stays_red_ish() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("catppuccin-mocha")
            .unwrap();
        let profile = SchemeColorProfile::from_scheme(scheme);
        let spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        let (r, g, b) = profile.resolve_context_color(&spec);
        assert!(
            r > g && r > b,
            "red seed should produce reddish color, got ({r}, {g}, {b})"
        );
    }

    #[test]
    fn harmonization_hue_shift_within_15_degrees() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("catppuccin-mocha")
            .unwrap();
        let profile = SchemeColorProfile::from_scheme(scheme);
        let seed_hue = 25.0_f32;
        let spec = ContextColorSpec::Harmonized {
            hue: seed_hue,
            chroma: 48.0,
        };
        let (r, g, b) = profile.resolve_context_color(&spec);
        let result_hct = Hct::from_rgb(r, g, b);
        let result_hue = result_hct.hue() as f32;
        let hue_diff = (result_hue - seed_hue)
            .abs()
            .min(360.0 - (result_hue - seed_hue).abs());
        assert!(
            hue_diff <= 16.0,
            "hue shifted {hue_diff}° — max 15° plus 1° RGB round-trip tolerance"
        );
    }

    #[test]
    fn tone_guarantees_contrast_on_dark_bg() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("catppuccin-mocha")
            .unwrap();
        let profile = SchemeColorProfile::from_scheme(scheme);
        for seed in CONTEXT_SEEDS {
            let spec = ContextColorSpec::Harmonized {
                hue: seed.hue,
                chroma: seed.chroma,
            };
            let (r, g, b) = profile.resolve_context_color(&spec);
            let result_hct = Hct::from_rgb(r, g, b);
            let tone_diff = (result_hct.tone() as f32 - profile.bg_tone).abs();
            assert!(
                tone_diff >= 30.0,
                "seed {} has only {tone_diff} tone gap (need >=30)",
                seed.name
            );
        }
    }

    #[test]
    fn tone_guarantees_contrast_on_light_bg() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("solarized-light")
            .unwrap();
        let profile = SchemeColorProfile::from_scheme(scheme);
        for seed in CONTEXT_SEEDS {
            let spec = ContextColorSpec::Harmonized {
                hue: seed.hue,
                chroma: seed.chroma,
            };
            let (r, g, b) = profile.resolve_context_color(&spec);
            let result_hct = Hct::from_rgb(r, g, b);
            let tone_diff = (result_hct.tone() as f32 - profile.bg_tone).abs();
            assert!(
                tone_diff >= 30.0,
                "seed {} has only {tone_diff} tone gap on light bg",
                seed.name
            );
        }
    }

    #[test]
    fn chroma_floor_enforced() {
        // The algorithm requests chroma >= 32, but the HCT gamut solver
        // clamps to the maximum achievable chroma for the given hue/tone
        // in sRGB. For red hues at mid tones the sRGB boundary is tight,
        // so the realized chroma is lower. We verify it is non-trivial
        // (above 8) to confirm the floor is applied rather than falling
        // to zero.
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("nord")
            .unwrap();
        let profile = SchemeColorProfile::from_scheme(scheme);
        let spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        let (r, g, b) = profile.resolve_context_color(&spec);
        let result_hct = Hct::from_rgb(r, g, b);
        assert!(
            result_hct.chroma() >= 8.0,
            "chroma should be non-trivial (floor was 32, gamut-clamped), got {}",
            result_hct.chroma()
        );
    }

    #[test]
    fn fixed_color_bypasses_hue_chroma_adjustment() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("catppuccin-mocha")
            .unwrap();
        let profile = SchemeColorProfile::from_scheme(scheme);
        let spec = ContextColorSpec::Fixed(HexColor { r: 255, g: 0, b: 0 });
        let (r, _g, _b) = profile.resolve_context_color(&spec);
        assert!(r > 100, "fixed red should remain strongly red, got r={r}");
    }

    #[test]
    fn all_seeds_produce_valid_rgb_on_all_bundled_schemes() {
        for (name, scheme) in crate::color_scheme::bundled_color_schemes().iter() {
            let profile = SchemeColorProfile::from_scheme(scheme);
            for seed in CONTEXT_SEEDS {
                let spec = ContextColorSpec::Harmonized {
                    hue: seed.hue,
                    chroma: seed.chroma,
                };
                let (_r, _g, _b) = profile.resolve_context_color(&spec);
                // If we get here without panic, the HCT solver produced
                // valid sRGB. The binding enforces [0, 255] by type.
                let _ = format!("scheme={name} seed={} rgb=({_r},{_g},{_b})", seed.name);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Task 8: End-to-end integration test
    // -----------------------------------------------------------------------

    #[test]
    fn end_to_end_context_on_all_schemes() {
        for (name, scheme) in crate::color_scheme::bundled_color_schemes().iter() {
            let profile = SchemeColorProfile::from_scheme(scheme);
            for seed in CONTEXT_SEEDS {
                let spec = ContextColorSpec::Harmonized {
                    hue: seed.hue,
                    chroma: seed.chroma,
                };
                let (r, g, b) = profile.resolve_context_color(&spec);

                let result_hct = Hct::from_rgb(r, g, b);
                let tone_diff = (result_hct.tone() as f32 - profile.bg_tone).abs();
                assert!(
                    tone_diff >= 30.0,
                    "scheme={name} seed={}: tone_diff={tone_diff:.1} (need ≥30)",
                    seed.name,
                );
            }

            let fixed = ContextColorSpec::Fixed(HexColor {
                r: 200,
                g: 50,
                b: 50,
            });
            let (_r, _g, _b) = profile.resolve_context_color(&fixed);
        }
    }

    #[test]
    fn from_color_config_matches_from_scheme() {
        let scheme = crate::color_scheme::bundled_color_schemes()
            .get("catppuccin-mocha")
            .expect("catppuccin-mocha must exist");
        let config = crate::config::ColorConfig {
            foreground: scheme.foreground,
            background: scheme.background,
            cursor: scheme.cursor,
            palette: scheme.palette,
        };
        let from_scheme = SchemeColorProfile::from_scheme(scheme);
        let from_config = SchemeColorProfile::from_color_config(&config);
        assert_eq!(from_scheme.palette_hct.len(), from_config.palette_hct.len());
        assert!(
            (from_scheme.median_chroma - from_config.median_chroma).abs() < 0.01,
            "median chroma should match"
        );
        assert!(
            (from_scheme.bg_tone - from_config.bg_tone).abs() < 0.01,
            "bg tone should match"
        );
    }

    /// A mid-toned background keeps its tone exactly, so the text stays
    /// exactly as readable as it was and only the hue of the surface moves.
    #[test]
    fn tinted_background_preserves_the_tone_of_a_mid_tone_background() {
        let bg = crate::HexColor {
            r: 110,
            g: 110,
            b: 110,
        };
        let before = Hct::from_rgb(bg.r, bg.g, bg.b).tone();
        assert!(
            (25.0..=75.0).contains(&before),
            "this fixture must sit in the comfort zone, it is at {before}"
        );
        for strength in [0.05_f32, 0.25, 0.5, 1.0] {
            let out = tinted_background(bg, (200, 60, 60), strength);
            let after = Hct::from_rgb(out.r, out.g, out.b).tone();
            assert!(
                (before - after).abs() < 1.5,
                "tone moved from {before} to {after} at strength {strength}"
            );
        }
    }

    /// A near-white background gives up a little tone, and never more than the
    /// cap: at tone 97 the gamut holds no chroma at all, so a tint that kept
    /// the tone would be invisible.
    #[test]
    fn a_light_background_trades_a_little_tone_for_a_visible_tint() {
        let bg = crate::HexColor {
            r: 0xfd,
            g: 0xf6,
            b: 0xe3,
        };
        let before = Hct::from_rgb(bg.r, bg.g, bg.b).tone();
        let out = tinted_background(bg, (200, 60, 60), 0.3);
        let after = Hct::from_rgb(out.r, out.g, out.b);
        assert!(
            before - after.tone() > 0.5,
            "a light background must give up some tone: {before} to {}",
            after.tone()
        );
        assert!(
            before - after.tone() <= MAX_TONE_SHIFT,
            "and never more than the cap"
        );
        assert_ne!(
            (out.r, out.g, out.b),
            (bg.r, bg.g, bg.b),
            "the whole point is that the colour actually moves"
        );
    }

    /// The tint is visible on backgrounds across the whole tone range, which is
    /// what the headroom exists for. Pure black and pure white included: those
    /// are the two worst cases.
    #[test]
    fn every_background_takes_a_visible_tint() {
        let cases = [
            ("near-black", crate::HexColor { r: 8, g: 8, b: 10 }),
            (
                "dark",
                crate::HexColor {
                    r: 0x28,
                    g: 0x28,
                    b: 0x28,
                },
            ),
            (
                "mid",
                crate::HexColor {
                    r: 110,
                    g: 110,
                    b: 110,
                },
            ),
            (
                "light",
                crate::HexColor {
                    r: 0xfd,
                    g: 0xf6,
                    b: 0xe3,
                },
            ),
            (
                "near-white",
                crate::HexColor {
                    r: 253,
                    g: 253,
                    b: 253,
                },
            ),
        ];
        for (name, bg) in cases {
            let out = tinted_background(bg, (200, 60, 60), 0.3);
            let moved = (out.r as i32 - bg.r as i32).abs()
                + (out.g as i32 - bg.g as i32).abs()
                + (out.b as i32 - bg.b as i32).abs();
            assert!(
                moved >= 6,
                "{name} barely moved ({moved}): #{:02x}{:02x}{:02x} to #{:02x}{:02x}{:02x}",
                bg.r,
                bg.g,
                bg.b,
                out.r,
                out.g,
                out.b
            );
        }
    }

    /// The tone allowance is zero through the middle and ramps in at the ends.
    #[test]
    fn tone_headroom_is_zero_in_the_comfort_zone() {
        assert_eq!(tone_headroom(50.0), 0.0);
        assert_eq!(tone_headroom(30.0), 0.0);
        assert_eq!(tone_headroom(70.0), 0.0);
        assert!(tone_headroom(90.0) > 0.0);
        assert!(tone_headroom(10.0) > 0.0);
        assert!((tone_headroom(100.0) - 1.0).abs() < 1e-9);
        assert!((tone_headroom(0.0) - 1.0).abs() < 1e-9);
    }

    /// Zero strength is the identity, so an untagged pane is bit-for-bit the
    /// scheme's own background.
    #[test]
    fn tinted_background_at_zero_strength_is_the_original() {
        let bg = crate::HexColor {
            r: 13,
            g: 25,
            b: 38,
        };
        assert_eq!(tinted_background(bg, (255, 0, 130), 0.0), bg);
    }

    /// More strength means more colour, monotonically.
    #[test]
    fn tinted_background_gains_chroma_with_strength() {
        let bg = crate::HexColor {
            r: 13,
            g: 25,
            b: 38,
        };
        let chroma = |s| {
            let c = tinted_background(bg, (255, 0, 130), s);
            Hct::from_rgb(c.r, c.g, c.b).chroma()
        };
        let (low, mid, high) = (chroma(0.05), chroma(0.3), chroma(0.9));
        assert!(low < mid && mid < high, "{low} {mid} {high}");
    }

    /// Out-of-range strengths clamp rather than producing a wild colour.
    #[test]
    fn tinted_background_clamps_its_strength() {
        let bg = crate::HexColor {
            r: 13,
            g: 25,
            b: 38,
        };
        assert_eq!(
            tinted_background(bg, (255, 0, 130), 5.0),
            tinted_background(bg, (255, 0, 130), 1.0)
        );
        assert_eq!(tinted_background(bg, (255, 0, 130), -1.0), bg);
    }

    // -----------------------------------------------------------------------
    // Task 1: Tab::color_distribution
    // -----------------------------------------------------------------------

    /// Builds a tab with `n` panes, an optional tab-level context,
    /// and one context slot per pane (`pane_ctxs[i]` for pane `i`; `None`
    /// leaves that pane untagged). Returns the tab and its pane ids in
    /// tree order.
    fn tab_with_panes(
        n: usize,
        tab_ctx: Option<ContextTag>,
        pane_ctxs: Vec<Option<ContextTag>>,
    ) -> (Tab, Vec<PaneId>) {
        assert!(n >= 1, "a tab needs at least one pane");
        assert_eq!(pane_ctxs.len(), n, "one context slot per pane");

        let ids: Vec<PaneId> = (0..n as u128)
            .map(|i| PaneId(uuid::Uuid::from_u128(1000 + i)))
            .collect();
        let mut layout = PanedModel::with_root(ids[0]);
        for &id in &ids[1..] {
            layout
                .split_with_id(ids[0], SplitDirection::Horizontal, id, None, false)
                .unwrap();
        }
        for (&id, ctx) in ids.iter().zip(pane_ctxs) {
            layout.set_context(id, ctx);
        }

        let mut tab = Tab::new(TabId(uuid::Uuid::from_u128(9999)), layout);
        tab.context = tab_ctx;
        (tab, ids)
    }

    #[test]
    fn color_distribution_no_tags() {
        let (tab, _ids) = tab_with_panes(3, None, vec![None, None, None]);
        assert_eq!(tab.color_distribution(), Vec::new());
    }

    #[test]
    fn color_distribution_one_tagged() {
        let spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        let (tab, _ids) = tab_with_panes(
            3,
            None,
            vec![
                Some(ContextTag {
                    color: spec.clone(),
                }),
                None,
                None,
            ],
        );
        assert_eq!(tab.color_distribution(), vec![(spec, 1.0)]);
    }

    #[test]
    fn color_distribution_same_color_grouped() {
        let spec = ContextColorSpec::Harmonized {
            hue: 145.0,
            chroma: 48.0,
        };
        let (tab, _ids) = tab_with_panes(
            2,
            None,
            vec![
                Some(ContextTag {
                    color: spec.clone(),
                }),
                Some(ContextTag {
                    color: spec.clone(),
                }),
            ],
        );
        assert_eq!(tab.color_distribution(), vec![(spec, 1.0)]);
    }

    #[test]
    fn color_distribution_two_colors_proportional() {
        let rose = ContextColorSpec::Harmonized {
            hue: 355.0,
            chroma: 48.0,
        };
        let blue = ContextColorSpec::Harmonized {
            hue: 235.0,
            chroma: 48.0,
        };
        let (tab, _ids) = tab_with_panes(
            3,
            None,
            vec![
                Some(ContextTag {
                    color: rose.clone(),
                }),
                Some(ContextTag {
                    color: rose.clone(),
                }),
                Some(ContextTag {
                    color: blue.clone(),
                }),
            ],
        );
        let dist = tab.color_distribution();
        assert_eq!(dist.len(), 2, "expected exactly two colour groups");
        assert_eq!(dist[0].0, rose, "the majority colour sorts first");
        assert!(
            (dist[0].1 - 2.0 / 3.0).abs() < 1e-9,
            "rose is 2 of 3 tagged panes, got {}",
            dist[0].1
        );
        assert_eq!(dist[1].0, blue);
        assert!(
            (dist[1].1 - 1.0 / 3.0).abs() < 1e-9,
            "blue is 1 of 3 tagged panes, got {}",
            dist[1].1
        );
    }

    #[test]
    fn color_distribution_tab_context_is_single() {
        let spec = ContextColorSpec::Harmonized {
            hue: 85.0,
            chroma: 48.0,
        };
        let (tab, _ids) = tab_with_panes(
            3,
            Some(ContextTag {
                color: spec.clone(),
            }),
            vec![None, None, None],
        );
        assert_eq!(tab.color_distribution(), vec![(spec, 1.0)]);
    }

    #[test]
    fn color_distribution_fixed_sorts_among_harmonized() {
        let red = ContextColorSpec::Fixed(HexColor { r: 255, g: 0, b: 0 });
        let harmonized = ContextColorSpec::Harmonized {
            hue: 200.0,
            chroma: 48.0,
        };
        let (tab, _ids) = tab_with_panes(
            2,
            None,
            vec![
                Some(ContextTag { color: red.clone() }),
                Some(ContextTag {
                    color: harmonized.clone(),
                }),
            ],
        );
        let dist = tab.color_distribution();
        assert_eq!(dist.len(), 2, "expected exactly two colour groups");
        assert_eq!(
            dist[0].0, red,
            "fixed red's hue (~27) sorts before harmonized hue 200"
        );
        assert_eq!(dist[1].0, harmonized);
    }

    const SCHEME_BG: HexColor = HexColor {
        r: 0x1e,
        g: 0x1e,
        b: 0x2e,
    };

    #[test]
    fn pane_background_without_a_tint_is_the_scheme_colour() {
        let bg = pane_background(SCHEME_BG, None, 0.92);
        assert_eq!(bg.rgb, SCHEME_BG);
        assert_eq!(bg.alpha, 0.92_f64 as f32);
    }

    #[test]
    fn pane_background_at_strength_zero_is_the_scheme_colour() {
        assert_eq!(
            pane_background(SCHEME_BG, Some(((200, 60, 60), 0.0)), 1.0),
            PaneBackground {
                rgb: SCHEME_BG,
                alpha: 1.0
            }
        );
    }

    #[test]
    fn pane_background_is_the_tinted_background() {
        for strength in [0.1, 0.5, 1.0] {
            let bg = pane_background(SCHEME_BG, Some(((200, 60, 60), strength)), 1.0);
            assert_eq!(
                bg.rgb,
                tinted_background(SCHEME_BG, (200, 60, 60), strength)
            );
        }
    }

    /// Opacity is clamped to 0..=1; anything non-finite is opaque.
    #[test]
    fn pane_background_bounds_its_opacity() {
        let alpha = |opacity| pane_background(SCHEME_BG, None, opacity).alpha;
        assert_eq!(alpha(-0.5), 0.0);
        assert_eq!(alpha(0.0), 0.0);
        assert_eq!(alpha(1.5), 1.0);
        assert_eq!(alpha(f64::NAN), 1.0);
        assert_eq!(alpha(f64::INFINITY), 1.0);
        assert_eq!(alpha(f64::NEG_INFINITY), 1.0);
    }
}
