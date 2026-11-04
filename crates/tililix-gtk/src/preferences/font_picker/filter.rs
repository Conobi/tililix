//! Which rows the list shows: the search text, the Monospace switch, and the
//! stored font's row, listed whatever they say.

use super::rows::{PickerRow, RowKey, SYSTEM_TITLE};
use tililix_i18n::gettext;

/// The list filter's inputs.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FilterState {
    pub(super) query: String,
    pub(super) monospace: bool,
    /// The stored font's row: always listed, so the current choice never disappears.
    pub(super) keep: RowKey,
}

impl FilterState {
    /// What the picker opens with: Monospace on, no search.
    pub(super) fn new(keep: RowKey) -> Self {
        Self {
            query: String::new(),
            monospace: true,
            keep,
        }
    }

    /// Whether `row` is listed. The kept row always is. The system row counts as monospace;
    /// entries pass Monospace on their (quick or full) check. The search is a case-insensitive substring of the displayed
    /// name or a member family name; a blank search matches everything.
    pub(super) fn accepts(&self, row: &PickerRow) -> bool {
        if row.key() == self.keep {
            return true;
        }
        let query = self.query.trim();
        match row {
            PickerRow::System => contains_ignoring_case(&gettext(SYSTEM_TITLE), query),
            PickerRow::NotInstalled(_) => false,
            PickerRow::Entry(entry) => {
                (!self.monospace || entry.monospace) && (query.is_empty() || entry.matches(query))
            }
        }
    }
}

/// Case-insensitive substring test; an empty `needle` matches.
fn contains_ignoring_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::font_picker::testing::test_entry;

    /// System, a monospace entry, a proportional one with a second member name, a Nerd one.
    fn rows() -> Vec<PickerRow> {
        let mono = test_entry("Fira Code");
        let mut proportional = test_entry("Inter");
        proportional.monospace = false;
        proportional.members.push("Inter Display".into());
        let mut nerd = test_entry("Hack");
        nerd.family = "Hack Nerd Font Mono".into();
        nerd.members = vec!["Hack Nerd Font Mono".into(), "Hack Nerd Font".into()];
        nerd.nerd = true;
        vec![
            PickerRow::System,
            PickerRow::Entry(mono),
            PickerRow::Entry(proportional),
            PickerRow::Entry(nerd),
        ]
    }

    fn listed(state: &FilterState) -> Vec<String> {
        rows()
            .iter()
            .filter(|row| state.accepts(row))
            .map(PickerRow::title)
            .collect()
    }

    fn keeping(family: &str) -> FilterState {
        FilterState::new(RowKey::Entry(family.into()))
    }

    #[test]
    fn the_picker_opens_on_monospace_fonts() {
        assert_eq!(
            listed(&keeping("Fira Code")),
            ["System monospace font", "Fira Code", "Hack"]
        );
    }

    #[test]
    fn monospace_off_lists_proportional_fonts() {
        let mut state = keeping("Fira Code");
        state.monospace = false;
        assert_eq!(
            listed(&state),
            ["System monospace font", "Fira Code", "Inter", "Hack"]
        );
    }

    #[test]
    fn search_matches_names_and_member_families_ignoring_case() {
        let mut state = keeping("Fira Code");
        state.monospace = false;
        state.query = "DISPLAY".into();
        assert_eq!(listed(&state), ["Fira Code", "Inter"]);
        state.query = "nerd font".into();
        assert_eq!(listed(&state), ["Fira Code", "Hack"]);
        state.query = "Mono".into();
        assert_eq!(
            listed(&state),
            ["System monospace font", "Fira Code", "Hack"]
        );
        state.query = "  ".into();
        assert_eq!(listed(&state).len(), 4, "blank search lists everything");
    }

    #[test]
    fn the_stored_font_is_listed_whatever_the_filters_say() {
        let mut state = keeping("Inter");
        state.query = "zzz".into();
        assert_eq!(listed(&state), ["Inter"]);
        let gone = PickerRow::NotInstalled("Gone Sans".into());
        let state = FilterState {
            keep: gone.key(),
            ..state
        };
        assert!(state.accepts(&gone));
    }
}
