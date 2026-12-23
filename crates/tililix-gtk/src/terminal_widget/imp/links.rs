//! The link under the mouse pointer: an OSC 8 link, read from the displayed frame and followed
//! across soft wraps, or else a URL found in the drawn row's text; the pointer shape and the
//! pane's link pill follow it. No lookup takes the terminal lock.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::borrow::Cow;
use tililix_engine::readers::frame::Frame;

use super::selection::{url_at, HoveredUrl, LinkSource};

/// `(viewport row, first col, end col exclusive)` of a link on one row.
pub(in crate::terminal_widget) type RowSpan = (usize, usize, usize);

/// An OSC 8 link found around a cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::terminal_widget) struct Osc8Link {
    /// `(viewport row, first col, end col exclusive)`, top to bottom.
    pub(in crate::terminal_widget) spans: Vec<RowSpan>,
    /// Untrusted.
    pub(in crate::terminal_widget) url: String,
    /// First and last viewport rows of the soft-wrapped line the link is on.
    pub(in crate::terminal_widget) lines: (usize, usize),
}

/// The OSC 8 link at viewport `(row, col)` of `frame`: the run of cells with the pointer cell's
/// link along its soft-wrapped rows (the engine bounds the walk). `None` on text with no link
/// and on concealed text.
pub(in crate::terminal_widget) fn link_around(
    frame: &Frame,
    row: usize,
    col: usize,
) -> Option<Osc8Link> {
    if row >= frame.rows() || col >= frame.cols() {
        return None;
    }
    let target = frame.link_at(row, col)?;
    let run = frame.link_span_at(row, col)?;
    let (first, last) = (run.first, run.last);
    let spans = (first.0..=last.0)
        .map(|r| {
            let from = if r == first.0 { first.1 } else { 0 };
            let to = if r == last.0 {
                last.1 + 1
            } else {
                frame.row(r).cells().len()
            };
            (r, from, to)
        })
        .collect();
    let mut top = first.0;
    while top > 0 && frame.row(top - 1).wraps() {
        top -= 1;
    }
    let mut bottom = last.0;
    while bottom + 1 < frame.rows() && frame.row(bottom).wraps() {
        bottom += 1;
    }
    Some(Osc8Link {
        spans,
        url: target.uri.to_owned(),
        lines: (top, bottom),
    })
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

impl super::TerminalWidget {
    /// Updates the hovered link and the pointer shape for a pointer at logical `(x, y)` on the
    /// surface. A motion over the cell of the last lookup of the same frame, or inside a fresh
    /// hovered link, looks nothing up.
    pub(in crate::terminal_widget) fn update_hovered_url(&self, x: f64, y: f64) {
        self.refresh_hover(x, y, false);
    }

    /// The link a press at logical `(x, y)` acts on, looked up again on a frame captured now
    /// (the hover may be stale: text rewritten or concealed since the last motion, and the
    /// displayed frame may not have drawn it yet). The hover,
    /// and with it the pill, follows the new reading; `hovered` says whether it shows the same
    /// target as before.
    pub(in crate::terminal_widget) fn link_at_press(&self, x: f64, y: f64) -> Option<PressedLink> {
        let shown = self
            .sel
            .hovered_url
            .borrow()
            .as_ref()
            .map(|h| h.url.clone());
        self.refresh_snapshot_blocking();
        self.refresh_hover(x, y, true);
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

    /// Forgets the hovered link: the pointer left the pane.
    pub(in crate::terminal_widget) fn clear_hovered_url(&self) {
        self.sel.last_probe.set(None);
        self.set_hovered_url(None);
    }

    /// Looks the link at `(x, y)` up on the displayed frame, then sets the pointer shape.
    /// Unless `force`, a lookup is skipped over the cell of the last one of the same frame
    /// and view, and inside a fresh hovered link.
    fn refresh_hover(&self, x: f64, y: f64, force: bool) {
        let Some(geometry) = self.hit_geometry() else {
            return;
        };
        let cell = geometry.cell_at(x, y);
        let (found, tracking) = {
            let snap = self.snapshot();
            let frame = snap.frame();
            let key = (frame.generation(), frame.viewport().offset);
            let skip = !force
                && cell.is_some_and(|(row, col)| {
                    self.sel.last_probe.get() == Some((row, col, key.0, key.1))
                        || self
                            .sel
                            .hovered_url
                            .borrow()
                            .as_ref()
                            .is_some_and(|h| h.contains(row, col) && h.is_fresh(frame))
                });
            if skip {
                (None, snap.modes().mouse_tracking)
            } else {
                let found = cell.map(|(row, col)| self.link_at(frame, row, col));
                self.sel
                    .last_probe
                    .set(cell.map(|(row, col)| (row, col, key.0, key.1)));
                (Some(found.flatten()), snap.modes().mouse_tracking)
            }
        };
        if let Some(found) = found {
            self.set_hovered_url(found);
        }
        self.update_pointer_shape(tracking);
    }

    /// The link at viewport `(row, col)` of `frame`: the OSC 8 link when the cell has one, else
    /// a regex URL of the row.
    fn link_at(&self, frame: &Frame, row: usize, col: usize) -> Option<HoveredUrl> {
        if row >= frame.rows() || col >= frame.cols() {
            return None;
        }
        if let Some(link) = link_around(frame, row, col) {
            return Some(HoveredUrl {
                spans: link.spans,
                url: link.url,
                source: LinkSource::Osc8,
                lines: link.lines,
                generation: frame.generation(),
                viewport: frame.viewport(),
            });
        }
        url_at(frame, row, col)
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
    use tililix_render::compat::testing::Term;
    use tililix_render::compat::Snapshot;

    fn osc8(uri: &str, text: &str) -> Vec<u8> {
        format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\").into_bytes()
    }

    /// The frame drawn from a terminal fed `bytes`.
    fn frame(rows: usize, cols: usize, bytes: &[u8]) -> Snapshot {
        let mut term = Term::new(rows, cols, (8, 16), [255; 3], [0; 3]);
        term.feed(bytes);
        term.snapshot()
    }

    /// The link at `(row, col)` as `(spans, URI)`.
    fn link(snap: &Snapshot, row: usize, col: usize) -> Option<(Vec<RowSpan>, String)> {
        link_around(snap.frame(), row, col).map(|l| (l.spans, l.url))
    }

    #[test]
    fn a_soft_wrapped_link_is_one_link() {
        let bytes = [
            b"ab".as_slice(),
            &osc8("https://w.example/", "0123456789xyz"),
        ]
        .concat();
        let snap = frame(4, 10, &bytes);
        let want = Some((vec![(0, 2, 10), (1, 0, 5)], "https://w.example/".to_owned()));
        assert_eq!(link(&snap, 0, 4), want);
        assert_eq!(link(&snap, 1, 4), want, "from the second row");
        assert_eq!(link(&snap, 1, 5), None, "past its end");
        assert_eq!(link(&snap, 0, 1), None, "before it");
        let found = link_around(snap.frame(), 1, 0).expect("a link");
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
        let snap = frame(2, 20, &bytes);
        assert_eq!(
            link(&snap, 0, 1),
            Some((vec![(0, 0, 3)], "https://a.example/".to_owned()))
        );
        assert_eq!(
            link(&snap, 0, 4),
            Some((vec![(0, 3, 6)], "https://b.example/".to_owned()))
        );
        assert_eq!(link(&snap, 0, 7), None, "concealed");
    }

    #[test]
    fn a_wide_character_link_keeps_both_halves() {
        let snap = frame(2, 10, &osc8("https://w.example/", "\u{4e2d}\u{6587}"));
        let want = Some((vec![(0, 0, 4)], "https://w.example/".to_owned()));
        assert_eq!(link(&snap, 0, 1), want, "on a second half");
        assert_eq!(link(&snap, 0, 2), want);
    }

    /// Adversary: the placeholder a wrapped wide character leaves at the end
    /// of a row is not the second half of the cell before it, so it never
    /// shows that cell's link.
    #[test]
    fn a_wrap_placeholder_is_not_a_wide_second_half() {
        let mut bytes = osc8("https://a.example/", "abcd");
        bytes.extend(osc8("https://b.example/", "\u{4e2d}"));
        let snap = frame(3, 5, &bytes);
        assert_ne!(
            link(&snap, 0, 4).map(|l| l.1).as_deref(),
            Some("https://a.example/")
        );
        assert_eq!(
            link(&snap, 0, 3).map(|l| l.1).as_deref(),
            Some("https://a.example/")
        );
    }

    /// A pointer outside the frame finds nothing, whatever it is asked.
    #[test]
    fn a_cell_outside_the_frame_has_no_link() {
        let snap = frame(2, 10, &osc8("https://a.example/", "link"));
        assert_eq!(link(&snap, 9, 0), None);
        assert_eq!(link(&snap, 0, 99), None);
    }
}
