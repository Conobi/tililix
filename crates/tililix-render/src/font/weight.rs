//! A profile's weights as the four faces get them: an explicit weight, else a trailing style
//! word of the family string, else the defaults.

use glib::translate::IntoGlib;

use crate::types::{DEFAULT_BOLD_WEIGHT, DEFAULT_NORMAL_WEIGHT, MAX_WEIGHT, MIN_WEIGHT};

/// The normal (regular, italic) and bold (bold, bold italic) weights of a profile, each in
/// 100–1000. Bold may be lighter than normal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaceWeights {
    pub normal: u16,
    pub bold: u16,
}

impl FaceWeights {
    /// normal = font_weight, else style_word_weight(family), else 400; bold = font_bold_weight,
    /// else 700; both clamped to 100–1000.
    pub fn resolve(family: &str, font_weight: Option<u16>, font_bold_weight: Option<u16>) -> Self {
        let normal = font_weight
            .or_else(|| style_word_weight(family))
            .unwrap_or(DEFAULT_NORMAL_WEIGHT);
        let bold = font_bold_weight.unwrap_or(DEFAULT_BOLD_WEIGHT);
        Self {
            normal: normal.clamp(MIN_WEIGHT, MAX_WEIGHT),
            bold: bold.clamp(MIN_WEIGHT, MAX_WEIGHT),
        }
    }
}

/// Weight Pango's description parser reads from a trailing style word ("Fira Code Medium" →
/// 500); None when the string sets no weight. Pango always reports one, so a parsed 400
/// ("Fira Code Regular") is None too; so is a string holding a NUL, which the bindings cannot
/// pass to C. A slant word too ("X Bold Italic") makes the words name one face, not the
/// normal weight: taking its weight alone would draw every upright face that heavy, so it is
/// None as well.
pub fn style_word_weight(family: &str) -> Option<u16> {
    if family.contains('\0') {
        return None;
    }
    let parsed = pango::FontDescription::from_string(family);
    if parsed.style() != pango::Style::Normal {
        return None;
    }
    let weight = parsed.weight().into_glib();
    if weight == i32::from(DEFAULT_NORMAL_WEIGHT) {
        return None;
    }
    u16::try_from(weight).ok()
}
