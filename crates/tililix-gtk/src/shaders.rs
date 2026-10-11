//! App-wide custom shaders on the main thread: each profile's shader generation, what its
//! files loaded to, the compile state of its chain, the panes drawing with it and the failure
//! notices. Files are read on the loader thread; programs compile in the app context's
//! `ShaderLibrary` from idles and a poll timer, never inside a frame.

#[allow(dead_code, reason = "the per-shader registry calls them")]
mod rules;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk4::prelude::*;
use tililix_core::profile::{resolve_shader_path, GenerationChange};
use tililix_core::{ChainKey, Config, ShaderAnimation, ShaderGenerations, ShaderPath};
use tililix_render::gl::{Gl, GlApi};
use tililix_render::shader::dialect::map_info_log;
use tililix_render::shader::library::{FailureKind, ShaderId, ShaderLibrary, ShaderStatus};
use tililix_render::shader::source::ShaderSource;
use tililix_render::text::display_safe;
use tililix_render::types::SlotId;
use tililix_term::visibility::PaneVisibility;

use crate::preferences::shaders::{FileStatus, ShaderStatusSource, StatusWatch};
use crate::shader_loader::{FileOutcome, LoadError, LoadResult, ShaderLoader};
use crate::terminal_widget::TerminalWidget;

/// Title of every failure notice; its body is the first error line.
pub(crate) const NOTICE_TITLE: &str = "Custom shader failed";
/// Appended to a compile error when the context is OpenGL ES.
const ES_NOTE: &str = " (this display offers only OpenGL ES)";
/// The headline of a chain failed by Tililix's own composite program, which stays broken until
/// the GL context is recreated.
const COMPOSITE_FAILED: &str =
    "built-in shader composite failed; reloading won't help until Tililix restarts";
/// The error of a chain whose files the loader had no room to read.
const LOADER_BUSY: &str = "loader busy";
/// The error of a library name with no file behind it.
const NOT_IN_LIBRARY: &str = "not in the shader library";
/// How often compiling chains are polled; the timer exists only while one compiles.
const POLL_INTERVAL: Duration = Duration::from_millis(16);

/// The profile a pane resolves to, as `resolve_profile` picks it: the requested one when the
/// config has it, else the default profile's name (which may not exist: then no shaders).
pub(crate) fn resolved_profile_name<'a>(requested: Option<&'a str>, config: &'a Config) -> &'a str {
    match requested {
        Some(name) if config.profiles.contains_key(name) => name,
        _ => &config.default_profile,
    }
}

/// What steps a shader pane's animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnimationDriver {
    /// No steps: the pane renders only when its content changes.
    Still,
    /// One step per frame of the pane surface's frame clock.
    FrameClock,
    /// One step per firing of the window's 30 Hz slow tick.
    SlowTick,
}

/// A key's shaders in the library, one per loaded file in list order. The key draws only while
/// all of them are ready, and any of them stopping fails the key.
pub(crate) type Chain = Vec<ShaderId>;

/// A key's chain read as one: the first failing shader (its index, its log, and whether
/// Tililix's own programs failed), else compiling until every shader is ready.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ChainStatus {
    Compiling,
    Ready,
    Failed {
        file: usize,
        log: Vec<String>,
        composite: bool,
    },
}

/// `chain` read as one (`ChainStatus`).
fn chain_status(library: &ShaderLibrary, chain: &[ShaderId]) -> ChainStatus {
    let mut compiling = false;
    for (file, shader) in chain.iter().enumerate() {
        match library.status(*shader) {
            ShaderStatus::Ready => {}
            ShaderStatus::Compiling => compiling = true,
            ShaderStatus::Failed(failure) => {
                return ChainStatus::Failed {
                    file,
                    composite: failure.kind == FailureKind::Composite,
                    log: failure.log,
                }
            }
        }
    }
    if compiling {
        ChainStatus::Compiling
    } else {
        ChainStatus::Ready
    }
}

/// A pane slot id this process never handed out before (main thread).
pub(crate) fn fresh_slot() -> SlotId {
    thread_local! {
        static NEXT: Cell<u64> = const { Cell::new(1) };
    }
    NEXT.with(|next| {
        let id = next.get();
        next.set(id.wrapping_add(1));
        SlotId(id)
    })
}

/// Animation needs a linked chain on a visible pane of an active window; then a focused pane
/// steps every frame unless animation is off, and an unfocused one only with `always`.
pub(crate) fn animation_driver(
    ready: bool,
    vis: PaneVisibility,
    mode: ShaderAnimation,
) -> AnimationDriver {
    if !ready || !vis.visible() || !vis.window_active || mode == ShaderAnimation::Off {
        return AnimationDriver::Still;
    }
    match (vis.focused(), mode) {
        (true, _) => AnimationDriver::FrameClock,
        (false, ShaderAnimation::Always) => AnimationDriver::SlowTick,
        (false, _) => AnimationDriver::Still,
    }
}

/// Why a chain key draws unshaded for the rest of its generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    /// The profile entry at fault; `None` when no single file is (loader busy, failing frames).
    pub(crate) entry: Option<usize>,
    /// `file:line: message` lines; the first one is the notice body. Never empty.
    pub(crate) lines: Vec<String>,
}

impl Failure {
    /// A failure told in `lines` (at least one), each made safe to show: its text comes from
    /// files, paths and the GL driver, and ends up in toasts, editor rows and the log.
    fn new(entry: Option<usize>, lines: Vec<String>) -> Self {
        Self {
            entry,
            lines: lines.iter().map(|line| display_safe(line)).collect(),
        }
    }

    /// A failure told in one line.
    fn one(entry: Option<usize>, line: String) -> Self {
        Self::new(entry, vec![line])
    }

    /// The notice body and the editor row's subtitle.
    pub(crate) fn headline(&self) -> &str {
        self.lines.first().map_or("", String::as_str)
    }
}

/// The name a file is shown by: its last component, without control or bidi characters.
fn file_label(path: &Path) -> String {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    display_safe(&name)
}

/// What the loader is asked to read for one chain key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FilePlan {
    /// Resolved paths and their optional flag, in entry order.
    files: Vec<(PathBuf, bool)>,
    /// The profile entry of each requested file.
    entries: Vec<usize>,
    /// Entries skipped as optional (unresolvable here, or missing once loaded).
    skipped: Vec<bool>,
    /// The library name of each requested file; `None` for a path entry.
    library: Vec<Option<String>>,
}

/// Resolves every entry (`~/` against `home`, relative against `config_dir`). An optional
/// entry that cannot be resolved is skipped; any other one fails the chain.
fn plan_files(
    entries: &[ShaderPath],
    home: Option<&Path>,
    config_dir: &Path,
) -> Result<FilePlan, Failure> {
    let mut plan = FilePlan {
        skipped: vec![false; entries.len()],
        ..FilePlan::default()
    };
    for (index, entry) in entries.iter().enumerate() {
        match resolve_shader_path(&entry.raw, home, config_dir) {
            Ok(path) => {
                plan.files.push((path, entry.optional));
                plan.entries.push(index);
                plan.library.push(entry.library_name().map(str::to_owned));
            }
            Err(_) if entry.optional => plan.skipped[index] = true,
            Err(error) => {
                let label = file_label(Path::new(&entry.raw));
                return Err(Failure::one(Some(index), format!("{label}: {error}")));
            }
        }
    }
    Ok(plan)
}

/// Where one chain key stands.
#[derive(Debug, Clone, PartialEq)]
enum Phase {
    /// Its files are being read.
    Loading,
    /// Every file read and validated.
    Loaded(Loaded),
    /// Only missing optional files: the profile draws unshaded, without an error.
    Empty,
    /// Off until the profile's next generation.
    Failed(Failure),
}

/// A chain key whose files all read and validated.
#[derive(Debug, Clone, PartialEq)]
struct Loaded {
    /// In pass order, skipped optional files left out; kept to compile again once a pane uses
    /// the key after its programs were freed.
    sources: Vec<Arc<ShaderSource>>,
    /// The profile entry of each source.
    entries: Vec<usize>,
    /// The library shaders, one reference each held while a pane draws with the key.
    chain: Option<Chain>,
    /// `chain` was seen linked on the current context. False whenever `chain` changes (taken
    /// or newly requested), so the poll that sees a new chain linked redraws its panes even
    /// when it linked at once; the editor reads `Ready` without a chain whatever this says.
    linked: bool,
}

/// The phase a finished load leads to, and the entries now skipped. `outcomes` follow
/// `plan.files` and stop after the first failure; no source left means no shaders.
fn loaded_phase(plan: &FilePlan, outcomes: Vec<FileOutcome>) -> (Phase, Vec<bool>) {
    let mut skipped = plan.skipped.clone();
    let mut sources = Vec::new();
    let mut entries = Vec::new();
    for (file, (outcome, &entry)) in outcomes.into_iter().zip(&plan.entries).enumerate() {
        match outcome {
            FileOutcome::Loaded { source, .. } => {
                sources.push(source);
                entries.push(entry);
            }
            FileOutcome::SkippedOptional { .. } => {
                if let Some(slot) = skipped.get_mut(entry) {
                    *slot = true;
                }
            }
            FileOutcome::Failed { path, error } => {
                let line = match plan.library.get(file).cloned().flatten() {
                    Some(name) if error == LoadError::NotFound => {
                        format!("{name}: {NOT_IN_LIBRARY}")
                    }
                    Some(name) => format!("{name}: {error}"),
                    None => format!("{}: {error}", file_label(&path)),
                };
                return (Phase::Failed(Failure::one(Some(entry), line)), skipped);
            }
        }
    }
    let phase = if sources.is_empty() {
        Phase::Empty
    } else {
        Phase::Loaded(Loaded {
            sources,
            entries,
            chain: None,
            linked: false,
        })
    };
    (phase, skipped)
}

/// The driver's log for the chain's source `file`, mapped to its entry's file name; on
/// OpenGL ES the first line says so.
fn compile_failure(
    loaded: &Loaded,
    entries: &[ShaderPath],
    file: usize,
    log: &[String],
    es: bool,
) -> Failure {
    let entry = loaded.entries.get(file).copied();
    let name = entry.and_then(|index| entries.get(index)).map_or_else(
        || "shader".to_owned(),
        |path| file_label(Path::new(&path.raw)),
    );
    let mut lines = map_info_log(&log.join("\n"), &name);
    if lines.is_empty() {
        lines.push(format!("{name}: compile or link failed"));
    }
    if es {
        if let Some(first) = lines.first_mut() {
            first.push_str(ES_NOTE);
        }
    }
    Failure::new(entry, lines)
}

/// A chain failed by the composite program: no entry is at fault; the driver's log follows
/// the headline.
fn composite_failure(log: &[String]) -> Failure {
    let mut lines = vec![COMPOSITE_FAILED.to_owned()];
    lines.extend(log.iter().cloned());
    Failure::new(None, lines)
}

/// Each entry's editor status, in list order: `Pending` while its files load or its chain
/// compiles; `Ready` once read and valid (and linked, when compiled); `Skipped` for a missing
/// optional file; `Failed` for the entry at fault (every entry when no single one is).
fn file_statuses(skipped: &[bool], phase: &Phase) -> Vec<FileStatus> {
    skipped
        .iter()
        .enumerate()
        .map(|(index, &skip)| {
            if skip {
                return FileStatus::Skipped;
            }
            match phase {
                Phase::Loading => FileStatus::Pending,
                Phase::Loaded(loaded) if loaded.chain.is_some() && !loaded.linked => {
                    FileStatus::Pending
                }
                Phase::Loaded(_) => FileStatus::Ready,
                Phase::Empty => FileStatus::Skipped,
                Phase::Failed(failure) if failure.entry.is_none_or(|at| at == index) => {
                    FileStatus::Failed {
                        first: failure.headline().to_owned(),
                        more: failure.lines.iter().skip(1).cloned().collect(),
                    }
                }
                Phase::Failed(_) => FileStatus::Ready,
            }
        })
        .collect()
}

/// A status watcher of the profile editor; runs with the profile whose status moved.
type Watcher = Rc<dyn Fn(&str)>;

/// The live watchers, by watch id; shared with each `StatusWatch` so its drop removes it.
type Watchers = Rc<RefCell<Vec<(u64, Watcher)>>>;

/// One chain key's state.
struct KeyState {
    /// The profile's `custom_shaders` when this generation began.
    entries: Vec<ShaderPath>,
    skipped: Vec<bool>,
    phase: Phase,
    /// Panes drawing with this key.
    users: Vec<glib::WeakRef<TerminalWidget>>,
}

impl KeyState {
    /// A key in `phase` with no pane and nothing skipped yet.
    fn new(entries: Vec<ShaderPath>, phase: Phase) -> Self {
        let skipped = vec![false; entries.len()];
        Self {
            entries,
            skipped,
            phase,
            users: Vec::new(),
        }
    }

    /// The live panes; dead references are dropped.
    fn live_users(&mut self) -> Vec<TerminalWidget> {
        self.users.retain(|weak| weak.upgrade().is_some());
        self.users
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .collect()
    }

    /// The chain held for the key's panes.
    fn held_chain(&self) -> Option<Chain> {
        match &self.phase {
            Phase::Loaded(loaded) => loaded.chain.clone(),
            _ => None,
        }
    }

    /// Held and not linked on the current context: a poll is needed.
    fn waiting(&self) -> bool {
        matches!(&self.phase, Phase::Loaded(l) if l.chain.is_some() && !l.linked)
    }
}

/// What a poll found for one held chain.
enum Transition {
    /// Linked, or restarted after a context loss: the panes redraw.
    Changed,
    Failed(Failure),
}

/// App-wide shader state on the main thread (module doc). Never holds a borrow of its own
/// state while it calls a pane, the loader, the library, a watcher or a toast: each of them
/// may call back into it.
pub(crate) struct ShaderRegistry {
    generations: RefCell<ShaderGenerations>,
    /// The config of the last replacement: entries of new keys, the profile a reload re-applies.
    config: RefCell<Config>,
    keys: RefCell<BTreeMap<ChainKey, KeyState>>,
    loader: ShaderLoader,
    watchers: Watchers,
    next_watch: Cell<u64>,
    poll: RefCell<Option<glib::SourceId>>,
    requests_queued: Cell<bool>,
    #[cfg(test)]
    hold_new_chains: Cell<bool>,
}

thread_local! {
    static REGISTRY: Rc<ShaderRegistry> = Rc::new(ShaderRegistry::new());
}

/// The main thread's registry; startup seeds it with the first config.
pub(crate) fn registry() -> Rc<ShaderRegistry> {
    REGISTRY.with(Rc::clone)
}

/// After a context recreation every live chain compiles again: polls until they are back.
pub(crate) fn resume_after_context_loss() {
    glib::idle_add_local_once(|| registry().ensure_polling());
}

/// Runs `f` with the app context current; `None` without a usable context. Never inside a frame
/// when `f` compiles, polls or releases.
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

/// Gives up the registry's references to `chain`'s shaders.
fn release(chain: Chain) {
    with_library(|gl, library| chain.iter().for_each(|shader| library.release(gl, *shader)));
}

/// Logs where each file of `key` was read from (the canonical path, symlinks followed) or
/// that a missing optional one was skipped; failures are logged by `fail`.
fn log_outcomes(key: &ChainKey, outcomes: &[FileOutcome]) {
    for outcome in outcomes {
        match outcome {
            FileOutcome::Loaded { path, .. } => {
                log::debug!(
                    "profile {:?}: shader read from {}",
                    key.profile,
                    path.display()
                );
            }
            FileOutcome::SkippedOptional { path } => {
                log::debug!(
                    "profile {:?}: optional shader {} is missing, skipped",
                    key.profile,
                    path.display()
                );
            }
            FileOutcome::Failed { .. } => {}
        }
    }
}

/// Every window forgets `key`'s notice.
fn forget_notices(key: &ChainKey) {
    let app = gio::Application::default().and_downcast::<crate::application::Application>();
    for window in app.map(|app| app.known_windows()).unwrap_or_default() {
        window.forget_shader_notice(key);
    }
}

impl ShaderRegistry {
    /// Empty; the loader thread starts here.
    fn new() -> Self {
        Self {
            generations: RefCell::new(ShaderGenerations::new()),
            config: RefCell::new(Config::default()),
            keys: RefCell::default(),
            loader: ShaderLoader::new(),
            watchers: Rc::default(),
            next_watch: Cell::new(0),
            poll: RefCell::new(None),
            requests_queued: Cell::new(false),
            #[cfg(test)]
            hold_new_chains: Cell::new(false),
        }
    }

    /// From the config-replacement sites (`old = None` at startup): moves generations, evicts
    /// the keys that ended, reads the files of the new ones and moves the panes of a profile
    /// whose key changed onto its new key.
    pub(crate) fn on_config_replaced(&self, old: Option<&Config>, new: &Config) {
        *self.config.borrow_mut() = new.clone();
        let change = self.generations.borrow_mut().apply(old, new);
        self.apply_change(change);
    }

    /// The current chain key of `profile`; `None` when the config has no such profile.
    pub(crate) fn key(&self, profile: &str) -> Option<ChainKey> {
        self.generations.borrow().key(profile)
    }

    /// Evicts (state, chain reference) and adds (file reads) keys; panes of an evicted key whose
    /// profile still exists take its new key. A deleted profile's pending reads are cancelled.
    fn apply_change(&self, change: GenerationChange) {
        let mut moved = Vec::new();
        for key in &change.evicted {
            let deleted = self.generations.borrow().key(&key.profile).is_none();
            if deleted {
                // Its files are no longer wanted: a queued or running read is cancelled.
                self.loader.forget_profile(&key.profile);
            }
            let Some(mut state) = self.keys.borrow_mut().remove(key) else {
                continue;
            };
            if let Some(chain) = state.held_chain() {
                release(chain);
            }
            moved.extend(
                state
                    .live_users()
                    .into_iter()
                    .map(|pane| (key.profile.clone(), pane)),
            );
            forget_notices(key);
        }
        for key in &change.added {
            self.start_load(key.clone());
        }
        let config = self.config.borrow().clone();
        for (profile, pane) in moved {
            if let Some(settings) = config.profiles.get(&profile) {
                pane.apply_shader_profile(&profile, settings);
            }
        }
        let mut touched: Vec<&str> = change
            .evicted
            .iter()
            .chain(&change.added)
            .map(|key| key.profile.as_str())
            .collect();
        touched.sort_unstable();
        touched.dedup();
        for profile in touched {
            self.notify_watchers(profile);
        }
    }

    /// Resolves `key`'s entries and asks the loader for them; a profile without shaders, or
    /// with only unresolvable optional ones, is `Empty`.
    fn start_load(&self, key: ChainKey) {
        let entries = self
            .config
            .borrow()
            .profiles
            .get(&key.profile)
            .map(|profile| profile.custom_shaders.clone())
            .unwrap_or_default();
        if entries.is_empty() {
            self.keys
                .borrow_mut()
                .insert(key, KeyState::new(entries, Phase::Empty));
            return;
        }
        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from);
        let config_path = crate::config_watcher::config_path();
        let config_dir = config_path.parent().unwrap_or(Path::new("/"));
        let plan = plan_files(&entries, home.as_deref(), config_dir);
        self.keys
            .borrow_mut()
            .insert(key.clone(), KeyState::new(entries, Phase::Loading));
        let plan = match plan {
            Ok(plan) => plan,
            Err(failure) => return self.fail(&key, failure),
        };
        if let Some(state) = self.keys.borrow_mut().get_mut(&key) {
            state.skipped = plan.skipped.clone();
        }
        if plan.files.is_empty() {
            return self.set_phase(&key, Phase::Empty);
        }
        let files = plan.files.clone();
        let done_key = key.clone();
        self.loader.request(key, files, move |result| {
            registry().on_loaded(&done_key, &plan, result);
        });
    }

    /// The loader's answer for `key`, on the main context.
    fn on_loaded(&self, key: &ChainKey, plan: &FilePlan, result: LoadResult) {
        let (phase, skipped) = match result {
            // A newer generation replaced this one; its key is gone or going.
            LoadResult::Superseded => return,
            LoadResult::Busy => return self.fail(key, Failure::one(None, LOADER_BUSY.to_owned())),
            LoadResult::Done(outcomes) => {
                log_outcomes(key, &outcomes);
                loaded_phase(plan, outcomes)
            }
        };
        let known = match self.keys.borrow_mut().get_mut(key) {
            Some(state) => {
                state.skipped = skipped;
                true
            }
            None => false,
        };
        if !known {
            return;
        }
        match phase {
            Phase::Failed(failure) => self.fail(key, failure),
            phase => {
                self.set_phase(key, phase);
                self.schedule_requests();
            }
        }
    }

    /// Stores `phase` and tells the watchers.
    fn set_phase(&self, key: &ChainKey, phase: Phase) {
        if let Some(state) = self.keys.borrow_mut().get_mut(key) {
            state.phase = phase;
        }
        self.notify_watchers(&key.profile);
    }

    /// Marks `key` failed for its generation, once: releases its chain, logs the mapped lines,
    /// redraws its panes unshaded.
    fn fail(&self, key: &ChainKey, failure: Failure) {
        let (users, held) = {
            let mut keys = self.keys.borrow_mut();
            let Some(state) = keys.get_mut(key) else {
                return;
            };
            if matches!(state.phase, Phase::Failed(_)) {
                return;
            }
            let held = state.held_chain();
            state.phase = Phase::Failed(failure.clone());
            (state.live_users(), held)
        };
        if let Some(chain) = held {
            release(chain);
        }
        log::warn!(
            "custom shaders of profile {:?} are off until they change or are reloaded:\n{}",
            key.profile,
            failure.lines.join("\n")
        );
        for pane in &users {
            pane.on_shader_chain_changed();
            self.notify_window(key, pane);
        }
        self.notify_watchers(&key.profile);
    }

    /// Shows `key`'s failure notice in `pane`'s window unless that window already showed it;
    /// nothing while the key has not failed or the pane has no window yet.
    pub(crate) fn notify_window(&self, key: &ChainKey, pane: &TerminalWidget) {
        let headline = match self.keys.borrow().get(key).map(|state| &state.phase) {
            Some(Phase::Failed(failure)) => failure.headline().to_owned(),
            _ => return,
        };
        let Some(window) = pane
            .root()
            .and_then(|root| root.dynamic_cast::<crate::window::Window>().ok())
        else {
            return;
        };
        if !window.note_shader_failure(key) {
            return;
        }
        let Some(app) =
            gio::Application::default().and_downcast::<crate::application::Application>()
        else {
            return;
        };
        let content = crate::toast::ToastContent {
            origin: "",
            dot: None,
            colors: crate::notifications::window_toast_colors(&app, &window),
            title: NOTICE_TITLE,
            body: &headline,
            target: None,
        };
        window.show_toast(&content, app.notifications_global().toast_position);
    }

    /// `pane` draws with `key` from now on; its chain is compiled from an idle when needed.
    /// A pane on an already failed key tells its window (once per window and key).
    pub(crate) fn attach(&self, key: &ChainKey, pane: &TerminalWidget) {
        let failed = {
            let mut keys = self.keys.borrow_mut();
            let Some(state) = keys.get_mut(key) else {
                return;
            };
            state
                .users
                .retain(|weak| weak.upgrade().is_some_and(|p| &p != pane));
            state.users.push(pane.downgrade());
            matches!(state.phase, Phase::Failed(_))
        };
        if failed {
            self.notify_window(key, pane);
        } else {
            self.schedule_requests();
        }
    }

    /// `pane` no longer draws with `key`. The last pane gone frees the chain's programs; the
    /// key, its sources and its failure state stay for the next pane.
    pub(crate) fn detach(&self, key: &ChainKey, pane: &TerminalWidget) {
        let released = {
            let mut keys = self.keys.borrow_mut();
            let Some(state) = keys.get_mut(key) else {
                return;
            };
            state
                .users
                .retain(|weak| weak.upgrade().is_some_and(|p| &p != pane));
            let unused = state.users.is_empty();
            match &mut state.phase {
                Phase::Loaded(loaded) if unused => {
                    loaded.linked = false;
                    loaded.chain.take()
                }
                _ => None,
            }
        };
        if let Some(chain) = released {
            release(chain);
            self.notify_watchers(&key.profile);
        }
    }

    /// The chain to draw `key` with this frame: `Some` only while it holds at least one shader
    /// and every one is linked on the current context. Reads cached state only, so it is safe
    /// inside a frame.
    pub(crate) fn ready_chain(&self, key: &ChainKey) -> Option<Chain> {
        let chain = self.keys.borrow().get(key)?.held_chain()?;
        let app = crate::gl_context::app_gl()?;
        let library = app.shaders();
        let ready = !chain.is_empty()
            && chain
                .iter()
                .all(|shader| library.program(*shader).is_some());
        ready.then_some(chain)
    }

    /// The renderer stopped a shader or the stack of `chain` inside a frame: every key drawing
    /// with it fails, from an idle.
    pub(crate) fn chain_failed_in_frame(&self, chain: Chain, message: String) {
        glib::idle_add_local_once(move || {
            let registry = registry();
            let keys: Vec<ChainKey> = registry
                .keys
                .borrow()
                .iter()
                .filter(|(_, state)| state.held_chain().as_ref() == Some(&chain))
                .map(|(key, _)| key.clone())
                .collect();
            for key in keys {
                registry.fail(&key, Failure::one(None, message.clone()));
            }
        });
    }

    /// Compiles, from one idle, every loaded chain a pane waits for.
    fn schedule_requests(&self) {
        if self.requests_queued.replace(true) {
            return;
        }
        glib::idle_add_local_once(|| registry().request_chains());
    }

    /// Requests a chain for each loaded key with panes and none held, then polls until each is
    /// seen linked (or failed), even one the library linked inside the request.
    fn request_chains(&self) {
        self.requests_queued.set(false);
        let wanted: Vec<(ChainKey, Vec<Arc<ShaderSource>>)> = self
            .keys
            .borrow_mut()
            .iter_mut()
            .filter_map(|(key, state)| {
                let has_users = !state.live_users().is_empty();
                match &state.phase {
                    Phase::Loaded(loaded) if has_users && loaded.chain.is_none() => {
                        Some((key.clone(), loaded.sources.clone()))
                    }
                    _ => None,
                }
            })
            .collect();
        for (key, sources) in wanted {
            let Some(chain) = with_library(|gl, library| {
                sources
                    .iter()
                    .map(|source| library.request(gl, source))
                    .collect::<Chain>()
            }) else {
                // No usable context: panes exist, so GL was initialised, which leaves only a
                // fatal context loss. The alert is up and nothing draws again; the keys keep
                // no chain and nothing is retried.
                return;
            };
            #[cfg(test)]
            if self.hold_new_chains.get() {
                with_library(|_, library| {
                    chain
                        .iter()
                        .for_each(|shader| library.hold_compiling(*shader, true))
                });
            }
            if let Some(state) = self.keys.borrow_mut().get_mut(&key) {
                if let Phase::Loaded(loaded) = &mut state.phase {
                    loaded.chain = Some(chain);
                    // Not seen linked yet: the poll below fires the change once it is.
                    loaded.linked = false;
                }
            }
            self.notify_watchers(&key.profile);
        }
        self.ensure_polling();
    }

    /// Keeps one poll timer while a chain compiles or waits to be seen linked; none otherwise.
    fn ensure_polling(&self) {
        if self.poll.borrow().is_some() {
            return;
        }
        let compiling = with_library(|_, library| library.is_compiling()).unwrap_or(false);
        if !compiling && !self.any_waiting() {
            return;
        }
        let id = glib::timeout_add_local(POLL_INTERVAL, || registry().poll_once());
        *self.poll.borrow_mut() = Some(id);
    }

    /// Whether a held chain is not yet seen linked.
    fn any_waiting(&self) -> bool {
        self.keys.borrow().values().any(KeyState::waiting)
    }

    /// One poll: advances compiles, then reads the status of every held chain.
    fn poll_once(&self) -> glib::ControlFlow {
        let held: Vec<(ChainKey, Chain)> = self
            .keys
            .borrow()
            .iter()
            .filter_map(|(key, state)| state.held_chain().map(|chain| (key.clone(), chain)))
            .collect();
        let polled = with_library(|gl, library| {
            library.poll(gl);
            let statuses: Vec<ChainStatus> = held
                .iter()
                .map(|(_, chain)| chain_status(library, chain))
                .collect();
            let es = gl.caps().api == GlApi::Gles30;
            (statuses, library.is_compiling(), es)
        });
        let Some((statuses, compiling, es)) = polled else {
            self.poll.borrow_mut().take();
            return glib::ControlFlow::Break;
        };
        for ((key, _), status) in held.iter().zip(statuses) {
            self.on_chain_status(key, status, es);
        }
        if compiling || self.any_waiting() {
            return glib::ControlFlow::Continue;
        }
        self.poll.borrow_mut().take();
        glib::ControlFlow::Break
    }

    /// Acts on one held chain's status: linked, restarted after a loss, or failed (by one of
    /// its files, or by Tililix's own programs).
    fn on_chain_status(&self, key: &ChainKey, status: ChainStatus, es: bool) {
        let transition = {
            let mut keys = self.keys.borrow_mut();
            let Some(state) = keys.get_mut(key) else {
                return;
            };
            let entries = state.entries.clone();
            let Phase::Loaded(loaded) = &mut state.phase else {
                return;
            };
            match status {
                ChainStatus::Ready if !loaded.linked => {
                    loaded.linked = true;
                    Transition::Changed
                }
                ChainStatus::Compiling if loaded.linked => {
                    loaded.linked = false;
                    Transition::Changed
                }
                ChainStatus::Failed {
                    log,
                    composite: true,
                    ..
                } => Transition::Failed(composite_failure(&log)),
                ChainStatus::Failed { file, log, .. } => {
                    Transition::Failed(compile_failure(loaded, &entries, file, &log, es))
                }
                _ => return,
            }
        };
        match transition {
            Transition::Failed(failure) => self.fail(key, failure),
            Transition::Changed => {
                for pane in self.users_of(key) {
                    pane.on_shader_chain_changed();
                }
                self.notify_watchers(&key.profile);
            }
        }
    }

    /// The live panes drawing with `key`.
    fn users_of(&self, key: &ChainKey) -> Vec<TerminalWidget> {
        self.keys
            .borrow_mut()
            .get_mut(key)
            .map(KeyState::live_users)
            .unwrap_or_default()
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

    /// Test seam: chains requested from now on stay `Compiling` until released by
    /// `ShaderLibrary::hold_compiling(shader, false)` on each of their shaders.
    #[cfg(test)]
    pub(crate) fn hold_new_chains_for_test(&self, hold: bool) {
        self.hold_new_chains.set(hold);
    }

    /// The chain held for `key`'s panes.
    #[cfg(test)]
    pub(crate) fn chain_for_test(&self, key: &ChainKey) -> Option<Chain> {
        self.keys.borrow().get(key)?.held_chain()
    }
}

impl ShaderStatusSource for ShaderRegistry {
    /// Statuses of the profile's current key; empty for an unknown profile.
    fn files(&self, profile: &str) -> Vec<FileStatus> {
        let Some(key) = self.key(profile) else {
            return Vec::new();
        };
        self.keys.borrow().get(&key).map_or_else(Vec::new, |state| {
            file_statuses(&state.skipped, &state.phase)
        })
    }

    /// A fresh generation: the old key is evicted (chain released, notices forgotten) and the
    /// files are read again.
    fn reload(&self, profile: &str) {
        let change = self.generations.borrow_mut().reload(profile);
        if let Some(change) = change {
            self.apply_change(change);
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

    /// A shader that validates.
    fn valid() -> Arc<ShaderSource> {
        Arc::new(
            tililix_render::shader::source::validate(
                b"void mainImage(out vec4 c, in vec2 p) { c = vec4(1.0); }\n".to_vec(),
            )
            .expect("a valid shader"),
        )
    }

    /// A profile entry as written in the config.
    fn entry(raw: &str) -> ShaderPath {
        ShaderPath::parse(raw).expect("a valid entry")
    }

    /// A sample with neither a suspended nor a minimised toplevel.
    fn vis(focused: bool, active: bool, visible: bool) -> PaneVisibility {
        PaneVisibility {
            mapped: visible,
            toplevel_suspended: false,
            toplevel_minimized: false,
            has_focus: focused,
            window_active: active,
        }
    }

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

    /// Unlinked, hidden, backdrop or minimised: no step, whatever the mode.
    #[test]
    fn animation_needs_a_ready_chain_a_visible_pane_and_an_active_window() {
        use ShaderAnimation::Always;
        let on = vis(true, true, true);
        assert_eq!(animation_driver(false, on, Always), AnimationDriver::Still);
        assert_eq!(
            animation_driver(true, vis(true, true, false), Always),
            AnimationDriver::Still
        );
        assert_eq!(
            animation_driver(true, vis(true, false, true), Always),
            AnimationDriver::Still,
            "backdrop"
        );
        let mut minimized = on;
        minimized.toplevel_minimized = true;
        assert_eq!(
            animation_driver(true, minimized, Always),
            AnimationDriver::Still
        );
    }

    /// `focused` and `always` both step a focused pane every frame.
    #[test]
    fn a_focused_pane_animates_on_its_frame_clock_unless_off() {
        let focused = vis(true, true, true);
        assert_eq!(
            animation_driver(true, focused, ShaderAnimation::Focused),
            AnimationDriver::FrameClock
        );
        assert_eq!(
            animation_driver(true, focused, ShaderAnimation::Always),
            AnimationDriver::FrameClock
        );
        assert_eq!(
            animation_driver(true, focused, ShaderAnimation::Off),
            AnimationDriver::Still
        );
    }

    /// `focused` stops when the pane loses the keyboard.
    #[test]
    fn an_unfocused_pane_animates_on_the_slow_tick_only_with_always() {
        let unfocused = vis(false, true, true);
        assert_eq!(
            animation_driver(true, unfocused, ShaderAnimation::Always),
            AnimationDriver::SlowTick
        );
        assert_eq!(
            animation_driver(true, unfocused, ShaderAnimation::Focused),
            AnimationDriver::Still
        );
    }

    /// `~/` joins `HOME`, a relative path the config directory, a name the library; the `?`
    /// flag is kept.
    #[test]
    fn plan_files_resolves_home_and_config_relative_paths() {
        let plan = plan_files(
            &[
                entry("~/s/a.glsl"),
                entry("s/b.glsl"),
                entry("?/abs/c.glsl"),
                entry("?vhs"),
            ],
            Some(Path::new("/h/me")),
            Path::new("/cfg/tililix"),
        )
        .expect("every entry resolves");
        assert_eq!(
            plan.files,
            vec![
                (PathBuf::from("/h/me/s/a.glsl"), false),
                (PathBuf::from("/cfg/tililix/s/b.glsl"), false),
                (PathBuf::from("/abs/c.glsl"), true),
                (PathBuf::from("/cfg/tililix/shaders/vhs.glsl"), true),
            ]
        );
        assert_eq!(plan.entries, vec![0, 1, 2, 3]);
        assert_eq!(plan.skipped, vec![false; 4]);
        assert_eq!(plan.library, vec![None, None, None, Some("vhs".to_owned())]);
    }

    /// A name missing from the library fails like a missing file, told by its name; an
    /// optional one is skipped.
    #[test]
    fn a_missing_library_name_fails_its_entry_by_name() {
        let plan = plan_files(
            &[entry("?gone"), entry("crt")],
            None,
            Path::new("/cfg/tililix"),
        )
        .expect("names need no HOME");
        let path = |name: &str| PathBuf::from(format!("/cfg/tililix/shaders/{name}.glsl"));
        let (phase, skipped) = loaded_phase(
            &plan,
            vec![
                FileOutcome::SkippedOptional { path: path("gone") },
                FileOutcome::Failed {
                    path: path("crt"),
                    error: LoadError::NotFound,
                },
            ],
        );
        assert_eq!(skipped, vec![true, false]);
        assert_eq!(
            phase,
            Phase::Failed(Failure {
                entry: Some(1),
                lines: vec!["crt: not in the shader library".into()],
            })
        );
        let (phase, _) = loaded_phase(
            &plan,
            vec![
                FileOutcome::SkippedOptional { path: path("gone") },
                FileOutcome::Failed {
                    path: path("crt"),
                    error: LoadError::NotRegular("device"),
                },
            ],
        );
        assert_eq!(
            phase,
            Phase::Failed(Failure {
                entry: Some(1),
                lines: vec!["crt: not a regular file (device)".into()],
            }),
            "other errors keep the loader's words, under the name"
        );
    }

    /// Without `HOME`, `~/` cannot resolve.
    #[test]
    fn plan_files_skips_an_unresolvable_optional_entry_and_fails_a_required_one() {
        let cfg = Path::new("/cfg");
        let plan = plan_files(&[entry("?~/a.glsl"), entry("b.glsl")], None, cfg)
            .expect("the optional entry is skipped");
        assert_eq!(plan.skipped, vec![true, false]);
        assert_eq!(plan.entries, vec![1]);
        let failure = plan_files(&[entry("b.glsl"), entry("~/a.glsl")], None, cfg)
            .expect_err("a required `~` entry without $HOME fails");
        assert_eq!(failure.entry, Some(1));
        assert_eq!(failure.lines, vec!["a.glsl: `~` needs $HOME".to_owned()]);
    }

    /// Each source keeps the profile entry it came from.
    #[test]
    fn loaded_phase_keeps_pass_order_and_skips_missing_optional_files() {
        let plan = FilePlan {
            files: vec![
                ("/s/a.glsl".into(), false),
                ("/s/b.glsl".into(), true),
                ("/s/c.glsl".into(), false),
            ],
            entries: vec![0, 1, 2],
            skipped: vec![false; 3],
            ..FilePlan::default()
        };
        let (a, c) = (valid(), valid());
        let (phase, skipped) = loaded_phase(
            &plan,
            vec![
                FileOutcome::Loaded {
                    path: "/s/a.glsl".into(),
                    source: Arc::clone(&a),
                },
                FileOutcome::SkippedOptional {
                    path: "/s/b.glsl".into(),
                },
                FileOutcome::Loaded {
                    path: "/s/c.glsl".into(),
                    source: Arc::clone(&c),
                },
            ],
        );
        assert_eq!(skipped, vec![false, true, false]);
        assert_eq!(
            phase,
            Phase::Loaded(Loaded {
                sources: vec![a, c],
                entries: vec![0, 2],
                chain: None,
                linked: false,
            })
        );
    }

    /// The failure names the file and blames its entry.
    #[test]
    fn loaded_phase_fails_on_the_first_failed_file() {
        let plan = FilePlan {
            files: vec![("/s/a.glsl".into(), false), ("/s/b.glsl".into(), false)],
            entries: vec![0, 1],
            skipped: vec![false; 2],
            ..FilePlan::default()
        };
        let (phase, _) = loaded_phase(
            &plan,
            vec![
                FileOutcome::Loaded {
                    path: "/s/a.glsl".into(),
                    source: valid(),
                },
                FileOutcome::Failed {
                    path: "/s/b.glsl".into(),
                    error: LoadError::NotFound,
                },
            ],
        );
        assert_eq!(
            phase,
            Phase::Failed(Failure {
                entry: Some(1),
                lines: vec!["b.glsl: file not found".into()],
            })
        );
    }

    /// No source left: no shaders, and no error.
    #[test]
    fn loaded_phase_with_only_skipped_files_is_empty() {
        let plan = FilePlan {
            files: vec![("/s/a.glsl".into(), true)],
            entries: vec![0],
            skipped: vec![false],
            ..FilePlan::default()
        };
        let (phase, skipped) = loaded_phase(
            &plan,
            vec![FileOutcome::SkippedOptional {
                path: "/s/a.glsl".into(),
            }],
        );
        assert_eq!(phase, Phase::Empty);
        assert_eq!(skipped, vec![true]);
    }

    /// The source index maps back to the entry past skipped ones; ES adds its note; an empty
    /// log still yields one line.
    #[test]
    fn a_compile_failure_names_the_entry_file_and_its_line() {
        let loaded = Loaded {
            sources: vec![valid(), valid()],
            entries: vec![0, 2],
            chain: None,
            linked: false,
        };
        let entries = [entry("a.glsl"), entry("?gone.glsl"), entry("/x/crt.glsl")];
        let log = vec!["0:12(5): error: `foo' undeclared".to_owned()];
        let desktop = compile_failure(&loaded, &entries, 1, &log, false);
        assert_eq!(desktop.entry, Some(2));
        assert!(
            desktop.lines[0].starts_with("crt.glsl:12:"),
            "{:?}",
            desktop.lines
        );
        let es = compile_failure(&loaded, &entries, 1, &log, true);
        assert!(
            es.lines[0].ends_with(" (this display offers only OpenGL ES)"),
            "{:?}",
            es.lines
        );
        let empty = compile_failure(&loaded, &entries, 0, &[], false);
        assert_eq!(
            empty.lines,
            vec!["a.glsl: compile or link failed".to_owned()]
        );
    }

    /// Adversary: a driver log and a file name carrying a bidi override, C0 bytes and an
    /// escape sequence reach the toast, the editor and the log without them.
    #[test]
    fn failure_text_is_shown_without_controls_or_bidi_overrides() {
        let clean = |line: &str| !line.chars().any(|c| c.is_control() || c == '\u{202E}');
        let loaded = Loaded {
            sources: vec![valid()],
            entries: vec![0],
            chain: None,
            linked: false,
        };
        let entries = [entry("/x/ev\u{202E}il\u{7}.glsl")];
        let log = vec![
            "0:2(1): error: \u{202E}gnp.exe\u{1b}[31m red".to_owned(),
            "\u{7}\u{202E}more".to_owned(),
        ];
        for failure in [
            compile_failure(&loaded, &entries, 0, &log, false),
            compile_failure(&loaded, &entries, 0, &[], true),
            composite_failure(&log),
            Failure::one(None, "GL \u{202E}error\u{0}".to_owned()),
        ] {
            assert!(
                failure.lines.iter().all(|l| clean(l)),
                "{:?}",
                failure.lines
            );
        }
        let mapped = compile_failure(&loaded, &entries, 0, &log, false);
        assert!(
            mapped.lines[0].starts_with("evil.glsl:2:"),
            "{:?}",
            mapped.lines
        );
        assert!(
            mapped.lines[0].contains("gnp.exe[31m red"),
            "{:?}",
            mapped.lines
        );
        assert_eq!(
            file_label(Path::new("/x/ev\u{202E}il\u{7}.glsl")),
            "evil.glsl"
        );
        let (phase, _) = loaded_phase(
            &FilePlan {
                files: vec![(PathBuf::from("/x/b\u{202E}ad\u{1b}.glsl"), false)],
                entries: vec![0],
                skipped: vec![false],
                ..FilePlan::default()
            },
            vec![FileOutcome::Failed {
                path: PathBuf::from("/x/b\u{202E}ad\u{1b}.glsl"),
                error: LoadError::Io("x\u{202E}y".into()),
            }],
        );
        let Phase::Failed(failure) = phase else {
            panic!("{phase:?}");
        };
        assert!(
            failure.lines.iter().all(|l| clean(l)),
            "{:?}",
            failure.lines
        );
    }

    /// The composite is Tililix's own program: no profile entry is blamed, and the headline
    /// says a reload cannot fix it; the driver's log follows.
    #[test]
    fn a_composite_failure_says_reloading_will_not_help() {
        let log = vec!["0:3(1): error: syntax error".to_owned()];
        let failure = composite_failure(&log);
        assert_eq!(failure.entry, None);
        assert_eq!(failure.headline(), COMPOSITE_FAILED);
        assert!(COMPOSITE_FAILED.contains("restart"), "{COMPOSITE_FAILED}");
        assert_eq!(failure.lines[1..], log);
    }

    /// A `ShaderId` cannot be built without GL, so "held and compiling → Pending" is checked by
    /// the display test `shader_compile_never_blocks` instead.
    #[test]
    fn file_statuses_follow_the_phase() {
        let skipped = [false, true, false];
        let loaded = |linked: bool| Loaded {
            sources: vec![valid(), valid()],
            entries: vec![0, 2],
            chain: None,
            linked,
        };
        use FileStatus::{Pending, Ready, Skipped};
        assert_eq!(
            file_statuses(&skipped, &Phase::Loading),
            vec![Pending, Skipped, Pending]
        );
        assert_eq!(
            file_statuses(&skipped, &Phase::Loaded(loaded(false))),
            vec![Ready, Skipped, Ready],
            "read and valid, not compiled: nothing is in progress"
        );
        assert_eq!(
            file_statuses(&skipped, &Phase::Loaded(loaded(true))),
            vec![Ready, Skipped, Ready],
            "linked once, programs since freed"
        );
        assert_eq!(file_statuses(&[false], &Phase::Empty), vec![Skipped]);
        let failed = Phase::Failed(Failure {
            entry: Some(2),
            lines: vec!["c.glsl:3: x".into(), "c.glsl:4: y".into()],
        });
        assert_eq!(
            file_statuses(&skipped, &failed),
            vec![
                Ready,
                Skipped,
                FileStatus::Failed {
                    first: "c.glsl:3: x".into(),
                    more: vec!["c.glsl:4: y".into()]
                },
            ]
        );
        let busy = Phase::Failed(Failure {
            entry: None,
            lines: vec!["loader busy".into()],
        });
        assert_eq!(
            file_statuses(&[false, false], &busy),
            vec![
                FileStatus::Failed {
                    first: "loader busy".into(),
                    more: vec![]
                };
                2
            ]
        );
    }

    /// Statuses follow the load: pending while read, ready and skipped after; an edit on disk is
    /// not read until "Reload Shaders", which re-reads it in a fresh generation.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shader_status_follows"]
    fn shader_status_follows_load_and_reload() {
        use crate::preferences::shaders::ShaderStatusSource;
        use crate::presenter::test_support::{corpus_path, pump_for, pump_until};
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::time::Duration;

        crate::test_display::init_test_display();
        let dir =
            std::env::temp_dir().join(format!("tililix-shader-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let file = dir.join("a.glsl");
        std::fs::copy(corpus_path("uniform_probe.glsl"), &file).expect("shader copied");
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
            "being read"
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
        pump_for(Duration::from_millis(300));
        assert_eq!(
            registry.files("p"),
            ready,
            "nothing re-reads an edited file by itself"
        );

        let before = registry.key("p").expect("a key");
        registry.reload("p");
        assert_ne!(registry.key("p"), Some(before), "a fresh generation");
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
        pump_for(Duration::from_millis(300));
        assert!(heard.borrow().is_empty(), "a dropped watch hears nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
