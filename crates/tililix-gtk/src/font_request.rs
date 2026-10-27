//! The font a profile asks for, shared by panes and the font picker's preview: one place
//! maps the profile's feature switches and applies the resolution and weight rules.

use tililix_render::types::{FeatureSetting, FontRenderOptions, FontSpec};

/// A font as a profile asks for it, for a pane or the font picker's preview; becomes a
/// `FontSpec` at the surface's current scale and the pane's zoom. The zoom stays out of the
/// request, so profile comparisons ignore it and a profile edit (weights included)
/// re-applies with the pane's zoom on top.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FontRequest {
    pub(crate) family: String,
    /// Points, at the widget Pango context's resolution.
    pub(crate) points: f64,
    /// Profile `font_weight`: `None` = a style word in `family`, else 400.
    pub(crate) weight: Option<u16>,
    /// Profile `font_bold_weight`: `None` = 700.
    pub(crate) bold_weight: Option<u16>,
    pub(crate) features: Vec<FeatureSetting>,
    pub(crate) ligatures: bool,
}

impl FontRequest {
    /// The profile's family, size, weights, feature switches (tag order) and ligature switch.
    pub(crate) fn from_profile(profile: &tililix_core::Profile) -> Self {
        Self {
            family: profile.font_family.clone(),
            points: profile.font_size,
            weight: profile.font_weight,
            bold_weight: profile.font_bold_weight,
            features: profile
                .font_features
                .iter()
                .map(|(tag, on)| FeatureSetting {
                    tag: tag.bytes(),
                    on: *on,
                })
                .collect(),
            ligatures: profile.ligatures,
        }
    }

    /// The spec at `scale` with the points multiplied by `zoom` (a
    /// [`tililix_core::FontZoom::factor`]); a `dpi` ≤ 0 (context resolution
    /// unset) reads as 96. Weights come from
    /// [`tililix_render::font::weight::FaceWeights::resolve`]: an explicit weight
    /// beats a style word in the family, which stays as stored.
    pub(crate) fn spec(
        &self,
        dpi: f64,
        scale: f64,
        zoom: f64,
        options: FontRenderOptions,
    ) -> FontSpec {
        let dpi = if dpi > 0.0 { dpi } else { 96.0 };
        let weights = tililix_render::font::weight::FaceWeights::resolve(
            &self.family,
            self.weight,
            self.bold_weight,
        );
        FontSpec::new(&self.family, self.points * zoom, dpi, scale, options)
            .with_weights(weights.normal, weights.bold)
    }
}

impl Default for FontRequest {
    fn default() -> Self {
        Self::from_profile(&tililix_core::Profile::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_core::FeatureTag;

    #[test]
    fn a_profile_s_switches_and_ligatures_reach_the_request() {
        let mut profile = tililix_core::Profile {
            font_family: "Fira Code".into(),
            font_size: 11.0,
            ligatures: false,
            ..tililix_core::Profile::default()
        };
        profile
            .font_features
            .insert(FeatureTag::parse("zero").expect("a valid tag"), true);
        profile
            .font_features
            .insert(FeatureTag::parse("ss01").expect("a valid tag"), false);

        let request = FontRequest::from_profile(&profile);

        assert_eq!(request.family, "Fira Code");
        assert_eq!(request.points, 11.0);
        assert!(!request.ligatures);
        assert_eq!(
            request.features,
            vec![
                FeatureSetting {
                    tag: *b"ss01",
                    on: false
                },
                FeatureSetting {
                    tag: *b"zero",
                    on: true
                },
            ],
            "tag order, switches kept as written"
        );
    }

    #[test]
    fn the_spec_is_in_device_px_and_an_unset_resolution_reads_96_dpi() {
        let request = FontRequest {
            family: "Fira Code".into(),
            points: 12.0,
            weight: None,
            bold_weight: None,
            features: Vec::new(),
            ligatures: true,
        };
        let spec = request.spec(-1.0, 1.5, 1.0, FontRenderOptions::default());
        assert_eq!(
            spec,
            FontSpec::new("Fira Code", 12.0, 96.0, 1.5, FontRenderOptions::default())
        );
        assert!(
            (spec.size_px - 24.0).abs() < 1e-9,
            "12 pt at 96 dpi × 1.5 = 24 px"
        );
    }

    #[test]
    fn the_zoom_multiplies_the_points_but_not_the_request() {
        let request = FontRequest {
            family: "Fira Code".into(),
            points: 10.0,
            weight: None,
            bold_weight: None,
            features: Vec::new(),
            ligatures: true,
        };
        let zoom = tililix_core::FontZoom::from_percent(130);
        let spec = request.spec(96.0, 1.0, zoom.factor(), FontRenderOptions::default());
        assert_eq!(
            spec,
            FontSpec::new("Fira Code", 13.0, 96.0, 1.0, FontRenderOptions::default())
        );
        assert_eq!(request.points, 10.0, "the profile's size is kept");
    }

    #[test]
    fn a_profile_s_weights_reach_the_spec() {
        let profile = tililix_core::Profile {
            font_family: "Cascadia Code".into(),
            font_weight: Some(350),
            font_bold_weight: Some(600),
            ..tililix_core::Profile::default()
        };
        let request = FontRequest::from_profile(&profile);
        assert_eq!(
            (request.weight, request.bold_weight),
            (Some(350), Some(600))
        );
        let spec = request.spec(96.0, 1.0, 1.0, FontRenderOptions::default());
        let faces: Vec<(u16, bool)> = spec.styles.iter().map(|s| (s.weight, s.italic)).collect();
        assert_eq!(
            faces,
            [(350, false), (600, false), (350, true), (600, true)]
        );
    }

    #[test]
    fn a_style_word_sets_the_normal_weight_only_while_font_weight_is_unset() {
        use tililix_render::types::FontStyle;
        let mut profile = tililix_core::Profile {
            font_family: "Fira Code Medium".into(),
            ..tililix_core::Profile::default()
        };
        let spec =
            FontRequest::from_profile(&profile).spec(96.0, 1.0, 1.0, FontRenderOptions::default());
        assert_eq!(spec.styles[FontStyle::Regular as usize].weight, 500);
        assert_eq!(spec.styles[FontStyle::Bold as usize].weight, 700);
        assert_eq!(
            spec.family, "Fira Code Medium",
            "the family reaches Pango unchanged"
        );
        profile.font_weight = Some(300);
        let spec =
            FontRequest::from_profile(&profile).spec(96.0, 1.0, 1.0, FontRenderOptions::default());
        assert_eq!(spec.styles[FontStyle::Regular as usize].weight, 300);
    }

    #[test]
    fn a_weight_edit_changes_the_request() {
        let base = FontRequest::from_profile(&tililix_core::Profile::default());
        for profile in [
            tililix_core::Profile {
                font_weight: Some(350),
                ..tililix_core::Profile::default()
            },
            tililix_core::Profile {
                font_bold_weight: Some(600),
                ..tililix_core::Profile::default()
            },
        ] {
            assert_ne!(
                FontRequest::from_profile(&profile),
                base,
                "a changed request re-applies the font on reload: {profile:?}"
            );
        }
    }
}
