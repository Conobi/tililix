//! The link under the mouse pointer: an OSC 8 link, read from the live
//! terminal and followed across soft wraps, or else a URL found in the drawn
//! row's text; the pointer shape and the pane's link pill follow it.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::borrow::Cow;
use std::time::Duration;
use tililix_core::bench::LockSite;
use tililix_term::shared::{LockMode, TryLock};
use tililix_vt::snapshot::Snapshot;
use tililix_vt::{Cell, CellFlags, Screen, Terminal};

use super::selection::{url_at, HoveredUrl, LinkSource};

/// Cells one OSC 8 lookup visits at most, the pointer's included: the span
/// found by then is the link. Bounds the main thread's time under the lock.
pub(in crate::terminal_widget) const WALK_CAP: usize = 4096;

/// `(viewport row, first col, end col exclusive)` of a link on one row.
pub(in crate::terminal_widget) type RowSpan = (usize, usize, usize);

/// The URIs a lookup compares, kept between lookups so a walk allocates
/// nothing per cell.
#[derive(Debug, Default)]
pub(in crate::terminal_widget) struct LinkBuffers {
    /// The pointer cell's URI.
    target: Vec<u8>,
    /// The URI of the cell being compared.
    probe: Vec<u8>,
}

/// What the walk learns from one cell of the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::terminal_widget) enum Probe {
    /// A wide character's second half (or the placeholder before one that
    /// wrapped): part of the link when the cell before it is.
    Spacer,
    /// Whether the cell carries the pointer cell's link.
    Link(bool),
}

/// An OSC 8 link found around a cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::terminal_widget) struct Osc8Link {
    /// `(viewport row, first col, end col exclusive)`, top to bottom.
    pub(in crate::terminal_widget) spans: Vec<RowSpan>,
    /// Untrusted.
    pub(in crate::terminal_widget) url: String,
    /// First and last viewport rows of the soft-wrapped line walked.
    pub(in crate::terminal_widget) lines: (usize, usize),
}

/// Inclusive bounds, in cells of a line of `len` cells, of the link around
/// cell `hit` (which is linked). One cell backward and one forward in turn,
/// until both sides stop or `cap` cells were visited (`hit` counts as one),
/// so a capped link stays centred on the pointer. `probe` is called once per
/// visited cell, never for `hit`.
pub(in crate::terminal_widget) fn link_span(
    hit: usize,
    len: usize,
    cap: usize,
    mut probe: impl FnMut(usize) -> Probe,
) -> (usize, usize) {
    let (mut start, mut end) = (hit, hit);
    let mut budget = cap.saturating_sub(1);
    let mut back = hit.checked_sub(1);
    let mut forward = (hit + 1 < len).then_some(hit + 1);
    while budget > 0 && (back.is_some() || forward.is_some()) {
        if let Some(i) = back {
            budget -= 1;
            back = match probe(i) {
                Probe::Spacer => i.checked_sub(1),
                Probe::Link(true) => {
                    start = i;
                    i.checked_sub(1)
                }
                Probe::Link(false) => None,
            };
        }
        if budget == 0 {
            break;
        }
        if let Some(i) = forward {
            budget -= 1;
            forward = match probe(i) {
                Probe::Spacer | Probe::Link(true) => {
                    end = i;
                    (i + 1 < len).then_some(i + 1)
                }
                Probe::Link(false) => None,
            };
        }
    }
    (start, end)
}

/// Cells `start..=end` of a line that begins at viewport row `first`, as row
/// spans `(viewport row, first col, end col exclusive)`, top to bottom.
pub(in crate::terminal_widget) fn row_spans(
    first: usize,
    cols: usize,
    start: usize,
    end: usize,
) -> Vec<RowSpan> {
    (start / cols..=end / cols)
        .map(|r| {
            let from = if r == start / cols { start % cols } else { 0 };
            let to = if r == end / cols {
                end % cols + 1
            } else {
                cols
            };
            (first + r, from, to)
        })
        .collect()
}

/// The column of the cell that owns viewport cell `(row, col)`: a wide
/// character's second half belongs to its first. The placeholder at the end
/// of a row whose wide character wrapped (a spacer after no wide character)
/// is its own cell. The only place that adjusts a pointer column.
pub(in crate::terminal_widget) fn lead_col(screen: &Screen, row: usize, col: usize) -> usize {
    let tail = col > 0
        && screen
            .cell(row, col)
            .flags
            .contains(CellFlags::WIDE_CHAR_SPACER)
        && screen
            .cell(row, col - 1)
            .flags
            .contains(CellFlags::WIDE_CHAR);
    if tail {
        col - 1
    } else {
        col
    }
}

/// First and last viewport rows of the soft-wrapped line through `row`.
fn wrapped_line(screen: &Screen, row: usize) -> (usize, usize) {
    let mut first = row;
    while first > 0 && screen.is_row_wrapped(first - 1) {
        first -= 1;
    }
    let mut last = row;
    while last + 1 < screen.rows() && screen.is_row_wrapped(last) {
        last += 1;
    }
    (first, last)
}

/// A drawn cell that can be part of an OSC 8 link: flagged and not concealed.
fn linkable(cell: &Cell) -> bool {
    cell.flags.contains(CellFlags::HYPERLINK) && !cell.attrs.invisible
}

/// The OSC 8 link at viewport `(row, col)` of the drawn frame `snap`, its URIs
/// read from the live `terminal` (lock held): the run of cells with the
/// pointer cell's URI along its soft-wrapped line. `None` when the drawn cell
/// has no link, the live one has none, or a synchronized-output hold is
/// active (the drawn frame is not the live one).
pub(in crate::terminal_widget) fn osc8_link_at(
    snap: &Snapshot,
    terminal: &Terminal,
    row: usize,
    col: usize,
    bufs: &mut LinkBuffers,
) -> Option<Osc8Link> {
    let (screen, cols) = (snap.screen(), snap.cols());
    if row >= snap.rows() || col >= cols || terminal.hold_state().held() {
        return None;
    }
    let col = lead_col(screen, row, col);
    let LinkBuffers { target, probe } = bufs;
    if !linkable(screen.cell(row, col)) || !terminal.hyperlink_at(row, col, target) {
        return None;
    }
    let (first, last) = wrapped_line(screen, row);
    let at = |i: usize| (first + i / cols, i % cols);
    let hit = (row - first) * cols + col;
    let (start, end) = link_span(hit, (last - first + 1) * cols, WALK_CAP, |i| {
        let (r, c) = at(i);
        let cell = screen.cell(r, c);
        if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
            Probe::Spacer
        } else {
            Probe::Link(linkable(cell) && terminal.hyperlink_at(r, c, probe) && *probe == *target)
        }
    });
    Some(Osc8Link {
        spans: row_spans(first, cols, start, end),
        url: String::from_utf8(target.clone()).ok()?,
        lines: (first, last),
    })
}

/// Whether the live `terminal` (lock held) is not yet what the drawn frame
/// `snap` shows at viewport `(row, col)`: the drawn cell is linkable but a
/// synchronized-output hold is active or the live cell has no link. The next
/// frame catches up; reading this as "no link" would drop the hover until the
/// pointer moves again.
pub(in crate::terminal_widget) fn live_lags(
    snap: &Snapshot,
    terminal: &Terminal,
    row: usize,
    col: usize,
    bufs: &mut LinkBuffers,
) -> bool {
    if row >= snap.rows() || col >= snap.cols() {
        return false;
    }
    let col = lead_col(snap.screen(), row, col);
    linkable(snap.screen().cell(row, col))
        && (terminal.hold_state().held() || !terminal.hyperlink_at(row, col, &mut bufs.target))
}

/// A link a press acts on, looked up again at the press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::terminal_widget) struct PressedLink {
    /// The OSC 8 URI or the matched text; untrusted.
    pub(in crate::terminal_widget) url: String,
    pub(in crate::terminal_widget) source: LinkSource,
    /// The hover showed this same target before the press (the pill's): only
    /// then does a Ctrl+click open it or the menu offer it.
    pub(in crate::terminal_widget) hovered: bool,
}

/// The target opening `link` classifies: an OSC 8 URI as it is, a regex URL
/// with `https://` before a bare `www.`.
fn link_target(link: &PressedLink) -> Cow<'_, str> {
    match link.source {
        LinkSource::Osc8 => Cow::Borrowed(link.url.as_str()),
        LinkSource::Regex => tililix_core::link::regex_target(&link.url),
    }
}

/// How long a hover waits for the terminal lock; on a timeout the previous
/// hover stays.
const HOVER_LOCK_BUDGET: Duration = Duration::from_millis(1);

/// What a lookup did.
enum Lookup {
    /// It completed: the link found, if any.
    Found(Option<HoveredUrl>),
    /// The lock was not had within the budget.
    TimedOut,
    /// The live terminal is not the one the frame shows: another viewport, a
    /// synchronized-output hold, or a linked cell not linked live yet.
    Stale,
}

/// What the lock closure read.
enum Read {
    Link(Option<Osc8Link>),
    Stale,
}

impl super::TerminalWidget {
    /// Updates the hovered link and the pointer shape for a pointer at logical
    /// `(x, y)` on the surface, with a short try-lock. A lookup that could not
    /// complete keeps the previous hover and is retried once from an idle,
    /// for a pointer that may not move again.
    pub(in crate::terminal_widget) fn update_hovered_url(&self, x: f64, y: f64) {
        if self.refresh_hover(x, y, LockMode::Try(HOVER_LOCK_BUDGET))
            || self.sel.hover_retry_queued.replace(true)
        {
            return;
        }
        let weak = self.obj().downgrade();
        glib::idle_add_local_once(move || {
            if let Some(widget) = weak.upgrade() {
                let imp = widget.imp();
                if imp.sel.hover_pending.get() {
                    let (x, y) = imp.last_mouse_pos.get();
                    imp.refresh_hover(x, y, LockMode::Try(HOVER_LOCK_BUDGET));
                }
                imp.sel.hover_retry_queued.set(false);
            }
        });
    }

    /// The link a press at logical `(x, y)` acts on, looked up again under a
    /// blocking lock (the hover may be stale: text rewritten or concealed
    /// since the last motion); `None` also when the live viewport is not the
    /// drawn one. The hover, and with it the pill, follows the new reading;
    /// `hovered` says whether it shows the same target as before.
    pub(in crate::terminal_widget) fn link_at_press(&self, x: f64, y: f64) -> Option<PressedLink> {
        let shown = self
            .sel
            .hovered_url
            .borrow()
            .as_ref()
            .map(|h| h.url.clone());
        if !self.refresh_hover(x, y, LockMode::Block) {
            return None;
        }
        let now = self.sel.hovered_url.borrow();
        let now = now.as_ref()?;
        Some(PressedLink {
            hovered: shown.as_deref() == Some(now.url.as_str()),
            url: now.url.clone(),
            source: now.source,
        })
    }

    /// Opens `link` as its scheme says (see `crate::link_open::open`).
    pub(in crate::terminal_widget) fn open_link(&self, link: &PressedLink) {
        crate::link_open::open(&*self.obj(), &link_target(link));
    }

    /// Forgets the hovered link and any pending lookup: the pointer left the
    /// pane.
    pub(in crate::terminal_widget) fn clear_hovered_url(&self) {
        self.sel.last_probe.set(None);
        self.sel.hover_pending.set(false);
        self.set_hovered_url(None);
    }

    /// Looks the link at `(x, y)` up, taking the lock as `mode` says, then sets
    /// the pointer shape. A `Try` lookup is skipped over the cell of the last
    /// completed lookup of the same frame, and inside a fresh hovered link;
    /// `Block` always looks up. False when the lookup timed out or was stale
    /// (the previous hover stays and `hover_pending` is set).
    fn refresh_hover(&self, x: f64, y: f64, mode: LockMode) -> bool {
        let Some(geometry) = self.hit_geometry() else {
            return true;
        };
        let cell = geometry.cell_at(x, y);
        let (generation, tracking, skip) = {
            let snap = self.snapshot();
            let generation = snap.generation();
            let skip = mode != LockMode::Block
                && cell.is_some_and(|(row, col)| {
                    self.sel.last_probe.get() == Some((row, col, generation))
                        || self
                            .sel
                            .hovered_url
                            .borrow()
                            .as_ref()
                            .is_some_and(|h| h.contains(row, col) && h.is_fresh(&snap))
                });
            (generation, snap.modes().mouse_tracking, skip)
        };
        let mut completed = true;
        if !skip {
            let lookup = match cell {
                Some((row, col)) => self.link_at(row, col, mode),
                None => Lookup::Found(None),
            };
            match lookup {
                Lookup::Found(found) => {
                    self.sel
                        .last_probe
                        .set(cell.map(|(row, col)| (row, col, generation)));
                    self.sel.hover_pending.set(false);
                    self.set_hovered_url(found);
                }
                Lookup::TimedOut | Lookup::Stale => {
                    self.sel.hover_pending.set(true);
                    completed = false;
                }
            }
        }
        self.update_pointer_shape(tracking);
        completed
    }

    /// The link at viewport `(row, col)` of the drawn frame: the OSC 8 link
    /// when the drawn cell has one and the live terminal (same viewport)
    /// agrees, else a regex URL of the row; `Stale` while the live terminal
    /// lags the frame (see [`live_lags`]). A refused lock reads as no OSC 8
    /// link.
    fn link_at(&self, row: usize, col: usize, mode: LockMode) -> Lookup {
        let snap = self.snapshot();
        if row >= snap.rows() || col >= snap.cols() {
            return Lookup::Found(None);
        }
        let col = lead_col(snap.screen(), row, col);
        if snap
            .screen()
            .cell(row, col)
            .flags
            .contains(CellFlags::HYPERLINK)
        {
            let viewport = snap.viewport();
            let mut bufs = self.sel.link_bufs.borrow_mut();
            let read = |t: &mut Terminal| {
                if t.scrollbar_state() != (viewport.total, viewport.offset, viewport.len)
                    || live_lags(&snap, t, row, col, &mut bufs)
                {
                    return Read::Stale;
                }
                Read::Link(osc8_link_at(&snap, t, row, col, &mut bufs))
            };
            let attempt = match mode {
                LockMode::Try(budget) => self.try_with_terminal_for(LockSite::Hover, budget, read),
                LockMode::Block => self
                    .with_terminal(LockSite::Hover, read)
                    .map_or(TryLock::Refused, TryLock::Done),
            };
            match attempt {
                TryLock::Done(Read::Link(Some(link))) => {
                    return Lookup::Found(Some(HoveredUrl {
                        spans: link.spans,
                        url: link.url,
                        source: LinkSource::Osc8,
                        lines: link.lines,
                        generation: snap.generation(),
                        viewport,
                    }));
                }
                TryLock::Done(Read::Stale) => return Lookup::Stale,
                TryLock::TimedOut => return Lookup::TimedOut,
                TryLock::Done(Read::Link(None)) | TryLock::Refused => {}
            }
        }
        Lookup::Found(url_at(&snap, row, col))
    }

    /// Stores `found` as the hovered link, redraws when its underline moved,
    /// and emits `hovered-link` when the OSC 8 target the pill shows changed
    /// or moved.
    fn set_hovered_url(&self, found: Option<HoveredUrl>) {
        let pill = |h: Option<&HoveredUrl>| {
            h.filter(|h| h.source == LinkSource::Osc8)
                .map(|h| h.url.clone())
        };
        let (moved, before, after) = {
            let mut current = self.sel.hovered_url.borrow_mut();
            let moved = current.as_ref().map(|h| &h.spans) != found.as_ref().map(|h| &h.spans);
            let before = pill(current.as_ref());
            *current = found;
            (moved, before, pill(current.as_ref()))
        };
        if moved {
            if let Some(surface) = self.surface.borrow().as_ref() {
                surface.queue_draw();
            }
        }
        if before != after || (moved && after.is_some()) {
            self.emit_hovered_link(self.sel.hover_ctrl.get());
        }
    }

    /// Emits `hovered-link` for the hovered OSC 8 link (an empty target when
    /// there is none): the pointer's x and the top and bottom edges of the
    /// link's rows in widget px, and whether its pill shows `now`.
    fn emit_hovered_link(&self, now: bool) {
        let (target, top, bottom) = {
            let hovered = self.sel.hovered_url.borrow();
            let link = hovered.as_ref().filter(|h| h.source == LinkSource::Osc8);
            let edges = link.zip(self.hit_geometry()).map(|(h, g)| {
                let first = h.spans.first().map_or(0, |s| s.0);
                let last = h.spans.last().map_or(first, |s| s.0);
                let (_, top, _, _) = g.cell_rect_logical(first, 0);
                let (_, y, _, height) = g.cell_rect_logical(last, 0);
                (f64::from(top), f64::from(y + height))
            });
            let (top, bottom) = edges.unwrap_or_default();
            (link.map(|h| h.url.clone()).unwrap_or_default(), top, bottom)
        };
        let x = self.last_mouse_pos.get().0;
        self.obj()
            .emit_by_name::<()>("hovered-link", &[&target, &x, &top, &bottom, &now]);
    }

    /// Ctrl went down (a key press, or a motion now carrying it): the pill of
    /// a hovered OSC 8 link shows at once, since a Ctrl+click opens it.
    pub(in crate::terminal_widget) fn on_ctrl_press(&self) {
        self.sel.hover_ctrl.set(true);
        let osc8 = self
            .sel
            .hovered_url
            .borrow()
            .as_ref()
            .is_some_and(|h| h.source == LinkSource::Osc8);
        if osc8 {
            self.emit_hovered_link(true);
        }
    }

    /// `pointer` over a link, else `default` while the program tracks the
    /// mouse, else `text`; set only when it changes. The cursor goes on the
    /// surface: GTK4 shows the deepest widget's cursor, so one set on the
    /// parent would be shadowed.
    pub(in crate::terminal_widget) fn update_pointer_shape(&self, tracking: bool) {
        let name = if self.sel.hovered_url.borrow().is_some() {
            "pointer"
        } else if tracking {
            "default"
        } else {
            "text"
        };
        if self.sel.cursor_name.replace(name) == name {
            return;
        }
        if let Some(surface) = self.surface.borrow().as_ref() {
            surface.set_cursor_from_name(Some(name));
        }
    }

    /// A pointer motion to logical `(x, y)` through the motion handler, with
    /// no modifier.
    #[cfg(test)]
    pub(in crate::terminal_widget) fn hover_for_test(&self, x: f64, y: f64) {
        self.on_motion(x, y, gdk4::ModifierType::empty());
    }

    /// The hovered link as `(target, from OSC 8, row spans)`.
    #[cfg(test)]
    pub(in crate::terminal_widget) fn hovered_link_for_test(
        &self,
    ) -> Option<(String, bool, Vec<RowSpan>)> {
        self.sel
            .hovered_url
            .borrow()
            .as_ref()
            .map(|h| (h.url.clone(), h.source == LinkSource::Osc8, h.spans.clone()))
    }
}

impl crate::terminal_widget::TerminalWidget {
    /// Whether the last menu shown by a right-click was over the hovered
    /// link: it then offers "Open Link" and "Copy Link Address".
    pub(crate) fn has_context_link(&self) -> bool {
        self.imp().sel.context_link.borrow().is_some()
    }

    /// "Open Link": opens the link of the last menu, by the same rules as a
    /// Ctrl+click.
    pub(crate) fn open_context_link(&self) {
        let link = self.imp().sel.context_link.borrow().clone();
        if let Some(link) = link {
            self.imp().open_link(&link);
        }
    }

    /// "Copy Link Address": puts exactly what Open would launch (see
    /// `crate::link_open::address`) on the clipboard and emits
    /// `copied`, so the copy toast follows "Confirm Copies" like any user
    /// copy.
    pub(crate) fn copy_context_link(&self) {
        let link = self.imp().sel.context_link.borrow().clone();
        if let Some(link) = link {
            let target = link_target(&link);
            self.clipboard()
                .set_text(&crate::link_open::address(&target));
            self.emit_by_name::<()>("copied", &[]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The walk over a line written as `L` (the pointer's link), `S` (a wide
    /// character's spacer) and `.` (anything else).
    fn walk(cells: &str, hit: usize) -> (usize, usize) {
        let cells: Vec<char> = cells.chars().collect();
        link_span(hit, cells.len(), WALK_CAP, |i| match cells[i] {
            'S' => Probe::Spacer,
            c => Probe::Link(c == 'L'),
        })
    }

    #[test]
    fn the_walk_stops_at_other_cells_and_keeps_wide_halves() {
        assert_eq!(walk("..LLL..", 3), (2, 4));
        assert_eq!(
            walk("LS.LSL", 3),
            (3, 5),
            "a wide link character keeps its second half"
        );
        assert_eq!(
            walk("LSL", 2),
            (0, 2),
            "backward over a spacer onto its first half"
        );
        assert_eq!(
            walk(".SLL", 2),
            (2, 3),
            "a spacer whose first half is not linked stays out"
        );
        assert_eq!(walk("LLLL", 0), (0, 3), "the line's edges");
    }

    /// Adversary: a link far longer than the cap is cut at the cap, around the
    /// pointer, and the pointer cell is not probed again.
    #[test]
    fn a_huge_link_stops_at_the_walk_cap() {
        let mut probed = 0;
        let (start, end) = link_span(5_000, 10_000, WALK_CAP, |_| {
            probed += 1;
            Probe::Link(true)
        });
        assert_eq!(end - start + 1, WALK_CAP);
        assert!(start < 5_000 && end > 5_000, "both sides of the pointer");
        assert_eq!(probed, WALK_CAP - 1);
        let (start, end) = link_span(0, 10_000, WALK_CAP, |_| Probe::Link(true));
        assert_eq!(
            (start, end),
            (0, WALK_CAP - 1),
            "the budget goes to the side that is left"
        );
    }

    #[test]
    fn a_span_becomes_one_range_per_row() {
        assert_eq!(row_spans(2, 10, 3, 6), [(2, 3, 7)]);
        assert_eq!(row_spans(2, 10, 7, 23), [(2, 7, 10), (3, 0, 10), (4, 0, 4)]);
    }

    fn osc8(uri: &str, text: &str) -> Vec<u8> {
        format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\").into_bytes()
    }

    /// A terminal fed `bytes` and the frame drawn from it.
    fn frame(rows: usize, cols: usize, bytes: &[u8]) -> (Terminal, Snapshot) {
        let mut t = Terminal::without_scrollback(rows, cols).expect("terminal");
        t.feed(bytes);
        let snap = t.snapshot();
        (t, snap)
    }

    /// The link at `(row, col)` as `(spans, URI)`, through fresh buffers.
    fn link(
        snap: &Snapshot,
        t: &Terminal,
        row: usize,
        col: usize,
    ) -> Option<(Vec<RowSpan>, String)> {
        osc8_link_at(snap, t, row, col, &mut LinkBuffers::default()).map(|l| (l.spans, l.url))
    }

    #[test]
    fn a_soft_wrapped_link_is_one_link() {
        let bytes = [
            b"ab".as_slice(),
            &osc8("https://w.example/", "0123456789xyz"),
        ]
        .concat();
        let (t, snap) = frame(4, 10, &bytes);
        let want = Some((vec![(0, 2, 10), (1, 0, 5)], "https://w.example/".to_owned()));
        assert_eq!(link(&snap, &t, 0, 4), want);
        assert_eq!(link(&snap, &t, 1, 4), want, "from the second row");
        assert_eq!(link(&snap, &t, 1, 5), None, "past its end");
        assert_eq!(link(&snap, &t, 0, 1), None, "before it");
        let found = osc8_link_at(&snap, &t, 1, 0, &mut LinkBuffers::default()).expect("a link");
        assert_eq!(found.lines, (0, 1), "the rows of the soft-wrapped line");
    }

    /// Another URI ends a link; concealed cells are never part of one, even
    /// with the same URI.
    #[test]
    fn neighbouring_links_and_concealed_cells_end_a_link() {
        let mut bytes = osc8("https://a.example/", "aaa");
        bytes.extend(osc8("https://b.example/", "bbb"));
        bytes.extend_from_slice(b"\x1b[8m");
        bytes.extend(osc8("https://b.example/", "hid"));
        let (t, snap) = frame(2, 20, &bytes);
        assert_eq!(
            link(&snap, &t, 0, 1),
            Some((vec![(0, 0, 3)], "https://a.example/".to_owned()))
        );
        assert_eq!(
            link(&snap, &t, 0, 4),
            Some((vec![(0, 3, 6)], "https://b.example/".to_owned()))
        );
        assert_eq!(link(&snap, &t, 0, 7), None, "concealed");
    }

    #[test]
    fn a_wide_character_link_keeps_both_halves() {
        let (t, snap) = frame(2, 10, &osc8("https://w.example/", "中文"));
        let want = Some((vec![(0, 0, 4)], "https://w.example/".to_owned()));
        assert_eq!(link(&snap, &t, 0, 1), want, "on a second half");
        assert_eq!(link(&snap, &t, 0, 2), want);
        assert_eq!(lead_col(snap.screen(), 0, 1), 0);
        assert_eq!(lead_col(snap.screen(), 0, 2), 2);
    }

    /// Adversary: the placeholder a wrapped wide character leaves at the end
    /// of a row is not the second half of the cell before it, so it never
    /// shows that cell's link.
    #[test]
    fn a_wrap_placeholder_is_not_a_wide_second_half() {
        let mut bytes = osc8("https://a.example/", "abcd");
        bytes.extend(osc8("https://b.example/", "中"));
        let (t, snap) = frame(3, 5, &bytes);
        assert!(snap
            .screen()
            .cell(0, 4)
            .flags
            .contains(CellFlags::WIDE_CHAR_SPACER));
        assert_eq!(lead_col(snap.screen(), 0, 4), 4);
        assert_ne!(
            link(&snap, &t, 0, 4).map(|l| l.1).as_deref(),
            Some("https://a.example/")
        );
        assert_eq!(
            link(&snap, &t, 0, 3).map(|l| l.1).as_deref(),
            Some("https://a.example/")
        );
    }

    /// A linked drawn cell lags a held or rewritten live terminal; a concealed,
    /// plain or agreeing one does not.
    #[test]
    fn a_frame_lags_a_held_or_rewritten_terminal() {
        let lags = |t: &Terminal, snap: &Snapshot, col: usize| {
            live_lags(snap, t, 0, col, &mut LinkBuffers::default())
        };
        let (mut t, snap) = frame(2, 20, &osc8("https://a.example/", "link"));
        assert!(!lags(&t, &snap, 1), "live and drawn agree");
        assert!(!lags(&t, &snap, 10), "a plain cell");
        t.feed(b"\x1b[?2026h");
        assert!(lags(&t, &snap, 1), "held");
        let (mut t, snap) = frame(2, 20, &osc8("https://a.example/", "link"));
        t.feed(b"\rplain");
        assert!(lags(&t, &snap, 1), "rewritten live, not drawn yet");
        let mut bytes = b"\x1b[8m".to_vec();
        bytes.extend(osc8("https://a.example/", "hid"));
        let (mut t, snap) = frame(2, 20, &bytes);
        t.feed(b"\x1b[?2026h");
        assert!(
            !lags(&t, &snap, 1),
            "a concealed cell is no link to wait for"
        );
    }

    /// The drawn frame may differ from the live screen: during a hold, or once
    /// the cell was rewritten, there is no OSC 8 link.
    #[test]
    fn a_held_or_rewritten_cell_has_no_osc8_link() {
        let (mut t, snap) = frame(2, 10, &osc8("https://a.example/", "link"));
        t.feed(b"\rplain");
        assert_eq!(link(&snap, &t, 0, 0), None, "rewritten");
        let (mut t, snap) = frame(2, 10, &osc8("https://a.example/", "link"));
        t.feed(b"\x1b[?2026h");
        assert_eq!(link(&snap, &t, 0, 0), None, "held");
    }
}
