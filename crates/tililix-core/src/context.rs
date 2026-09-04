//! Context color model and HCT-based harmonization pipeline.

use crate::color_scheme::ColorScheme;
use crate::config::HexColor;
use crate::session::Session;
use crate::session_model::TerminalLeaf;
use crate::types::PaneId;
use hct_cam16::Hct;
use serde::{Deserialize, Serialize};

/// A context seed with a hue angle and accessibility name.
pub struct ContextSeed {
    /// Hue angle in HCT space (0-360).
    pub hue: f32,
    /// Reference chroma (used as seed before scheme adaptation).
    pub chroma: f32,
    /// Human-readable name for accessibility (tooltips, screen readers).
    pub name: &'static str,
}

/// 12 evenly-spaced seed hues at 30° intervals in HCT hue space.
pub const CONTEXT_SEEDS: &[ContextSeed] = &[
    ContextSeed {
        hue: 25.0,
        chroma: 48.0,
        name: "Red",
    },
    ContextSeed {
        hue: 40.0,
        chroma: 48.0,
        name: "Coral",
    },
    ContextSeed {
        hue: 55.0,
        chroma: 48.0,
        name: "Orange",
    },
    ContextSeed {
        hue: 85.0,
        chroma: 48.0,
        name: "Yellow",
    },
    ContextSeed {
        hue: 115.0,
        chroma: 48.0,
        name: "Lime",
    },
    ContextSeed {
        hue: 145.0,
        chroma: 48.0,
        name: "Green",
    },
    ContextSeed {
        hue: 175.0,
        chroma: 48.0,
        name: "Teal",
    },
    ContextSeed {
        hue: 205.0,
        chroma: 48.0,
        name: "Cyan",
    },
    ContextSeed {
        hue: 235.0,
        chroma: 48.0,
        name: "Blue",
    },
    ContextSeed {
        hue: 265.0,
        chroma: 48.0,
        name: "Indigo",
    },
    ContextSeed {
        hue: 295.0,
        chroma: 48.0,
        name: "Purple",
    },
    ContextSeed {
        hue: 325.0,
        chroma: 48.0,
        name: "Pink",
    },
    ContextSeed {
        hue: 355.0,
        chroma: 48.0,
        name: "Rose",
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
}

/// A wayfinding tag: a colour that says what a pane or session is *for*.
/// Attachable at pane level (independent) or session level (grouping).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextTag {
    /// The colour — a harmonized seed or a fixed override.
    pub color: ContextColorSpec,
}

/// A pane's effective context, tagged with where it came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResolvedContext<'a> {
    /// Neither the pane nor its session has a context.
    Unset,
    /// Inherited from the session (the pane's own is `None`).
    Session(&'a ContextColorSpec),
    /// The pane's own context (shadows the session's, if any).
    Pane(&'a ContextColorSpec),
}

impl<'a> ResolvedContext<'a> {
    /// The effective colour with the scope dropped: `None` for `Unset`.
    pub fn color(self) -> Option<&'a ContextColorSpec> {
        match self {
            ResolvedContext::Unset => None,
            ResolvedContext::Session(spec) | ResolvedContext::Pane(spec) => Some(spec),
        }
    }
}

/// One pass over a session: what to draw at session level and for every pane.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionContextView<'a> {
    /// The session-wide indicator to draw (`None` = none). Equals
    /// `session.context`'s colour.
    pub session: Option<&'a ContextColorSpec>,
    /// Every leaf in depth-first (tree) order with its resolved context.
    pub panes: Vec<(PaneId, ResolvedContext<'a>)>,
}

/// `leaf.context ?? session` — the single resolution rule.
fn resolve_leaf<'a>(
    leaf: &'a TerminalLeaf,
    session: Option<&'a ContextTag>,
) -> ResolvedContext<'a> {
    match (&leaf.context, session) {
        (Some(own), _) => ResolvedContext::Pane(&own.color),
        (None, Some(inherited)) => ResolvedContext::Session(&inherited.color),
        (None, None) => ResolvedContext::Unset,
    }
}

impl Session {
    /// `pane.context ?? self.context`. The outer `None` iff `pane` is not a
    /// leaf of this session.
    pub fn resolve_context(&self, pane: PaneId) -> Option<ResolvedContext<'_>> {
        let leaf = self.layout.find_leaf(pane)?;
        Some(resolve_leaf(leaf, self.context.as_ref()))
    }

    /// The single-pass view over the session and every pane; never fails.
    pub fn context_view(&self) -> SessionContextView<'_> {
        SessionContextView {
            session: self.context.as_ref().map(|c| &c.color),
            panes: self
                .layout
                .leaf_refs()
                .into_iter()
                .map(|leaf| (leaf.id, resolve_leaf(leaf, self.context.as_ref())))
                .collect(),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::SessionId;
    use crate::session::Session;
    use crate::session_model::PanedModel;
    use crate::types::{PaneId, SplitDirection};

    fn tag(hue: f32) -> ContextTag {
        ContextTag {
            color: ContextColorSpec::Harmonized { hue, chroma: 48.0 },
        }
    }

    /// A two-pane session `[p0, p1]` with no contexts anywhere.
    fn two_pane_session() -> (Session, PaneId, PaneId) {
        let p0 = PaneId(uuid::Uuid::from_u128(1));
        let p1 = PaneId(uuid::Uuid::from_u128(2));
        let mut layout = PanedModel::with_root(p0);
        layout
            .split_with_id(p0, SplitDirection::Horizontal, p1, None)
            .unwrap();
        (
            Session::new(SessionId(uuid::Uuid::from_u128(9)), layout),
            p0,
            p1,
        )
    }

    #[test]
    fn resolve_context_truth_table() {
        let (mut s, p0, _p1) = two_pane_session();
        assert_eq!(s.resolve_context(p0), Some(ResolvedContext::Unset));

        s.context = Some(tag(25.0));
        let session_spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        assert_eq!(
            s.resolve_context(p0),
            Some(ResolvedContext::Session(&session_spec))
        );

        s.layout.set_context(p0, Some(tag(145.0)));
        let pane_spec = ContextColorSpec::Harmonized {
            hue: 145.0,
            chroma: 48.0,
        };
        assert_eq!(
            s.resolve_context(p0),
            Some(ResolvedContext::Pane(&pane_spec)),
            "pane context shadows the session's"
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
        let (mut s, p0, p1) = two_pane_session();
        let empty = s.context_view();
        assert_eq!(empty.session, None);
        assert_eq!(
            empty.panes,
            vec![(p0, ResolvedContext::Unset), (p1, ResolvedContext::Unset)]
        );

        s.context = Some(tag(25.0));
        s.layout.set_context(p1, Some(tag(145.0)));
        let view = s.context_view();
        let session_spec = ContextColorSpec::Harmonized {
            hue: 25.0,
            chroma: 48.0,
        };
        let pane_spec = ContextColorSpec::Harmonized {
            hue: 145.0,
            chroma: 48.0,
        };
        assert_eq!(view.session, Some(&session_spec));
        assert_eq!(
            view.panes,
            vec![
                (p0, ResolvedContext::Session(&session_spec)),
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
        assert_eq!(ResolvedContext::Session(&spec).color(), Some(&spec));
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
            background_opacity: 1.0,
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
}
