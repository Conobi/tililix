//! Pure rules of the shader registry: what a failure says, which slot a shader keeps when a
//! pane's list changes, when a pane animates, and which notices a window already showed. No
//! GTK, no GL: the registry in the parent module makes the calls.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tililix_core::profile::SHADER_SUFFIX;
use tililix_core::shader_loads::{ListEntry, LoadTicket};
use tililix_core::ShaderAnimation;
use tililix_render::shader::dialect::map_info_log;
use tililix_render::shader::library::{FailureKind, ShaderFailure, ShaderId};
use tililix_render::shader::source::ShaderSource;
use tililix_render::shader::stack;
use tililix_render::text::display_safe;
use tililix_render::types::SlotId;
use tililix_term::visibility::PaneVisibility;

use crate::preferences::shaders::FileStatus;
use crate::shader_loader::LoadError;

/// Title of every failure notice; its body is the failure's first line.
pub(crate) const NOTICE_TITLE: &str = "Custom shader failed";
/// Appended to a compile error's first line on OpenGL ES.
const ES_NOTE: &str = " (this display offers only OpenGL ES)";
/// Headline of a shader failed by Tililix's own composite program, which stays broken until
/// the GL context is recreated.
const COMPOSITE_FAILED: &str =
    "built-in shader composite failed; reloading won't help until Tililix restarts";
/// A read the loader had no room for.
pub(crate) const LOADER_BUSY: &str = "loader busy";
/// A library name with no file behind it.
const NOT_IN_LIBRARY: &str = "not in the shader library";
/// A shader that needs float render targets on an OpenGL ES without them.
pub(crate) const NEEDS_FLOAT_BUFFERS: &str =
    "{file}: needs float buffers, which this display's OpenGL ES does not offer";
/// A shader the renderer stopped in one pane after GL errors; `{detail}` is the error.
pub(crate) const STOPPED_IN_PANE: &str =
    "{file}: stopped in this pane after graphics errors ({detail})";
/// A shader whose allocations ran out of graphics memory in one pane.
pub(crate) const OUT_OF_MEMORY: &str = "{file}: stopped in this pane: out of graphics memory";
/// A shader whose pane-sized buffer `{name}` is over the card's largest texture.
pub(crate) const TOO_LARGE: &str = "{file}: buffer {name} is too large for this graphics card";
/// A pane whose whole stack the renderer stopped without knowing which shader failed.
pub(crate) const STACK_STOPPED: &str =
    "shaders stopped in this pane after graphics errors ({detail})";

/// `template` with each `{key}` of `values` replaced in one pass: inserted text is never
/// scanned again, so a file name holding `{detail}` stays as written.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    'scan: while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        for (key, value) in values {
            let token = format!("{{{key}}}");
            if let Some(after) = tail.strip_prefix(token.as_str()) {
                out.push_str(value);
                rest = after;
                continue 'scan;
            }
        }
        out.push('{');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

/// Why a shader does not run, told in lines; the first is the notice body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) lines: Vec<String>,
}

impl Failure {
    /// `lines` (at least one) made safe to show: their text comes from files, paths and the GL
    /// driver, and ends up in toasts, editor rows and the log.
    pub(crate) fn new(lines: Vec<String>) -> Self {
        Self {
            lines: lines.iter().map(|line| display_safe(line)).collect(),
        }
    }

    /// A failure told in one line.
    pub(crate) fn one(line: String) -> Self {
        Self::new(vec![line])
    }

    /// The notice body and the editor row's subtitle.
    pub(crate) fn headline(&self) -> &str {
        self.lines.first().map_or("", String::as_str)
    }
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
    match error {
        LoadError::NotFound if in_library => Failure::one(format!("{label}: {NOT_IN_LIBRARY}")),
        error => Failure::one(format!("{label}: {error}")),
    }
}

/// A shader the library could not make runnable: the driver's log mapped to `label` (on
/// OpenGL ES the first line says so), the float-buffer refusal, or the composite failure.
pub(crate) fn compile_failure(label: &str, failure: &ShaderFailure, es: bool) -> Failure {
    match &failure.kind {
        FailureKind::Compile => {
            let mut lines = map_info_log(&failure.log.join("\n"), label);
            if lines.is_empty() {
                lines.push(format!("{label}: compile or link failed"));
            }
            if es {
                if let Some(first) = lines.first_mut() {
                    first.push_str(ES_NOTE);
                }
            }
            Failure::new(lines)
        }
        FailureKind::NeedsFloatBuffers => {
            Failure::one(fill(NEEDS_FLOAT_BUFFERS, &[("file", label)]))
        }
        FailureKind::Composite => {
            let mut lines = vec![COMPOSITE_FAILED.to_owned()];
            lines.extend(failure.log.iter().cloned());
            Failure::new(lines)
        }
    }
}

/// The notice of a shader the renderer stopped in one pane: out of memory, a buffer too large,
/// or the GL errors in `message`.
pub(crate) fn runtime_notice(label: &str, message: &str) -> String {
    if message == stack::OUT_OF_MEMORY_MESSAGE {
        return fill(OUT_OF_MEMORY, &[("file", label)]);
    }
    if let Some(name) = stack::too_large_buffer(message) {
        return fill(TOO_LARGE, &[("file", label), ("name", &name.to_string())]);
    }
    fill(
        STOPPED_IN_PANE,
        &[("file", label), ("detail", &display_safe(message))],
    )
}

/// The notice of a pane whose whole stack the renderer stopped without knowing which shader
/// failed.
pub(crate) fn stack_notice(message: &str) -> String {
    fill(STACK_STOPPED, &[("detail", &display_safe(message))])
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
            runtime_notice("koi.glsl", "GL error 0x0505"),
            "koi.glsl: stopped in this pane after graphics errors (GL error 0x0505)"
        );
        assert_eq!(
            runtime_notice("koi.glsl", stack::OUT_OF_MEMORY_MESSAGE),
            "koi.glsl: stopped in this pane: out of graphics memory"
        );
        assert_eq!(
            runtime_notice("koi.glsl", &stack::too_large_message('A')),
            "koi.glsl: buffer A is too large for this graphics card"
        );
        assert_eq!(
            stack_notice("GL error 0x0502"),
            "shaders stopped in this pane after graphics errors (GL error 0x0502)"
        );
    }

    /// Adversary: file names and driver logs carrying bidi overrides, C0 bytes and escape
    /// sequences reach notices, editor rows and the log without them.
    #[test]
    fn failure_text_is_shown_without_controls_or_bidi_overrides() {
        let clean = |line: &str| !line.chars().any(|c| c.is_control() || c == '\u{202E}');
        let (label, _) = shader_label(
            Path::new("/x/ev\u{202E}il\u{7}.glsl"),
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
        }
        assert!(clean(&runtime_notice(&label, "GL \u{202E}error\u{0}")));
        assert!(clean(&stack_notice("\u{1b}[2J")));
    }

    #[test]
    fn a_failed_status_shows_the_headline_then_the_rest() {
        let failed = Failure::new(vec!["c.glsl:3: x".into(), "c.glsl:4: y".into()]);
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
            Read::Failed(Failure::one("b.glsl: file not found".into())),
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
            runtime_notice("{detail}.glsl", "{file}"),
            "{detail}.glsl: stopped in this pane after graphics errors ({file})"
        );
        assert_eq!(fill("{a}{b}{", &[("a", "{b}"), ("b", "x")]), "{b}x{");
    }
}
