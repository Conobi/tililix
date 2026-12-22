//! Terminal pane widget.
//!
//! A custom [`gtk4::Widget`] whose one child, a `PaneSurface`, covers the whole
//! pane wrapper (header strip included) and shows the GL renderer's texture.
//! Wires together the PTY process, the VT terminal engine and the renderer so
//! that keystrokes flow from GTK to the shell and output flows from the shell
//! back to the screen.
//!
//! ## Data flow
//!
//! ```text
//! Keyboard ──► KeyEncoder ──► PtyWriter ──► PTY          (main thread)
//!
//! PTY ──► parse thread: feed under the terminal lock,
//!         merge events, write replies through PtyWriter
//!                │ wake (G_PRIORITY_HIGH_IDLE)
//!                ▼
//! main thread: apply events ──► queue draw
//!              surface snapshot(): copy dirty rows into the Snapshot (lock
//!                    held briefly), build FrameParams, the presenter renders
//!                    with no lock ──► GL texture ──► GSK
//! ```

mod appearance;
pub(crate) use appearance::write_terminal_colors;
mod imp;
#[cfg(test)]
mod tests;

use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use gtk4::prelude::WidgetExt;
use std::sync::atomic::{AtomicU64, Ordering};
use tililix_core::search::matches::Nav;
use tililix_i18n::{gettext, gettext_f};

/// Sets what the next `TerminalWidget::new()` spawns, and the pane number
/// exported to it as `TILILIX_PANE` (`None` exports none).
///
/// Call on the GTK main thread right before construction: `constructed()`
/// takes the value and panics if it is missing.
pub(crate) fn set_pending_launch(
    launch: impl Into<tililix_pty::PaneLaunch>,
    pane_number: Option<u32>,
) {
    imp::PENDING_LAUNCH.with(|s| *s.borrow_mut() = Some((launch.into(), pane_number)));
}

/// What screen readers announce for a pane: "Terminal pane N" with its public
/// number, so the spoken number is the one `tililix list` shows and the CLI
/// accepts. Unnumbered (no application) panes are just "Terminal pane".
fn accessible_label(pane_number: Option<u32>) -> String {
    match pane_number {
        // Translators: [a11y-name] Terminal pane. Read by screen readers; the number tells panes apart and matches `tililix list`. {n}: the pane's number, e.g. `2`.
        Some(n) => gettext_f("Terminal pane {n}", &[("n", &n)]),
        // Translators: [a11y-name] Terminal pane. Read by screen readers for a pane that has no number yet.
        None => gettext("Terminal pane"),
    }
}

/// A pane's pacing identity: a process-wide serial minted at widget
/// construction, kept across window moves (the widget does not know its
/// `PaneId`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PaneKey(u64);

impl PaneKey {
    /// A key no other pane of this process had.
    fn mint() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Sets the profile font family consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_font_family(family: Option<String>) {
    imp::PROFILE_FONT_FAMILY.with(|s| *s.borrow_mut() = family);
}

/// Sets the profile font size consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_font_size(size: Option<f64>) {
    imp::PROFILE_FONT_SIZE.with(|s| *s.borrow_mut() = size);
}

/// Sets the profile cursor style consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_cursor_style(style: Option<tililix_core::CursorStyle>) {
    imp::PROFILE_CURSOR_STYLE.with(|s| *s.borrow_mut() = style);
}

/// Sets the profile scrollback lines consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_scrollback(lines: Option<usize>) {
    imp::PROFILE_SCROLLBACK.with(|s| *s.borrow_mut() = lines);
}

/// Sets the profile's `kitty_file_mediums` consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_kitty_file_mediums(on: bool) {
    imp::PROFILE_KITTY_FILE_MEDIUMS.with(|s| *s.borrow_mut() = Some(on));
}

glib::wrapper! {
    /// Terminal pane widget.
    ///
    /// A focusable custom widget whose `PaneSurface` child shows the GL
    /// renderer's texture of a libghostty-vt terminal fed by a PTY process.
    /// Keyboard input is encoded and sent to the shell; PTY output is parsed
    /// by the VT engine and rendered from a snapshot.
    pub struct TerminalWidget(ObjectSubclass<imp::TerminalWidget>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

#[cfg(test)]
thread_local! {
    /// Whether new panes start a search maintainer; see
    /// [`TerminalWidget::start_maintainers_for_test`].
    static MAINTAINERS_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl TerminalWidget {
    /// Creates a new terminal widget with a PTY-backed terminal surface.
    pub fn new() -> Self {
        Object::builder().build()
    }

    /// Returns the most recent OSC window title, else the launched command's
    /// name (see `Launch::title`), else empty. Never the derived title: the
    /// shaders' Title event and its callers want only what a program sent.
    pub fn current_title(&self) -> String {
        self.imp().current_title.borrow().clone()
    }

    /// What the tab and pane header show: [`Self::current_title`], else the title derived
    /// from the pane's process (shell directory or running program), else empty.
    pub fn display_title(&self) -> String {
        let sent = self.current_title();
        if sent.is_empty() {
            self.imp().derived_title.borrow().clone()
        } else {
            sent
        }
    }

    /// Returns the Pango font family configured for this terminal.
    pub(crate) fn font_family(&self) -> String {
        self.imp().font_request.borrow().family.clone()
    }

    /// Returns the scroll adjustment for use by an external scrollbar widget.
    pub fn scroll_adjustment(&self) -> gtk4::Adjustment {
        self.imp().scroll_adjustment.clone()
    }

    /// Stores a weak reference to the scrollbar widget for visibility toggling.
    pub(crate) fn set_scrollbar_widget(&self, scrollbar: &gtk4::Scrollbar) {
        let weak = glib::WeakRef::new();
        weak.set(Some(scrollbar));
        *self.imp().scrollbar_widget.borrow_mut() = Some(weak);
    }

    /// Sets whether the user is actively dragging the scrollbar thumb.
    ///
    /// While `true`, programmatic adjustment updates from
    /// [`sync_scroll_adjustment`](Self::sync_scroll_adjustment) are suppressed
    /// so the thumb does not jump under the user's pointer.
    pub(crate) fn set_user_dragging(&self, dragging: bool) {
        self.imp().is_user_dragging.set(dragging);
    }

    /// Re-syncs the scroll adjustment from the terminal's scrollbar state.
    ///
    /// Delegates to the imp's `sync_adjustment_from_terminal`, which reads
    /// `(total, offset, visible_len)` from the VT engine and configures
    /// the [`gtk4::Adjustment`] accordingly. Skipped automatically when
    /// the user is dragging the scrollbar thumb.
    pub(crate) fn sync_scroll_adjustment(&self) {
        self.imp().sync_adjustment_from_terminal();
    }

    /// Attempts a performable action. Returns `true` if the action executed
    /// and the key should be consumed; `false` if the action cannot perform
    /// and the key should pass through to the terminal.
    fn try_perform_action(&self, action: &str) -> bool {
        match action {
            "terminal.copy" => {
                if self.imp().has_selection() {
                    self.imp().copy_selection_to_clipboard(self);
                    true
                } else {
                    false
                }
            }
            "terminal.paste" => {
                self.imp().paste_from_clipboard(self, &self.clipboard());
                true
            }
            // This pane, not the tab's focused one the group action targets.
            "terminal.zoom-in" => {
                self.zoom_in();
                true
            }
            "terminal.zoom-out" => {
                self.zoom_out();
                true
            }
            "terminal.zoom-normal" => {
                self.zoom_reset();
                true
            }
            // The find key: with the card open, it selects the query.
            "terminal.find" => {
                self.open_find_with(true);
                true
            }
            "terminal.find-next" => self.find_nav(Nav::Next),
            "terminal.find-previous" => self.find_nav(Nav::Previous),
            _ => self.activate_action(action, None).is_ok(),
        }
    }

    /// Forces the pane surface to re-measure and repaint.
    ///
    /// A terminal adopted into a freshly-created tab (a pane torn off into a
    /// new tab or window) is reparented while that tab is not yet realized, so
    /// it can keep a stale allocation and never repaint on its own once the
    /// page maps. A fresh terminal, by contrast, self-repaints from its shell's
    /// first output. Calling this once the destination page is realized
    /// re-allocates the surface (its geometry hook resizes the grid when the
    /// size differs) and redraws the current grid.
    pub(crate) fn force_repaint(&self) {
        if let Some(surface) = self.imp().surface.borrow().as_ref() {
            surface.queue_resize();
            surface.queue_draw();
        }
    }

    /// Logical px of the pane's top strip that the header or the context rule
    /// covers. The surface keeps covering it; the grid starts below it and is
    /// resized now (the allocation does not change with the inset).
    pub(crate) fn set_top_inset(&self, logical_px: i32) {
        if let Some(surface) = self.imp().surface.borrow().as_ref() {
            surface.set_top_inset(logical_px);
        }
        // The find card sits below the strip.
        self.imp().search.top_inset.set(logical_px);
        self.imp().update_card_insets();
    }

    /// Whether splitting a `pane`-sized (logical px) slot of this terminal
    /// along `direction` leaves both terminals at least
    /// [`tililix_core::MIN_PANE_COLS`] x [`tililix_core::MIN_PANE_ROWS`] at its font and
    /// scale, with a `handle` px divider and an `inset` px header over each half. True while
    /// the slot is unallocated or the pane has no font yet.
    pub(crate) fn split_fits(
        &self,
        pane: (i32, i32),
        direction: tililix_core::SplitDirection,
        handle: i32,
        inset: i32,
    ) -> bool {
        self.imp().split_fits(pane, direction, handle, inset)
    }

    /// Opens this pane's find card, or focuses its entry when it is open
    /// ("Find…" in the menu: never selects the query).
    pub(crate) fn open_find(&self) {
        self.open_find_with(false);
    }

    /// Opens the card from a LOW-priority idle: a closing popover menu queues
    /// a focus grab back to the terminal on a default-priority idle, which
    /// must run first. `select` selects the query of an open card.
    fn open_find_with(&self, select: bool) {
        let weak = glib::prelude::ObjectExt::downgrade(self);
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            if let Some(widget) = weak.upgrade() {
                widget.imp().show_find(select);
            }
            glib::ControlFlow::Break
        });
    }

    /// Closes the card (no-op when closed). The card's own Escape and close
    /// button close it in the app; tests close it here.
    #[cfg(test)]
    pub(crate) fn close_find(&self) {
        self.imp().close_find();
    }

    /// One step through the matches; `false` when the card is closed or
    /// the query empty, so the key goes to the program.
    pub(crate) fn find_nav(&self, nav: Nav) -> bool {
        self.imp().find_nav(nav)
    }

    /// Builds the card and marks strip for a new wrapper.
    pub(crate) fn build_search_ui(&self) -> imp::SearchUi {
        self.imp().build_search_ui()
    }

    /// Gives this pane the keyboard: its card's entry when the keys belong
    /// there (a relayout or a reconcile then hands them back to the query),
    /// else the terminal.
    pub(crate) fn grab_keyboard_focus(&self) {
        let search = &self.imp().search;
        let card = search.card.borrow().clone();
        match card {
            Some(card) if search.open.get() && search.card_wants_keys.get() => {
                card.focus_entry(false)
            }
            _ => {
                self.grab_focus();
            }
        }
    }

    /// A deliberate focus move away from this pane's card: its next grab
    /// gives the keys to the terminal.
    pub(crate) fn release_card_keys(&self) {
        self.imp().release_card_keys();
    }

    /// The pane's find card has the keys.
    pub(crate) fn search_card_focused(&self) -> bool {
        self.imp().search.card_focused.get()
    }

    /// This pane's key in its window's pacer.
    pub(crate) fn pane_key(&self) -> PaneKey {
        self.imp().pane_key
    }

    /// A slow tick routed this pane's deferred output: queues a draw.
    pub(crate) fn draw_paced(&self) {
        let imp = self.imp();
        if imp.is_visible() {
            imp.queue_draw();
            #[cfg(feature = "bench")]
            crate::bench::record_pacing(imp.pane_number.get(), crate::bench::PacingEvent::Fired);
        }
    }

    /// The pane's public number for the bench log; `None` outside an application.
    #[cfg(feature = "bench")]
    pub(crate) fn bench_pane_number(&self) -> Option<u32> {
        self.imp().pane_number.get()
    }

    /// One animation step: moves `anim_seq` so the frame key changes, then queues a draw.
    /// Called by the pane's surface tick (focused) and the window's slow tick (unfocused
    /// `always`).
    pub(crate) fn advance_animation(&self) {
        let imp = self.imp();
        imp.frame
            .anim_seq
            .set(imp.frame.anim_seq.get().wrapping_add(1));
        imp.queue_draw();
    }

    /// The newest texture of the pane's presenter. Test-only.
    #[cfg(test)]
    pub(crate) fn latest_texture_for_test(&self) -> Option<gdk4::Texture> {
        self.imp()
            .surface
            .borrow()
            .as_ref()?
            .with_presenter(|p| p.latest())
    }

    /// The presenter's cell size in device px, once a font is applied. Test-only.
    #[cfg(test)]
    pub(crate) fn device_cell_for_test(&self) -> Option<(u32, u32)> {
        self.imp().cell_metrics().map(|m| (m.width, m.height))
    }

    /// The `(cols, rows)` the terminal was last resized to. Test-only.
    #[cfg(test)]
    pub(crate) fn grid_for_test(&self) -> Option<(usize, usize)> {
        self.imp().frame.grid.get().map(|g| (g.cols, g.rows))
    }

    /// Feeds `bytes` as program output, then copies the snapshot the way a draw does.
    /// Test-only.
    #[cfg(test)]
    pub(crate) fn feed_and_refresh_for_test(&self, bytes: &[u8]) {
        let imp = self.imp();
        imp.with_terminal(tililix_core::bench::LockSite::Other, |t| t.feed(bytes));
        imp.refresh_snapshot_blocking();
    }

    /// Sets the title the way a program's OSC title does: stored as `current_title`, so the
    /// derived title yields to it, then announced. Takes text an OSC cannot carry. Test-only.
    #[cfg(test)]
    pub(crate) fn set_title_for_test(&self, title: &str) {
        use glib::prelude::ObjectExt as _;
        let title = title.to_owned();
        *self.imp().current_title.borrow_mut() = title.clone();
        self.emit_by_name::<()>("title-changed", &[&title]);
    }

    /// Params of the last frame handed to the presenter. Test-only.
    #[cfg(test)]
    pub(crate) fn last_frame_params(&self) -> Option<tililix_render::types::FrameParams> {
        self.imp().frame.last_params.borrow().clone()
    }

    /// The public pane number this terminal was built with, which its
    /// accessible label announces; `None` when built outside an application.
    /// Test-only: GTK offers no getter for an accessible label.
    #[cfg(test)]
    pub(crate) fn pane_number(&self) -> Option<u32> {
        self.imp().pane_number.get()
    }

    #[cfg(test)]
    pub(crate) fn find_card_for_test(&self) -> Option<crate::find_card::FindCard> {
        self.imp().search.card.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn user_scroll_epoch_for_test(&self) -> u64 {
        self.imp().search.user_scroll_epoch.get()
    }

    /// The strip's tick rows in px, as its draw function computes them.
    #[cfg(test)]
    pub(crate) fn search_marks_for_test(&self) -> Vec<u32> {
        let imp = self.imp();
        let height = imp.search.marks.borrow().as_ref().map_or(0, |m| m.height());
        let (rows, total) = imp.search.mark_rows.borrow().clone();
        tililix_core::search::mark_buckets(&rows, total, height.max(0) as u32)
    }

    #[cfg(test)]
    pub(crate) fn search_open_for_test(&self) -> bool {
        self.imp().search.open.get()
    }

    /// The latest post answers the newest needle, is complete, and the
    /// search has nothing more to say: no pick waits and the progress is not
    /// building.
    #[cfg(test)]
    pub(crate) fn search_complete_for_test(&self) -> bool {
        let s = &self.imp().search;
        s.latest
            .borrow()
            .as_ref()
            .is_some_and(|u| u.generation == s.generation.get() && u.matches.complete())
            && s.pending.get().is_none()
    }

    #[cfg(test)]
    pub(crate) fn search_counter_for_test(&self) -> String {
        self.find_card_for_test()
            .map(|c| c.counter.text().into())
            .unwrap_or_default()
    }

    /// Makes the panes this thread creates from now on start a search
    /// maintainer; none do otherwise, so a display test that never searches
    /// has no second thread taking its terminal lock.
    #[cfg(test)]
    pub(crate) fn start_maintainers_for_test() {
        MAINTAINERS_FOR_TEST.set(true);
    }

    #[cfg(test)]
    pub(crate) fn search_maintainer_running_for_test(&self) -> bool {
        self.imp().search.maintainer.borrow().is_some()
    }

    /// The maintainer's counters.
    #[cfg(test)]
    pub(crate) fn search_stats_for_test(&self) -> tililix_term::maintainer::Stats {
        self.imp()
            .search
            .maintainer
            .borrow()
            .as_ref()
            .map(tililix_term::maintainer::Maintainer::stats)
            .unwrap_or_default()
    }

    /// The maintainer has nothing left to do: its copy is current.
    #[cfg(test)]
    pub(crate) fn search_settled_for_test(&self) -> bool {
        self.imp()
            .search
            .maintainer
            .borrow()
            .as_ref()
            .is_some_and(tililix_term::maintainer::Maintainer::settled)
    }

    /// What the maintainer was last told about this pane's visibility.
    #[cfg(test)]
    pub(crate) fn search_told_visible_for_test(&self) -> Option<bool> {
        let maintainer = self.imp().search.maintainer.borrow();
        maintainer
            .as_ref()
            .map(tililix_term::maintainer::Maintainer::is_visible)
    }

    /// Lets `event` through the inbox as the maintainer's post would, then
    /// applies it.
    #[cfg(test)]
    pub(crate) fn inject_search_event_for_test(&self, event: tililix_term::maintainer::Event) {
        let s = &self.imp().search;
        let _ = s.inbox.put(event);
        self.imp().apply_search_events();
    }

    /// The newest needle's generation.
    #[cfg(test)]
    pub(crate) fn search_generation_for_test(&self) -> u64 {
        self.imp().search.generation.get()
    }

    /// Pretends the search has been building for `by` longer.
    #[cfg(test)]
    pub(crate) fn age_search_building_for_test(&self, by: std::time::Duration) {
        let s = &self.imp().search;
        if let Some(since) = s.building_since.get() {
            s.building_since
                .set(Some(since.checked_sub(by).unwrap_or(since)));
        }
        self.imp().update_card();
    }
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self::new()
    }
}
