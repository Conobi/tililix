//! The pane's search (the spec's `PaneSearch`): card state, the pane's
//! worker, its latest results and the selection. It lives on the widget, so
//! a pane moved to another tab or window keeps its query, corner, counter
//! and search; the wrapper rebuilds the card from it (`build_search_ui`).
//!
//! The only file of this widget that speaks tililix-term's search API.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;
use tililix_core::search::index::AbsRow;
use tililix_core::search::matches::{Nav, Restart, Want};
use tililix_core::search::view::{
    after_update, applies, navigate, typing_pick, PendingPick, PickFrom, Selection, ViewRows,
};
use tililix_core::search::{counter_label, normalize_query, scroll_target, Corner};
use tililix_term::search::{Command, SearchUpdate, Worker};
use tililix_vt::snapshot::{ScreenKey, Viewport};

use crate::find_card::{counter_description, CardEvent, FindCard};

/// The card and the marks strip of one wrapper.
pub(crate) struct SearchUi {
    pub(crate) card: FindCard,
    pub(crate) marks: gtk4::DrawingArea,
}

/// The newest-wins hand-off from the worker thread: the latest update and
/// whether an idle source is queued to apply it. Never locked inside the
/// terminal lock.
///
/// A post reports the strongest restart since its screen's previous post, so
/// a post that is never applied (overwritten here, or dropped as stale) must
/// not take its restart with it: it is carried into that screen's next post.
/// Otherwise a `Grid` restart followed by a quiet post would reach the card
/// as no restart, and the selection would clear instead of re-selecting.
#[derive(Default)]
pub(crate) struct Slot {
    inner: Mutex<SlotInner>,
}

#[derive(Default)]
struct SlotInner {
    update: Option<SearchUpdate>,
    /// An idle source is queued.
    queued: bool,
    /// Restarts of unapplied posts, per screen (primary, alternate).
    carried: [Option<Restart>; 2],
}

impl SlotInner {
    fn carry(&mut self, update: &SearchUpdate) {
        let carried = &mut self.carried[screen_index(update.screen)];
        *carried = (*carried).max(update.restarted);
    }
}

/// A screen's place in per-screen arrays.
fn screen_index(screen: ScreenKey) -> usize {
    match screen {
        ScreenKey::Primary => 0,
        ScreenKey::Alternate => 1,
    }
}

impl Slot {
    /// Worker thread: keeps `update` (an unapplied older one is dropped, its
    /// restart carried); true when no idle source is queued yet, so the caller
    /// queues one.
    pub(crate) fn put(&self, update: SearchUpdate) -> bool {
        let mut slot = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(old) = slot.update.take() {
            slot.carry(&old);
        }
        slot.update = Some(update);
        !std::mem::replace(&mut slot.queued, true)
    }

    /// Main thread: the newest update, with the strongest restart of its
    /// screen's unapplied posts; the next `put` queues a new source.
    pub(crate) fn take(&self) -> Option<SearchUpdate> {
        let mut slot = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        slot.queued = false;
        let mut update = slot.update.take()?;
        let carried = slot.carried[screen_index(update.screen)].take();
        update.restarted = update.restarted.max(carried);
        Some(update)
    }

    /// Main thread: `update` was taken but dropped as stale; its restart goes
    /// to its screen's next post.
    pub(crate) fn carry(&self, update: &SearchUpdate) {
        let mut slot = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        slot.carry(update);
    }

    /// Forgets everything (the worker is gone).
    pub(crate) fn clear(&self) {
        *self.inner.lock().unwrap_or_else(PoisonError::into_inner) = SlotInner::default();
    }
}

/// The primary screen's selection key and the post it was made in.
type SavedPrimary = (Option<(AbsRow, u32)>, SearchUpdate);

/// The pane's search state. Invariant: `worker` is `Some` exactly while
/// `open` (unless the worker failed to start).
#[derive(Default)]
pub(in crate::terminal_widget) struct SearchState {
    pub(in crate::terminal_widget) open: Cell<bool>,
    /// The entry's text as typed; normalised only on its way to the worker.
    pub(in crate::terminal_widget) query: RefCell<String>,
    pub(in crate::terminal_widget) corner: Cell<Corner>,
    pub(in crate::terminal_widget) worker: RefCell<Option<Worker>>,
    /// The newest needle's generation.
    pub(in crate::terminal_widget) generation: Cell<u64>,
    pub(in crate::terminal_widget) slot: Arc<Slot>,
    /// The last applied post.
    pub(in crate::terminal_widget) latest: RefCell<Option<SearchUpdate>>,
    /// The current match, by key (valid in `latest`'s epoch).
    pub(in crate::terminal_widget) selected: Cell<Option<(AbsRow, u32)>>,
    /// While the alternate screen shows: the primary screen's selection and
    /// the post it was made in, so leaving it follows the key across the
    /// primary copy's changes.
    saved_primary: RefCell<Option<SavedPrimary>>,
    pub(in crate::terminal_widget) pending: Cell<Option<PendingPick>>,
    /// The card's entry has the keys: the pane keeps its focused look.
    pub(in crate::terminal_widget) card_focused: Cell<bool>,
    /// The keys belong in the card: set when its entry takes them, cleared
    /// only by closing the card or a deliberate move (a click on a terminal,
    /// a pane focus action), not by the entry losing them. A relayout
    /// unparents the entry, which drops its focus first; the grab that
    /// follows (`grab_keyboard_focus`) then gives the keys back to the card.
    pub(in crate::terminal_widget) card_wants_keys: Cell<bool>,
    /// Bumped by real user scrolls only; a command scrolls only if unchanged.
    pub(in crate::terminal_widget) user_scroll_epoch: Cell<u64>,
    pub(in crate::terminal_widget) card: RefCell<Option<FindCard>>,
    pub(in crate::terminal_widget) marks: RefCell<Option<gtk4::DrawingArea>>,
    /// Screen rows of the marks, and the scrollback's rows.
    pub(in crate::terminal_widget) mark_rows: Rc<RefCell<(Vec<usize>, usize)>>,
    /// Logical px of header or context rule over the pane's top.
    pub(in crate::terminal_widget) top_inset: Cell<i32>,
    /// The card's colours, from this pane's scheme; one class per pane, kept
    /// across the cards its wrappers build.
    pub(in crate::terminal_widget) style: std::cell::OnceCell<crate::scoped_css::ScopedStyle>,
    /// The needle, epoch and count the marks were computed for: two needles
    /// with the same count (both capped) have different marks.
    marks_for: Cell<Option<(u64, u32, usize)>>,
    /// The needle and count, and when either last changed.
    count_since: Cell<Option<(u64, usize, std::time::Instant)>>,
    last_marks: Cell<Option<std::time::Instant>>,
    /// The queued marks re-check; removed when the card closes.
    marks_timer: RefCell<Option<glib::SourceId>>,
    #[cfg(test)]
    pub(in crate::terminal_widget) applied: Cell<u64>,
    #[cfg(test)]
    pub(in crate::terminal_widget) pokes: Cell<u64>,
}

impl super::TerminalWidget {
    /// Tells the worker new output may be there (output, resize, reveal):
    /// only while the card is open and the pane is visible.
    pub(in crate::terminal_widget) fn search_poke(&self) {
        if !self.search.open.get() || !self.is_visible() {
            return;
        }
        if let Some(worker) = self.search.worker.borrow().as_ref() {
            worker.send(Command::Output);
            #[cfg(test)]
            self.search.pokes.set(self.search.pokes.get() + 1);
        }
    }

    /// A real user scroll moved (or may have moved) the view.
    pub(in crate::terminal_widget) fn note_user_scroll(&self) {
        let epoch = &self.search.user_scroll_epoch;
        epoch.set(epoch.get().wrapping_add(1));
    }

    /// The worker for this pane. Its `post` stores the update in the slot and
    /// queues one idle source when none is pending (the output wake's
    /// pattern); the idle applies it on the main thread.
    fn spawn_worker(&self) -> std::io::Result<Worker> {
        let shared = self
            .shared
            .borrow()
            .clone()
            // i18n-ignore: logged only ("search unavailable")
            .ok_or_else(|| std::io::Error::other("the pane has no terminal"))?;
        let slot = Arc::clone(&self.search.slot);
        let ctx = glib::MainContext::default();
        // Cloned as an `Arc` on the worker thread: cloning the weak ref itself
        // takes a strong ref for a moment, and its release could then be the
        // widget's last, running `dispose` off the main thread.
        let widget = Arc::new(glib::SendWeakRef::from(self.obj().downgrade()));
        Worker::spawn(
            shared,
            Box::new(move |update| {
                if slot.put(update) {
                    let widget = Arc::clone(&widget);
                    super::pty_io::post_wake(&ctx, move || {
                        if let Some(widget) = widget.upgrade() {
                            widget.imp().apply_search_update();
                        }
                    });
                }
            }),
        )
    }

    /// Opens the card, or focuses its entry when it is open; `select` (only
    /// for the find key, which the user presses on purpose) then also selects
    /// the query, which claims PRIMARY. Called from a LOW idle
    /// (`TerminalWidget::open_find`) and, with the card's keys, directly
    /// (`CardEvent::Find`). Reopening searches for the last query again.
    pub(in crate::terminal_widget) fn show_find(&self, select: bool) {
        let s = &self.search;
        let card = s.card.borrow().clone();
        if s.open.get() {
            if let Some(card) = card {
                card.focus_entry(select);
            }
            return;
        }
        match self.spawn_worker() {
            Ok(worker) => *s.worker.borrow_mut() = Some(worker),
            Err(e) => {
                log::warn!("search unavailable: {e}");
                return;
            }
        }
        s.open.set(true);
        let query = s.query.borrow().clone();
        if !query.is_empty() {
            self.send_needle(&query);
        }
        if let Some(card) = card {
            card.set_corner(s.corner.get());
            card.root.set_visible(true);
            self.update_card();
            card.focus_entry(false);
        }
    }

    /// Closes the card: stops and joins the worker (outside any lock hold),
    /// drops results still in the slot, clears the highlights and gives the
    /// terminal the keys. The viewport is not touched; the query is kept.
    pub(in crate::terminal_widget) fn close_find(&self) {
        let s = &self.search;
        if !s.open.replace(false) {
            return;
        }
        s.card_focused.set(false);
        s.card_wants_keys.set(false);
        if let Some(card) = s.card.borrow().clone() {
            card.root.set_visible(false);
        }
        let worker = s.worker.take();
        if let Some(Err(e)) = worker.map(Worker::stop) {
            log::error!("{e}");
        }
        // After the join nothing more is put; an idle already queued finds
        // the slot empty or the card closed.
        s.slot.clear();
        s.latest.take();
        s.selected.set(None);
        s.saved_primary.take();
        s.pending.set(None);
        self.forget_marks();
        // Even a held frame (mode 2026) loses them.
        self.frame
            .snapshot
            .borrow_mut()
            .set_search(Default::default());
        self.update_card();
        self.queue_draw();
        self.refocus_after_card();
    }

    /// The highlights a frame draws from `snap`: built from the latest post
    /// and the selection with that frame's own origin while the card is open
    /// with a query, none otherwise. No terminal lock: the origin was copied
    /// in the draw's hold.
    pub(in crate::terminal_widget) fn search_highlights_for(
        &self,
        snap: &tililix_vt::snapshot::Snapshot,
    ) -> tililix_vt::snapshot::SearchHighlights {
        let s = &self.search;
        if !s.open.get() || s.query.borrow().is_empty() {
            return Default::default();
        }
        let latest = s.latest.borrow();
        let results = latest.as_ref().map(|u| (u.screen, &*u.matches));
        tililix_core::search::view::highlights_for(results, s.selected.get(), snap)
    }

    /// A deliberate move took the keys away from the card (a click on a
    /// terminal, a pane focus action): the next grab gives them to the
    /// terminal.
    pub(in crate::terminal_widget) fn release_card_keys(&self) {
        self.search.card_wants_keys.set(false);
    }

    /// Takes the worker out for `dispose`, which stops it before the PTY.
    pub(in crate::terminal_widget) fn worker_for_dispose(&self) -> Option<Worker> {
        self.search.open.set(false);
        self.search.worker.take()
    }

    /// The gated focus grab back to the tab's focused pane; a bare widget
    /// (tests outside an application) grabs directly.
    fn refocus_after_card(&self) {
        let tab = self
            .obj()
            .ancestor(crate::tab::TabWidget::static_type())
            .and_downcast::<crate::tab::TabWidget>();
        let app = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok());
        match (app, tab.as_ref().and_then(|t| t.tab_id().map(|id| (t, id)))) {
            (Some(app), Some((tab, tid))) => {
                crate::reconcile::queue_focus_grab(&app, tid, tab.focused_pane())
            }
            _ => {
                self.obj().grab_focus();
            }
        }
    }

    /// Sends the normalised `query` as the new needle and records the
    /// typing pick its answer resolves.
    fn send_needle(&self, query: &str) {
        let s = &self.search;
        let Some(generation) = s
            .worker
            .borrow()
            .as_ref()
            .map(|w| w.set_needle(normalize_query(query).into_bytes()))
        else {
            return;
        };
        s.generation.set(generation);
        let latest = s.latest.borrow();
        let view = latest.as_ref().and_then(|u| self.view_rows(u));
        let set = latest.as_ref().map(|u| &*u.matches);
        s.pending.set(Some(typing_pick(
            set,
            s.selected.get(),
            view.as_ref(),
            s.user_scroll_epoch.get(),
        )));
    }

    /// The entry's text changed. An empty query clears the counter and the
    /// highlights at once and tells the worker to stop matching (it keeps
    /// its copy, so the next query is answered from it).
    pub(in crate::terminal_widget) fn set_query(&self, text: &str) {
        let s = &self.search;
        if *s.query.borrow() == text {
            return;
        }
        *s.query.borrow_mut() = text.to_owned();
        if text.is_empty() {
            if let Some(worker) = s.worker.borrow().as_ref() {
                s.generation.set(worker.set_needle(Vec::new()));
            }
            s.latest.take();
            s.selected.set(None);
            s.saved_primary.take();
            s.pending.set(None);
            self.forget_marks();
            self.update_card();
            self.queue_draw();
            return;
        }
        self.send_needle(text);
    }

    /// One step; `false` (fall through to the program) unless the card is
    /// open with a non-empty query.
    pub(in crate::terminal_widget) fn find_nav(&self, nav: Nav) -> bool {
        let s = &self.search;
        if !s.open.get() || s.query.borrow().is_empty() || s.worker.borrow().is_none() {
            return false;
        }
        let epoch = s.user_scroll_epoch.get();
        let selection = {
            let latest = s.latest.borrow();
            match latest.as_ref() {
                Some(update) => {
                    let view = self.view_rows(update);
                    navigate(&update.matches, s.selected.get(), nav, view.as_ref(), epoch)
                }
                // No post yet: the pick waits for the first one.
                None => {
                    let (from, want) = match nav {
                        Nav::Next => (PickFrom::BottomRight, Want::AtOrAbove),
                        Nav::Previous => (PickFrom::TopLeft, Want::AtOrBelow),
                    };
                    Selection {
                        key: None,
                        pending: Some(PendingPick {
                            from,
                            want,
                            command: Some(epoch),
                        }),
                        scroll: None,
                    }
                }
            }
        };
        self.apply_selection(selection);
        true
    }

    /// The view in `update`'s numbering, read in one terminal lock hold:
    /// `None` when the terminal's anchor belongs to another epoch (the
    /// worker restarted; its next post brings the new numbering).
    fn view_rows(&self, update: &SearchUpdate) -> Option<ViewRows> {
        let (anchor, (_, offset, len)) =
            self.with_terminal(LockSite::Other, |t| (t.row_anchor(), t.scrollbar_state()))?;
        let base = match update.screen {
            ScreenKey::Alternate => 0,
            ScreenKey::Primary => {
                let at = anchor.filter(|a| a.mark.epoch == update.matches.epoch())?;
                at.mark.abs.checked_sub(at.y)?
            }
        };
        Some(ViewRows {
            base,
            rows: base + offset..base + offset + len,
        })
    }

    /// The idle source: applies the newest post. Dropped when the card closed
    /// or it answers an older needle. A screen switch saves or restores the
    /// primary screen's selection with the post it was made in; then the
    /// selection follows the rules of `after_update`; the counter, the marks
    /// and a draw follow.
    pub(in crate::terminal_widget) fn apply_search_update(&self) {
        let s = &self.search;
        let Some(update) = s.slot.take() else {
            return;
        };
        if !applies(s.open.get(), s.generation.get(), update.generation) {
            if s.open.get() {
                s.slot.carry(&update);
            }
            return;
        }
        let mut before = s.latest.take();
        let switched = before.as_ref().is_some_and(|b| b.screen != update.screen);
        if switched {
            match update.screen {
                ScreenKey::Alternate => {
                    *s.saved_primary.borrow_mut() =
                        before.take().map(|primary| (s.selected.take(), primary));
                }
                ScreenKey::Primary => {
                    let saved = s.saved_primary.take();
                    s.selected.set(saved.as_ref().and_then(|(key, _)| *key));
                    before = saved.map(|(_, primary)| primary);
                }
            }
        }
        let needs_view = s.pending.get().is_some() || update.restarted.is_some();
        let view = needs_view.then(|| self.view_rows(&update)).flatten();
        let selection = after_update(
            &update.matches,
            before.as_ref().map(|b| &*b.matches),
            s.selected.get(),
            update.restarted,
            s.pending.get(),
            view.as_ref(),
            s.user_scroll_epoch.get(),
        );
        *s.latest.borrow_mut() = Some(update);
        #[cfg(test)]
        s.applied.set(s.applied.get() + 1);
        self.apply_selection(selection);
        self.marks_check();
    }

    /// Hides the strip and drops its rows and timing (closed card, empty
    /// query).
    fn forget_marks(&self) {
        let s = &self.search;
        *s.mark_rows.borrow_mut() = (Vec::new(), 0);
        s.marks_for.set(None);
        s.count_since.set(None);
        s.last_marks.set(None);
        if let Some(timer) = s.marks_timer.take() {
            timer.remove();
        }
        if let Some(marks) = s.marks.borrow().clone() {
            marks.set_visible(false);
        }
    }

    /// Recomputes the marks when `marks_due` says so: every match's start row
    /// (sampled to 1024), as screen rows with the latest snapshot's origin
    /// (base 0 on the alternate screen). While a pass waits for a stable
    /// count or the interval, one timeout re-checks; nothing runs closed.
    fn marks_check(&self) {
        use std::time::{Duration, Instant};
        use tililix_core::search::schedule::{marks_due, MARKS_INTERVAL, MARKS_STABLE};
        let s = &self.search;
        let latest = s.latest.borrow();
        let Some(update) = latest.as_ref().filter(|_| s.open.get()) else {
            return;
        };
        let set = &update.matches;
        let now = Instant::now();
        let needle = update.generation;
        let since = match s.count_since.get() {
            Some((g, len, at)) if (g, len) == (needle, set.len()) => at,
            _ => {
                s.count_since.set(Some((needle, set.len(), now)));
                now
            }
        };
        let up_to_date = s.marks_for.get() == Some((needle, set.epoch(), set.len()));
        let stable_for = now - since;
        let since_last = s.last_marks.get().map(|t| now - t);
        if marks_due(set.complete(), up_to_date, stable_for, since_last) {
            let snap = self.snapshot();
            let vp = snap.viewport();
            let base = match update.screen {
                ScreenKey::Alternate => Some(0),
                ScreenKey::Primary => snap
                    .origin()
                    .filter(|o| o.epoch == set.epoch())
                    .map(|o| o.base),
            };
            if let Some(base) = base {
                let rows = tililix_core::search::matches::mark_rows(set)
                    .into_iter()
                    .filter_map(|row| usize::try_from(row.checked_sub(base)?).ok())
                    .collect();
                *s.mark_rows.borrow_mut() = (rows, usize::try_from(vp.total).unwrap_or(usize::MAX));
                s.marks_for.set(Some((needle, set.epoch(), set.len())));
                s.last_marks.set(Some(now));
            }
            if let Some(marks) = s.marks.borrow().clone() {
                marks.set_visible(!set.is_empty() && vp.total > vp.len);
                marks.queue_draw();
            }
        } else if set.complete() && !up_to_date && s.marks_timer.borrow().is_none() {
            let wait = MARKS_STABLE
                .saturating_sub(stable_for)
                .max(since_last.map_or(Duration::ZERO, |l| MARKS_INTERVAL.saturating_sub(l)))
                .max(Duration::from_millis(1));
            let weak = self.obj().downgrade();
            let timer = glib::timeout_add_local_once(wait, move || {
                if let Some(widget) = weak.upgrade() {
                    // Fired: its id is spent, not removed.
                    let _spent = widget.imp().search.marks_timer.take();
                    widget.imp().marks_check();
                }
            });
            *s.marks_timer.borrow_mut() = Some(timer);
        }
    }

    /// Stores a selection; scrolls to its match when it asks to; the counter
    /// and a draw follow.
    fn apply_selection(&self, selection: Selection) {
        let s = &self.search;
        s.selected.set(selection.key);
        s.pending.set(selection.pending);
        if let Some(i) = selection.scroll {
            self.scroll_to_match(i);
        }
        self.update_card();
        self.queue_draw();
    }

    /// Scrolls so match `i` of the latest post lands a third of the way down:
    /// one lock hold reads the base from the anchor and scrolls to the screen
    /// row; then the scrollbar follows (programmatic: no epoch bump).
    fn scroll_to_match(&self, i: usize) {
        let s = &self.search;
        let Some((m, screen, epoch)) = s
            .latest
            .borrow()
            .as_ref()
            .and_then(|u| u.matches.get(i).map(|m| (*m, u.screen, u.matches.epoch())))
        else {
            return;
        };
        let scrolled = self.with_terminal(LockSite::Other, |t| {
            let base = match screen {
                ScreenKey::Alternate => 0,
                ScreenKey::Primary => {
                    let at = t.row_anchor().filter(|a| a.mark.epoch == epoch)?;
                    at.mark.abs.checked_sub(at.y)?
                }
            };
            let (total, offset, len) = t.scrollbar_state();
            let rows = (
                usize::try_from(m.start.0.checked_sub(base)?).ok()?,
                usize::try_from(m.end.0.checked_sub(base)?).ok()?,
            );
            let row = scroll_target(rows, Viewport { total, offset, len })?;
            t.scroll_viewport_to_row(row);
            Some(())
        });
        if scrolled.flatten().is_some() {
            self.sync_adjustment_from_terminal();
        }
    }

    /// The counter and the error state from the latest post; none while
    /// the card is closed.
    pub(in crate::terminal_widget) fn update_card(&self) {
        let s = &self.search;
        let Some(card) = s.card.borrow().clone() else {
            return;
        };
        let query_empty = !s.open.get() || s.query.borrow().is_empty();
        let latest = s.latest.borrow();
        let (selected, total, complete, capped) =
            latest.as_ref().map_or((None, 0, false, false), |u| {
                let set = &u.matches;
                let k = s
                    .selected
                    .get()
                    .and_then(|key| set.index_of(key))
                    .map(|i| set.k_of(i));
                (k, set.len(), set.complete(), set.capped())
            });
        let (label, error) = counter_label(query_empty, selected, total, complete, capped);
        let words = counter_description(query_empty, selected, total, capped);
        card.set_counter(&label, error, &words);
    }

    /// Answers the card.
    pub(in crate::terminal_widget) fn on_card_event(&self, event: CardEvent) {
        match event {
            CardEvent::QueryChanged(text) => self.set_query(&text),
            CardEvent::Next => {
                self.find_nav(Nav::Next);
            }
            CardEvent::Previous => {
                self.find_nav(Nav::Previous);
            }
            CardEvent::Close => self.close_find(),
            CardEvent::Find => self.show_find(true),
            CardEvent::Action(name) => {
                if let Err(e) = self.obj().activate_action(&name, None) {
                    log::debug!("card action {name}: {e}");
                }
            }
            CardEvent::Focus(focused) => {
                self.search.card_focused.set(focused);
                if focused {
                    self.search.card_wants_keys.set(true);
                }
                self.queue_draw();
            }
            CardEvent::Dropped { centre, pane } => {
                let corner = tililix_core::search::snap_corner(centre, pane);
                self.search.corner.set(corner);
                if let Some(card) = self.search.card.borrow().clone() {
                    card.set_corner(corner);
                }
            }
        }
    }

    /// Keeps the card clear of the header/context rule (top) and of the
    /// scrollbar while it shows (end).
    pub(in crate::terminal_widget) fn update_card_insets(&self) {
        let Some(card) = self.search.card.borrow().clone() else {
            return;
        };
        let scrollbar = self
            .scrollbar_widget
            .borrow()
            .as_ref()
            .and_then(glib::WeakRef::upgrade)
            .filter(|s| s.get_visible())
            .map_or(0, |s| s.measure(gtk4::Orientation::Horizontal, -1).1);
        card.set_insets(self.search.top_inset.get(), scrollbar);
    }

    /// Dresses the card in this pane's scheme (the popover palette of its own
    /// colours, not the focused pane's). Runs when the card is built and when
    /// the pane's scheme changes (`apply_color_config`).
    pub(in crate::terminal_widget) fn update_card_style(&self) {
        let Some(card) = self.search.card.borrow().clone() else {
            return;
        };
        let style = self
            .search
            .style
            .get_or_init(|| crate::scoped_css::ScopedStyle::new("tililix-find-card"));
        card.root.add_css_class(style.class());
        let colors = self
            .base_colors
            .borrow()
            .as_ref()
            .map(|c| (c.foreground, c.background));
        let css = colors.map_or_else(String::new, |(fg, bg)| {
            crate::find_card::palette_css(style.class(), fg, bg)
        });
        style.set(css);
    }

    /// Builds this wrapper's card (and marks strip) from the search state.
    pub(in crate::terminal_widget) fn build_search_ui(&self) -> SearchUi {
        let weak = self.obj().downgrade();
        let card = FindCard::new(move |event| {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_card_event(event);
            }
        });
        let s = &self.search;
        card.set_corner(s.corner.get());
        card.entry.set_text(&s.query.borrow());
        card.root.set_visible(s.open.get());
        // One 2 px tick per bucket in the current-match colour at 70 %,
        // along the scrollbar track; never takes a click.
        let marks = gtk4::DrawingArea::new();
        marks.set_content_width(4);
        marks.set_halign(gtk4::Align::End);
        marks.set_valign(gtk4::Align::Fill);
        marks.set_can_target(false);
        marks.set_visible(false);
        let rows = s.mark_rows.clone();
        marks.set_draw_func(move |_, cr, width, height| {
            let (rows, total) = &*rows.borrow();
            let [r, g, b] = tililix_render::types::SearchColors::default().selected_bg;
            cr.set_source_rgba(
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                0.7,
            );
            for y in tililix_core::search::mark_buckets(rows, *total, height.max(0) as u32) {
                cr.rectangle(0.0, f64::from(y), f64::from(width), 2.0);
            }
            let _ = cr.fill();
        });
        *s.card.borrow_mut() = Some(card.clone());
        *s.marks.borrow_mut() = Some(marks.clone());
        self.update_card();
        self.update_card_insets();
        self.update_card_style();
        SearchUi { card, marks }
    }
}

#[cfg(test)]
mod slot_tests {
    use super::*;
    use tililix_core::search::matches::MatchSet;

    fn post(generation: u64, screen: ScreenKey, restarted: Option<Restart>) -> SearchUpdate {
        SearchUpdate {
            generation,
            matches: Arc::new(MatchSet::new(1)),
            screen,
            restarted,
            stats: tililix_term::search::WorkerStats::default(),
        }
    }

    #[test]
    fn an_overwritten_post_keeps_its_restart() {
        let slot = Slot::default();
        assert!(slot.put(post(1, ScreenKey::Primary, Some(Restart::Grid))));
        assert!(
            !slot.put(post(1, ScreenKey::Primary, None)),
            "one idle source"
        );
        let taken = slot.take().expect("an update");
        assert_eq!(taken.restarted, Some(Restart::Grid));
        assert!(slot.put(post(1, ScreenKey::Primary, None)));
        assert_eq!(
            slot.take().expect("an update").restarted,
            None,
            "carried once"
        );
    }

    #[test]
    fn the_strongest_restart_wins_per_screen() {
        let slot = Slot::default();
        slot.put(post(1, ScreenKey::Primary, Some(Restart::Lost)));
        slot.put(post(1, ScreenKey::Primary, Some(Restart::Grid)));
        slot.put(post(1, ScreenKey::Alternate, Some(Restart::Open)));
        let alt = slot.take().expect("an update");
        assert_eq!(
            alt.restarted,
            Some(Restart::Open),
            "the primary's stays with it"
        );
        slot.put(post(1, ScreenKey::Primary, None));
        assert_eq!(
            slot.take().expect("an update").restarted,
            Some(Restart::Lost)
        );
    }

    #[test]
    fn a_stale_post_hands_its_restart_on() {
        let slot = Slot::default();
        slot.put(post(1, ScreenKey::Primary, Some(Restart::Grid)));
        let stale = slot.take().expect("an update");
        slot.carry(&stale);
        slot.put(post(2, ScreenKey::Primary, None));
        assert_eq!(
            slot.take().expect("an update").restarted,
            Some(Restart::Grid)
        );
        slot.put(post(2, ScreenKey::Primary, Some(Restart::Grid)));
        slot.clear();
        slot.put(post(3, ScreenKey::Primary, None));
        assert_eq!(slot.take().expect("an update").restarted, None, "cleared");
    }
}
