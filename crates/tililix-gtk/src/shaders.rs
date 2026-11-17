//! App-wide custom shaders on the main thread. A shader is its file plus the code loaded for
//! it: `ShaderLoads` decides when a file is read (when it joins a used profile's list, at the
//! profile's first use, on Reload Shaders) and the loader thread reads it. Each pane runs a
//! stack of slots, one per loaded shader of its profile's list; a new list (an edit, a profile
//! switch, a reload) replaces the stack once every file of it has loaded or failed, and a
//! shader that is the same file with the same code keeps its slot (buffers, load time, skip).
//! Programs compile per shader in the app context's `ShaderLibrary` (on its worker thread
//! when it has one), requested from idles and collected by a poll timer, never inside a
//! frame. A compile failure skips the shader in every pane listing it; a failure while
//! running skips it in one pane. Under `--no-shaders` nothing is read, compiled or run.

mod rules;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk4::prelude::*;
use tililix_core::profile::{resolve_shader_path, ShaderPathError};
use tililix_core::shader_loads::{ListEntry, LoadChange, LoadRequest, LoadTicket, ShaderLoads};
use tililix_core::{Config, ShaderPath};
use tililix_render::gl::{Gl, GlApi};
use tililix_render::shader::library::{ShaderFailure, ShaderId, ShaderLibrary, ShaderStatus};
use tililix_render::shader::source::ShaderSource;
use tililix_render::types::{SlotId, StackEntry};

use crate::preferences::shaders::{FileStatus, ShaderStatusSource, StatusWatch};
use crate::shader_loader::{FileOutcome, LoadResult, ShaderLoader};
use crate::terminal_widget::TerminalWidget;
use rules::{
    busy_failure, commit_stack, compile_failure, failed_status, path_failure, read_failure,
    reset_slots, runtime_notice, settle_list, settle_spec, shader_label, stack_notice, Failure,
    Identity, PaneSlot, Read, TicketState,
};
use tililix_i18n::{gettext, Lang};

pub(crate) use rules::{
    animation_driver, paste_window, settle_allowed, settle_for_frame, settle_rearm, wake_action,
    AnimationDriver, NoticeBook, NoticeKey, PasteState, RelayoutMarks, SettleSpec, ViewportMoves,
    WakeAction, BURST, NOTICE_TITLE,
};

/// How often compiling shaders are polled; the timer exists only while one compiles.
const POLL_INTERVAL: Duration = Duration::from_millis(16);

/// The profile a pane resolves to, as `resolve_profile` picks it: the requested one when the
/// config has it, else the default profile's name (which may not exist: then no shaders).
pub(crate) fn resolved_profile_name<'a>(requested: Option<&'a str>, config: &'a Config) -> &'a str {
    match requested {
        Some(name) if config.profiles.contains_key(name) => name,
        _ => &config.default_profile,
    }
}

/// The library status a held program was last seen in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Known {
    Compiling,
    Ready,
    Failed,
}

/// One pane's shaders: the profile whose list it runs, its stack, and whether a new list
/// waits for its reads.
struct PaneState {
    pane: glib::WeakRef<TerminalWidget>,
    profile: String,
    stack: Vec<PaneSlot>,
    /// `Some(fresh)` while the profile's current list waits to replace `stack`; `fresh`
    /// (Reload) gives every shader a new slot.
    pending: Option<bool>,
    /// The pane asked for `profile` itself (spawn, switch) and has not taken its list yet.
    /// A profile that vanished from the config (renamed, deleted) is only left on such a
    /// request: until the pane moves to its fallback, its stack keeps running, so the
    /// fallback keeps every shader that is the same and no frame runs unshaded in between.
    requested: bool,
    /// The profile whose Reload Shaders this pane's stack has not taken yet: a switch away
    /// and back before the reads are over still commits it fresh, even when the profile in
    /// between committed.
    owed_reload: Option<String>,
}

/// A status watcher of the profile editor; runs with the profile whose status moved.
type Watcher = Rc<dyn Fn(&str)>;

/// The live watchers, by watch id; shared with each `StatusWatch` so its drop removes it.
type Watchers = Rc<RefCell<Vec<(u64, Watcher)>>>;

/// App-wide shader state on the main thread (module doc). Never holds a borrow of its own
/// state while it calls a pane, the loader, the library, a watcher or a toast: each of them
/// may call back into it.
pub(crate) struct ShaderRegistry {
    loads: RefCell<ShaderLoads>,
    tickets: RefCell<BTreeMap<LoadTicket, TicketState>>,
    panes: RefCell<Vec<PaneState>>,
    known: RefCell<BTreeMap<ShaderId, Known>>,
    loader: ShaderLoader,
    watchers: Watchers,
    next_watch: Cell<u64>,
    poll: RefCell<Option<glib::SourceId>>,
    requests_queued: Cell<bool>,
    /// The last slot id handed out; ids are never reused.
    next_slot: Cell<u64>,
    disabled: Cell<bool>,
    #[cfg(test)]
    hold_new_shaders: Cell<bool>,
}

thread_local! {
    static REGISTRY: Rc<ShaderRegistry> = Rc::new(ShaderRegistry::new());
}

/// The main thread's registry; startup seeds it with the first config.
pub(crate) fn registry() -> Rc<ShaderRegistry> {
    REGISTRY.with(Rc::clone)
}

/// After a context recreation, from an idle: runtime skips end and every program is requested
/// again.
pub(crate) fn resume_after_context_loss() {
    glib::idle_add_local_once(|| registry().on_context_recreated());
}

/// Runs `f` with the app context current; `None` without a usable context. Never inside a
/// frame when `f` compiles, polls, requests or releases.
fn with_library<T>(f: impl FnOnce(&Gl, &mut ShaderLibrary) -> T) -> Option<T> {
    let app = crate::gl_context::app_gl()?;
    if app.is_fatal() {
        return None;
    }
    app.make_current();
    let gl = app.gl();
    let mut library = app.shaders();
    Some(f(&gl, &mut library))
}

/// Gives up one library reference. A job still in flight on the worker keeps the poll timer
/// running, so its late result is drained and deleted.
fn release(shader: ShaderId) {
    let in_flight = with_library(|gl, library| {
        library.release(gl, shader);
        library.is_compiling()
    });
    if in_flight == Some(true) {
        registry().ensure_polling();
    }
}

/// An entry's file: library names in the config's shader folder, `~/` against `$HOME`,
/// relative paths against the config folder.
fn resolve_entry(entry: &ShaderPath) -> Result<PathBuf, ShaderPathError> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    resolve_shader_path(
        &entry.raw,
        home.as_deref(),
        &crate::config_watcher::config_dir(),
    )
}

/// The app context is OpenGL ES (compile errors say so).
fn opengl_es() -> bool {
    crate::gl_context::app_gl().is_some_and(|app| app.gl().caps().api == GlApi::Gles30)
}

/// The running application, if any.
fn application() -> Option<crate::application::Application> {
    gio::Application::default().and_downcast()
}

/// Every window forgets the notices of dropped reads and the path errors of changed lists.
fn forget_notices(tickets: &[LoadTicket], profiles: &[String]) {
    if tickets.is_empty() && profiles.is_empty() {
        return;
    }
    for window in application()
        .map(|app| app.known_windows())
        .unwrap_or_default()
    {
        window.forget_shader_notices(tickets, profiles);
    }
}

/// Shows `body` as a failure notice in `pane`'s window, unless that window already showed
/// `key`; nothing while the pane has no window.
fn notify_window(pane: &TerminalWidget, key: &NoticeKey, body: &str) {
    let Some(window) = pane
        .root()
        .and_then(|root| root.dynamic_cast::<crate::window::Window>().ok())
    else {
        return;
    };
    if !window.note_shader_failure(key) {
        return;
    }
    let Some(app) = application() else {
        return;
    };
    let title = gettext(NOTICE_TITLE);
    let content = crate::toast::ToastContent {
        origin: "",
        dot: None,
        colors: crate::notifications::window_toast_colors(&app, &window),
        title: &title,
        body,
        target: None,
    };
    window.show_toast(&content, app.notifications_global().toast_position);
}

/// `more` added to `into`; a profile is listed once.
fn merge(into: &mut LoadChange, more: LoadChange) {
    into.read.extend(more.read);
    into.dropped.extend(more.dropped);
    for profile in more.lists_changed {
        if !into.lists_changed.contains(&profile) {
            into.lists_changed.push(profile);
        }
    }
}

impl ShaderRegistry {
    /// Empty; the loader thread starts here.
    fn new() -> Self {
        Self {
            loads: RefCell::new(ShaderLoads::new()),
            tickets: RefCell::default(),
            panes: RefCell::default(),
            known: RefCell::default(),
            loader: ShaderLoader::new(),
            watchers: Rc::default(),
            next_watch: Cell::new(0),
            poll: RefCell::new(None),
            requests_queued: Cell::new(false),
            next_slot: Cell::new(0),
            disabled: Cell::new(false),
            #[cfg(test)]
            hold_new_shaders: Cell::new(false),
        }
    }

    /// `--no-shaders`, set at startup: from then on nothing is read, compiled or run; lists
    /// still follow the config, so the editor edits and saves as usual.
    pub(crate) fn set_disabled(&self, disabled: bool) {
        self.disabled.set(disabled);
    }

    /// This session runs without shaders (`--no-shaders`).
    pub(crate) fn disabled(&self) -> bool {
        self.disabled.get()
    }

    /// From the config-replacement sites (`old = None` at startup): lists follow the config; a
    /// profile with panes reads the files new to its list and drops the ones it lost, and its
    /// panes take the new list once its reads are over.
    pub(crate) fn on_config_replaced(&self, old: Option<&Config>, new: &Config) {
        let mut change = self.loads.borrow_mut().apply(old, new, &resolve_entry);
        {
            // A profile gone from under a pane that asked for it is no request to run nothing:
            // the pane keeps its stack, its new list still pending, until it moves to its
            // fallback.
            let loads = self.loads.borrow();
            for state in self.panes.borrow_mut().iter_mut() {
                if state.requested && !loads.knows(&state.profile) {
                    state.requested = false;
                }
            }
        }
        for profile in change.lists_changed.clone() {
            if self.has_panes(&profile) {
                let used = self
                    .loads
                    .borrow_mut()
                    .use_profile(&profile, &resolve_entry);
                merge(&mut change, used);
            }
        }
        self.apply_change(change, false);
    }

    /// A live pane runs (or waits for) `profile`'s list.
    fn has_panes(&self, profile: &str) -> bool {
        self.panes
            .borrow()
            .iter()
            .any(|state| state.profile == profile && state.pane.upgrade().is_some())
    }

    /// Acts on a `ShaderLoads` change: forgets dropped reads (and their notices), starts new
    /// reads, marks the panes of changed lists for a new stack (`fresh` for Reload), commits
    /// what settled, then tells the editor.
    fn apply_change(&self, change: LoadChange, fresh: bool) {
        {
            let mut tickets = self.tickets.borrow_mut();
            for ticket in &change.dropped {
                tickets.remove(ticket);
            }
        }
        if !change.dropped.is_empty() {
            self.loader.forget(&change.dropped);
        }
        forget_notices(&change.dropped, &change.lists_changed);
        let mut touched: BTreeSet<String> = change.lists_changed.iter().cloned().collect();
        for request in change.read {
            touched.insert(request.profile.clone());
            self.start_read(request);
        }
        for state in self.panes.borrow_mut().iter_mut() {
            if change.lists_changed.contains(&state.profile) {
                state.pending = Some(fresh || state.pending == Some(true));
                if fresh {
                    state.owed_reload = Some(state.profile.clone());
                }
            }
        }
        self.commit_settled();
        for profile in touched {
            self.notify_watchers(&profile);
        }
    }

    /// Records `request` as being read and asks the loader for it.
    fn start_read(&self, request: LoadRequest) {
        let (label, in_library) =
            shader_label(&request.path, &crate::shader_library::library_dir());
        let ticket = request.ticket;
        self.tickets.borrow_mut().insert(
            ticket,
            TicketState {
                profile: request.profile,
                label,
                in_library,
                read: Read::Reading,
            },
        );
        self.loader
            .request(ticket, request.path, request.optional, move |result| {
                registry().on_read(ticket, result);
            });
    }

    /// The loader's answer for `ticket`, on the main context; a dropped ticket's is ignored.
    /// A failed read tells the windows of the profile's panes.
    fn on_read(&self, ticket: LoadTicket, result: LoadResult) {
        let outcome = match result {
            LoadResult::Superseded => return,
            LoadResult::Busy => None,
            LoadResult::Done(outcome) => Some(outcome),
        };
        let (profile, failure) = {
            let mut tickets = self.tickets.borrow_mut();
            let Some(state) = tickets.get_mut(&ticket) else {
                return;
            };
            state.read = match outcome {
                None => Read::Failed(busy_failure(&state.label)),
                Some(FileOutcome::Loaded { path, source }) => {
                    log::debug!(
                        "profile {:?}: shader read from {}",
                        state.profile,
                        path.display()
                    );
                    Read::Loaded {
                        identity: Identity {
                            path,
                            code: source.sha256(),
                        },
                        source,
                    }
                }
                Some(FileOutcome::SkippedOptional { path }) => {
                    log::debug!(
                        "profile {:?}: optional shader {} is missing, skipped",
                        state.profile,
                        path.display()
                    );
                    Read::Missing
                }
                Some(FileOutcome::Failed { path, error }) => {
                    log::debug!(
                        "profile {:?}: shader {} did not load",
                        state.profile,
                        path.display()
                    );
                    Read::Failed(read_failure(&state.label, state.in_library, &error))
                }
            };
            let failure = match &state.read {
                Read::Failed(failure) => Some(failure.clone()),
                _ => None,
            };
            (state.profile.clone(), failure)
        };
        if let Some(failure) = failure {
            log::warn!(
                "a custom shader of profile {profile:?} is skipped until it changes or is reloaded:\n{}",
                failure.log_text()
            );
            let key = (profile.clone(), Some(ticket));
            for pane in self.panes_of(&profile) {
                notify_window(&pane, &key, failure.headline());
            }
        }
        self.commit_settled();
        self.notify_watchers(&profile);
    }

    /// The live panes running (or waiting for) `profile`'s list.
    fn panes_of(&self, profile: &str) -> Vec<TerminalWidget> {
        self.panes
            .borrow()
            .iter()
            .filter(|state| state.profile == profile)
            .filter_map(|state| state.pane.upgrade())
            .collect()
    }

    /// `ticket`'s read still matters. A slot keeps a dropped ticket (Reload, a list edit)
    /// until its pane takes the new list; its failures then stay silent, so an old notice,
    /// which the windows forgot with the ticket, never shows again.
    fn live(&self, ticket: LoadTicket) -> bool {
        self.tickets.borrow().contains_key(&ticket)
    }

    /// A slot id never handed out before.
    fn new_slot(&self) -> SlotId {
        let next = self.next_slot.get() + 1;
        self.next_slot.set(next);
        SlotId(next)
    }

    /// Replaces the stack of every pane whose new list settled; slots left over give up their
    /// programs; the panes redraw and their windows learn the list's failures.
    fn commit_settled(&self) {
        let mut released = Vec::new();
        let mut committed = Vec::new();
        {
            let loads = self.loads.borrow();
            let tickets = self.tickets.borrow();
            let mut panes = self.panes.borrow_mut();
            for state in panes.iter_mut() {
                let Some(fresh) = state.pending else {
                    continue;
                };
                let wanted = if loads.knows(&state.profile) {
                    match settle_list(&loads.entries(&state.profile), &tickets) {
                        Some(wanted) => wanted,
                        None => continue,
                    }
                } else if state.requested {
                    Vec::new()
                } else {
                    continue;
                };
                let owed = state.owed_reload.as_deref() == Some(state.profile.as_str());
                let fresh = fresh || owed;
                let old = std::mem::take(&mut state.stack);
                let (stack, left) = commit_stack(old, wanted, fresh, || self.new_slot());
                state.stack = stack;
                state.pending = None;
                state.requested = false;
                if owed {
                    // Taken; a commit of another profile leaves it owed.
                    state.owed_reload = None;
                }
                released.extend(left.into_iter().filter_map(|slot| slot.shader));
                committed.extend(state.pane.upgrade());
            }
        }
        for shader in released {
            release(shader);
        }
        if committed.is_empty() {
            return;
        }
        self.schedule_requests();
        for pane in committed {
            pane.on_shader_chain_changed();
            self.notify_pane_window(&pane);
        }
    }

    /// `pane` runs `profile`'s list from now on (spawn, switch): the profile is used (its
    /// unread files are read) and the pane's stack is replaced once the list settles, keeping
    /// the slot of every shader that stays the same. Nothing under `--no-shaders`.
    pub(crate) fn attach(&self, profile: &str, pane: &TerminalWidget) {
        if self.disabled.get() {
            return;
        }
        {
            let mut panes = self.panes.borrow_mut();
            match panes
                .iter_mut()
                .find(|state| state.pane.upgrade().as_ref() == Some(pane))
            {
                Some(state) => {
                    state.profile = profile.to_owned();
                    state.pending = Some(false);
                    state.requested = true;
                }
                None => panes.push(PaneState {
                    pane: pane.downgrade(),
                    profile: profile.to_owned(),
                    stack: Vec::new(),
                    pending: Some(false),
                    requested: true,
                    owed_reload: None,
                }),
            }
        }
        let change = self.loads.borrow_mut().use_profile(profile, &resolve_entry);
        self.apply_change(change, false);
    }

    /// `pane` runs no shader any more (dispose, no profile): its slots give up their programs;
    /// dead panes go too.
    pub(crate) fn detach(&self, pane: &TerminalWidget) {
        let mut released = Vec::new();
        let mut profiles = BTreeSet::new();
        self.panes.borrow_mut().retain(|state| {
            let gone = state.pane.upgrade().is_none_or(|p| &p == pane);
            if gone {
                released.extend(state.stack.iter().filter_map(|slot| slot.shader));
                profiles.insert(state.profile.clone());
            }
            !gone
        });
        for shader in released {
            release(shader);
        }
        for profile in profiles {
            self.notify_watchers(&profile);
        }
    }

    /// The running slots of `pane` as the next frame draws them: not skipped, with a program
    /// ready on the app context, in list order, each with its source. Reads cached state only,
    /// so it is safe inside a frame.
    fn running(&self, pane: &TerminalWidget) -> Vec<(StackEntry, Arc<ShaderSource>)> {
        let candidates: Vec<(SlotId, ShaderId, Arc<ShaderSource>)> = self
            .panes
            .borrow()
            .iter()
            .find(|state| state.pane.upgrade().as_ref() == Some(pane))
            .map(|state| {
                state
                    .stack
                    .iter()
                    .filter(|slot| slot.skipped.is_none())
                    .filter_map(|slot| {
                        slot.shader
                            .map(|shader| (slot.slot, shader, Arc::clone(&slot.source)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if candidates.is_empty() {
            return Vec::new();
        }
        let Some(app) = crate::gl_context::app_gl() else {
            return Vec::new();
        };
        let library = app.shaders();
        candidates
            .into_iter()
            .filter(|(_, shader, _)| library.program(*shader).is_some())
            .map(|(slot, shader, source)| (StackEntry { slot, shader }, source))
            .collect()
    }

    /// The stack to draw `pane` with this frame: its slots that run (not skipped) with a ready
    /// program, in list order. Reads cached state only, so it is safe inside a frame.
    pub(crate) fn stack_for_frame(&self, pane: &TerminalWidget) -> Vec<StackEntry> {
        self.running(pane)
            .into_iter()
            .map(|(entry, _)| entry)
            .collect()
    }

    /// How long `pane` keeps drawing after cell births of each cause: the
    /// `#pragma tililix cell-age` durations of its running Tililix steps. Safe inside a frame.
    pub(crate) fn settle_spec(&self, pane: &TerminalWidget) -> SettleSpec {
        let running = self.running(pane);
        settle_spec(running.iter().filter_map(|(_, source)| source.tililix()))
    }

    /// At least one shader runs in `pane` (its animation, the shader icon).
    pub(crate) fn pane_running(&self, pane: &TerminalWidget) -> bool {
        !self.stack_for_frame(pane).is_empty()
    }

    /// The renderer stopped `slot` (GL errors after its passes, an allocation it could not
    /// get): it is skipped in its pane until Reload, a context recreation or a fresh slot, and
    /// its window gets one notice. Acts from an idle, never inside the frame.
    pub(crate) fn slot_failed_in_frame(&self, slot: SlotId, message: String) {
        glib::idle_add_local_once(move || {
            registry().skip(&[slot], |lang, label| runtime_notice(lang, label, &message));
        });
    }

    /// The renderer stopped the whole stack without knowing which shader failed: every slot of
    /// `slots` is skipped in its pane; one notice.
    pub(crate) fn stack_failed_in_frame(&self, slots: Vec<SlotId>, message: String) {
        glib::idle_add_local_once(move || {
            registry().skip(&slots, |lang, _| stack_notice(lang, &message));
        });
    }

    /// Skips every slot of `slots` that still runs; each pane hit redraws and its window gets
    /// the notice `body(Lang::Ui, label)` of its first skipped slot; the log gets it in English.
    fn skip(&self, slots: &[SlotId], body: impl Fn(Lang, &str) -> String) {
        let mut hits = Vec::new();
        for state in self.panes.borrow_mut().iter_mut() {
            for slot in state
                .stack
                .iter_mut()
                .filter(|slot| slots.contains(&slot.slot) && slot.skipped.is_none())
            {
                let text = body(Lang::Ui, &slot.label);
                slot.skipped = Some(text.clone());
                if let Some(pane) = state.pane.upgrade() {
                    let live = self.live(slot.ticket);
                    let english = body(Lang::English, &slot.label);
                    let key = (state.profile.clone(), Some(slot.ticket));
                    hits.push((pane, key, text, english, live));
                }
            }
        }
        let mut told: Vec<TerminalWidget> = Vec::new();
        for (pane, key, text, english, live) in hits {
            if told.contains(&pane) {
                continue;
            }
            log::warn!("{english}");
            if live {
                notify_window(&pane, &key, &text);
            }
            pane.on_shader_chain_changed();
            told.push(pane);
        }
    }

    /// After a context recreation: every runtime skip ends and every slot's program is
    /// requested again from its kept source.
    fn on_context_recreated(&self) {
        let mut released = Vec::new();
        let mut panes = Vec::new();
        for state in self.panes.borrow_mut().iter_mut() {
            released.extend(reset_slots(&mut state.stack));
            panes.extend(state.pane.upgrade());
        }
        self.known.borrow_mut().clear();
        for shader in released {
            release(shader);
        }
        self.schedule_requests();
        for pane in panes {
            pane.on_shader_chain_changed();
        }
    }

    /// Requests, from one idle, a program for every running slot without one.
    fn schedule_requests(&self) {
        if self.requests_queued.replace(true) {
            return;
        }
        glib::idle_add_local_once(|| registry().request_shaders());
    }

    /// Requests a program for every running slot without one, then polls until each is linked
    /// or failed (also one the library linked inside the request).
    fn request_shaders(&self) {
        self.requests_queued.set(false);
        let wanted: Vec<(SlotId, Arc<ShaderSource>)> = self
            .panes
            .borrow()
            .iter()
            .flat_map(|state| &state.stack)
            .filter(|slot| slot.shader.is_none() && slot.skipped.is_none())
            .map(|slot| (slot.slot, Arc::clone(&slot.source)))
            .collect();
        if wanted.is_empty() {
            return;
        }
        let mut got = Vec::new();
        for (slot, source) in wanted {
            // No usable context: panes exist, so GL was initialised, which leaves only a fatal
            // loss: the alert is up and nothing draws again.
            let Some(shader) = with_library(|gl, library| library.request(gl, &source)) else {
                break;
            };
            #[cfg(test)]
            if self.hold_new_shaders.get() {
                with_library(|_, library| library.hold_compiling(shader, true));
            }
            got.push((slot, shader));
        }
        let mut stray = Vec::new();
        let mut profiles = BTreeSet::new();
        let mut served: Vec<TerminalWidget> = Vec::new();
        {
            let mut panes = self.panes.borrow_mut();
            for (slot, shader) in got {
                let target = panes.iter_mut().find_map(|state| {
                    let profile = state.profile.clone();
                    let pane = state.pane.upgrade();
                    state
                        .stack
                        .iter_mut()
                        .find(|held| held.slot == slot && held.shader.is_none())
                        .map(|held| (held, profile, pane))
                });
                match target {
                    Some((held, profile, pane)) => {
                        held.shader = Some(shader);
                        profiles.insert(profile);
                        served.extend(pane.filter(|pane| !served.contains(pane)));
                    }
                    None => stray.push(shader),
                }
            }
        }
        for shader in stray {
            release(shader);
        }
        // A shader another pane already linked or failed never moves again, so the poll never
        // tells these panes: restart them (animation, layout, a draw) and tell their windows
        // now.
        for pane in served {
            pane.on_shader_chain_changed();
            self.notify_pane_window(&pane);
        }
        for profile in profiles {
            self.notify_watchers(&profile);
        }
        self.ensure_polling();
    }

    /// Keeps one poll timer while programs compile; it stops itself.
    fn ensure_polling(&self) {
        if self.poll.borrow().is_some() {
            return;
        }
        let id = glib::timeout_add_local(POLL_INTERVAL, || registry().poll_once());
        *self.poll.borrow_mut() = Some(id);
    }

    /// One poll: advances compiles, then acts on every held program whose status moved:
    /// linked or restarted (its panes redraw), failed (its panes' windows get a notice).
    fn poll_once(&self) -> glib::ControlFlow {
        let held: BTreeSet<ShaderId> = self
            .panes
            .borrow()
            .iter()
            .flat_map(|state| &state.stack)
            .filter_map(|slot| slot.shader)
            .collect();
        let polled = with_library(|gl, library| {
            library.poll(gl);
            let statuses: Vec<(ShaderId, ShaderStatus)> =
                held.iter().map(|id| (*id, library.status(*id))).collect();
            (statuses, library.is_compiling())
        });
        let Some((statuses, compiling)) = polled else {
            self.poll.borrow_mut().take();
            return glib::ControlFlow::Break;
        };
        let mut moved = BTreeSet::new();
        let mut failed = Vec::new();
        {
            let mut known = self.known.borrow_mut();
            known.retain(|id, _| held.contains(id));
            for (id, status) in statuses {
                let now = match &status {
                    ShaderStatus::Compiling => Known::Compiling,
                    ShaderStatus::Ready => Known::Ready,
                    ShaderStatus::Failed(_) => Known::Failed,
                };
                let changed = known.insert(id, now) != Some(now);
                if changed {
                    moved.insert(id);
                }
                // Every poll: a pane that took a failed shader recompiled it, and may have
                // missed the move back to failed between two polls.
                if let ShaderStatus::Failed(failure) = status {
                    failed.push((id, failure, changed));
                }
            }
        }
        for (id, failure, changed) in &failed {
            self.on_compile_failed(*id, failure, *changed);
        }
        if !moved.is_empty() {
            let (panes, profiles): (Vec<TerminalWidget>, BTreeSet<String>) = {
                let states = self.panes.borrow();
                let hit: Vec<&PaneState> = states
                    .iter()
                    .filter(|state| {
                        state
                            .stack
                            .iter()
                            .any(|slot| slot.shader.is_some_and(|id| moved.contains(&id)))
                    })
                    .collect();
                (
                    hit.iter()
                        .filter_map(|state| state.pane.upgrade())
                        .collect(),
                    hit.iter().map(|state| state.profile.clone()).collect(),
                )
            };
            for pane in panes {
                pane.on_shader_chain_changed();
            }
            for profile in profiles {
                self.notify_watchers(&profile);
            }
        }
        if compiling {
            return glib::ControlFlow::Continue;
        }
        self.poll.borrow_mut().take();
        glib::ControlFlow::Break
    }

    /// `shader` failed to compile or link: every pane holding it skips it (it never becomes
    /// ready); each window gets one notice per (profile, read). Logged when `newly`.
    fn on_compile_failed(&self, shader: ShaderId, failure: &ShaderFailure, newly: bool) {
        let es = opengl_es();
        let hits: Vec<(TerminalWidget, NoticeKey, Failure)> = self
            .panes
            .borrow()
            .iter()
            .flat_map(|state| {
                state
                    .stack
                    .iter()
                    .filter(|slot| slot.shader == Some(shader) && self.live(slot.ticket))
                    .filter_map(|slot| {
                        Some((
                            state.pane.upgrade()?,
                            (state.profile.clone(), Some(slot.ticket)),
                            compile_failure(&slot.label, failure, es),
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        if let Some((_, _, first)) = hits.first().filter(|_| newly) {
            log::warn!(
                "a custom shader is skipped until it changes or is reloaded:\n{}",
                first.log_text()
            );
        }
        for (pane, key, failure) in &hits {
            notify_window(pane, key, failure.headline());
        }
    }

    /// The failures `pane`'s window must know of: its list's unresolvable required entries
    /// and failed reads, and its skipped and failed shaders.
    fn pane_failures(&self, pane: &TerminalWidget) -> Vec<(NoticeKey, String)> {
        let found = self
            .panes
            .borrow()
            .iter()
            .find(|state| state.pane.upgrade().as_ref() == Some(pane))
            .map(|state| (state.profile.clone(), state.stack.clone()));
        let Some((profile, slots)) = found else {
            return Vec::new();
        };
        let mut out = Vec::new();
        {
            let tickets = self.tickets.borrow();
            for entry in self.loads.borrow().entries(&profile) {
                match (&entry.path, entry.ticket) {
                    (Err(error), _) if !entry.entry.optional => out.push((
                        (profile.clone(), None),
                        path_failure(Lang::Ui, &entry.entry.raw, error),
                    )),
                    (Ok(_), Some(ticket)) => {
                        if let Some(Read::Failed(failure)) = tickets.get(&ticket).map(|t| &t.read) {
                            out.push((
                                (profile.clone(), Some(ticket)),
                                failure.headline().to_owned(),
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        let es = opengl_es();
        let app = crate::gl_context::app_gl();
        for slot in slots.into_iter().filter(|slot| self.live(slot.ticket)) {
            let key = (profile.clone(), Some(slot.ticket));
            if let Some(body) = slot.skipped {
                out.push((key, body));
                continue;
            }
            let failed = slot.shader.zip(app.as_ref()).and_then(|(shader, app)| {
                match app.shaders().status(shader) {
                    ShaderStatus::Failed(failure) => Some(failure),
                    _ => None,
                }
            });
            if let Some(failure) = failed {
                out.push((
                    key,
                    compile_failure(&slot.label, &failure, es)
                        .headline()
                        .to_owned(),
                ));
            }
        }
        out
    }

    /// Tells `pane`'s window (a new pane, a root change) of every failure it has not shown.
    pub(crate) fn notify_pane_window(&self, pane: &TerminalWidget) {
        for (key, body) in self.pane_failures(pane) {
            notify_window(pane, &key, &body);
        }
    }

    /// One entry's editor status.
    fn entry_status(&self, entry: &ListEntry) -> FileStatus {
        match (&entry.path, entry.ticket) {
            (Err(_), _) if entry.entry.optional => FileStatus::Skipped,
            (Err(error), _) => failed_status(&Failure::one(|lang| {
                path_failure(lang, &entry.entry.raw, error)
            })),
            (Ok(_), None) => FileStatus::Pending,
            (Ok(_), Some(ticket)) => {
                let read = self
                    .tickets
                    .borrow()
                    .get(&ticket)
                    .map(|state| state.read.clone());
                match read {
                    None | Some(Read::Reading) => FileStatus::Pending,
                    Some(Read::Missing) => FileStatus::Skipped,
                    Some(Read::Failed(failure)) => failed_status(&failure),
                    Some(Read::Loaded { .. }) => self.compile_status(ticket),
                }
            }
        }
    }

    /// A loaded read's status from the program of a slot holding it: pending while it
    /// compiles, failed when it failed; ready when it linked or no pane runs it.
    fn compile_status(&self, ticket: LoadTicket) -> FileStatus {
        let held = self
            .panes
            .borrow()
            .iter()
            .flat_map(|state| &state.stack)
            .find_map(|slot| {
                (slot.ticket == ticket)
                    .then(|| slot.shader.map(|shader| (shader, slot.label.clone())))
                    .flatten()
            });
        let (Some((shader, label)), Some(app)) = (held, crate::gl_context::app_gl()) else {
            return FileStatus::Ready;
        };
        let status = app.shaders().status(shader);
        match status {
            ShaderStatus::Compiling => FileStatus::Pending,
            ShaderStatus::Ready => FileStatus::Ready,
            ShaderStatus::Failed(failure) => {
                failed_status(&compile_failure(&label, &failure, opengl_es()))
            }
        }
    }

    /// Runs every watcher with `profile`.
    fn notify_watchers(&self, profile: &str) {
        let watchers: Vec<Watcher> = self
            .watchers
            .borrow()
            .iter()
            .map(|(_, watcher)| Rc::clone(watcher))
            .collect();
        for watcher in watchers {
            watcher(profile);
        }
    }

    /// Test seam: programs requested from now on stay `Compiling` until released by
    /// `ShaderLibrary::hold_compiling(shader, false)`.
    #[cfg(test)]
    pub(crate) fn hold_new_shaders_for_test(&self, hold: bool) {
        self.hold_new_shaders.set(hold);
    }

    /// `pane`'s committed slots: id, program, skipped.
    #[cfg(test)]
    pub(crate) fn slots_for_test(
        &self,
        pane: &TerminalWidget,
    ) -> Vec<(SlotId, Option<ShaderId>, bool)> {
        self.panes
            .borrow()
            .iter()
            .find(|state| state.pane.upgrade().as_ref() == Some(pane))
            .map(|state| {
                state
                    .stack
                    .iter()
                    .map(|slot| (slot.slot, slot.shader, slot.skipped.is_some()))
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl ShaderStatusSource for ShaderRegistry {
    /// Statuses of the profile's list, in order; the editor showing a profile is its first use
    /// (its files are read). Empty for an unknown profile and under `--no-shaders`.
    fn files(&self, profile: &str) -> Vec<FileStatus> {
        if self.disabled.get() {
            return Vec::new();
        }
        let change = self.loads.borrow_mut().use_profile(profile, &resolve_entry);
        for request in change.read {
            self.start_read(request);
        }
        let entries = self.loads.borrow().entries(profile);
        entries
            .iter()
            .map(|entry| self.entry_status(entry))
            .collect()
    }

    /// Reload Shaders: every file of the profile is read again; its panes take fresh slots
    /// (buffers cleared, skips ended) once the reads are over. Nothing under `--no-shaders`.
    fn reload(&self, profile: &str) {
        if self.disabled.get() {
            return;
        }
        let change = self.loads.borrow_mut().reload(profile, &resolve_entry);
        if let Some(change) = change {
            self.apply_change(change, true);
        }
    }

    /// The watcher is held by the registry until the returned watch drops.
    fn watch(&self, changed: Box<dyn Fn(&str)>) -> StatusWatch {
        let id = self.next_watch.get();
        self.next_watch.set(id + 1);
        self.watchers.borrow_mut().push((id, Rc::from(changed)));
        let watchers = Rc::downgrade(&self.watchers);
        StatusWatch::new(move || {
            if let Some(watchers) = watchers.upgrade() {
                watchers.borrow_mut().retain(|(watch, _)| *watch != id);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `None` asks for the default profile.
    #[test]
    fn resolved_profile_name_prefers_an_existing_requested_profile() {
        let mut config = Config {
            default_profile: "main".into(),
            ..Config::default()
        };
        config
            .profiles
            .insert("main".into(), tililix_core::Profile::default());
        config
            .profiles
            .insert("fx".into(), tililix_core::Profile::default());
        assert_eq!(resolved_profile_name(Some("fx"), &config), "fx");
        assert_eq!(resolved_profile_name(None, &config), "main");
    }

    /// The fallback name need not exist itself.
    #[test]
    fn resolved_profile_name_falls_back_to_the_default_name() {
        let config = Config {
            default_profile: "main".into(),
            ..Config::default()
        };
        assert_eq!(
            resolved_profile_name(Some("gone"), &config),
            "main",
            "a missing profile resolves to the default's name, as resolve_profile does"
        );
    }

    /// Statuses follow the reads: the editor's first look reads the files; an edit on disk is
    /// not read until Reload Shaders, which reads it again.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_status_follows"]
    fn shader_status_follows_load_and_reload() {
        use crate::presenter::test_support::{corpus_path, pump_for, pump_until};

        crate::test_display::init_test_display();
        let dir =
            std::env::temp_dir().join(format!("tililix-shader-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let file = dir.join("a.glsl");
        std::fs::copy(corpus_path("uniform_probe.glsl"), &file).expect("shader copied");
        let entry = |raw: &str| ShaderPath::parse(raw).expect("a valid entry");
        let mut config = Config::default();
        config.profiles.insert(
            "p".into(),
            tililix_core::Profile {
                custom_shaders: vec![
                    entry(&file.display().to_string()),
                    entry(&format!("?{}", dir.join("missing.glsl").display())),
                ],
                ..tililix_core::Profile::default()
            },
        );
        let registry = registry();
        let heard = Rc::new(RefCell::new(Vec::<String>::new()));
        let log = Rc::clone(&heard);
        let watch = registry.watch(Box::new(move |profile| {
            log.borrow_mut().push(profile.into())
        }));

        registry.on_config_replaced(None, &config);
        assert_eq!(
            registry.files("p"),
            vec![FileStatus::Pending; 2],
            "the first look starts the reads"
        );
        let ready = vec![FileStatus::Ready, FileStatus::Skipped];
        assert!(
            pump_until(Duration::from_secs(10), || registry.files("p") == ready),
            "{:?}",
            registry.files("p")
        );
        assert!(
            heard.borrow().iter().any(|p| p == "p"),
            "the watch heard it"
        );

        std::fs::write(
            &file,
            b"#version 330\nvoid mainImage(out vec4 c, in vec2 p) {}\n",
        )
        .expect("rewritten");
        // Time wait: nothing signals that the registry did not re-read.
        pump_for(Duration::from_millis(300));
        assert_eq!(
            registry.files("p"),
            ready,
            "nothing re-reads an edited file by itself"
        );

        registry.reload("p");
        assert!(pump_until(Duration::from_secs(10), || matches!(
            registry.files("p").first(),
            Some(FileStatus::Failed { .. })
        )));
        let Some(FileStatus::Failed { first, .. }) = registry.files("p").into_iter().next() else {
            panic!("the edited file failed");
        };
        assert_eq!(first, "a.glsl: line 1: #version is set by Tililix");
        assert!(registry.files("unknown").is_empty());

        heard.borrow_mut().clear();
        drop(watch);
        registry.reload("p");
        // Time wait: nothing signals that a dropped watch stays silent.
        pump_for(Duration::from_millis(300));
        assert!(heard.borrow().is_empty(), "a dropped watch hears nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
