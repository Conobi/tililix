//! When a pane briefly shows its size, and the text it shows.
//!
//! Like Ghostty's `resize-overlay = after-first`: a pane's first grid shows
//! nothing, later changes do. Times are passed in, so this stays clock-free.

use std::time::{Duration, Instant};

use tililix_i18n::gettext_f;

use crate::FontZoom;

/// How long after a pane is mapped its grid changes stay silent: mapping
/// allocates the pane a few times before it settles.
pub const SETTLE: Duration = Duration::from_millis(300);

/// `"96 × 30"` (columns × rows), or `"130% · 96 × 30"` when `zoom` is given;
/// in the session language.
pub fn size_hint_text(cols: usize, rows: usize, zoom: Option<FontZoom>) -> String {
    match zoom {
        Some(zoom) => gettext_f(
            // Translators: [label] Pane › Size pill. Shown while a pane is resized or zoomed. {zoom}: the zoom level, e.g. `130%`. {cols}: columns, e.g. `96`. {rows}: rows, e.g. `30`. Max 30 chars.
            "{zoom} · {cols} × {rows}",
            &[("zoom", &zoom.label()), ("cols", &cols), ("rows", &rows)],
        ),
        // Translators: [label] Pane › Size pill. Shown while a pane is resized. {cols}: columns, e.g. `96`. {rows}: rows, e.g. `30`. Max 20 chars.
        None => gettext_f("{cols} × {rows}", &[("cols", &cols), ("rows", &rows)]),
    }
}

/// Decides, per pane, which grid changes and zooms show the size hint.
#[derive(Debug, Clone, Default)]
pub struct SizeHintTracker {
    /// The last grid seen, `(cols, rows)`.
    last: Option<(usize, usize)>,
    /// Changes before this instant are silent.
    settle_until: Option<Instant>,
}

impl SizeHintTracker {
    /// The pane was (re)mapped at `now`: its sizes stay silent for [`SETTLE`].
    pub fn on_mapped(&mut self, now: Instant) {
        self.settle_until = Some(now + SETTLE);
    }

    /// Records the grid `(cols, rows)` set at `now`, returning it when the hint
    /// should show: not for the first grid, an unchanged one, or while settling.
    pub fn on_grid(&mut self, cols: usize, rows: usize, now: Instant) -> Option<(usize, usize)> {
        let grid = (cols, rows);
        let previous = self.last.replace(grid);
        let changed = previous.is_some_and(|p| p != grid);
        (changed && !self.settling(now)).then_some(grid)
    }

    /// Whether a zoom changed at `now` shows the hint: yes, unless settling.
    pub fn on_zoom(&self, now: Instant) -> bool {
        !self.settling(now)
    }

    fn settling(&self, now: Instant) -> bool {
        self.settle_until.is_some_and(|until| now < until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_shows_the_grid_and_the_zoom_when_given() {
        assert_eq!(size_hint_text(96, 30, None), "96 × 30");
        let zoom = FontZoom::DEFAULT.zoom_in().zoom_in().zoom_in();
        assert_eq!(size_hint_text(96, 30, Some(zoom)), "130% · 96 × 30");
    }

    #[test]
    fn the_first_grid_and_unchanged_grids_are_silent() {
        let now = Instant::now();
        let mut t = SizeHintTracker::default();
        assert_eq!(t.on_grid(80, 24, now), None, "first grid");
        assert_eq!(t.on_grid(80, 24, now), None, "unchanged");
        assert_eq!(t.on_grid(96, 30, now), Some((96, 30)));
        assert_eq!(t.on_grid(96, 31, now), Some((96, 31)));
    }

    #[test]
    fn changes_while_settling_are_silent_but_recorded() {
        let now = Instant::now();
        let mut t = SizeHintTracker::default();
        t.on_grid(80, 24, now);
        t.on_mapped(now);
        assert_eq!(t.on_grid(90, 24, now + SETTLE / 2), None);
        assert!(!t.on_zoom(now + SETTLE / 2));
        let later = now + SETTLE;
        assert_eq!(t.on_grid(90, 24, later), None, "recorded while settling");
        assert_eq!(t.on_grid(100, 24, later), Some((100, 24)));
        assert!(t.on_zoom(later));
        assert!(SizeHintTracker::default().on_zoom(now), "never mapped");
    }
}
