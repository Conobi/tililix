//! The whole-percent slider shared by Preferences and the first-run setup, and the per-frame
//! hand-off of its live applies.

use tililix_i18n::gettext_f;

/// `value` clamped to `0..=1` and rounded to a whole percent (`0.371` becomes `0.37`).
pub(crate) fn whole_percent(value: f64) -> f64 {
    (value.clamp(0.0, 1.0) * 100.0).round() / 100.0
}

/// A slider value as the whole percentage the user reads, in the session language's percent
/// typography; shared by every percent slider so they never disagree.
pub(crate) fn format_percent(value: f64) -> String {
    let percent = (value.clamp(0.0, 1.0) * 100.0).round() as u32;
    // Translators: [status] Pane header › Progress badge, zoom button and tab indicator tooltip; Preferences › opacity, tint and unfocused-text sliders. A percentage: the progress of a program, the font zoom level or the value of a slider. Use your language's percent typography (French: “40 %” with a no-break space). {percent}: a whole number, e.g. `40`.
    gettext_f("{percent}%", &[("percent", &percent)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_snaps_to_a_whole_percent_inside_the_range() {
        assert_eq!(whole_percent(0.371), 0.37);
        assert_eq!(whole_percent(0.375), 0.38);
        assert_eq!(whole_percent(-0.2), 0.0);
        assert_eq!(whole_percent(1.4), 1.0);
        assert_eq!(whole_percent(0.9), 0.9);
    }

    #[test]
    fn a_value_shows_as_a_whole_percentage() {
        assert_eq!(format_percent(0.37), "37%");
        assert_eq!(format_percent(0.0), "0%");
        assert_eq!(format_percent(1.0), "100%");
    }
}
