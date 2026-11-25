//! The process environment GTK sees versus the one children get: desktop GL is asked of GDK
//! before GTK starts, and every child sees the user's own `GDK_DEBUG`.

use std::ffi::{OsStr, OsString};
use std::sync::{Once, OnceLock};

use gtk4::prelude::*;

use tililix_core::child_env::{with_prefer_gl, Restore, GDK_DEBUG_VAR};

/// `GDK_DEBUG` as this process inherited it, byte-exact; `None` when it was unset.
static ORIGINAL: OnceLock<Option<OsString>> = OnceLock::new();

/// Guards the one `set_var`.
static PREFERRED: Once = Once::new();

/// Runs in `launch()` right after the locale setup, before any thread exists: stores the
/// original `GDK_DEBUG` once (byte-exact) and sets `with_prefer_gl(original)`. Idempotent. The
/// user's `GDK_DISABLE=gl-api`, or a display without desktop GL, still ends on GLES.
pub(crate) fn prefer_desktop_gl() {
    let original = original();
    PREFERRED.call_once(|| std::env::set_var(GDK_DEBUG_VAR, with_prefer_gl(original)));
}

/// The inherited `GDK_DEBUG`. The first caller takes the snapshot; `prefer_desktop_gl` reads it
/// before changing the variable, so it never sees our own value.
fn original() -> Option<&'static OsStr> {
    ORIGINAL
        .get_or_init(|| std::env::var_os(GDK_DEBUG_VAR))
        .as_deref()
}

/// `[Restore { key: GDK_DEBUG_VAR, original }]`, `original` being the inherited value: a child
/// gets exactly what this process inherited, whether or not the preference was set. `None`
/// (it was unset) removes the variable from the child's environment.
pub(crate) fn child_restores() -> [Restore<'static>; 1] {
    [Restore {
        key: GDK_DEBUG_VAR,
        original: original(),
    }]
}

/// Puts the original `GDK_DEBUG` back (or removes it) in `cmd`'s environment.
pub(crate) fn restore_for_child(cmd: &mut std::process::Command) {
    apply_restores(cmd, &child_restores());
}

/// Each restore as a `Command` environment change: set to the original, or removed.
fn apply_restores(cmd: &mut std::process::Command, restores: &[Restore<'_>]) {
    for restore in restores {
        match restore.original {
            Some(value) => cmd.env(restore.key, value),
            None => cmd.env_remove(restore.key),
        };
    }
}

/// Opens `target` (a URL or an absolute path) with `xdg-open`, the user's own `GDK_DEBUG`
/// restored, reaped like [`spawn_reaped`]. Main thread in the app. Returns the child's pid. A
/// target starting with `-` is refused (`InvalidInput`): xdg-open would read it as an option.
pub(crate) fn xdg_open(target: &OsStr) -> std::io::Result<u32> {
    use std::os::unix::ffi::OsStrExt;
    if target.as_bytes().starts_with(b"-") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to pass an option-like argument to xdg-open",
        ));
    }
    let mut open = std::process::Command::new("xdg-open");
    open.arg(target);
    restore_for_child(&mut open);
    spawn_reaped(&mut open)
}

/// Spawns `cmd` and has the thread-default main context reap it when it exits (a GLib
/// child-watch source), so no zombie is left and no thread blocks in `wait`. Main thread in
/// the app. Returns the child's pid.
pub(crate) fn spawn_reaped(cmd: &mut std::process::Command) -> std::io::Result<u32> {
    let child = cmd.spawn()?;
    let pid = child.id();
    let watched = glib::Pid(i32::try_from(pid).expect("Linux pids fit in an i32"));
    // GLib waits for this pid only, and only once it has exited; dropping `Child` neither
    // waits nor kills.
    glib::child_watch_source_new(watched, None, glib::Priority::DEFAULT_IDLE, |_, _| {})
        .attach(Some(&glib::MainContext::ref_thread_default()));
    Ok(pid)
}

/// A `gio::Subprocess` launcher for a program whose standard output is read back: stdout piped,
/// stderr dropped, stdin `/dev/null`, and the user's own `GDK_DEBUG`, as [`child_restores`] says.
pub(crate) fn subprocess_launcher() -> gio::SubprocessLauncher {
    let launcher = gio::SubprocessLauncher::new(
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    );
    for restore in child_restores() {
        match restore.original {
            Some(value) => launcher.setenv(restore.key, value, true),
            None => launcher.unsetenv(restore.key),
        }
    }
    launcher
}

/// A launch context on `display` whose children get the user's own
/// `GDK_DEBUG`, as [`child_restores`] says. Main thread.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn launch_context(display: &gdk4::Display) -> gdk4::AppLaunchContext {
    let context = display.app_launch_context();
    restore_on_context(&context, &child_restores());
    context
}

/// Each restore as a launch-context environment change: set to the original,
/// or removed.
fn restore_on_context(context: &impl IsA<gio::AppLaunchContext>, restores: &[Restore<'_>]) {
    for restore in restores {
        match restore.original {
            Some(value) => context.setenv(restore.key, value),
            None => context.unsetenv(restore.key),
        }
    }
}

/// What a log may say about a GIO error: its I/O kind, never its message,
/// which can name the URI or path.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn error_kind(error: &glib::Error) -> String {
    error
        .kind::<gio::IOErrorEnum>()
        .map_or_else(|| "error".to_owned(), |kind| format!("{kind:?}"))
}

/// The application the desktop registered for a URI scheme; it starts only
/// through [`launch_context`], like every other child.
#[derive(Clone)]
pub(crate) struct SchemeHandler(gio::AppInfo);

impl SchemeHandler {
    /// Starts the handler on `uri`. Main thread.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn launch(&self, uri: &str, display: &gdk4::Display) -> Result<(), glib::Error> {
        self.0.launch_uris(&[uri], Some(&launch_context(display)))
    }

    /// The handler registered for `scheme` (lowercase, no colon), if any.
    pub(crate) fn for_scheme(scheme: &str) -> Option<Self> {
        gio::AppInfo::default_for_uri_scheme(scheme).map(Self)
    }

    /// The default application for files of `content_type`, if any: what
    /// GIO's default handler would start for such a file.
    pub(crate) fn for_content_type(content_type: &str) -> Option<Self> {
        gio::AppInfo::default_for_type(content_type, false).map(Self)
    }

    /// What the desktop calls the handler.
    pub(crate) fn name(&self) -> String {
        self.0.display_name().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    /// Adversary: a target that xdg-open would read as an option is refused before any spawn.
    #[test]
    fn xdg_open_refuses_an_option_like_target() {
        for target in ["-h", "--manual", "-"] {
            let error = xdg_open(OsStr::new(target)).expect_err(target);
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{target}");
        }
    }

    #[test]
    fn restore_for_child_sets_or_removes_each_variable() {
        let mut cmd = std::process::Command::new("true");
        let original = OsStr::from_bytes(b"gl-debug\xff");
        apply_restores(
            &mut cmd,
            &[
                Restore {
                    key: GDK_DEBUG_VAR,
                    original: Some(original),
                },
                Restore {
                    key: "TILILIX_TEST_ABSENT",
                    original: None,
                },
            ],
        );
        let envs: Vec<(&OsStr, Option<&OsStr>)> = cmd.get_envs().collect();
        assert!(
            envs.contains(&(OsStr::new(GDK_DEBUG_VAR), Some(original))),
            "{envs:?}"
        );
        assert!(
            envs.contains(&(OsStr::new("TILILIX_TEST_ABSENT"), None)),
            "{envs:?}"
        );
    }

    /// A launch context's environment gets each restore: the original set
    /// back byte-exact, or the variable removed.
    #[test]
    fn restore_on_context_sets_or_removes_each_variable() {
        let context = gio::AppLaunchContext::new();
        context.setenv(GDK_DEBUG_VAR, "gl-prefer");
        context.setenv("TILILIX_TEST_ABSENT", "x");
        let original = OsStr::from_bytes(b"gl-debug\xff");
        restore_on_context(
            &context,
            &[
                Restore {
                    key: GDK_DEBUG_VAR,
                    original: Some(original),
                },
                Restore {
                    key: "TILILIX_TEST_ABSENT",
                    original: None,
                },
            ],
        );
        let env = context.environment();
        let mut want = OsString::from("GDK_DEBUG=");
        want.push(original);
        let debug: Vec<&OsString> = env
            .iter()
            .filter(|e| e.as_bytes().starts_with(b"GDK_DEBUG="))
            .collect();
        assert_eq!(debug, [&want]);
        assert!(
            !env.iter()
                .any(|e| e.as_bytes().starts_with(b"TILILIX_TEST_ABSENT=")),
            "{env:?}"
        );
    }

    /// Text that starts (or builds) a child process in this crate's code.
    const LAUNCH_NEEDLES: &[&str] = &[
        "Command::new",
        "child_env::child_env(",
        "spawn_pty(",
        "spawn_async",
        "spawn_sync",
        "spawn_command_line",
        "Subprocess",
        "AppInfo",
        "AppLaunchContext",
        "AppInfoExt",
        "launch_uris",
        "launch_default_for_uri",
        "UriLauncher",
        "FileLauncher",
        "show_uri",
        "libc::fork",
        "libc::exec",
        "posix_spawn",
        "process::Command",
        "vfork",
        "libc::system",
        "popen",
        "nix::unistd",
    ];

    /// How a reviewed site shows its child gets the user's `GDK_DEBUG`.
    enum Proof {
        /// This text appears within `NEAR` kept lines of the site.
        Near(&'static str),
        /// The file imports the name from a crate that starts no process.
        NotAProcess(&'static str),
        /// A helper here that takes a `Command` its caller built: the caller is the reviewed site.
        CallerBuilt,
        /// It names or looks up a GIO type and starts nothing.
        NoLaunch,
    }

    /// A reviewed launch site: its file under `src/` and a fragment of the hit's line.
    struct Reviewed {
        file: &'static str,
        line: &'static str,
        proof: Proof,
    }

    /// Kept lines on either side of a site searched for its `Proof::Near` text.
    const NEAR: usize = 8;

    /// Every production child-launch site, reviewed. A new site fails `env_scrub_sites` until
    /// it restores `GDK_DEBUG` and is added here.
    const REVIEWED: &[Reviewed] = &[
        Reviewed {
            file: "terminal_widget/imp/pty_io.rs",
            line: "child_env::child_env(",
            proof: Proof::Near("child_restores()"),
        },
        Reviewed {
            file: "terminal_widget/imp/pty_io.rs",
            line: "spawn_pty(",
            proof: Proof::Near("child_restores()"),
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "Command::new(\"xdg-open\")",
            proof: Proof::Near("restore_for_child("),
        },
        Reviewed {
            file: "completion.rs",
            line: "Command::new(BIN)",
            proof: Proof::NotAProcess("use clap::{Arg, Command};"),
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "(cmd: &mut std::process::Command",
            proof: Proof::CallerBuilt,
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "-> gdk4::AppLaunchContext",
            proof: Proof::Near("child_restores()"),
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "fn restore_on_context(",
            proof: Proof::CallerBuilt,
        },
        Reviewed {
            file: "launcher_env.rs",
            line: ".launch_uris(&[uri],",
            proof: Proof::Near("Some(&launch_context(display))"),
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "-> gio::SubprocessLauncher {",
            proof: Proof::Near("child_restores()"),
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "gio::SubprocessLauncher::new(",
            proof: Proof::Near("child_restores()"),
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "gio::SubprocessFlags::STDOUT_PIPE",
            proof: Proof::Near("child_restores()"),
        },
        Reviewed {
            file: "default_terminal/env.rs",
            line: "fn find_app_info(",
            proof: Proof::NoLaunch,
        },
        Reviewed {
            file: "default_terminal/env.rs",
            line: "gio::AppInfo::all()",
            proof: Proof::NoLaunch,
        },
        Reviewed {
            file: "default_terminal/exec_lookup.rs",
            line: "gio::AppInfo::all()",
            proof: Proof::NoLaunch,
        },
        Reviewed {
            file: "default_terminal/mod.rs",
            line: "AppInfoExt::display_name(",
            proof: Proof::NoLaunch,
        },
        Reviewed {
            file: "default_terminal/offer.rs",
            line: "AppInfoExt::display_name(",
            proof: Proof::NoLaunch,
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "struct SchemeHandler(gio::AppInfo)",
            proof: Proof::NoLaunch,
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "AppInfo::default_for_uri_scheme(",
            proof: Proof::NoLaunch,
        },
        Reviewed {
            file: "launcher_env.rs",
            line: "AppInfo::default_for_type(",
            proof: Proof::NoLaunch,
        },
    ];

    /// One file with its `#[cfg(test)]` items and comment lines dropped (rustfmt layout).
    struct NonTest {
        /// (1-based line number, text) of every kept line.
        lines: Vec<(usize, String)>,
        /// Names declared by `#[cfg(test)] mod name;`: whole test-only files.
        test_modules: Vec<String>,
    }

    /// Leading whitespace width, in bytes.
    fn indent(line: &str) -> usize {
        line.len() - line.trim_start().len()
    }

    /// (index of the gated item's first line, index after the item), or `None` when the item
    /// never closes. rustfmt ends a multi-line item on a line indented like its attribute that
    /// starts with `}`; a gated statement split over a method chain ends on its first `;`.
    fn skip_item(lines: &[&str], attr: usize) -> Option<(usize, usize)> {
        let mut item = attr + 1;
        while lines.get(item).is_some_and(|l| {
            let t = l.trim_start();
            t.starts_with("#[") || t.starts_with("//")
        }) {
            item += 1;
        }
        let first = lines.get(item)?.trim_end();
        if first.ends_with(';') || first.ends_with(',') || first.ends_with('}') {
            return Some((item, item + 1));
        }
        let depth = indent(lines[attr]);
        if !first.ends_with(['{', '(', '[']) {
            return (item + 1..lines.len())
                .find(|&j| indent(lines[j]) > depth && lines[j].trim_end().ends_with(';'))
                .map(|end| (item, end + 1));
        }
        (item + 1..lines.len())
            .find(|&j| indent(lines[j]) == depth && lines[j].trim_start().starts_with('}'))
            .map(|end| (item, end + 1))
    }

    /// `mod name;` (any visibility) → `name`.
    fn declared_module(line: &str) -> Option<String> {
        let words: Vec<&str> = line.trim().strip_suffix(';')?.split_whitespace().collect();
        match words.as_slice() {
            [.., "mod", name] => Some((*name).to_owned()),
            _ => None,
        }
    }

    /// Scans `src` for its non-test lines; errs on a `#[cfg(test)]` item that never closes.
    fn non_test(src: &str) -> Result<NonTest, String> {
        let lines: Vec<&str> = src.lines().collect();
        let mut kept = Vec::new();
        let mut test_modules = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            let trimmed = lines[i].trim_start();
            if trimmed == "#[cfg(test)]" {
                let (item, end) = skip_item(&lines, i)
                    .ok_or_else(|| format!("unclosed #[cfg(test)] item at line {}", i + 1))?;
                test_modules.extend(declared_module(lines[item]));
                i = end;
                continue;
            }
            if !trimmed.starts_with("//") {
                kept.push((i + 1, lines[i].to_owned()));
            }
            i += 1;
        }
        Ok(NonTest {
            lines: kept,
            test_modules,
        })
    }

    /// The directory holding `path`'s child modules.
    fn module_dir(path: &Path) -> PathBuf {
        let parent = path.parent().expect("a source file has a parent");
        match path.file_stem().and_then(OsStr::to_str) {
            Some("main" | "lib" | "mod") | None => parent.to_path_buf(),
            Some(stem) => parent.join(stem),
        }
    }

    /// Appends every `.rs` file under `dir`, recursively, to `out`.
    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read a source directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// Whether `line` starts (or builds) a child process: it holds one of `LAUNCH_NEEDLES`.
    fn is_launch(line: &str) -> bool {
        LAUNCH_NEEDLES.iter().any(|n| line.contains(n))
    }

    /// Whether the site at kept-line index `at` carries its `proof`.
    fn proven(proof: &Proof, lines: &[(usize, String)], at: usize) -> bool {
        match proof {
            Proof::Near(text) => lines[at.saturating_sub(NEAR)..(at + NEAR + 1).min(lines.len())]
                .iter()
                .any(|(_, l)| l.contains(text)),
            Proof::NotAProcess(import) => lines.iter().any(|(_, l)| l.contains(import)),
            Proof::CallerBuilt | Proof::NoLaunch => true,
        }
    }

    // Indented by 4 (the `\` eats the first line's indent): a `}` at column 0 inside this
    // string would end the scan's skip of this very test module early.
    const FIXTURE: &str = "\
    fn kept_a() {}
    use std::process::Command as Cmd;
    #[cfg(test)]
    pub(crate) const GONE_A: u8 = 1;
    #[cfg(test)]
    #[derive(Debug)]
    struct GoneB {
        x: u8,
    }
    enum E {
        A,
        #[cfg(test)]
        GoneC(u8),
    }
    impl E {
        #[cfg(test)]
        pub(crate) fn gone_d(
            &self,
        ) -> u8 {
            1
        }
        fn kept_b() {}
    }
    fn kept_d() {
        #[cfg(test)]
        gone
            .g();
        kept();
    }
    #[cfg(test)]
    mod gone_e;
    // a comment naming Command::new
    #[cfg(test)]
    mod tests {
        fn gone_f() {}
    }
    fn kept_c() {}";

    #[test]
    fn non_test_drops_cfg_test_items_and_comments() {
        let scan = non_test(FIXTURE).expect("every item closes");
        let kept: Vec<&str> = scan.lines.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(
            kept,
            [
                "fn kept_a() {}",
                "    use std::process::Command as Cmd;",
                "    enum E {",
                "        A,",
                "    }",
                "    impl E {",
                "        fn kept_b() {}",
                "    }",
                "    fn kept_d() {",
                "        kept();",
                "    }",
                "    fn kept_c() {}",
            ]
        );
        assert_eq!(scan.test_modules, ["gone_e"]);
        assert_eq!(scan.lines.last().map(|(n, _)| *n), Some(37));
    }

    #[test]
    fn launch_needles_catch_aliases_and_raw_spawners() {
        let scan = non_test(FIXTURE).expect("every item closes");
        let flagged: Vec<&str> = scan
            .lines
            .iter()
            .map(|(_, l)| l.as_str())
            .filter(|l| is_launch(l))
            .collect();
        assert_eq!(flagged, ["    use std::process::Command as Cmd;"]);
        for line in [
            "let pid = unsafe { libc::vfork() };",
            "libc::system(command.as_ptr());",
            "let stream = libc::popen(command, mode);",
            "use nix::unistd::{execv, fork};",
            "gio::AppInfo::launch_default_for_uri_async(uri, None::<&gio::AppLaunchContext>, None::<&gio::Cancellable>, |_| {});",
            "app.launch_uris(&[uri], ctx.as_ref());",
            "use gio::prelude::AppInfoExt;",
        ] {
            assert!(is_launch(line), "{line}");
        }
    }

    #[test]
    fn non_test_reports_an_unclosed_item() {
        let err = non_test("#[cfg(test)]\nmod tests {\n    fn f() {}\n")
            .err()
            .expect("the module never closes");
        assert!(err.contains("line 1"), "{err}");
    }

    /// Every child Tililix starts must see the user's `GDK_DEBUG`, not ours: each launch in
    /// non-test code is a reviewed site that proves it restores the variable.
    #[test]
    fn env_scrub_sites() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();
        let mut scans = Vec::new();
        let mut test_only: Vec<PathBuf> = Vec::new();
        for path in &files {
            let text = std::fs::read_to_string(path).expect("read a source file");
            let scan = non_test(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let dir = module_dir(path);
            test_only.extend(scan.test_modules.iter().map(|m| dir.join(m)));
            scans.push((path.clone(), scan));
        }
        let mut problems = Vec::new();
        let mut used = vec![false; REVIEWED.len()];
        for (path, scan) in &scans {
            if test_only
                .iter()
                .any(|m| path.with_extension("") == *m || path.starts_with(m))
            {
                continue;
            }
            let rel = path
                .strip_prefix(&src)
                .expect("under src/")
                .to_string_lossy()
                .into_owned();
            for (at, (number, text)) in scan.lines.iter().enumerate() {
                if !is_launch(text) {
                    continue;
                }
                match REVIEWED
                    .iter()
                    .position(|r| r.file == rel && text.contains(r.line))
                {
                    Some(k) if proven(&REVIEWED[k].proof, &scan.lines, at) => used[k] = true,
                    Some(_) => problems.push(format!(
                        "{rel}:{number}: reviewed site lost its GDK_DEBUG restore: {}",
                        text.trim()
                    )),
                    None => problems.push(format!(
                        "{rel}:{number}: unreviewed child launch: {}",
                        text.trim()
                    )),
                }
            }
        }
        for (k, site) in REVIEWED.iter().enumerate() {
            if !used[k] {
                problems.push(format!(
                    "{}: reviewed site `{}` not found or not proven",
                    site.file, site.line
                ));
            }
        }
        assert!(
            problems.is_empty(),
            "every child must see the user's GDK_DEBUG:\n{}",
            problems.join("\n")
        );
    }

    /// The `/proc` state letter of `pid` (`Z` = zombie), or `gone` once reaped.
    fn proc_state(pid: u32) -> String {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                let (_, after_name) = stat.rsplit_once(") ")?;
                after_name.split(' ').next().map(str::to_owned)
            })
            .unwrap_or_else(|| "gone".to_owned())
    }

    #[test]
    fn a_subprocess_launcher_child_sees_the_users_gdk_debug() {
        let launcher = subprocess_launcher();
        let child = launcher
            .spawn(&[
                OsStr::new("/bin/sh"),
                OsStr::new("-c"),
                OsStr::new("printf %s \"${GDK_DEBUG-unset}\""),
            ])
            .expect("spawn sh");
        let (out, _) = child
            .communicate_utf8(None, gio::Cancellable::NONE)
            .expect("communicate");
        let expected = original()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unset".to_owned());
        assert_eq!(out.expect("stdout").as_str(), expected);
    }

    #[test]
    fn spawn_reaped_leaves_no_zombie() {
        use std::time::{Duration, Instant};
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let pid =
                    spawn_reaped(&mut std::process::Command::new("true")).expect("spawn `true`");
                // Bounded: only catches a child that is never reaped.
                let deadline = Instant::now() + Duration::from_secs(10);
                while proc_state(pid) != "gone" {
                    assert!(
                        Instant::now() < deadline,
                        "pid {pid} not reaped after 10 s, state {}",
                        proc_state(pid)
                    );
                    context.iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
            .expect("a fresh context becomes thread-default");
    }

    use tililix_core::child_env::PREFER_GL_FLAG;

    /// Set in the child process only; the child test does nothing without it.
    const GL_CHILD_VAR: &str = "TILILIX_TEST_GL_PREFER_CHILD";

    /// Re-runs this test binary on `gl_prefer_gl_child` in `mode`, with no `GDK_DEBUG` and the
    /// given `GDK_DISABLE`; returns its stdout after asserting it exited 0.
    fn run_gl_child(mode: &str, gdk_disable: Option<&str>) -> String {
        let exe = std::env::current_exe().expect("the test binary");
        let mut child = std::process::Command::new(exe);
        child
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                "--test-threads=1",
                "launcher_env::tests::gl_prefer_gl_child",
            ])
            .env(GL_CHILD_VAR, mode)
            .env_remove(GDK_DEBUG_VAR)
            .env_remove("GDK_DISABLE")
            // gtk-test.sh provides no private bus: keep the child off the session's.
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        if let Some(disable) = gdk_disable {
            child.env("GDK_DISABLE", disable);
        }
        let out = child.output().expect("spawn the child");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{mode} child failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        stdout
    }

    /// The app context is desktop GL once `prefer_desktop_gl` ran; without it the private Xvfb
    /// gives GLES (so the flag is what changed it); `GDK_DISABLE=gl-api` still wins.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh gl_prefer_gl_picks_desktop_gl"]
    fn gl_prefer_gl_picks_desktop_gl() {
        crate::test_display::init_test_display_without_gl();
        let preferred = run_gl_child("prefer", None);
        assert!(preferred.contains("api: Gl33Core"), "{preferred}");
        assert!(preferred.contains("shader: Ready"), "{preferred}");
        let control = run_gl_child("control", None);
        assert!(control.contains("api: Gles30"), "{control}");
        assert!(control.contains("shader: Failed"), "{control}");
        let disabled = run_gl_child("prefer", Some("gl-api"));
        assert!(disabled.contains("api: Gles30"), "{disabled}");
        assert!(disabled.contains("shader: Failed"), "{disabled}");
    }

    /// Runs in the child process: sets the preference in `prefer` mode (twice: idempotent),
    /// then initialises GTK and the app context, prints its API, and compiles a corpus shader
    /// that builds only under desktop GL through the app context's shader library, printing
    /// the shader's status.
    #[test]
    #[ignore = "child of gl_prefer_gl_picks_desktop_gl; passes at once when run alone"]
    fn gl_prefer_gl_child() {
        let Some(mode) = std::env::var_os(GL_CHILD_VAR) else {
            return;
        };
        if mode == "prefer" {
            prefer_desktop_gl();
            prefer_desktop_gl();
            assert_eq!(
                std::env::var_os(GDK_DEBUG_VAR).as_deref(),
                Some(OsStr::new(PREFER_GL_FLAG)),
                "the preference is set, once"
            );
            assert_eq!(
                child_restores(),
                [Restore {
                    key: GDK_DEBUG_VAR,
                    original: None,
                }],
                "children still get no GDK_DEBUG"
            );
        }
        crate::test_display::init_test_display_without_gl();
        let display = gdk4::Display::default().expect("the wrapper's display");
        crate::gl_context::init(&display).unwrap_or_else(|e| panic!("{}", e.user_message(false)));
        let app = crate::gl_context::app_gl().expect("init stores the AppGl");
        println!("api: {:?}", app.gl().caps().api);

        use crate::presenter::test_support::{corpus_source, pump_until};
        use tililix_render::shader::library::ShaderStatus;
        app.make_current();
        let shader = app
            .shaders()
            .request(&app.gl(), &corpus_source("c_style_init.glsl"));
        let status = || {
            app.make_current();
            let gl = app.gl();
            let mut library = app.shaders();
            library.poll(&gl);
            library.status(shader)
        };
        pump_until(std::time::Duration::from_secs(10), || {
            status() != ShaderStatus::Compiling
        });
        let shown = match status() {
            ShaderStatus::Compiling => "Compiling",
            ShaderStatus::Ready => "Ready",
            ShaderStatus::Failed(_) => "Failed",
        };
        println!("shader: {shown}");
    }
}
