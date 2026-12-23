//! The pane's search (the spec's `PaneSearch`): card state, the pane's
//! maintainer handle, its latest results and the selection. It lives on the
//! widget, so a pane moved to another tab or window keeps its query, corner,
//! counter and search; the wrapper rebuilds the card from it
//! (`build_search_ui`).
//!
//! The maintainer lives as long as the pane's terminal; the card only tells it
//! when events are wanted and which needle to answer. The only files of this
//! widget that speak tililix-term's search API are this one and
//! `search_cells`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::search::matcher::Key;
use tililix_core::search::matches::{MatchSet, Nav, Want};
use tililix_core::search::progress::Progress;
use tililix_core::search::select::{
    after_update_patient, applies, navigate, typing_pick, PendingPick, PickFrom, Selection,
    ViewLines,
};
use tililix_core::search::{
    card_state, marks_on_screen, normalize_query, Corner, MarkView, Spinner,
};
use tililix_engine::engine::ViewScroll;
use tililix_engine::readers::frame::Frame;
use tililix_engine::readers::search::locate_joined_byte;
use tililix_engine::storage::{
    BlockCache, Cell as EngineCell, LineCellRel, LineId as EngineLine, LocateLimits, LocateResume,
    ReadError, ScreenKey, DEFAULT_CACHE_BYTES,
};
use tililix_term::maintainer::{
    Command, Event, Maintainer, MarksUpdate, MatchesUpdate, ProgressUpdate,
};

use crate::find_card::{counter_description, CardEvent, FindCard};

/// Scan work one placement turn spends on a line (the engine's `max_scan_bytes`): a match
/// deeper into a huge line takes several turns.
const PLACE_SCAN_BYTES: usize = 256 << 10;

/// Turns a placement may wait for a frame that agrees with the history before it gives up.
const PLACE_TRIES: u8 = 8;

/// Bytes of the unsealed tail a placement copies to read a line above the frame.
const PLACE_COPY_BYTES: usize = 4 << 20;

/// The engine's name for a search line (the search store counts the same lines as raw ids).
pub(super) fn eid(raw: u64) -> EngineLine {
    EngineLine::ORIGIN.saturating_add(raw.saturating_sub(EngineLine::ORIGIN.get()))
}

/// How far placing a match got over several turns.
#[derive(Clone, Copy, Default)]
pub(in crate::terminal_widget) struct PlaceProgress {
    resume: Option<LocateResume>,
    /// The match's first byte, once located.
    start: Option<LineCellRel>,
    /// Turns spent waiting for a frame or exact numbers.
    tries: u8,
}

/// How long a pick waits for the copy to read the output it is behind on; a flood can keep the
/// copy behind for as long as it runs.
const PICK_PATIENCE: Duration = Duration::from_secs(1);

/// Where the selected match was located: rows (counted from the first row of its line, across
/// the pieces that continue it) and columns of its first and last byte, valid while the pane's
/// width and `base` hold.
#[derive(Clone, Copy)]
pub(in crate::terminal_widget) struct Placed {
    pub(in crate::terminal_widget) key: Key,
    /// `(row in the line, col)` of the first byte.
    pub(in crate::terminal_widget) start: (u64, u16),
    /// `(row in the line, col)` of the last byte.
    pub(in crate::terminal_widget) end: (u64, u16),
    /// The pane width the rows were counted at.
    pub(in crate::terminal_widget) layout: u64,
    /// The first kept line the rows count from.
    pub(in crate::terminal_widget) base: u64,
}

/// The card and the marks strip of one wrapper.
pub(crate) struct SearchUi {
    pub(crate) card: FindCard,
    pub(crate) marks: gtk4::DrawingArea,
}

/// What the maintainer posted since the main thread last looked.
#[derive(Default)]
pub(crate) struct Drained {
    matches: Option<MatchesUpdate>,
    marks: Option<MarksUpdate>,
    progress: Option<ProgressUpdate>,
}

/// The newest-wins hand-off from the maintainer thread: the latest event of
/// each kind and whether an idle source is queued to apply them. Never locked
/// inside the terminal lock.
#[derive(Default)]
pub(crate) struct Inbox {
    inner: Mutex<InboxInner>,
}

#[derive(Default)]
struct InboxInner {
    drained: Drained,
    /// An idle source is queued.
    queued: bool,
}

impl Inbox {
    /// Maintainer thread: keeps `event` over an unapplied older one of its
    /// kind; true when no idle source is queued yet, so the caller queues one.
    pub(crate) fn put(&self, event: Event) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        match event {
            Event::Matches(u) => inner.drained.matches = Some(u),
            Event::Marks(u) => inner.drained.marks = Some(u),
            Event::Progress(u) => inner.drained.progress = Some(u),
        }
        !std::mem::replace(&mut inner.queued, true)
    }

    /// Main thread: everything posted so far; the next `put` queues a new
    /// source.
    fn take(&self) -> Drained {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.queued = false;
        std::mem::take(&mut inner.drained)
    }

    /// Forgets everything (the card closed).
    fn clear(&self) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drained = Drained::default();
    }
}

/// A screen's place in per-screen arrays.
fn screen_index(screen: ScreenKey) -> usize {
    match screen {
        ScreenKey::Primary => 0,
        ScreenKey::Alternate => 1,
    }
}

/// The marks strip's input: what the maintainer posted, and the view the strip
/// was last placed for (cleared when new marks arrive, so the next placement
/// runs).
#[derive(Default)]
struct MarksState {
    /// Absolute rows, the width they were counted at and the first line they count from.
    posted: Option<(Arc<[u64]>, u64, u64)>,
    placed_for: Option<(MarkView, u64)>,
}

/// The pane's search state. Invariant: the maintainer is `Some` from the
/// terminal's creation to `dispose` (unless it failed to start); events flow
/// only while `open`.
#[derive(Default)]
pub(in crate::terminal_widget) struct SearchState {
    pub(in crate::terminal_widget) open: Cell<bool>,
    /// The entry's text as typed; normalised only on its way to the maintainer.
    pub(in crate::terminal_widget) query: RefCell<String>,
    pub(in crate::terminal_widget) corner: Cell<Corner>,
    pub(in crate::terminal_widget) maintainer: RefCell<Option<Maintainer>>,
    /// The newest needle's generation.
    pub(in crate::terminal_widget) generation: Cell<u64>,
    /// Bytes of the newest needle, as sent.
    needle_len: Cell<usize>,
    pub(in crate::terminal_widget) inbox: Arc<Inbox>,
    /// The last applied match set, with the needle length it answers.
    pub(in crate::terminal_widget) latest: RefCell<Option<MatchesUpdate>>,
    pub(in crate::terminal_widget) latest_len: Cell<usize>,
    /// The current match of each screen (primary, alternate), by key.
    selected: Cell<[Option<Key>; 2]>,
    pub(in crate::terminal_widget) pending: Cell<Option<PendingPick>>,
    /// When the waiting pick began to wait: after `PICK_PATIENCE` it settles on what is known.
    pending_since: Cell<Option<Instant>>,
    /// The last applied progress, for the newest needle.
    progress: Cell<Option<ProgressUpdate>>,
    /// When the search began building, and the timer that shows the spinner.
    pub(in crate::terminal_widget) building_since: Cell<Option<Instant>>,
    spinner_timer: RefCell<Option<glib::SourceId>>,
    /// Where the selected match was last located, for the frame to draw.
    pub(in crate::terminal_widget) placed: Cell<Option<Placed>>,
    /// The frame found the selected match unplaceable for the current layout: locate it again
    /// (once per key and layout), from an idle.
    pub(super) relocate: Cell<Option<(Key, u64)>>,
    pub(super) relocated: Cell<Option<(Key, u64)>>,
    /// The timer of a match being placed over several lock turns.
    place_timer: RefCell<Option<glib::SourceId>>,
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
    /// The marks the maintainer posted, and where they were last placed.
    marks_state: RefCell<MarksState>,
    /// Screen rows of the marks, and the scrollback's rows.
    pub(in crate::terminal_widget) mark_rows: Rc<RefCell<(Vec<usize>, usize)>>,
    /// What the last frame saw of the terminal.
    pub(super) view_seen: Cell<Option<MarkView>>,
    /// The first kept line the last frame's rows count from.
    pub(super) view_base: Cell<u64>,
    /// The block cache the placement's reads share, made on first use.
    cache: RefCell<Option<BlockCache>>,
    /// Logical px of header or context rule over the pane's top.
    pub(in crate::terminal_widget) top_inset: Cell<i32>,
    /// The card's colours, from this pane's scheme; one class per pane, kept
    /// across the cards its wrappers build.
    pub(in crate::terminal_widget) style: std::cell::OnceCell<crate::scoped_css::ScopedStyle>,
}

/// What one placement turn ended with.
enum PlaceStep {
    Done(Placed, bool),
    Pruned,
    More(PlaceProgress),
}

/// Where a located match starts and ends, as `(row in its line, col)`, or why not yet.
enum Ends {
    Cells((u64, u16), (u64, u16)),
    Pruned,
    More(PlaceProgress),
}

/// Whether the rows of the unsealed-or-sealed line `line` up to its row `row` are all on the
/// frame: its first row starts the line and the rows run through `row` within the frame.
fn rows_shown(frame: &Frame, line: u64, row: u64) -> bool {
    let Some(top) =
        (0..frame.rows()).find(|&r| frame.row(r).key().is_some_and(|k| k.line.get() == line))
    else {
        return false;
    };
    if frame.row(top).key().is_none_or(|k| k.start != 0) {
        return false;
    }
    let (mut last, mut left) = (top, row);
    while left > 0 && last + 1 < frame.rows() && frame.row(last).wraps() {
        last += 1;
        left -= 1;
    }
    left == 0
}

/// How a line on the frame's own rows resolved.
enum Located {
    At(Ends),
    /// No row of the frame shows the line, or not all of it.
    NotShown,
    /// The line starts above the frame, or a byte is past its text.
    Unplaceable,
}

/// The cells of the first and last byte of `bytes` (one or two) of the unsealed line `line`,
/// from the frame's rows; rows count from the line's first row.
fn locate_in_frame(frame: &Frame, line: u64, bytes: &[u64]) -> Located {
    let rows: Vec<usize> = (0..frame.rows())
        .filter(|&r| frame.row(r).key().is_some_and(|k| k.line.get() == line))
        .collect();
    let Some(&top) = rows.first() else {
        return Located::NotShown;
    };
    // A line that wraps past the frame's last row has rows the frame does not show.
    if rows.last().is_some_and(|&r| frame.row(r).wraps()) {
        return Located::NotShown;
    }
    if frame.row(top).key().is_none_or(|k| k.start != 0) {
        return Located::Unplaceable;
    }
    let pairs: Vec<_> = rows
        .iter()
        .map(|&r| (frame.row(r).cells(), frame.row(r).wraps()))
        .collect();
    let cluster = |i: usize, cell: &EngineCell| {
        let r = rows.get(i).copied().unwrap_or(0);
        u32::try_from(frame.cluster(r, cell).len()).unwrap_or(u32::MAX)
    };
    let at = |byte: u64| {
        let (i, col) = locate_joined_byte(&pairs, byte, &cluster)?;
        Some((u64::try_from(i).ok()?, u16::try_from(col).ok()?))
    };
    let (Some(a), Some(b)) = (
        bytes.first().and_then(|&x| at(x)),
        bytes.last().and_then(|&x| at(x)),
    ) else {
        return Located::Unplaceable;
    };
    Located::At(Ends::Cells(a, b))
}

impl SearchState {
    /// The placement's block cache, made on first use.
    pub(super) fn cache_mut(&self) -> std::cell::RefMut<'_, BlockCache> {
        std::cell::RefMut::map(self.cache.borrow_mut(), |c| {
            c.get_or_insert_with(|| BlockCache::new(DEFAULT_CACHE_BYTES))
        })
    }

    /// The current match of `screen`.
    pub(in crate::terminal_widget) fn selected(&self, screen: ScreenKey) -> Option<Key> {
        self.selected.get()[screen_index(screen)]
    }

    fn set_selected(&self, screen: ScreenKey, key: Option<Key>) {
        let mut all = self.selected.get();
        all[screen_index(screen)] = key;
        self.selected.set(all);
    }
}

impl super::TerminalWidget {
    /// Tells the maintainer new output or a new grid may be there (output,
    /// resize, reveal, a reflow step). Pokes merge, and a hidden pane's are
    /// spaced by the maintainer itself.
    pub(in crate::terminal_widget) fn search_poke(&self) {
        if let Some(maintainer) = self.search.maintainer.borrow().as_ref() {
            maintainer.poke();
        }
    }

    /// Tells the maintainer whether the pane is on screen.
    pub(in crate::terminal_widget) fn search_set_visible(&self, visible: bool) {
        if let Some(maintainer) = self.search.maintainer.borrow().as_ref() {
            maintainer.set_visible(visible);
        }
    }

    /// A real user scroll moved (or may have moved) the view.
    pub(in crate::terminal_widget) fn note_user_scroll(&self) {
        let epoch = &self.search.user_scroll_epoch;
        epoch.set(epoch.get().wrapping_add(1));
    }

    /// Starts the pane's maintainer, once its terminal is shared. Its `post`
    /// stores the event in the inbox and queues one idle source when none is
    /// pending (the output wake's pattern); the idle applies them on the main
    /// thread.
    pub(in crate::terminal_widget) fn spawn_maintainer(&self) {
        #[cfg(test)]
        if !crate::terminal_widget::MAINTAINERS_FOR_TEST.get() {
            return;
        }
        let Some(shared) = self.shared.borrow().clone() else {
            return;
        };
        let inbox = Arc::clone(&self.search.inbox);
        let ctx = glib::MainContext::default();
        // Cloned as an `Arc` on the maintainer thread: cloning the weak ref
        // itself takes a strong ref for a moment, and its release could then be
        // the widget's last, running `dispose` off the main thread.
        let widget = Arc::new(glib::SendWeakRef::from(self.obj().downgrade()));
        let spawned = Maintainer::spawn(
            shared,
            Box::new(move |event| {
                if inbox.put(event) {
                    let widget = Arc::clone(&widget);
                    super::pty_io::post_wake(&ctx, move || {
                        if let Some(widget) = widget.upgrade() {
                            widget.imp().apply_search_events();
                        }
                    });
                }
            }),
        );
        match spawned {
            Ok(maintainer) => *self.search.maintainer.borrow_mut() = Some(maintainer),
            Err(e) => log::warn!("search unavailable: {e}"),
        }
    }

    /// Takes the maintainer out for `dispose`, which stops it before the PTY.
    pub(in crate::terminal_widget) fn maintainer_for_dispose(&self) -> Option<Maintainer> {
        self.search.open.set(false);
        self.search.maintainer.take()
    }

    /// Tells the maintainer, if there is one.
    fn tell_maintainer(&self, f: impl FnOnce(&Maintainer)) {
        if let Some(maintainer) = self.search.maintainer.borrow().as_ref() {
            f(maintainer);
        }
    }

    /// Opens the card, or focuses its entry when it is open; `select` (only
    /// for the find key, which the user presses on purpose) then also selects
    /// the query, which claims PRIMARY. Called from a LOW idle
    /// (`TerminalWidget::open_find`) and, with the card's keys, directly
    /// (`CardEvent::Find`). Reopening searches for the last query again, from
    /// the maintainer's copy.
    pub(in crate::terminal_widget) fn show_find(&self, select: bool) {
        let s = &self.search;
        let card = s.card.borrow().clone();
        if s.open.get() {
            if let Some(card) = card {
                card.focus_entry(select);
            }
            return;
        }
        if s.maintainer.borrow().is_none() {
            log::warn!("search unavailable: the pane has no maintainer");
            return;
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

    /// Closes the card: tells the maintainer (it drops the match set, never
    /// its copy), drops results still in the inbox, clears the highlights and
    /// gives the terminal the keys. The viewport is not touched; the query is
    /// kept.
    pub(in crate::terminal_widget) fn close_find(&self) {
        let s = &self.search;
        if !s.open.replace(false) {
            return;
        }
        s.card_focused.set(false);
        s.card_wants_keys.set(false);
        if let Some(card) = s.card.borrow().clone() {
            card.root.set_visible(false);
            // A hidden card drops its count and the room it took.
            card.set_counter("", false, "", true);
        }
        self.tell_maintainer(|m| m.send(Command::CardClosed));
        // An idle already queued finds the inbox empty or the card closed.
        s.inbox.clear();
        self.forget_results();
        // Even a held frame (mode 2026) loses them.
        self.frame.snapshot.borrow_mut().set_search(None);
        self.update_card();
        self.queue_draw();
        self.refocus_after_card();
    }

    /// Drops what the last needle found: the match set, selections, pick,
    /// progress, marks and timers.
    fn forget_results(&self) {
        let s = &self.search;
        s.latest.take();
        s.selected.set([None; 2]);
        s.placed.set(None);
        s.pending.set(None);
        s.pending_since.set(None);
        s.progress.set(None);
        s.building_since.set(None);
        for timer in [&s.spinner_timer, &s.place_timer] {
            if let Some(timer) = timer.take() {
                timer.remove();
            }
        }
        self.forget_marks();
    }

    /// A deliberate move took the keys away from the card (a click on a
    /// terminal, a pane focus action): the next grab gives them to the
    /// terminal.
    pub(in crate::terminal_widget) fn release_card_keys(&self) {
        self.search.card_wants_keys.set(false);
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

    /// Sends the normalised `query` as the new needle, starts a new progress
    /// epoch and records the typing pick its answer resolves.
    ///
    /// `latest` (the old needle's set) is kept on purpose until the new
    /// needle's first post replaces it, one maintainer round-trip: the
    /// highlights and the typing pick do not flash empty between keystrokes.
    fn send_needle(&self, query: &str) {
        let s = &self.search;
        let needle = normalize_query(query).into_bytes();
        let len = needle.len();
        let Some(generation) = s.maintainer.borrow().as_ref().map(|m| m.set_needle(needle)) else {
            return;
        };
        s.generation.set(generation);
        s.needle_len.set(len);
        s.progress.set(None);
        s.building_since.set(None);
        let screen = s
            .latest
            .borrow()
            .as_ref()
            .map_or(ScreenKey::Primary, |u| u.screen);
        let view = self
            .view_lines()
            .filter(|(on, _)| *on == screen)
            .map(|(_, v)| v);
        let latest = s.latest.borrow();
        let set = latest.as_ref().map(|u| &*u.matches);
        s.pending_since.set(Some(Instant::now()));
        s.pending.set(Some(typing_pick(
            set,
            s.selected(screen),
            view.as_ref(),
            s.user_scroll_epoch.get(),
        )));
    }

    /// The entry's text changed. An empty query clears the counter and the
    /// highlights at once and tells the maintainer to stop matching (it keeps
    /// its copy, so the next query is answered from it).
    pub(in crate::terminal_widget) fn set_query(&self, text: &str) {
        let s = &self.search;
        if *s.query.borrow() == text {
            return;
        }
        *s.query.borrow_mut() = text.to_owned();
        if text.is_empty() {
            self.tell_maintainer(|m| s.generation.set(m.set_needle(Vec::new())));
            s.needle_len.set(0);
            self.forget_results();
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
        if !s.open.get() || s.query.borrow().is_empty() || s.maintainer.borrow().is_none() {
            return false;
        }
        let epoch = s.user_scroll_epoch.get();
        let screen = s.latest.borrow().as_ref().map(|u| u.screen);
        let selection = match screen {
            Some(screen) => {
                let view = self
                    .view_lines()
                    .filter(|(on, _)| *on == screen)
                    .map(|(_, v)| v);
                let latest = s.latest.borrow();
                latest.as_ref().map_or_else(Selection::default, |u| {
                    navigate(&u.matches, s.selected(screen), nav, view.as_ref(), epoch)
                })
            }
            // No post yet: the pick waits for the first one.
            None => Selection {
                pending: Some(PendingPick {
                    from: match nav {
                        Nav::Next => PickFrom::BottomRight,
                        Nav::Previous => PickFrom::TopLeft,
                    },
                    want: match nav {
                        Nav::Next => Want::AtOrAbove,
                        Nav::Previous => Want::AtOrBelow,
                    },
                    command: Some(epoch),
                }),
                ..Selection::default()
            },
        };
        self.apply_selection(selection, screen.unwrap_or(ScreenKey::Primary));
        true
    }

    /// The lines the view shows, in the numbering of the screen the pane shows, read off the
    /// displayed frame. `None` while the frame shows no line.
    fn view_lines(&self) -> Option<(ScreenKey, ViewLines)> {
        let snap = self.snapshot();
        let frame = snap.frame();
        match frame.screen_key() {
            // An alternate screen's lines are named by screen row.
            screen @ ScreenKey::Alternate => Some((
                screen,
                ViewLines {
                    first: 0,
                    last: u64::try_from(frame.rows()).ok()?.checked_sub(1)?,
                },
            )),
            screen @ ScreenKey::Primary => {
                let (first, last) = frame.view_lines()?;
                Some((
                    screen,
                    ViewLines {
                        first: first.get(),
                        last: last.get(),
                    },
                ))
            }
        }
    }

    /// The idle source: applies what the maintainer posted. Dropped when the
    /// card closed; an answer to an older needle is ignored. The counter and a
    /// draw follow.
    pub(in crate::terminal_widget) fn apply_search_events(&self) {
        let s = &self.search;
        let drained = s.inbox.take();
        if !s.open.get() {
            return;
        }
        if let Some(update) = drained.progress {
            self.apply_progress(update);
        }
        if let Some(update) = drained.matches {
            self.apply_matches(update);
        }
        if let Some(update) = drained.marks {
            self.apply_marks(update);
        }
        self.update_card();
        self.queue_draw();
    }

    /// Keeps `update` when it answers the newest needle.
    fn apply_progress(&self, update: ProgressUpdate) {
        let s = &self.search;
        if applies(s.open.get(), s.generation.get(), update.generation) {
            s.progress.set(Some(update));
        }
    }

    /// Stores a match set and moves the selection by the rules of
    /// `after_update`. Entering the alternate screen selects nothing: the
    /// counter shows "0/N" until Next or Previous; the primary screen's
    /// selection waits for the way back.
    fn apply_matches(&self, update: MatchesUpdate) {
        let s = &self.search;
        if !applies(s.open.get(), s.generation.get(), update.generation) {
            return;
        }
        let screen = update.screen;
        let before = s.latest.borrow().as_ref().map(|u| u.screen);
        if screen == ScreenKey::Alternate && before != Some(ScreenKey::Alternate) {
            s.set_selected(screen, None);
        }
        let view = s
            .pending
            .get()
            .and_then(|_| self.view_lines())
            .filter(|(on, _)| *on == screen)
            .map(|(_, v)| v);
        let pending = s.pending.get();
        let patience_out = s
            .pending_since
            .get()
            .is_some_and(|since| since.elapsed() >= PICK_PATIENCE);
        let mut selection = after_update_patient(
            &update.matches,
            s.selected(screen),
            pending,
            view.as_ref(),
            s.user_scroll_epoch.get(),
            patience_out,
        );
        // A set that is not complete (the copy is still being built or read)
        // says nothing final: a pick that found no match waits for the next
        // set, which the maintainer posts whenever the coverage changes.
        if selection.key.is_none() && selection.pending.is_none() && !update.matches.complete() {
            selection.pending = pending;
        }
        s.latest_len.set(s.needle_len.get());
        *s.latest.borrow_mut() = Some(update);
        self.apply_selection(selection, screen);
    }

    /// Stores a selection of `screen`; places its match (a user command's
    /// pick) in view; the counter and a draw follow.
    fn apply_selection(&self, selection: Selection, screen: ScreenKey) {
        let s = &self.search;
        s.set_selected(screen, selection.key);
        let before = s.pending.replace(selection.pending);
        match selection.pending {
            None => s.pending_since.set(None),
            Some(p) if before != Some(p) || s.pending_since.get().is_none() => {
                s.pending_since.set(Some(Instant::now()));
            }
            Some(_) => {}
        }
        if let Some(timer) = s.place_timer.take() {
            timer.remove();
        }
        if let (true, Some(key)) = (selection.scroll, selection.key) {
            self.place_selected(
                key,
                s.user_scroll_epoch.get(),
                true,
                PlaceProgress::default(),
            );
        }
        self.update_card();
        self.queue_draw();
    }

    /// Finds the cells of the match at `key` and, when `scroll`, scrolls so the whole match
    /// shows (a third of the way down when it was off screen). A sealed line is located
    /// through a history snapshot, off the terminal lock; a match deep in a huge line takes
    /// several turns, each spending `PLACE_SCAN_BYTES`, and the rest follows from a timer, until
    /// the user scrolls or picks again. A match on pruned rows is dropped. The cells are kept
    /// (`Placed`) so the frame can draw a match too deep for its own per-frame locate.
    pub(in crate::terminal_widget) fn place_selected(
        &self,
        key: Key,
        epoch: u64,
        scroll: bool,
        progress: PlaceProgress,
    ) {
        let s = &self.search;
        let on = s.latest.borrow().as_ref().map(|u| u.screen);
        // The alternate screen has no history to scroll through.
        if on != Some(ScreenKey::Primary) || s.user_scroll_epoch.get() != epoch {
            return;
        }
        let needle_len = u64::try_from(s.latest_len.get()).unwrap_or(1).max(1);
        match self.place_step(key, needle_len, scroll, progress) {
            Some(PlaceStep::Done(placed, scrolled)) => {
                s.placed.set(Some(placed));
                if scrolled {
                    self.sync_adjustment_from_terminal();
                }
                self.queue_draw();
            }
            Some(PlaceStep::Pruned) => {
                s.set_selected(ScreenKey::Primary, None);
                self.update_card();
            }
            Some(PlaceStep::More(next)) => {
                let wait = if next.tries > progress.tries { 16 } else { 1 };
                let weak = self.obj().downgrade();
                let timer = glib::timeout_add_local_once(Duration::from_millis(wait), move || {
                    if let Some(widget) = weak.upgrade() {
                        // Fired: its id is spent, not removed.
                        let _spent = widget.imp().search.place_timer.take();
                        widget.imp().place_selected(key, epoch, scroll, next);
                    }
                });
                *s.place_timer.borrow_mut() = Some(timer);
            }
            None => {}
        }
    }

    /// One placement turn for the match at `key`; `None` when it cannot be placed (the pane is
    /// gone, the line starts above the frame, a read failed).
    fn place_step(
        &self,
        key: Key,
        needle_len: u64,
        scroll: bool,
        progress: PlaceProgress,
    ) -> Option<PlaceStep> {
        let shared = self.shared.borrow().clone()?;
        let wait = PlaceProgress {
            tries: progress.tries + 1,
            ..progress
        };
        let again = |p: PlaceProgress| (p.tries < PLACE_TRIES).then_some(PlaceStep::More(p));
        let first = u64::from(key.byte);
        let last = first + needle_len - 1;
        let all = [first, last];
        let all = if last == first { &all[..1] } else { &all[..] };
        let hs = shared.history_snapshot()?;
        if scroll {
            // The view moves from where it is now, not from the frame a scroll just before left.
            self.refresh_snapshot_blocking();
        }
        if key.line < hs.first_line().get() {
            // Pruned whatever the frame shows: waiting for a frame that agrees would not bring it back.
            return Some(PlaceStep::Pruned);
        }
        let (vp, ends, visible) = {
            let snap = self.snapshot();
            let frame = snap.frame();
            let vp = frame.viewport();
            if vp.width == 0 || vp.base != hs.first_line() {
                // The frame lags the history (a prune, a resize): a newer one will agree.
                return again(wait);
            }
            let sealed = key.line < hs.sealed_end().get();
            let in_frame = (!sealed).then(|| locate_in_frame(frame, key.line, all));
            let (ends, visible) = match in_frame {
                Some(Located::At(ends)) => (ends, true),
                Some(Located::Unplaceable) => return None,
                _ if sealed => {
                    let ends = self.locate_via(
                        |line, offsets, limits, cache, out| {
                            hs.locate_in_line(vp.width, line, offsets, limits, cache, out)
                        },
                        key,
                        all,
                        progress,
                    )?;
                    let seen = match ends {
                        Ends::Cells(_, end) => rows_shown(frame, key.line, end.0),
                        _ => false,
                    };
                    (ends, seen)
                }
                _ => {
                    // Unsealed history above the frame: read it from a copy of the tail.
                    let mem = self.with_terminal(tililix_core::bench::LockSite::Other, |t| {
                        let set = t.engine().screens();
                        set.get(ScreenKey::Primary)
                            .lines_from(set.tables(), hs.sealed_end(), PLACE_COPY_BYTES)
                            .ok()
                    });
                    let Some(mem) = mem.flatten() else {
                        return again(wait);
                    };
                    let ends = self.locate_via(
                        |line, offsets, limits, cache, out| {
                            mem.locate_in_line(vp.width, line, offsets, limits, cache, out)
                        },
                        key,
                        all,
                        progress,
                    )?;
                    (ends, false)
                }
            };
            (vp, ends, visible)
        };
        let (start, end) = match ends {
            Ends::Pruned => return Some(PlaceStep::Pruned),
            Ends::More(next) => return Some(PlaceStep::More(next)),
            Ends::Cells(start, end) => (start, end),
        };
        let scrolled = scroll && !visible;
        if scrolled {
            // The engine finds the row from the line itself: no row count is needed.
            self.scroll_viewport(ViewScroll::ToLineRow {
                line: eid(key.line),
                row_in_line: u32::try_from(start.0).unwrap_or(u32::MAX),
                context_rows: u16::try_from(vp.len / 3).unwrap_or(u16::MAX),
            });
        }
        let placed = Placed {
            key,
            start,
            end,
            layout: u64::from(vp.width),
            base: vp.base.get(),
        };
        Some(PlaceStep::Done(placed, scrolled))
    }

    /// The first and last byte of a match, read through `locate` (the history snapshot for a sealed
    /// line, a copy of the unsealed tail otherwise; its rows count from the first sealed line).
    fn locate_via(
        &self,
        locate: impl FnOnce(
            EngineLine,
            &[usize],
            &LocateLimits,
            &mut BlockCache,
            &mut Vec<LineCellRel>,
        ) -> Result<tililix_engine::storage::Located, ReadError>,
        key: Key,
        all: &[u64],
        progress: PlaceProgress,
    ) -> Option<Ends> {
        let mut cache = self.search.cache_mut();
        let rest = &all[usize::from(progress.start.is_some())..];
        // Offsets count from the piece a resumed locate reached.
        let skip = progress
            .resume
            .map_or(0, |r| u64::try_from(r.byte).unwrap_or(u64::MAX));
        let offsets: Vec<usize> = rest
            .iter()
            .map(|&b| usize::try_from(b.saturating_sub(skip)).unwrap_or(usize::MAX))
            .collect();
        let line = progress.resume.map_or(eid(key.line), |r| eid(r.line));
        let limits = LocateLimits {
            max_scan_bytes: PLACE_SCAN_BYTES,
        };
        let mut out = Vec::new();
        let located = match locate(line, &offsets, &limits, &mut cache, &mut out) {
            Ok(l) => l,
            Err(ReadError::Revoked | ReadError::NotReady) => {
                return (progress.tries < PLACE_TRIES).then_some(Ends::More(PlaceProgress {
                    tries: progress.tries + 1,
                    ..progress
                }));
            }
            Err(e) => {
                log::debug!("placing a match: {e:?}");
                return None;
            }
        };
        let mut found: Vec<LineCellRel> = progress.start.into_iter().collect();
        found.extend(out.iter().take(located.located).copied());
        if found.contains(&LineCellRel::Pruned) {
            return Some(Ends::Pruned);
        }
        if found.len() < all.len() {
            // Not there yet; or the line ends before the match does.
            return (!located.complete).then_some(Ends::More(PlaceProgress {
                resume: Some(located.next),
                start: found.first().copied(),
                ..progress
            }));
        }
        let at = |c: &LineCellRel| match c {
            LineCellRel::At {
                row_in_line, col, ..
            } => Some((u64::from(*row_in_line), *col)),
            _ => None,
        };
        let (a, b) = (at(found.first()?)?, at(found.last()?)?);
        Some(Ends::Cells(a, b))
    }

    /// Stores marks that answer the newest needle and places them for the
    /// view the last frame saw.
    fn apply_marks(&self, update: MarksUpdate) {
        let s = &self.search;
        if !applies(s.open.get(), s.generation.get(), update.generation) {
            return;
        }
        *s.marks_state.borrow_mut() = MarksState {
            posted: Some((update.rows, update.layout_generation, update.base)),
            placed_for: None,
        };
        self.place_marks();
    }

    /// Puts the marks on the strip for the view the last frame saw, unless
    /// that is where they already are.
    fn place_marks(&self) {
        let s = &self.search;
        let Some(view) = s.view_seen.get() else {
            return;
        };
        let rows = {
            let mut state = s.marks_state.borrow_mut();
            let base_seen = s.view_base.get();
            let Some((abs, layout, base)) = state
                .posted
                .clone()
                .filter(|_| state.placed_for != Some((view, base_seen)))
            else {
                return;
            };
            state.placed_for = Some((view, base_seen));
            // Rows of another base belong to a history that was pruned since.
            if base == base_seen {
                marks_on_screen(&abs, layout, view)
            } else {
                Vec::new()
            }
        };
        let shown = !rows.is_empty() && view.total > view.len;
        *s.mark_rows.borrow_mut() = (rows, usize::try_from(view.total).unwrap_or(usize::MAX));
        if let Some(marks) = s.marks.borrow().clone() {
            marks.set_visible(shown);
            marks.queue_draw();
        }
    }

    /// After a frame: places the relocated match, and re-places the marks
    /// when its view moved (a prune, new rows, a new layout, a switch of
    /// screen).
    pub(super) fn follow_marks(&self) {
        let s = &self.search;
        if let Some((key, layout)) = s.relocate.take() {
            s.relocated.set(Some((key, layout)));
            let weak = self.obj().downgrade();
            glib::idle_add_local_once(move || {
                if let Some(widget) = weak.upgrade() {
                    let imp = widget.imp();
                    if imp.search.selected(ScreenKey::Primary) == Some(key) {
                        let epoch = imp.search.user_scroll_epoch.get();
                        imp.place_selected(key, epoch, false, PlaceProgress::default());
                    }
                }
            });
        }
        self.place_marks();
    }

    /// Hides the strip and drops its rows (closed card, empty query).
    fn forget_marks(&self) {
        let s = &self.search;
        s.marks_state.take();
        *s.mark_rows.borrow_mut() = (Vec::new(), 0);
        if let Some(marks) = s.marks.borrow().clone() {
            marks.set_visible(false);
        }
    }

    /// Where the search stands for the newest needle: what its last progress
    /// post said, or building before the first.
    fn progress_state(&self) -> Progress {
        let s = &self.search;
        match s.progress.get() {
            Some(p) if p.generation >= s.generation.get() => p.state,
            _ => Progress::Building {
                scanned: 0,
                backlog: 0,
            },
        }
    }

    /// The counter, the error state and the spinner from the latest
    /// results; none while the card is closed.
    pub(in crate::terminal_widget) fn update_card(&self) {
        let s = &self.search;
        let Some(card) = s.card.borrow().clone() else {
            return;
        };
        let query_empty = !s.open.get() || s.query.borrow().is_empty();
        let progress = self.progress_state();
        let building = matches!(progress, Progress::Building { .. });
        let latest = s.latest.borrow();
        let (selected, total, capped) = latest.as_ref().map_or((None, 0, false), |u| {
            let set: &MatchSet = &u.matches;
            let k = s
                .selected(u.screen)
                .and_then(|key| set.index_of(key))
                .map(|i| set.k_of(i));
            (k, set.len(), set.capped())
        });
        let since =
            (building && !query_empty).then(|| s.building_since.get().unwrap_or_else(Instant::now));
        s.building_since.set(since);
        let waited = since.map_or(Duration::ZERO, |t| t.elapsed());
        let needle_len = normalize_query(&s.query.borrow()).len();
        let state = card_state(
            query_empty,
            needle_len,
            selected,
            total,
            capped,
            &progress,
            waited,
        );
        card.set_counter(
            &state.label,
            state.error,
            &counter_description(&state.words),
            query_empty,
        );
        match state.spinner {
            Spinner::Hidden => card.set_spinner(None),
            Spinner::After(wait) => {
                card.set_spinner(None);
                self.arm_spinner_timer(wait);
            }
            Spinner::Shown(percent) => card.set_spinner(Some(percent)),
        }
    }

    /// Re-checks the spinner once its delay has passed.
    fn arm_spinner_timer(&self, wait: Duration) {
        let s = &self.search;
        if s.spinner_timer.borrow().is_some() {
            return;
        }
        let weak = self.obj().downgrade();
        let timer = glib::timeout_add_local_once(wait.max(Duration::from_millis(1)), move || {
            if let Some(widget) = weak.upgrade() {
                // Fired: its id is spent, not removed.
                let _spent = widget.imp().search.spinner_timer.take();
                widget.imp().update_card();
            }
        });
        *s.spinner_timer.borrow_mut() = Some(timer);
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
mod inbox_tests {
    use super::*;

    fn progress(generation: u64) -> Event {
        Event::Progress(ProgressUpdate {
            generation,
            state: Progress::Complete,
        })
    }

    #[test]
    fn the_inbox_keeps_the_newest_event_of_each_kind_and_queues_one_idle() {
        let inbox = Inbox::default();
        assert!(inbox.put(progress(1)), "the first put queues the idle");
        assert!(!inbox.put(progress(2)), "one idle source");
        let taken = inbox.take();
        assert_eq!(taken.progress.map(|p| p.generation), Some(2), "newest wins");
        assert!(taken.matches.is_none() && taken.marks.is_none());
        assert!(inbox.put(progress(3)), "taken: the next put queues again");
        inbox.clear();
        assert!(inbox.take().progress.is_none(), "cleared");
    }
}
