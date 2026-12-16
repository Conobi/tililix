//! The window rule: which of the rebuilt rows the grid shows.

/// The rows of the rebuilt content `V` (`n` rows) the new grid shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Window {
    /// First shown row; rows above it go to history.
    pub start: usize,
    /// Rows shown (the rest of the grid is blank).
    pub keep: usize,
    /// Rows below the window that do not fit and are dropped.
    pub dropped: usize,
    /// Rows to pull from history above row 0 (0 unless pulling, `start == 0` and room is left).
    pub want_pull: usize,
}

/// Chooses the window for `n` content rows in a grid of `h` rows with the cursor on content row
/// `cursor` (`< n`). The cursor keeps `old_below` rows under it when they fit; otherwise the
/// rows under it are cut. With `pull`, a window that starts at row 0 and has room above the
/// cursor asks for `want_pull` rows of history. The cursor row is always inside the window.
pub fn choose_window(n: usize, h: usize, cursor: usize, old_below: usize, pull: bool) -> Window {
    let h = h.max(1);
    let n = n.max(cursor.saturating_add(1));
    let avail_below = n.saturating_sub(cursor).saturating_sub(1);
    let below = old_below.min(avail_below).min(h.saturating_sub(1));
    let end = cursor.saturating_add(1).saturating_add(below);
    let start = end.saturating_sub(h);
    let keep = end.saturating_sub(start);
    let dropped = n.saturating_sub(end);
    let above_wanted = h.saturating_sub(1).saturating_sub(below);
    let want_pull = if pull && start == 0 {
        above_wanted
            .saturating_sub(cursor)
            .min(h.saturating_sub(keep))
    } else {
        0
    };
    Window {
        start,
        keep,
        dropped,
        want_pull,
    }
}
