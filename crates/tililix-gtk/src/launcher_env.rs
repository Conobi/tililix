//! The process environment GTK sees versus the one children get: desktop GL is asked of GDK
//! before GTK starts, and every child sees the user's own `GDK_DEBUG`.

use std::ffi::{OsStr, OsString};
use std::sync::OnceLock;

use tililix_core::child_env::{Restore, GDK_DEBUG_VAR};

/// `GDK_DEBUG` as this process inherited it, byte-exact; `None` when it was unset.
static ORIGINAL: OnceLock<Option<OsString>> = OnceLock::new();

/// The inherited `GDK_DEBUG`. The first caller takes the snapshot; `prefer_desktop_gl` reads it
/// before changing the variable, so it never sees our own value.
fn original() -> Option<&'static OsStr> {
    ORIGINAL
        .get_or_init(|| std::env::var_os(GDK_DEBUG_VAR))
        .as_deref()
}

/// `[Restore { key: GDK_DEBUG_VAR, original }]`, `original` being the inherited value: a child
/// gets exactly what this process inherited, whether or not the preference was set.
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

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
        "UriLauncher",
        "FileLauncher",
        "show_uri",
        "libc::fork",
        "libc::exec",
        "posix_spawn",
    ];

    /// How a reviewed site shows its child gets the user's `GDK_DEBUG`.
    enum Proof {
        /// This text appears within `NEAR` kept lines of the site.
        Near(&'static str),
        /// The file imports the name from a crate that starts no process.
        NotAProcess(&'static str),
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
            file: "terminal_widget/imp/pointer.rs",
            line: "Command::new(\"xdg-open\")",
            proof: Proof::Near("restore_for_child("),
        },
        Reviewed {
            file: "completion.rs",
            line: "Command::new(BIN)",
            proof: Proof::NotAProcess("use clap::{Arg, Command};"),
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

    /// Whether the site at kept-line index `at` carries its `proof`.
    fn proven(proof: &Proof, lines: &[(usize, String)], at: usize) -> bool {
        match proof {
            Proof::Near(text) => lines[at.saturating_sub(NEAR)..(at + NEAR + 1).min(lines.len())]
                .iter()
                .any(|(_, l)| l.contains(text)),
            Proof::NotAProcess(import) => lines.iter().any(|(_, l)| l.contains(import)),
        }
    }

    // Indented by 4 (the `\` eats the first line's indent): a `}` at column 0 inside this
    // string would end the scan's skip of this very test module early.
    const FIXTURE: &str = "\
    fn kept_a() {}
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
        assert_eq!(scan.lines.last().map(|(n, _)| *n), Some(36));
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
                if !LAUNCH_NEEDLES.iter().any(|n| text.contains(n)) {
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
}
