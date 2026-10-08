//! OpenType feature switches: tag validation, the Pango feature string, interning, and the
//! per-font list the profile editor shows.

use crate::types::{FeatureInfo, FeatureSetId, FeatureSetting};

/// User switches applied at most: Pango's 32 features per item minus calt/liga/dlig.
pub const MAX_USER_FEATURES: usize = 29;
/// Owned by the ligature switch; never shown as feature switches.
pub const LIGATURE_TAGS: [[u8; 4]; 3] = [*b"calt", *b"liga", *b"dlig"];
/// Shaping-internal tags never offered as switches; `kern` too, because anchoring ignores
/// cross-cell advances.
pub const DENY_LIST: &[[u8; 4]] = &[
    *b"aalt", *b"abvf", *b"abvm", *b"abvs", *b"akhn", *b"blwf", *b"blwm", *b"blws", *b"ccmp",
    *b"cfar", *b"cjct", *b"curs", *b"dist", *b"fina", *b"half", *b"haln", *b"init", *b"isol",
    *b"kern", *b"locl", *b"ltra", *b"ltrm", *b"mark", *b"medi", *b"mkmk", *b"nukt", *b"pref",
    *b"pres", *b"pstf", *b"psts", *b"rclt", *b"rkrf", *b"rlig", *b"rphf", *b"rtla", *b"rtlm",
    *b"tjmo", *b"vatu", *b"vert", *b"vjmo", *b"vrt2",
];

/// Exactly 4 ASCII [A-Za-z0-9]: the only bytes a Pango feature string may carry as a tag.
pub fn valid_tag(tag: [u8; 4]) -> bool {
    tag.iter().all(u8::is_ascii_alphanumeric)
}

/// Pango feature string from valid tags and 0/1 only: user switches present in `present`
/// (at most 29, extras dropped), then `calt 0, liga 0, dlig 0` last when ligatures are off.
/// Not implemented yet: returns an empty string.
pub fn feature_string(_user: &[FeatureSetting], _ligatures: bool, _present: &[[u8; 4]]) -> String {
    String::new()
}

/// An interned feature list with its Pango attribute string.
pub struct FeatureSet {
    id: FeatureSetId,
    pango: String,
}

impl FeatureSet {
    /// The id `FrameParams.feature_set` carries.
    pub fn id(&self) -> FeatureSetId {
        self.id
    }

    /// The string Pango receives; empty for the default set.
    pub fn pango_features(&self) -> &str {
        &self.pango
    }
}

/// Owner-thread interner; `FeatureSetId::DEFAULT` pre-interned.
pub struct FeatureRegistry {
    default: FeatureSet,
}

impl FeatureRegistry {
    /// Holds only the `DEFAULT` set.
    pub fn new() -> Self {
        Self {
            default: FeatureSet {
                id: FeatureSetId::DEFAULT,
                pango: String::new(),
            },
        }
    }

    /// Equal final feature lists get equal ids. Not implemented yet: returns `DEFAULT`.
    pub fn intern(
        &mut self,
        _user: &[FeatureSetting],
        _ligatures: bool,
        _present: &[[u8; 4]],
    ) -> FeatureSetId {
        FeatureSetId::DEFAULT
    }

    /// An id this registry never issued yields the `DEFAULT` set.
    /// Not implemented yet: returns the `DEFAULT` set for every id.
    pub fn get(&self, _id: FeatureSetId) -> &FeatureSet {
        &self.default
    }
}

impl Default for FeatureRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// GSUB + GPOS tags of a font. Not implemented yet: returns an empty list.
pub fn font_feature_tags(_font: &pango::Font) -> Vec<[u8; 4]> {
    Vec::new()
}

/// The switches the UI offers for `family`, using the caller's context: font tags minus
/// DENY_LIST and LIGATURE_TAGS, named, sorted by tag. Main thread; independent of
/// FontSystem. Not implemented yet: returns an empty list.
pub fn available_features(_ctx: &pango::Context, _family: &str) -> Vec<FeatureInfo> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::fonts::font_common;

    #[test]
    fn deny_list_is_sorted_unique_valid_and_disjoint_from_ligatures() {
        assert_eq!(DENY_LIST.len(), 41);
        assert!(
            DENY_LIST.windows(2).all(|w| w[0] < w[1]),
            "sorted, no duplicates"
        );
        assert!(DENY_LIST.iter().all(|tag| valid_tag(*tag)));
        assert!(LIGATURE_TAGS.iter().all(|t| !DENY_LIST.contains(t)));
    }

    /// Adversary: separators, quotes, spaces, control and non-ASCII bytes.
    #[test]
    fn valid_tags_are_four_ascii_letters_or_digits() {
        for tag in [*b"ss01", *b"zero", *b"CV01", *b"0000", *b"calt"] {
            assert!(valid_tag(tag), "{tag:?}");
        }
        for tag in [
            *b"ss,1",
            *b"ss=1",
            *b"ss\"1",
            *b"ss 1",
            *b"ss-1",
            *b"ss\n1",
            [0; 4],
            [0xc3, 0xa9, b'a', b'b'],
            [0xff; 4],
        ] {
            assert!(!valid_tag(tag), "{tag:?}");
        }
    }

    #[test]
    fn the_registry_starts_with_the_default_set() {
        let registry = FeatureRegistry::default();
        let set = registry.get(FeatureSetId::DEFAULT);
        assert_eq!(
            (set.id(), set.pango_features()),
            (FeatureSetId::DEFAULT, "")
        );
        assert_eq!(registry.get(FeatureSetId(77)).id(), FeatureSetId::DEFAULT);
    }

    /// The profile editor calls this before enumeration exists; replace this test when
    /// enumeration lands.
    #[test]
    fn available_features_is_empty_until_enumeration_exists() {
        font_common::init();
        let ctx = font_common::context(1.0);
        assert!(available_features(&ctx, "Fira Code").is_empty());
    }
}
