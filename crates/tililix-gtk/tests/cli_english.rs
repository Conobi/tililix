//! The CLI stays English: every output is byte-identical under a French
//! session and under `LC_ALL=C`, with the build's French catalogue present.
//! The CLI paths never set the locale, so neither Tililix's text nor clap's
//! can change.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_tililix");

/// One CLI run: extra environment variables, then the arguments.
type Case<'a> = (&'a [(&'a str, &'a str)], &'a [&'a str]);

/// The French catalogue the build compiled; without it the comparison proves nothing.
fn french_catalogue() -> PathBuf {
    Path::new(env!("TILILIX_DEV_LOCALEDIR")).join("fr/LC_MESSAGES/tililix.mo")
}

/// Whether `fr_FR.UTF-8` is generated; under an ungenerated locale glibc stays in `C`.
fn french_locale_generated() -> bool {
    Command::new("locale").arg("-a").output().is_ok_and(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .any(|l| l == "fr_FR.utf8")
    })
}

/// A fresh, empty config dir, removed when dropped (also when an assertion
/// unwinds).
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("tililix-cli-english-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `tililix args` with a cleared environment: `locale`, `extra`, its own
/// config dir and no reachable session bus.
fn run(config: &Path, locale: &[(&str, &str)], extra: &[(&str, &str)], args: &[&str]) -> Output {
    Command::new(BIN)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", config)
        .env("XDG_CONFIG_HOME", config)
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/nonexistent/tililix-test",
        )
        .envs(locale.iter().copied())
        .envs(extra.iter().copied())
        .args(args)
        .output()
        .expect("run tililix")
}

#[test]
fn cli_output_is_the_same_under_french_and_c() {
    assert!(
        french_catalogue().is_file(),
        "no French catalogue at {}: build with the gettext tools installed",
        french_catalogue().display()
    );
    assert!(
        french_locale_generated(),
        "fr_FR.UTF-8 is not generated (locale-gen)"
    );
    let config = Scratch::new("outputs");
    let french = [("LANG", "fr_FR.UTF-8"), ("LANGUAGE", "fr")];
    let c = [("LC_ALL", "C")];
    let cases: &[Case] = &[
        (&[], &["--help"]),
        (&[], &["split", "--help"]),
        (&[], &["no-such-verb"]),
        (&[], &["split", "sideways"]),
        (&[], &["check"]),
        (&[], &["list", "keys"]),
        (&[], &["list", "keys", "--json"]),
        (&[], &["man"]),
        (&[], &["completions", "bash"]),
        (&[("COMPLETE", "fish")], &["--", "tililix", ""]),
        (&[], &["maximize", "--pane", "1"]),
    ];
    for (extra, args) in cases {
        let under_c = run(&config.0, &c, extra, args);
        let under_french = run(&config.0, &french, extra, args);
        assert_eq!(
            under_french.status.code(),
            under_c.status.code(),
            "{args:?}: exit code"
        );
        for (stream, french, c) in [
            ("stdout", &under_french.stdout, &under_c.stdout),
            ("stderr", &under_french.stderr, &under_c.stderr),
        ] {
            assert!(
                french == c,
                "{args:?}: {stream} differs\n--- French ---\n{}\n--- C ---\n{}",
                String::from_utf8_lossy(french),
                String::from_utf8_lossy(c)
            );
        }
    }
}
