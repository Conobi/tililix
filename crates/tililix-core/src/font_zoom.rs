//! A pane's font zoom: a whole percentage of the profile's font size.
//!
//! Per pane and never persisted; a new pane starts at [`FontZoom::DEFAULT`].

use tililix_i18n::gettext_f;

/// A font zoom in whole percent, always within `[MIN, MAX]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontZoom(u16);

impl FontZoom {
    /// 100%: the profile's own font size.
    pub const DEFAULT: Self = Self(100);
    pub const MIN: Self = Self(50);
    pub const MAX: Self = Self(300);
    /// Percentage points one zoom step moves.
    pub const STEP: u16 = 10;

    /// The zoom at `percent`, clamped to `[MIN, MAX]`.
    pub fn from_percent(percent: u16) -> Self {
        Self(percent.clamp(Self::MIN.0, Self::MAX.0))
    }

    /// One step larger; stays at [`Self::MAX`].
    pub fn zoom_in(self) -> Self {
        Self::from_percent(self.0.saturating_add(Self::STEP))
    }

    /// One step smaller; stays at [`Self::MIN`].
    pub fn zoom_out(self) -> Self {
        Self::from_percent(self.0.saturating_sub(Self::STEP))
    }

    /// Back to [`Self::DEFAULT`].
    pub fn reset(self) -> Self {
        Self::DEFAULT
    }

    pub fn percent(self) -> u16 {
        self.0
    }

    /// The multiplier for the profile's font size: 1.3 at 130%.
    pub fn factor(self) -> f64 {
        f64::from(self.0) / 100.0
    }

    pub fn is_default(self) -> bool {
        self == Self::DEFAULT
    }

    /// `"130%"` in English; the session language's percent typography otherwise.
    pub fn label(self) -> String {
        // Translators: [status] Pane header › Progress badge, zoom button and tab indicator tooltip; Preferences › opacity, tint and unfocused-text sliders. A percentage: the progress of a program, the font zoom level or the value of a slider. Use your language's percent typography (French: “40 %” with a no-break space). {percent}: a whole number, e.g. `40`.
        gettext_f("{percent}%", &[("percent", &self.0)])
    }
}

impl Default for FontZoom {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_move_ten_points_and_reset_returns_to_default() {
        let z = FontZoom::DEFAULT.zoom_in().zoom_in().zoom_in();
        assert_eq!(z.percent(), 130);
        assert_eq!(z.label(), "130%");
        assert!((z.factor() - 1.3).abs() < 1e-9);
        assert!(!z.is_default());
        assert_eq!(z.zoom_out().percent(), 120);
        assert!(z.reset().is_default());
        assert_eq!(FontZoom::default(), FontZoom::DEFAULT);
    }

    #[test]
    fn zoom_clamps_to_its_bounds() {
        let mut z = FontZoom::DEFAULT;
        for _ in 0..100 {
            z = z.zoom_in();
        }
        assert_eq!(z, FontZoom::MAX);
        for _ in 0..100 {
            z = z.zoom_out();
        }
        assert_eq!(z, FontZoom::MIN);
        assert_eq!(FontZoom::from_percent(0), FontZoom::MIN);
        assert_eq!(FontZoom::from_percent(u16::MAX), FontZoom::MAX);
        assert_eq!(FontZoom::from_percent(55).zoom_out(), FontZoom::MIN);
    }
}
