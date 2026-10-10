//! App-wide custom shaders on the main thread: each profile's shader generation, what its
//! files loaded to, the compile state of its chain, the panes drawing with it and the failure
//! notices. Files are read on the loader thread; programs compile in the app context's
//! `ShaderLibrary` from idles and a poll timer, never inside a frame.

#![cfg_attr(not(test), expect(dead_code, reason = "wired by the next commit"))]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tililix_core::profile::resolve_shader_path;
use tililix_core::{Config, ShaderAnimation, ShaderPath};
use tililix_render::shader::dialect::map_info_log;
use tililix_render::shader::library::ChainId;
use tililix_render::shader::source::ShaderSource;
use tililix_term::visibility::PaneVisibility;

use crate::preferences::shaders::FileStatus;
use crate::shader_loader::FileOutcome;

/// Title of every failure notice; its body is the first error line.
pub(crate) const NOTICE_TITLE: &str = "Custom shader failed";
/// Appended to a compile error when the context is OpenGL ES.
const ES_NOTE: &str = " (this display offers only OpenGL ES)";
/// The error of a chain whose files the loader had no room to read.
const LOADER_BUSY: &str = "loader busy";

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
    /// A failure told in one line.
    fn one(entry: Option<usize>, line: String) -> Self {
        Self {
            entry,
            lines: vec![line],
        }
    }

    /// The notice body and the editor row's subtitle.
    pub(crate) fn headline(&self) -> &str {
        self.lines.first().map_or("", String::as_str)
    }
}

/// The name a file is shown by: its last component.
fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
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
    /// The library chain, one reference held while a pane draws with the key.
    chain: Option<ChainId>,
    /// Linked on the current context at the last poll; stays true once the programs are freed.
    linked: bool,
}

/// The phase a finished load leads to, and the entries now skipped. `outcomes` follow
/// `plan.files` and stop after the first failure; no source left means no shaders.
fn loaded_phase(plan: &FilePlan, outcomes: Vec<FileOutcome>) -> (Phase, Vec<bool>) {
    let mut skipped = plan.skipped.clone();
    let mut sources = Vec::new();
    let mut entries = Vec::new();
    for (outcome, &entry) in outcomes.into_iter().zip(&plan.entries) {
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
                let line = format!("{}: {error}", file_label(&path));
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
    Failure { entry, lines }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader_loader::LoadError;

    fn valid() -> Arc<ShaderSource> {
        Arc::new(
            tililix_render::shader::source::validate(
                b"void mainImage(out vec4 c, in vec2 p) { c = vec4(1.0); }\n".to_vec(),
            )
            .expect("a valid shader"),
        )
    }

    fn entry(raw: &str) -> ShaderPath {
        ShaderPath::parse(raw).expect("a valid entry")
    }

    fn vis(focused: bool, active: bool, visible: bool) -> PaneVisibility {
        PaneVisibility {
            mapped: visible,
            toplevel_suspended: false,
            toplevel_minimized: false,
            has_focus: focused,
            window_active: active,
        }
    }

    #[test]
    fn resolved_profile_name_prefers_an_existing_requested_profile() {
        let mut config = Config::default();
        config.default_profile = "main".into();
        config
            .profiles
            .insert("main".into(), tililix_core::Profile::default());
        config
            .profiles
            .insert("fx".into(), tililix_core::Profile::default());
        assert_eq!(resolved_profile_name(Some("fx"), &config), "fx");
        assert_eq!(resolved_profile_name(None, &config), "main");
    }

    #[test]
    fn resolved_profile_name_falls_back_to_the_default_name() {
        let mut config = Config::default();
        config.default_profile = "main".into();
        assert_eq!(
            resolved_profile_name(Some("gone"), &config),
            "main",
            "a missing profile resolves to the default's name, as resolve_profile does"
        );
    }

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

    #[test]
    fn plan_files_resolves_home_and_config_relative_paths() {
        let plan = plan_files(
            &[entry("~/s/a.glsl"), entry("b.glsl"), entry("?/abs/c.glsl")],
            Some(Path::new("/h/me")),
            Path::new("/cfg/tililix"),
        )
        .expect("every entry resolves");
        assert_eq!(
            plan.files,
            vec![
                (PathBuf::from("/h/me/s/a.glsl"), false),
                (PathBuf::from("/cfg/tililix/b.glsl"), false),
                (PathBuf::from("/abs/c.glsl"), true),
            ]
        );
        assert_eq!(plan.entries, vec![0, 1, 2]);
        assert_eq!(plan.skipped, vec![false; 3]);
    }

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

    #[test]
    fn loaded_phase_fails_on_the_first_failed_file() {
        let plan = FilePlan {
            files: vec![("/s/a.glsl".into(), false), ("/s/b.glsl".into(), false)],
            entries: vec![0, 1],
            skipped: vec![false; 2],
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

    #[test]
    fn loaded_phase_with_only_skipped_files_is_empty() {
        let plan = FilePlan {
            files: vec![("/s/a.glsl".into(), true)],
            entries: vec![0],
            skipped: vec![false],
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

    /// `ChainId` cannot be built without GL, so "held and compiling → Pending" is checked by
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
}
