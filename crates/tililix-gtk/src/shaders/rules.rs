//! Pure rules of the shader registry and its panes. They cover what a failure says, which
//! slot a shader keeps when a pane's list changes, and when a pane animates and when it
//! settles after cell births. They also cover the cell-age inputs (the paste window, viewport
//! moves) and which notices a window already showed. No widgets, no GL (only the text
//! direction is read, to isolate file names): the registry and the panes make the calls.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tililix_core::profile::{ShaderPathError, SHADER_SUFFIX};
use tililix_core::shader_loads::{ListEntry, LoadTicket};
use tililix_core::ShaderAnimation;
use tililix_render::shader::dialect::map_info_log;
use tililix_render::shader::library::{FailureKind, ShaderFailure, ShaderId};
use tililix_render::shader::source::ShaderSource;
use tililix_render::shader::stack;
use tililix_render::shader::tililix::TililixLayout;
use tililix_render::text::display_safe;
use tililix_render::types::{CauseSet, CellCause, SlotId};
use tililix_term::visibility::PaneVisibility;

use crate::bidi::user_text_in;
use crate::preferences::shaders::FileStatus;
use crate::shader_loader::LoadError;
use tililix_i18n::{gettext_in, gettext_in_f, gettext_noop, Lang};

/// Title of every failure notice; its body is the failure's first line. A msgid:
/// `gettext` it where shown.
// Translators: [toast] Shader failure notification › Title. A custom shader of a pane stopped working. Max 40 chars.
pub(crate) const NOTICE_TITLE: &str = gettext_noop("Custom shader failed");
/// Headline of a shader failed by Tililix's own composite program, which stays broken until
/// the GL context is recreated.
const COMPOSITE_FAILED: &str = gettext_noop(
    // Translators: [error] Shader failure notification and Preferences › Shaders list. Tililix's own shader code failed; only restarting Tililix fixes it.
    "built-in shader composite failed; reloading won't help until Tililix restarts",
);
/// A read the loader had no room for.
// Translators: [error] Shader failure notification and Preferences › Shaders list. Too many shader files were being read at once. {file}: the shader's name, e.g. `crt`.
const LOADER_BUSY: &str = gettext_noop("{file}: loader busy");
/// A library name with no file behind it.
// Translators: [error] Shader failure notification and Preferences › Shaders list. The profile names a shader the library does not have. {file}: the shader's name, e.g. `crt`.
const NOT_IN_LIBRARY: &str = gettext_noop("{file}: not in the shader library");
/// A shader that needs float render targets on an OpenGL ES without them.
pub(crate) const NEEDS_FLOAT_BUFFERS: &str = gettext_noop(
    // Translators: [error] Shader failure notification and Preferences › Shaders list. Keep "OpenGL ES" as written. {file}: the shader's name, e.g. `crt`.
    "{file}: needs float buffers, which this display's OpenGL ES does not offer",
);
/// A shader the renderer stopped in one pane after GL errors; `{detail}` is the error.
pub(crate) const STOPPED_IN_PANE: &str = gettext_noop(
    // Translators: [error] Shader failure notification and Preferences › Shaders list. The renderer stopped this shader in one pane. {file}: the shader's name, e.g. `crt`. {detail}: the graphics driver's error, in English, e.g. `GL error 0x0505`.
    "{file}: stopped in this pane after graphics errors ({detail})",
);
/// A shader whose allocations ran out of graphics memory in one pane.
pub(crate) const OUT_OF_MEMORY: &str = gettext_noop(
    // Translators: [error] Shader failure notification and Preferences › Shaders list. The shader used all the graphics card's memory, so this pane stopped it. {file}: the shader's name, e.g. `crt`.
    "{file}: stopped in this pane: out of graphics memory",
);
/// A shader whose pane-sized buffer `{name}` is over the card's largest texture.
pub(crate) const TOO_LARGE: &str = gettext_noop(
    // Translators: [error] Shader failure notification and Preferences › Shaders list. A pane-sized buffer of the shader exceeds what the graphics card can hold. {file}: the shader's name, e.g. `crt`. {name}: the buffer's one-letter name, never translated, e.g. `A`.
    "{file}: buffer {name} is too large for this graphics card",
);
/// A pane whose whole stack the renderer stopped without knowing which shader failed.
pub(crate) const STACK_STOPPED: &str = gettext_noop(
    // Translators: [error] Shader failure notification. The renderer stopped every shader of one pane. {detail}: the graphics driver's error, in English, e.g. `GL error 0x0502`.
    "shaders stopped in this pane after graphics errors ({detail})",
);

/// Why a shader does not run, told in lines; the first is the notice body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    /// In the session language: toasts and editor rows.
    pub(crate) lines: Vec<String>,
    /// The same lines in English, for the log.
    pub(crate) english: Vec<String>,
}

impl Failure {
    /// The lines `tell` gives (at least one) in the session language and in English. Their
    /// values come from files, paths and the GL driver and end up in toasts, editor rows and
    /// the log: `tell` makes each value safe to show ([`display_safe`], [`file_arg`]) before
    /// it fills a template, and never cleans the translated line itself.
    pub(crate) fn told(tell: impl Fn(Lang) -> Vec<String>) -> Self {
        Self {
            lines: tell(Lang::Ui),
            english: tell(Lang::English),
        }
    }

    /// A failure told in one line.
    pub(crate) fn one(tell: impl Fn(Lang) -> String) -> Self {
        Self::told(|lang| vec![tell(lang)])
    }

    /// The notice body and the editor row's subtitle.
    pub(crate) fn headline(&self) -> &str {
        self.lines.first().map_or("", String::as_str)
    }

    /// The English lines, for the log.
    pub(crate) fn log_text(&self) -> String {
        self.english.join("\n")
    }
}

/// `label` as the `{file}` value of a notice in `lang`: without control or bidi characters,
/// then isolated in a right-to-left UI (never in English, so the log stays byte-identical).
fn file_arg(lang: Lang, label: &str) -> String {
    user_text_in(lang, label)
}

/// The last component of `path`, without control or bidi characters.
pub(crate) fn file_label(path: &Path) -> String {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    display_safe(&name)
}

/// What a file is called in notices, and whether it is a library file: a file directly in
/// `library` by its name (`crt`), any other by its file name (`crt.glsl`).
pub(crate) fn shader_label(path: &Path, library: &Path) -> (String, bool) {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(SHADER_SUFFIX));
    match name {
        Some(name) if path.parent() == Some(library) => (display_safe(name), true),
        _ => (file_label(path), false),
    }
}

/// A read that failed: the loader's words under the label; a missing library file is "not in
/// the shader library".
pub(crate) fn read_failure(label: &str, in_library: bool, error: &LoadError) -> Failure {
    Failure::one(|lang| {
        let file = file_arg(lang, label);
        match error {
            LoadError::NotFound if in_library => {
                gettext_in_f(lang, NOT_IN_LIBRARY, &[("file", &file)])
            }
            error => gettext_in_f(
                lang,
                // Translators: [error] Shader failure notification and Preferences › Shaders list. A shader file could not be used. {file}: the shader's name or file, e.g. `crt.glsl`. {reason}: why it did not load, e.g. `file not found`.
                "{file}: {reason}",
                &[("file", &file), ("reason", &error.message(lang))],
            ),
        }
    })
}

/// A read the loader had no room for.
pub(crate) fn busy_failure(label: &str) -> Failure {
    Failure::one(|lang| gettext_in_f(lang, LOADER_BUSY, &[("file", &file_arg(lang, label))]))
}

/// A configured path that names no shader file: the entry's file name and why it is refused,
/// in `lang`.
pub(crate) fn path_failure(lang: Lang, raw: &str, error: &ShaderPathError) -> String {
    gettext_in_f(
        lang,
        // Translators: [error] Shader failure notification and Preferences › Shaders list. A shader file could not be used. {file}: the shader's name or file, e.g. `crt.glsl`. {reason}: why it did not load, e.g. `file not found`.
        "{file}: {reason}",
        &[
            ("file", &file_arg(lang, &file_label(Path::new(raw)))),
            ("reason", &error.message(lang)),
        ],
    )
}

/// A shader the library could not make runnable: the driver's log mapped to `label` (on
/// OpenGL ES the first line says so), the float-buffer refusal, or the composite failure.
pub(crate) fn compile_failure(label: &str, failure: &ShaderFailure, es: bool) -> Failure {
    Failure::told(|lang| match &failure.kind {
        FailureKind::Compile => {
            let mut lines: Vec<String> = map_info_log(&failure.log.join("\n"), label)
                .iter()
                .map(|line| display_safe(line))
                .collect();
            if lines.is_empty() {
                lines.push(gettext_in_f(
                    lang,
                    // Translators: [error] Shader failure notification and Preferences › Shaders list. The graphics driver gave no message. {file}: the shader's name, e.g. `crt`.
                    "{file}: compile or link failed",
                    &[("file", &file_arg(lang, label))],
                ));
            }
            if es {
                if let Some(first) = lines.first_mut() {
                    *first = gettext_in_f(
                        lang,
                        // Translators: [error] Shader failure notification and Preferences › Shaders list. Added after the graphics driver's first error line; keep "OpenGL ES" as written. {line}: that line, in English, e.g. `crt:12: error: 'texture2D' undeclared`.
                        "{line} (this display offers only OpenGL ES)",
                        &[("line", &first.as_str())],
                    );
                }
            }
            lines
        }
        FailureKind::NeedsFloatBuffers => {
            vec![gettext_in_f(
                lang,
                NEEDS_FLOAT_BUFFERS,
                &[("file", &file_arg(lang, label))],
            )]
        }
        FailureKind::Composite => {
            let mut lines = vec![gettext_in(lang, COMPOSITE_FAILED)];
            lines.extend(failure.log.iter().map(|line| display_safe(line)));
            lines
        }
    })
}

/// The notice, in `lang`, of a shader the renderer stopped in one pane: out of memory, a
/// buffer too large, or the GL errors in `message`.
pub(crate) fn runtime_notice(lang: Lang, label: &str, message: &str) -> String {
    let file = file_arg(lang, label);
    if message == stack::OUT_OF_MEMORY_MESSAGE {
        return gettext_in_f(lang, OUT_OF_MEMORY, &[("file", &file)]);
    }
    if let Some(name) = stack::too_large_buffer(message) {
        return gettext_in_f(lang, TOO_LARGE, &[("file", &file), ("name", &name)]);
    }
    gettext_in_f(
        lang,
        STOPPED_IN_PANE,
        &[("file", &file), ("detail", &display_safe(message))],
    )
}

/// The notice, in `lang`, of a pane whose whole stack the renderer stopped without knowing
/// which shader failed.
pub(crate) fn stack_notice(lang: Lang, message: &str) -> String {
    gettext_in_f(lang, STACK_STOPPED, &[("detail", &display_safe(message))])
}

/// The editor row of a failed entry: the headline as subtitle, the rest in the tooltip.
pub(crate) fn failed_status(failure: &Failure) -> FileStatus {
    FileStatus::Failed {
        first: failure.headline().to_owned(),
        more: failure.lines.iter().skip(1).cloned().collect(),
    }
}

/// A loaded shader: the canonical path the loader read back and the SHA-256 of the code read.
/// Two reads are the same shader only when both match.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Identity {
    pub(crate) path: PathBuf,
    pub(crate) code: [u8; 32],
}

/// What one read gave.
#[derive(Debug, Clone)]
pub(crate) enum Read {
    Reading,
    Loaded {
        identity: Identity,
        source: Arc<ShaderSource>,
    },
    /// An optional file that does not exist.
    Missing,
    Failed(Failure),
}

/// One read: its profile, what its file is called in notices, and its result.
#[derive(Debug, Clone)]
pub(crate) struct TicketState {
    pub(crate) profile: String,
    pub(crate) label: String,
    pub(crate) in_library: bool,
    pub(crate) read: Read,
}

/// A loaded shader of a settled list.
#[derive(Debug, Clone)]
pub(crate) struct Wanted {
    pub(crate) ticket: LoadTicket,
    pub(crate) identity: Identity,
    pub(crate) label: String,
    pub(crate) source: Arc<ShaderSource>,
}

/// One shader of one pane's stack. `slot` names its renderer state (buffers, load time); its
/// library reference `shader` is requested from an idle and given up when the slot goes.
#[derive(Debug, Clone)]
pub(crate) struct PaneSlot {
    pub(crate) slot: SlotId,
    pub(crate) ticket: LoadTicket,
    pub(crate) identity: Identity,
    pub(crate) label: String,
    pub(crate) source: Arc<ShaderSource>,
    pub(crate) shader: Option<ShaderId>,
    /// The notice of the runtime failure that stopped it in this pane; `None` while it runs.
    pub(crate) skipped: Option<String>,
}

/// The loaded shaders of `entries`, in list order, once every read is over; `None` while one
/// is being read or the profile was never used. Missing optional files, failed reads and
/// unresolvable entries are left out.
pub(crate) fn settle_list(
    entries: &[ListEntry],
    tickets: &BTreeMap<LoadTicket, TicketState>,
) -> Option<Vec<Wanted>> {
    let mut wanted = Vec::new();
    for entry in entries {
        if entry.path.is_err() {
            continue;
        }
        let ticket = entry.ticket?;
        let state = tickets.get(&ticket)?;
        match &state.read {
            Read::Reading => return None,
            Read::Loaded { identity, source } => wanted.push(Wanted {
                ticket,
                identity: identity.clone(),
                label: state.label.clone(),
                source: Arc::clone(source),
            }),
            Read::Missing | Read::Failed(_) => {}
        }
    }
    Some(wanted)
}

/// The stack for a settled list: each shader takes the first unused old slot of the same
/// identity (buffers, load time, program and skip kept), unless `fresh` (Reload), else a new
/// slot from `new_slot`. Returns the stack and the old slots left over (to release).
pub(crate) fn commit_stack(
    old: Vec<PaneSlot>,
    wanted: Vec<Wanted>,
    fresh: bool,
    mut new_slot: impl FnMut() -> SlotId,
) -> (Vec<PaneSlot>, Vec<PaneSlot>) {
    let mut left: Vec<Option<PaneSlot>> = old.into_iter().map(Some).collect();
    let stack = wanted
        .into_iter()
        .map(|want| {
            let kept = if fresh {
                None
            } else {
                left.iter_mut()
                    .find(|slot| slot.as_ref().is_some_and(|s| s.identity == want.identity))
                    .and_then(Option::take)
            };
            match kept {
                Some(slot) => PaneSlot {
                    ticket: want.ticket,
                    label: want.label,
                    ..slot
                },
                None => PaneSlot {
                    slot: new_slot(),
                    ticket: want.ticket,
                    identity: want.identity,
                    label: want.label,
                    source: want.source,
                    shader: None,
                    skipped: None,
                },
            }
        })
        .collect();
    (stack, left.into_iter().flatten().collect())
}

/// A context recreation: every runtime skip ends and every program is requested again.
/// Returns the library references to give up.
pub(crate) fn reset_slots(slots: &mut [PaneSlot]) -> Vec<ShaderId> {
    slots
        .iter_mut()
        .filter_map(|slot| {
            slot.skipped = None;
            slot.shader.take()
        })
        .collect()
}

/// How long a wake event animates a still pane.
pub(crate) const BURST: Duration = Duration::from_secs(1);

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

/// Animation needs a running shader on a visible pane and an animation mode other than Off.
/// A focused pane (keyboard focus in an active window) steps every frame; an unfocused one in
/// an active window only with `always`; any other visible pane while `bursting`, on the slow
/// tick.
pub(crate) fn animation_driver(
    running: bool,
    vis: PaneVisibility,
    mode: ShaderAnimation,
    bursting: bool,
) -> AnimationDriver {
    if !running || !vis.visible() || mode == ShaderAnimation::Off {
        return AnimationDriver::Still;
    }
    if vis.focused() {
        return AnimationDriver::FrameClock;
    }
    if (vis.window_active && mode == ShaderAnimation::Always) || bursting {
        return AnimationDriver::SlowTick;
    }
    AnimationDriver::Still
}

/// What a wake event (key, bell, click, title…) does to a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WakeAction {
    Nothing,
    /// One more frame (animation Off).
    OneFrame,
    /// [`BURST`] of animation.
    Burst,
}

/// Nothing for a pane without a running shader, a hidden one, or one already animating; one
/// frame under Off; a burst otherwise.
pub(crate) fn wake_action(running: bool, vis: PaneVisibility, mode: ShaderAnimation) -> WakeAction {
    if !running || !vis.visible() {
        return WakeAction::Nothing;
    }
    if mode == ShaderAnimation::Off {
        return WakeAction::OneFrame;
    }
    match animation_driver(running, vis, mode, false) {
        AnimationDriver::Still => WakeAction::Burst,
        AnimationDriver::FrameClock | AnimationDriver::SlowTick => WakeAction::Nothing,
    }
}

/// How long the paste window stays open after the last paste byte left the writer's queue:
/// the program's echo arrives in that time.
pub(crate) const PASTE_GRACE_MS: i64 = 250;

/// One pane's paste between frames: when its bytes were last written or still queued
/// (monotonic µs), and whether it may still be in flight.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PasteState {
    last_us: i64,
    active: bool,
}

impl PasteState {
    /// Tililix wrote paste bytes at `now_us`.
    pub(crate) fn written(now_us: i64) -> Self {
        Self {
            last_us: now_us,
            active: true,
        }
    }

    /// A paste may still be in flight: only then is the writer's queue worth reading.
    pub(crate) fn active(self) -> bool {
        self.active
    }
}

/// Whether the paste window is open at the frame drawn at `frame_us`, and the state after
/// it. While the paste is active and the writer still queues input bytes (keys typed behind
/// the paste included), its last instant moves to the frame. The window is open while the
/// frame is at most `PASTE_GRACE_MS` past that instant. A closed window ends the paste, and
/// queued bytes alone never reopen it.
pub(crate) fn paste_window(
    state: PasteState,
    frame_us: i64,
    queued_input_bytes: usize,
) -> (bool, PasteState) {
    if !state.active {
        return (false, state);
    }
    let last_us = if queued_input_bytes > 0 {
        state.last_us.max(frame_us)
    } else {
        state.last_us
    };
    let open = frame_us.saturating_sub(last_us) <= PASTE_GRACE_MS * 1_000;
    (
        open,
        PasteState {
            last_us,
            active: open,
        },
    )
}

/// Per cause (`CellCause::ALL` order, indexed by `CellCause::index`): how long a pane keeps
/// drawing after a cell of that cause is born. `None` means no running shader declares the
/// cause.
pub(crate) type SettleSpec = [Option<Duration>; 5];

/// The settle spec of a pane whose running Tililix steps have `layouts`: per cause, the
/// longest `#pragma tililix cell-age` duration that names it. A step without the pragma adds
/// nothing, so a stack without one never settles.
pub(crate) fn settle_spec<'a>(layouts: impl IntoIterator<Item = &'a TililixLayout>) -> SettleSpec {
    let mut spec: SettleSpec = [None; 5];
    for declared in layouts.into_iter().filter_map(|layout| layout.cell_age) {
        let duration = Duration::from_millis(u64::from(declared.settle_ms));
        for (slot, cause) in spec.iter_mut().zip(CellCause::ALL) {
            if declared.causes.contains(cause) {
                *slot = Some(slot.map_or(duration, |longest| longest.max(duration)));
            }
        }
    }
    spec
}

/// The settle deadline (frame-clock µs) after a frame drawn at `frame_us` that stamped
/// `births`. It is `frame_us` plus the longest duration `spec` declares for a stamped cause,
/// when that is later than `current`. It never moves earlier than `current`, and stays
/// unchanged when no stamped cause has a duration.
pub(crate) fn settle_deadline(
    births: CauseSet,
    spec: &SettleSpec,
    frame_us: i64,
    current: Option<i64>,
) -> Option<i64> {
    let longest = spec
        .iter()
        .zip(CellCause::ALL)
        .filter(|(_, cause)| births.contains(*cause))
        .filter_map(|(duration, _)| *duration)
        .max();
    let Some(longest) = longest else {
        return current;
    };
    let until = frame_us.saturating_add(i64::try_from(longest.as_micros()).unwrap_or(i64::MAX));
    Some(current.map_or(until, |current| current.max(until)))
}

/// Whether a pane may keep drawing so that ages settle: it is visible and its animation is
/// not Off. Off panes and hidden panes never get settle frames.
pub(crate) fn settle_allowed(vis: PaneVisibility, mode: ShaderAnimation) -> bool {
    vis.visible() && mode != ShaderAnimation::Off
}

/// The deadline after a presented frame: `settle_deadline` for a pane that `settle_allowed`,
/// `None` (no settle) otherwise.
pub(crate) fn settle_for_frame(
    vis: PaneVisibility,
    mode: ShaderAnimation,
    births: CauseSet,
    spec: &SettleSpec,
    frame_us: i64,
    current: Option<i64>,
) -> Option<i64> {
    if !settle_allowed(vis, mode) {
        return None;
    }
    settle_deadline(births, spec, frame_us, current)
}

/// A settle deadline this little later than the armed timer's keeps that timer: re-arming a
/// glib source on every frame of a flood costs more than the one early fire it saves, which
/// the final frame's short-deadline check settles anyway.
pub(crate) const SETTLE_REARM_SLACK_US: i64 = 1_000;

/// Whether the settle timer, armed for `armed` (None: no timer), must be re-armed for
/// `deadline`: no timer, an earlier deadline, or one at least `SETTLE_REARM_SLACK_US` later.
pub(crate) fn settle_rearm(armed: Option<i64>, deadline: i64) -> bool {
    armed.is_none_or(|armed| deadline < armed || deadline - armed >= SETTLE_REARM_SLACK_US)
}

/// A pane's viewport moves for the cell-age bookkeeping: how many Tililix scrolls actually
/// moved the view, and how far they moved it, reported with the first frame whose snapshot
/// shows them. A move shows in any snapshot copied after it, i.e. of a later generation, so
/// the draw that copied it does not matter (selection autoscroll copies from its own timer).
/// A delta is the new viewport offset − the old one (negative = toward history), so new row r
/// shows what old row r + delta showed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ViewportMoves {
    /// Moves noted, ≥ `shown`.
    moves: u64,
    /// Moves a copied snapshot shows, ≥ `reported`.
    shown: u64,
    reported: u64,
    /// Summed delta of the shown moves not yet reported.
    shown_delta: i64,
    /// Summed delta of the moves no snapshot shows yet.
    pending_delta: i64,
    /// The snapshot generation when the last move was noted.
    noted_at: u64,
}

impl ViewportMoves {
    /// A viewport scroll moved the view by `delta` rows while the pane's snapshot was of
    /// `generation`. A delta of 0 (the scroll could not move) is no move.
    pub(crate) fn note(&mut self, delta: i64, generation: u64) {
        if delta == 0 {
            return;
        }
        self.catch_up(generation);
        self.moves = self.moves.wrapping_add(1);
        self.pending_delta = self.pending_delta.saturating_add(delta);
        self.noted_at = generation;
    }

    /// The (move counter, delta) a frame drawing a snapshot of `generation` hands the
    /// renderer: the moves that snapshot shows and no earlier frame reported. Otherwise the
    /// last counter, with no delta. The delta is `None` when the summed moves do not fit an
    /// `i32`.
    pub(crate) fn for_frame(&mut self, generation: u64) -> (u64, Option<i32>) {
        self.catch_up(generation);
        if self.shown == self.reported {
            return (self.reported, None);
        }
        let delta = i32::try_from(self.shown_delta).ok();
        self.reported = self.shown;
        self.shown_delta = 0;
        (self.reported, delta)
    }

    /// A snapshot of `generation` was copied after the pending moves when it is newer than
    /// the generation they were noted at: it shows them.
    fn catch_up(&mut self, generation: u64) {
        if self.shown != self.moves && generation > self.noted_at {
            self.shown = self.moves;
            self.shown_delta = self.shown_delta.saturating_add(self.pending_delta);
            self.pending_delta = 0;
        }
    }

    /// Moves noted so far.
    #[cfg(test)]
    pub(crate) fn count(&self) -> u64 {
        self.moves
    }
}

/// Background reflow steps that re-laid rows the viewport shows, between frames.
///
/// A frame whose snapshot was copied after such a step shows cells that moved without
/// being written, so the cell-age pass must not call them births. A step noted at snapshot
/// generation `g` shows in the first frame drawing a snapshot newer than `g`, once.
///
/// The mark covers the whole frame, not the moved cells: a real write that lands in the same
/// frame as a step is not animated either. The age pass cannot tell the two apart, and a
/// missed birth animation on one frame is the cheaper error than a screenful of false ones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RelayoutMarks {
    /// The snapshot generation when the earliest step not yet shown was noted.
    noted_at: Option<u64>,
}

impl RelayoutMarks {
    /// A reflow step replaced rows the viewport shows while the pane's snapshot was of `generation`.
    pub(crate) fn note(&mut self, generation: u64) {
        self.noted_at.get_or_insert(generation);
    }

    /// Whether a frame drawing a snapshot of `generation` shows a noted step; reported once.
    pub(crate) fn for_frame(&mut self, generation: u64) -> bool {
        if self.noted_at.is_some_and(|noted| generation > noted) {
            self.noted_at = None;
            return true;
        }
        false
    }
}

/// A notice's identity: the profile and the read at fault (`None`: the list's unresolvable
/// entries).
pub(crate) type NoticeKey = (String, Option<LoadTicket>);

/// The notices one window showed; each shows once per window.
#[derive(Debug, Default)]
pub(crate) struct NoticeBook(HashSet<NoticeKey>);

impl NoticeBook {
    /// Records `key`; false when this window already showed it.
    pub(crate) fn note(&mut self, key: &NoticeKey) -> bool {
        self.0.insert(key.clone())
    }

    /// Dropped reads, and the path errors of lists that changed, may notice again.
    pub(crate) fn forget(&mut self, tickets: &[LoadTicket], profiles: &[String]) {
        self.0.retain(|(profile, ticket)| match ticket {
            Some(ticket) => !tickets.contains(ticket),
            None => !profiles.contains(profile),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A failure of `kind` with the driver `log`.
    fn failure(kind: FailureKind, log: &[&str]) -> ShaderFailure {
        ShaderFailure {
            kind,
            log: log.iter().map(|line| (*line).to_owned()).collect(),
        }
    }

    #[test]
    fn a_library_file_is_named_by_its_library_name() {
        let library = Path::new("/cfg/shaders");
        assert_eq!(
            shader_label(Path::new("/cfg/shaders/crt.glsl"), library),
            ("crt".to_owned(), true)
        );
        assert_eq!(
            shader_label(Path::new("/x/crt.glsl"), library),
            ("crt.glsl".to_owned(), false)
        );
        assert_eq!(
            shader_label(Path::new("/cfg/shaders/sub/crt.glsl"), library),
            ("crt.glsl".to_owned(), false)
        );
    }

    #[test]
    fn a_read_failure_names_the_file() {
        assert_eq!(
            read_failure("crt", true, &LoadError::NotFound).lines,
            ["crt: not in the shader library"]
        );
        assert_eq!(
            read_failure("crt", true, &LoadError::NotRegular("device")).lines,
            ["crt: not a regular file (device)"]
        );
        assert_eq!(
            read_failure("b.glsl", false, &LoadError::NotFound).lines,
            ["b.glsl: file not found"]
        );
    }

    #[test]
    fn each_failure_kind_says_what_stopped_the_shader() {
        let log = ["0:12(5): error: `foo' undeclared"];
        let compile = compile_failure("crt.glsl", &failure(FailureKind::Compile, &log), false);
        assert!(
            compile.headline().starts_with("crt.glsl:12:"),
            "{compile:?}"
        );
        let es = compile_failure("crt.glsl", &failure(FailureKind::Compile, &log), true);
        assert!(
            es.headline()
                .ends_with(" (this display offers only OpenGL ES)"),
            "{es:?}"
        );
        assert_eq!(
            compile_failure("a.glsl", &failure(FailureKind::Compile, &[]), false).lines,
            ["a.glsl: compile or link failed"]
        );
        assert_eq!(
            compile_failure(
                "koi.glsl",
                &failure(FailureKind::NeedsFloatBuffers, &[]),
                true
            )
            .lines,
            ["koi.glsl: needs float buffers, which this display's OpenGL ES does not offer"]
        );
        let composite = compile_failure(
            "crt.glsl",
            &failure(FailureKind::Composite, &["0:3(1): error: syntax error"]),
            false,
        );
        assert_eq!(
            composite.lines,
            [COMPOSITE_FAILED, "0:3(1): error: syntax error"]
        );
    }

    #[test]
    fn a_runtime_failure_says_why_the_pane_stopped_the_shader() {
        assert_eq!(
            runtime_notice(Lang::English, "koi.glsl", "GL error 0x0505"),
            "koi.glsl: stopped in this pane after graphics errors (GL error 0x0505)"
        );
        assert_eq!(
            runtime_notice(Lang::English, "koi.glsl", stack::OUT_OF_MEMORY_MESSAGE),
            "koi.glsl: stopped in this pane: out of graphics memory"
        );
        assert_eq!(
            runtime_notice(Lang::English, "koi.glsl", &stack::too_large_message('A')),
            "koi.glsl: buffer A is too large for this graphics card"
        );
        assert_eq!(
            stack_notice(Lang::English, "GL error 0x0502"),
            "shaders stopped in this pane after graphics errors (GL error 0x0502)"
        );
    }

    /// Adversary: file names and driver logs carrying bidi overrides, C0 bytes and escape
    /// sequences reach notices, editor rows and the log without them.
    #[test]
    fn failure_text_is_shown_without_controls_or_bidi_overrides() {
        let clean = |line: &str| {
            !line
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{202E}' | '\u{2066}'..='\u{2069}'))
        };
        let (label, _) = shader_label(
            Path::new("/x/ev\u{202E}il\u{7}\u{2069}.glsl"),
            Path::new("/cfg/shaders"),
        );
        assert_eq!(label, "evil.glsl");
        let log = [
            "0:2(1): error: \u{202E}gnp.exe\u{1b}[31m red",
            "\u{7}\u{202E}more",
        ];
        for shown in [
            compile_failure(&label, &failure(FailureKind::Compile, &log), false),
            compile_failure(&label, &failure(FailureKind::Composite, &log), false),
            read_failure(&label, false, &LoadError::Io("x\u{202E}y".into())),
        ] {
            assert!(shown.lines.iter().all(|l| clean(l)), "{:?}", shown.lines);
            assert!(
                shown.english.iter().all(|l| clean(l)),
                "{:?}",
                shown.english
            );
        }
        assert!(clean(&runtime_notice(
            Lang::Ui,
            &label,
            "GL \u{202E}error\u{0}"
        )));
        assert!(clean(&stack_notice(Lang::Ui, "\u{1b}[2J")));
    }

    /// A translated reason keeps the joiners and marks its script needs (ZWNJ, RLM, ALM,
    /// ZWJ): only the values inside it are cleaned. Without a catalogue the msgid stands in
    /// for the translation.
    #[test]
    fn a_translated_reason_keeps_its_joiners_and_marks() {
        const KIND: &str =
            "\u{62F}\u{633}\u{62A}\u{200C}\u{6AF}\u{627}\u{647}\u{200F}\u{61C}\u{200D}";
        let failure = read_failure("c\u{202E}rt", false, &LoadError::NotRegular(KIND));
        assert_eq!(failure.lines, [format!("crt: not a regular file ({KIND})")]);
        assert_eq!(
            read_failure(
                "crt",
                false,
                &LoadError::Io("x\u{1b}[31m\u{202E}y\u{9b}".into())
            )
            .lines,
            ["crt: x[31my"],
            "system text is a value: cleaned"
        );
    }

    /// The log is English whatever the session language; widgets get the session's.
    #[test]
    fn a_failure_logs_its_english_lines() {
        let failure = Failure::told(|lang| match lang {
            Lang::Ui => vec!["crt : introuvable".into(), "plus".into()],
            Lang::English => vec!["crt: not found".into(), "more".into()],
        });
        assert_eq!(failure.headline(), "crt : introuvable");
        assert_eq!(failure.log_text(), "crt: not found\nmore");
        let busy = busy_failure("crt");
        assert_eq!(busy.english, ["crt: loader busy"]);
        assert_eq!(
            read_failure("b.glsl", false, &LoadError::NotFound).english,
            ["b.glsl: file not found"]
        );
    }

    /// A right-to-left UI isolates the file name in what it shows; the log never.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh right_to_left_notices_isolate_the_file_name"]
    fn right_to_left_notices_isolate_the_file_name() {
        crate::test_display::init_test_display();
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Rtl);
        let busy = busy_failure("cr\u{2069}t");
        let missing = read_failure("crt", true, &LoadError::NotFound);
        let stopped = runtime_notice(Lang::Ui, "koi.glsl", stack::OUT_OF_MEMORY_MESSAGE);
        let english = runtime_notice(Lang::English, "koi.glsl", stack::OUT_OF_MEMORY_MESSAGE);
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Ltr);
        assert_eq!(busy.lines, ["\u{2068}crt\u{2069}: loader busy"]);
        assert_eq!(busy.english, ["crt: loader busy"]);
        assert_eq!(
            missing.lines,
            ["\u{2068}crt\u{2069}: not in the shader library"]
        );
        assert_eq!(
            stopped,
            "\u{2068}koi.glsl\u{2069}: stopped in this pane: out of graphics memory"
        );
        assert_eq!(
            english,
            "koi.glsl: stopped in this pane: out of graphics memory"
        );
    }

    #[test]
    fn a_failed_status_shows_the_headline_then_the_rest() {
        let failed = Failure::told(|_| vec!["c.glsl:3: x".into(), "c.glsl:4: y".into()]);
        assert_eq!(
            failed_status(&failed),
            FileStatus::Failed {
                first: "c.glsl:3: x".into(),
                more: vec!["c.glsl:4: y".into()],
            }
        );
    }

    use tililix_core::profile::ShaderPathError;
    use tililix_core::ShaderPath;

    const KOI: &str = "void mainImage(out vec4 c, in vec2 p) { c = vec4(1.0); }\n";
    const CRT: &str = "void mainImage(out vec4 c, in vec2 p) { c = vec4(0.5); }\n";

    /// `text` validated.
    fn source(text: &str) -> Arc<ShaderSource> {
        Arc::new(
            tililix_render::shader::source::validate(text.as_bytes().to_vec())
                .expect("a valid shader"),
        )
    }

    /// The shader `text` read at `path`.
    fn identity(path: &str, text: &str) -> Identity {
        Identity {
            path: PathBuf::from(path),
            code: source(text).sha256(),
        }
    }

    /// A read that loaded `text` at `path`.
    fn loaded(path: &str, text: &str) -> Read {
        Read::Loaded {
            identity: identity(path, text),
            source: source(text),
        }
    }

    /// A read of profile "p" in state `read`.
    fn ticket_state(read: Read) -> TicketState {
        TicketState {
            profile: "p".into(),
            label: "x.glsl".into(),
            in_library: false,
            read,
        }
    }

    /// The list entry `raw`, resolved to itself, read under `ticket`.
    fn listed(raw: &str, ticket: Option<u64>) -> ListEntry {
        let entry = ShaderPath::parse(raw).expect("a valid entry");
        ListEntry {
            path: Ok(PathBuf::from(&entry.raw)),
            entry,
            ticket: ticket.map(LoadTicket),
        }
    }

    /// The loaded shader `text` at `path`, read under `ticket`.
    fn wanted(ticket: u64, path: &str, text: &str) -> Wanted {
        Wanted {
            ticket: LoadTicket(ticket),
            identity: identity(path, text),
            label: "x.glsl".into(),
            source: source(text),
        }
    }

    /// Slot `slot` running `text` read at `path`, without a program yet.
    fn running(slot: u64, path: &str, text: &str) -> PaneSlot {
        PaneSlot {
            slot: SlotId(slot),
            ticket: LoadTicket(0),
            identity: identity(path, text),
            label: "x.glsl".into(),
            source: source(text),
            shader: None,
            skipped: None,
        }
    }

    /// New slot ids from 101 on.
    fn counter() -> impl FnMut() -> SlotId {
        let mut next = 100;
        move || {
            next += 1;
            SlotId(next)
        }
    }

    /// The slot ids of `stack`.
    fn ids(stack: &[PaneSlot]) -> Vec<u64> {
        stack.iter().map(|slot| slot.slot.0).collect()
    }

    #[test]
    fn a_new_list_waits_until_no_file_is_being_read() {
        let entries = [listed("/a.glsl", Some(1)), listed("?/b.glsl", Some(2))];
        let mut tickets = BTreeMap::from([
            (LoadTicket(1), ticket_state(loaded("/a.glsl", KOI))),
            (LoadTicket(2), ticket_state(Read::Reading)),
        ]);
        assert!(settle_list(&entries, &tickets).is_none(), "b is being read");
        for over in [
            Read::Missing,
            Read::Failed(Failure::one(|_| "b.glsl: file not found".into())),
        ] {
            tickets.get_mut(&LoadTicket(2)).expect("b").read = over;
            let settled = settle_list(&entries, &tickets).expect("settled");
            assert_eq!(
                settled.iter().map(|w| w.ticket).collect::<Vec<_>>(),
                [LoadTicket(1)],
                "a missing or failed file is left out"
            );
        }
        assert!(
            settle_list(&[listed("/a.glsl", None)], &tickets).is_none(),
            "an unused profile's list never settles"
        );
        let unresolved = ListEntry {
            path: Err(ShaderPathError::NoHome),
            ..listed("/a.glsl", None)
        };
        assert_eq!(
            settle_list(&[unresolved], &tickets).map(|w| w.len()),
            Some(0),
            "an unresolvable entry is left out"
        );
    }

    #[test]
    fn a_shader_keeps_its_slot_when_the_list_changes() {
        let mut koi = running(1, "/koi.glsl", KOI);
        koi.skipped = Some("koi.glsl: stopped".into());
        let old = vec![koi, running(2, "/crt.glsl", CRT)];
        let (stack, left) = commit_stack(
            old,
            vec![
                wanted(7, "/crt.glsl", CRT),
                wanted(8, "/koi.glsl", KOI),
                wanted(9, "/glow.glsl", CRT),
            ],
            false,
            counter(),
        );
        assert_eq!(ids(&stack), [2, 1, 101]);
        assert_eq!(
            stack[1].skipped.as_deref(),
            Some("koi.glsl: stopped"),
            "kept exactly as it was, skipped included"
        );
        assert_eq!(
            stack.iter().map(|s| s.ticket.0).collect::<Vec<_>>(),
            [7, 8, 9],
            "each slot names the read of its new list"
        );
        assert!(left.is_empty());
    }

    #[test]
    fn the_same_shader_is_the_same_file_with_the_same_code() {
        for other in [
            wanted(1, "/koi.glsl", CRT),
            wanted(1, "/elsewhere/koi.glsl", KOI),
        ] {
            let (stack, left) = commit_stack(
                vec![running(1, "/koi.glsl", KOI)],
                vec![other],
                false,
                counter(),
            );
            assert_eq!(ids(&stack), [101]);
            assert_eq!(ids(&left), [1]);
        }
    }

    #[test]
    fn a_reload_gives_every_shader_a_fresh_slot() {
        let (stack, left) = commit_stack(
            vec![running(1, "/koi.glsl", KOI)],
            vec![wanted(2, "/koi.glsl", KOI)],
            true,
            counter(),
        );
        assert_eq!(ids(&stack), [101]);
        assert_eq!(ids(&left), [1]);
    }

    #[test]
    fn a_shader_listed_twice_runs_in_two_slots() {
        let old = vec![running(1, "/koi.glsl", KOI), running(2, "/koi.glsl", KOI)];
        let (stack, _) = commit_stack(old, vec![wanted(5, "/koi.glsl", KOI); 3], false, counter());
        assert_eq!(ids(&stack), [1, 2, 101]);
    }

    #[test]
    fn a_context_recreation_ends_every_runtime_skip() {
        let mut slots = vec![running(1, "/koi.glsl", KOI)];
        slots[0].skipped = Some("koi.glsl: stopped".into());
        assert!(reset_slots(&mut slots).is_empty(), "no program held here");
        assert_eq!(slots[0].skipped, None);
        assert_eq!(slots[0].shader, None);
    }

    use ShaderAnimation::{Always, Focused, Off};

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

    /// Not running, hidden, backdrop or minimised: no step, whatever the mode.
    #[test]
    fn animation_needs_a_running_shader_a_visible_pane_and_an_active_window() {
        let on = vis(true, true, true);
        assert_eq!(
            animation_driver(false, on, Always, false),
            AnimationDriver::Still
        );
        assert_eq!(
            animation_driver(true, vis(true, true, false), Always, false),
            AnimationDriver::Still
        );
        assert_eq!(
            animation_driver(true, vis(true, false, true), Always, false),
            AnimationDriver::Still,
            "backdrop"
        );
        let mut minimized = on;
        minimized.toplevel_minimized = true;
        assert_eq!(
            animation_driver(true, minimized, Always, true),
            AnimationDriver::Still
        );
    }

    #[test]
    fn a_focused_pane_animates_on_its_frame_clock_unless_off() {
        let focused = vis(true, true, true);
        assert_eq!(
            animation_driver(true, focused, Focused, false),
            AnimationDriver::FrameClock
        );
        assert_eq!(
            animation_driver(true, focused, Always, false),
            AnimationDriver::FrameClock
        );
        assert_eq!(
            animation_driver(true, focused, Off, true),
            AnimationDriver::Still
        );
    }

    #[test]
    fn an_unfocused_pane_animates_on_the_slow_tick_only_with_always() {
        let unfocused = vis(false, true, true);
        assert_eq!(
            animation_driver(true, unfocused, Always, false),
            AnimationDriver::SlowTick
        );
        assert_eq!(
            animation_driver(true, unfocused, Focused, false),
            AnimationDriver::Still
        );
    }

    #[test]
    fn a_burst_steps_a_still_visible_pane_on_the_slow_tick() {
        assert_eq!(
            animation_driver(true, vis(false, true, true), Focused, true),
            AnimationDriver::SlowTick
        );
        assert_eq!(
            animation_driver(true, vis(true, false, true), Focused, true),
            AnimationDriver::SlowTick,
            "an inactive window's focused pane"
        );
        assert_eq!(
            animation_driver(true, vis(false, true, false), Always, true),
            AnimationDriver::Still
        );
        assert_eq!(
            animation_driver(false, vis(false, true, true), Always, true),
            AnimationDriver::Still
        );
    }

    /// The wake policy, one row per case.
    #[test]
    fn a_wake_event_draws_a_frame_or_plays_a_burst() {
        let mut minimized = vis(false, true, true);
        minimized.toplevel_minimized = true;
        let table = [
            (false, vis(true, true, true), Focused, WakeAction::Nothing),
            (true, vis(true, true, false), Always, WakeAction::Nothing),
            (true, minimized, Focused, WakeAction::Nothing),
            (true, vis(false, true, true), Off, WakeAction::OneFrame),
            (true, vis(true, true, true), Focused, WakeAction::Nothing),
            (true, vis(false, true, true), Always, WakeAction::Nothing),
            (true, vis(false, true, true), Focused, WakeAction::Burst),
            (true, vis(true, false, true), Always, WakeAction::Burst),
        ];
        for (running, sample, mode, expected) in table {
            assert_eq!(
                wake_action(running, sample, mode),
                expected,
                "{running} {sample:?} {mode:?}"
            );
        }
        assert_eq!(BURST, Duration::from_secs(1));
    }

    #[test]
    fn a_window_shows_each_notice_once_per_read() {
        let mut book = NoticeBook::default();
        let crt = ("p".to_owned(), Some(LoadTicket(1)));
        assert!(book.note(&crt));
        assert!(!book.note(&crt), "once per window");
        assert!(
            book.note(&("q".to_owned(), Some(LoadTicket(1)))),
            "per profile"
        );
        assert!(
            book.note(&("p".to_owned(), Some(LoadTicket(2)))),
            "a reload's new read notices again"
        );
        let path_error = ("p".to_owned(), None);
        assert!(book.note(&path_error));
        book.forget(&[LoadTicket(1)], &["p".to_owned()]);
        assert!(book.note(&crt), "a dropped read is forgotten");
        assert!(
            book.note(&path_error),
            "a changed list may tell its path errors again"
        );
        assert!(!book.note(&("p".to_owned(), Some(LoadTicket(2)))));
    }

    /// A file name or GL message holding a placeholder is shown as written.
    #[test]
    fn notice_placeholders_are_filled_once() {
        assert_eq!(
            runtime_notice(Lang::English, "{detail}.glsl", "{file}"),
            "{detail}.glsl: stopped in this pane after graphics errors ({file})"
        );
        assert_eq!(
            runtime_notice(Lang::English, "{file}", stack::OUT_OF_MEMORY_MESSAGE),
            "{file}: stopped in this pane: out of graphics memory"
        );
    }

    use proptest::prelude::*;

    #[test]
    fn the_paste_window_is_open_for_exactly_250_ms_after_the_last_byte() {
        assert!(PasteState::written(0).active());
        assert!(!PasteState::default().active());
        let (open, state) = paste_window(PasteState::written(1_000_000), 1_250_000, 0);
        assert!(open, "250 ms after the write");
        let (open, state) = paste_window(state, 1_250_001, 0);
        assert!(!open, "past the grace");
        let (open, _) = paste_window(state, 1_250_002, 4096);
        assert!(!open, "queued bytes never reopen an ended paste");
        let (open, state) = paste_window(PasteState::written(0), 100_000, 10);
        assert!(open);
        let (open, _) = paste_window(state, 350_000, 0);
        assert!(
            open,
            "250 ms after the last frame that still had bytes queued"
        );
        assert_eq!(
            paste_window(PasteState::default(), 0, 4096),
            (false, PasteState::default()),
            "no paste, no window"
        );
    }

    /// One step of a paste trace, `gap_ms` after the previous one: Tililix writes paste
    /// bytes, or a frame is drawn while the writer queues `queued` input bytes.
    #[derive(Debug, Clone)]
    enum PasteStep {
        Write { gap_ms: u16 },
        Frame { gap_ms: u16, queued: usize },
    }

    fn paste_step() -> impl Strategy<Value = PasteStep> {
        prop_oneof![
            (0u16..600).prop_map(|gap_ms| PasteStep::Write { gap_ms }),
            (0u16..600, prop_oneof![Just(0usize), 1usize..100_000])
                .prop_map(|(gap_ms, queued)| PasteStep::Frame { gap_ms, queued }),
        ]
    }

    proptest! {
        /// Never open without a write; open exactly while the frame is within 250 ms of the
        /// write or of the last frame that still had bytes queued; once closed, closed until
        /// the next write.
        #[test]
        fn the_paste_window_follows_the_queue_and_a_250_ms_grace(
            steps in prop::collection::vec(paste_step(), 1..40),
        ) {
            let mut state = PasteState::default();
            let mut now = 1_000_000_000_i64;
            let mut anchor: Option<i64> = None;
            let mut ended = true;
            for step in steps {
                match step {
                    PasteStep::Write { gap_ms } => {
                        now += i64::from(gap_ms) * 1_000;
                        state = PasteState::written(now);
                        anchor = Some(now);
                        ended = false;
                    }
                    PasteStep::Frame { gap_ms, queued } => {
                        now += i64::from(gap_ms) * 1_000;
                        let (open, next) = paste_window(state, now, queued);
                        state = next;
                        if ended {
                            prop_assert!(!open, "no paste in flight at {}", now);
                            continue;
                        }
                        let from = if queued > 0 { now } else { anchor.expect("a paste") };
                        prop_assert_eq!(open, now - from <= 250_000, "now {} from {}", now, from);
                        anchor = Some(from);
                        ended = !open;
                    }
                }
            }
        }
    }

    /// The layout of a Tililix shader declaring `pragma` (empty: none) after the marker.
    fn age_layout(pragma: &str) -> TililixLayout {
        let text =
            format!("#pragma tililix\n{pragma}\nvec4 front(vec2 p, vec4 c) {{ return c; }}\n");
        *source(&text).tililix().expect("a Tililix shader")
    }

    /// The set of `list`.
    fn causes(list: &[CellCause]) -> CauseSet {
        let mut set = CauseSet::default();
        for cause in list {
            set.insert(*cause);
        }
        set
    }

    fn ms(n: u64) -> Option<Duration> {
        Some(Duration::from_millis(n))
    }

    #[test]
    fn settle_spec_takes_the_longest_duration_per_cause() {
        let layouts = [
            age_layout("#pragma tililix cell-age 1.5"),
            age_layout("#pragma tililix cell-age 0.8 typed pasted"),
            age_layout("#pragma tililix cell-age 2 typed"),
            age_layout(""),
        ];
        assert_eq!(
            settle_spec(&layouts),
            [ms(1500), ms(2000), ms(1500), ms(1500), ms(1500)]
        );
        assert_eq!(
            settle_spec(&layouts[1..2]),
            [None, ms(800), None, None, ms(800)]
        );
        assert_eq!(
            settle_spec(&layouts[3..]),
            [None; 5],
            "no pragma, no settle"
        );
    }

    /// Any subset of the five causes.
    fn cause_set() -> impl Strategy<Value = CauseSet> {
        proptest::bits::u8::masked(0b1_1111).prop_map(|mask| {
            let mut set = CauseSet::default();
            for (i, cause) in CellCause::ALL.into_iter().enumerate() {
                if mask & (1 << i) != 0 {
                    set.insert(cause);
                }
            }
            set
        })
    }

    /// Any spec the pragma bounds allow.
    fn settle_spec_strategy() -> impl Strategy<Value = SettleSpec> {
        proptest::array::uniform5(
            proptest::option::of(1u64..=10_000).prop_map(|ms| ms.map(Duration::from_millis)),
        )
    }

    #[test]
    fn births_of_undeclared_causes_do_not_settle() {
        let spec = settle_spec(&[age_layout("#pragma tililix cell-age 0.8 typed")]);
        let output = causes(&[CellCause::Written, CellCause::Scrolled]);
        assert_eq!(settle_deadline(output, &spec, 5_000_000, None), None);
        assert_eq!(
            settle_deadline(output, &spec, 5_000_000, Some(4_000_000)),
            Some(4_000_000),
            "an undeclared birth leaves the deadline as it is"
        );
        assert_eq!(
            settle_deadline(
                causes(&[CellCause::Written, CellCause::Typed]),
                &spec,
                5_000_000,
                None
            ),
            Some(5_800_000)
        );
    }

    #[test]
    fn no_pragma_never_settles() {
        let every = causes(&CellCause::ALL);
        for spec in [
            settle_spec(&[age_layout("")]),
            settle_spec(std::iter::empty()),
        ] {
            assert_eq!(settle_deadline(every, &spec, 5_000_000, None), None);
        }
    }

    proptest! {
        /// The deadline is the frame plus the longest duration of a stamped declared cause,
        /// or the current one if that is later; never earlier than the current one.
        #[test]
        fn the_settle_deadline_extends_and_never_shortens(
            births in cause_set(),
            spec in settle_spec_strategy(),
            frame_us in 0i64..1_000_000_000_000,
            current in proptest::option::of(0i64..1_000_000_000_000),
        ) {
            let next = settle_deadline(births, &spec, frame_us, current);
            if let Some(current) = current {
                prop_assert!(next.is_some_and(|next| next >= current), "{:?} before {}", next, current);
            }
            let longest = CellCause::ALL
                .iter()
                .zip(spec)
                .filter(|(cause, _)| births.contains(**cause))
                .filter_map(|(_, duration)| duration)
                .max();
            match longest {
                None => prop_assert_eq!(next, current, "nothing declared was born"),
                Some(longest) => {
                    let until = frame_us + i64::try_from(longest.as_micros()).expect("10 s fits");
                    prop_assert_eq!(next, Some(current.map_or(until, |current| current.max(until))));
                }
            }
        }
    }

    #[test]
    fn settling_drives_an_unfocused_pane_on_the_slow_tick() {
        let spec = settle_spec(&[age_layout("#pragma tililix cell-age 1.5")]);
        let output = causes(&[CellCause::Written]);
        let unfocused = vis(false, true, true);
        let settling = settle_for_frame(unfocused, Focused, output, &spec, 5_000_000, None);
        assert_eq!(settling, Some(6_500_000));
        assert_eq!(
            animation_driver(true, unfocused, Focused, settling.is_some()),
            AnimationDriver::SlowTick
        );
        assert_eq!(
            animation_driver(true, vis(true, true, true), Focused, settling.is_some()),
            AnimationDriver::FrameClock,
            "a focused pane keeps its frame clock"
        );
        assert_eq!(
            animation_driver(true, unfocused, Focused, false),
            AnimationDriver::Still,
            "settled: still again"
        );
    }

    proptest! {
        /// Off never settles; a hidden pane never settles nor steps, whatever the mode; a
        /// visible pane not under Off settles as `settle_deadline` says.
        #[test]
        fn animation_off_and_hidden_never_settle(
            births in cause_set(),
            spec in settle_spec_strategy(),
            mapped: bool,
            suspended: bool,
            minimized: bool,
            has_focus: bool,
            active: bool,
            current in proptest::option::of(0i64..1_000_000_000),
        ) {
            let sample = PaneVisibility {
                mapped,
                toplevel_suspended: suspended,
                toplevel_minimized: minimized,
                has_focus,
                window_active: active,
            };
            prop_assert_eq!(settle_for_frame(sample, Off, births, &spec, 5_000_000, current), None);
            prop_assert!(!settle_allowed(sample, Off));
            for mode in [Focused, Always] {
                let deadline = settle_for_frame(sample, mode, births, &spec, 5_000_000, current);
                if sample.visible() {
                    prop_assert_eq!(deadline, settle_deadline(births, &spec, 5_000_000, current));
                } else {
                    prop_assert_eq!(deadline, None, "hidden");
                    prop_assert_eq!(
                        animation_driver(true, sample, mode, true),
                        AnimationDriver::Still,
                        "a hidden pane never steps"
                    );
                }
            }
        }
    }

    #[test]
    fn the_settle_timer_is_re_armed_only_for_a_deadline_it_misses_by_a_millisecond() {
        assert!(settle_rearm(None, 5_000), "no timer yet");
        assert!(!settle_rearm(Some(5_000), 5_000), "the same deadline");
        assert!(
            !settle_rearm(Some(5_000), 5_000 + SETTLE_REARM_SLACK_US - 1),
            "under a millisecond later"
        );
        assert!(settle_rearm(Some(5_000), 5_000 + SETTLE_REARM_SLACK_US));
        assert!(settle_rearm(Some(5_000), 4_999), "earlier");
    }

    #[test]
    fn a_viewport_move_reaches_the_next_copied_frame_once() {
        let mut moves = ViewportMoves::default();
        assert_eq!(moves.for_frame(1), (0, None), "never moved");
        moves.note(0, 1);
        assert_eq!(
            moves.for_frame(2),
            (0, None),
            "a scroll that did not move is no move"
        );
        moves.note(-3, 2);
        moves.note(-3, 2);
        assert_eq!(moves.count(), 2);
        assert_eq!(
            moves.for_frame(2),
            (0, None),
            "a frame that did not copy shows the old view"
        );
        assert_eq!(moves.for_frame(3), (2, Some(-6)), "both moves, summed");
        assert_eq!(moves.for_frame(4), (2, None), "reported once");
        moves.note(i64::from(i32::MAX) + 1, 4);
        assert_eq!(moves.for_frame(5), (3, None), "a delta past i32 is unknown");
    }

    #[test]
    fn a_viewport_move_shows_with_the_snapshot_copied_after_it() {
        let mut moves = ViewportMoves::default();
        // Selection autoscroll: the move at generation 5, its own copy makes 6, then the
        // draw's try-lock skips and draws that copy.
        moves.note(-2, 5);
        assert_eq!(moves.for_frame(6), (1, Some(-2)), "the kept copy shows it");
        // A move after a copy no draw used yet waits for the next copy.
        moves.note(-1, 6);
        moves.note(-1, 6);
        assert_eq!(moves.for_frame(6), (1, None), "not copied yet");
        // Copied (7), then one more move before the next frame: only the copied ones show.
        moves.note(-4, 7);
        assert_eq!(moves.for_frame(7), (3, Some(-2)), "the copied moves only");
        assert_eq!(moves.for_frame(8), (4, Some(-4)), "then the last one");
    }

    #[test]
    fn a_relayout_reaches_the_next_copied_frame_once() {
        let mut marks = RelayoutMarks::default();
        assert!(!marks.for_frame(1), "never noted");
        marks.note(2);
        marks.note(2);
        assert!(
            !marks.for_frame(2),
            "a frame that did not copy shows the old rows"
        );
        assert!(marks.for_frame(3));
        assert!(!marks.for_frame(4), "reported once");
    }

    #[test]
    fn a_relayout_noted_after_a_copy_waits_for_the_next_one() {
        let mut marks = RelayoutMarks::default();
        marks.note(7);
        assert!(!marks.for_frame(7));
        marks.note(7);
        assert!(marks.for_frame(8));
        marks.note(8);
        assert!(!marks.for_frame(8));
    }
}
