//! Pure rules of the shader registry: what a failure says, which slot a shader keeps when a
//! pane's list changes, when a pane animates, and which notices a window already showed. No
//! GTK, no GL: the registry in the parent module makes the calls.

use std::path::Path;

use tililix_core::profile::SHADER_SUFFIX;
use tililix_render::shader::dialect::map_info_log;
use tililix_render::shader::library::{FailureKind, ShaderFailure};
use tililix_render::shader::stack;
use tililix_render::text::display_safe;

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
        FailureKind::NeedsFloatBuffers => Failure::one(format!(
            "{label}: needs float buffers, which this display's OpenGL ES does not offer"
        )),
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
        return format!("{label}: stopped in this pane: out of graphics memory");
    }
    if let Some(name) = stack::too_large_buffer(message) {
        return format!("{label}: buffer {name} is too large for this graphics card");
    }
    let message = display_safe(message);
    format!("{label}: stopped in this pane after graphics errors ({message})")
}

/// The notice of a pane whose whole stack the renderer stopped without knowing which shader
/// failed.
pub(crate) fn stack_notice(message: &str) -> String {
    format!(
        "shaders stopped in this pane after graphics errors ({})",
        display_safe(message)
    )
}

/// The editor row of a failed entry: the headline as subtitle, the rest in the tooltip.
pub(crate) fn failed_status(failure: &Failure) -> FileStatus {
    FileStatus::Failed {
        first: failure.headline().to_owned(),
        more: failure.lines.iter().skip(1).cloned().collect(),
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
        assert!(compile.headline().starts_with("crt.glsl:12:"), "{compile:?}");
        let es = compile_failure("crt.glsl", &failure(FailureKind::Compile, &log), true);
        assert!(
            es.headline().ends_with(" (this display offers only OpenGL ES)"),
            "{es:?}"
        );
        assert_eq!(
            compile_failure("a.glsl", &failure(FailureKind::Compile, &[]), false).lines,
            ["a.glsl: compile or link failed"]
        );
        assert_eq!(
            compile_failure("koi.glsl", &failure(FailureKind::NeedsFloatBuffers, &[]), true).lines,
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
        let log = ["0:2(1): error: \u{202E}gnp.exe\u{1b}[31m red", "\u{7}\u{202E}more"];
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
}
