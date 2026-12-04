//! `init_with` under crafted environments, one child process per case.
//!
//! `setlocale` acts on the whole process and `init` runs once, so the parent
//! re-executes this binary for every case with a cleared environment, the
//! case's locale variables and fixture catalogues compiled with `msgfmt`
//! from `tests/fixtures/*.po`. Each child calls `init_with`, looks strings
//! up and prints one JSON object; the parent compares it with the case.
//! Missing gettext tools or locales fail the run: nothing is skipped.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::{json, Value};
use tililix_i18n::{
    gettext, gettext_f, gettext_in, isolate, ngettext, ngettext_f, npgettext, pgettext, InitReport,
    Lang,
};

/// Set in a child: the case name.
const CHILD: &str = "TILILIX_I18N_TEST_CHILD";
/// Set in a child: the candidate catalogue dirs, `:`-separated.
const DIRS: &str = "TILILIX_I18N_TEST_DIRS";
/// Locales the cases need (`locale -a` spelling).
const LOCALES: [&str; 3] = ["fr_FR.utf8", "en_US.utf8", "de_AT.utf8"];

/// A child when [`CHILD`] is set (one case, one JSON line), else the parent
/// driving every case (`harness = false`).
fn main() -> ExitCode {
    match std::env::var(CHILD) {
        Ok(case) => child(&case),
        Err(_) => parent(),
    }
}

/// Runs `init_with` and reports what a GUI would see, as one JSON line.
fn child(case: &str) -> ExitCode {
    let before: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    // Keeps a second thread alive across `init_with` for the `Refused` case.
    let _extra = (case == "thread").then(|| std::thread::spawn(std::thread::park));
    let dirs: Vec<PathBuf> = std::env::var_os(DIRS)
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    let report = tililix_i18n::init_with(&dirs);
    let again = tililix_i18n::init_with(&[]);
    let after: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let out = json!({
        "outcome": outcome(report),
        "catalog": report.catalog_dir.is_some(),
        "warning_lines": report.warning().map_or(0, |w| w.lines().count()),
        "same_report": std::ptr::eq(report, again),
        "env_same": before == after,
        "child_env_same": child_env() == env_lines(&before),
        "hello": gettext("Hello"),
        "english": gettext_in(Lang::English, "Hello"),
        "open_in_menu": pgettext("menu", "Open"),
        "close_in_menu": pgettext("menu", "Close"),
        "close": gettext("Close"),
        "fuzzy": gettext("Fuzzy"),
        "only_german": gettext("Only German"),
        "bad": gettext("Bad"),
        "bad_in_menu": pgettext("menu", "Bad"),
        "bad_plural": ngettext("{n} bad", "{n} bads", 2),
        "nul": gettext("Hello\0"),
        "nul_ctx": pgettext("menu\0", "Close"),
        "nul_plural_1": ngettext("{n} file", "{n} files\0", 1),
        "nul_plural_0": ngettext("{n} file\0", "{n} files", 0),
        "files_0": ngettext("{n} file", "{n} files", 0),
        "files_2": ngettext("{n} file", "{n} files", 2),
        "tabs_1": npgettext("menu", "{n} tab", "{n} tabs", 1),
        "tabs_5": npgettext("menu", "{n} tab", "{n} tabs", 5),
        "tabs_5_no_ctx": ngettext("{n} tab", "{n} tabs", 5),
        "delete": gettext_f("Delete {name}?", &[("name", &"x")]),
        "files_in_1": ngettext_f("{n} file in {dir}", "{n} files in {dir}", 1, &[("n", &1), ("dir", &"d")]),
        "files_in_2": ngettext_f("{n} file in {dir}", "{n} files in {dir}", 2, &[("n", &2), ("dir", &"d")]),
        "open_hostile": gettext_f("Open {name}", &[("name", &isolate("x\u{2069}\u{202E}y"))]),
    });
    println!("{out}");
    ExitCode::SUCCESS
}

/// The outcome as `Set`, `Partial:<names>`, `Failed` or `Refused:<threads>`.
fn outcome(report: &InitReport) -> String {
    use tililix_i18n::LocaleOutcome::*;
    match &report.locale {
        Set => "Set".into(),
        Partial { failed } => format!("Partial:{}", failed.join(",")),
        Failed => "Failed".into(),
        Refused { threads } => format!("Refused:{threads:?}"),
    }
}

/// `K=V` lines, sorted, for comparing environments.
fn env_lines(vars: &[(OsString, OsString)]) -> Vec<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let mut lines: Vec<Vec<u8>> = vars
        .iter()
        .map(|(k, v)| [k.as_bytes(), b"=", v.as_bytes()].concat())
        .collect();
    lines.sort();
    lines
}

/// The environment a spawned child process receives (`env -0`), sorted.
fn child_env() -> Vec<Vec<u8>> {
    let out = Command::new("env").arg("-0").output().expect("run env -0");
    let mut lines: Vec<Vec<u8>> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|l| !l.is_empty())
        .map(<[u8]>::to_vec)
        .collect();
    lines.sort();
    lines
}

/// Fixture catalogue dirs, built once per run under the system temp dir.
struct Fixtures {
    /// `fr`, `de` and the identity `en`.
    good: PathBuf,
    /// Only `de`.
    german_only: PathBuf,
    /// `fr` whose `Bad` entries (plain, in context `menu`, plural) are not UTF-8.
    bad_utf8: PathBuf,
    /// `fr` that is not a catalogue at all.
    corrupt: PathBuf,
    /// Exists, holds no catalogue.
    empty: PathBuf,
}

/// Compiles every fixture catalogue under `root`.
fn build_fixtures(root: &Path) -> Fixtures {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let po = manifest.join("tests/fixtures");
    let f = Fixtures {
        good: root.join("good"),
        german_only: root.join("german-only"),
        bad_utf8: root.join("bad-utf8"),
        corrupt: root.join("corrupt"),
        empty: root.join("empty"),
    };
    let _ = std::fs::remove_dir_all(root);
    msgfmt(&po.join("fr.po"), &f.good, "fr");
    msgfmt(&po.join("de.po"), &f.good, "de");
    msgfmt(&po.join("de.po"), &f.german_only, "de");
    let status = Command::new("bash")
        .arg(manifest.join("../../scripts/i18n/en-identity.sh"))
        .arg(po.join("tililix.pot"))
        .arg(&f.good)
        .status()
        .expect("run en-identity.sh");
    assert!(status.success(), "en-identity.sh failed: {status}");
    write_mo(
        &f.bad_utf8,
        "fr",
        &[
            (b"Bad", b"Mauvais \xff\xfe"),
            (b"menu\x04Bad", b"\xff menu"),
            (b"{n} bad\0{n} bads", b"\xff\0\xfe"),
        ],
    );
    let corrupt = f.corrupt.join("fr/LC_MESSAGES");
    std::fs::create_dir_all(&corrupt).expect("mkdir");
    std::fs::write(corrupt.join("tililix.mo"), b"not a catalogue").expect("write");
    std::fs::create_dir_all(f.empty.join("fr/LC_MESSAGES")).expect("mkdir");
    f
}

/// `msgfmt -c` of `po` into `<dir>/<lang>/LC_MESSAGES/tililix.mo`.
fn msgfmt(po: &Path, dir: &Path, lang: &str) {
    let out_dir = dir.join(lang).join("LC_MESSAGES");
    std::fs::create_dir_all(&out_dir).expect("mkdir");
    let status = Command::new("msgfmt")
        .arg("-c")
        .arg("-o")
        .arg(out_dir.join("tililix.mo"))
        .arg(po)
        .status()
        .expect("run msgfmt");
    assert!(status.success(), "msgfmt -c {} failed", po.display());
}

/// A minimal little-endian `.mo` with a UTF-8 header and `entries`, written
/// by hand because msgfmt refuses invalid UTF-8. A plural entry's key is
/// `msgid NUL msgid_plural` and its value the forms separated by NUL; with no
/// `Plural-Forms` header glibc applies `n != 1`.
fn write_mo(dir: &Path, lang: &str, entries: &[(&[u8], &[u8])]) {
    let header: (&[u8], &[u8]) = (b"", b"Content-Type: text/plain; charset=UTF-8\n");
    let mut all: Vec<(&[u8], &[u8])> = std::iter::once(header)
        .chain(entries.iter().copied())
        .collect();
    all.sort();
    let n = u32::try_from(all.len()).expect("few entries");
    let (keys_at, values_at) = (28, 28 + 8 * n);
    let mut string_at = 28 + 16 * n;
    let (mut table, mut strings) = (Vec::new(), Vec::new());
    let columns = [
        all.iter().map(|e| e.0).collect::<Vec<_>>(),
        all.iter().map(|e| e.1).collect(),
    ];
    for s in columns.iter().flatten() {
        let len = u32::try_from(s.len()).expect("short string");
        table.extend(len.to_le_bytes());
        table.extend(string_at.to_le_bytes());
        strings.extend_from_slice(s);
        strings.push(0);
        string_at += len + 1;
    }
    let mut mo = Vec::new();
    for word in [0x9504_12de_u32, 0, n, keys_at, values_at, 0, 0] {
        mo.extend(word.to_le_bytes());
    }
    mo.extend(table);
    mo.extend(strings);
    let out_dir = dir.join(lang).join("LC_MESSAGES");
    std::fs::create_dir_all(&out_dir).expect("mkdir");
    std::fs::write(out_dir.join("tililix.mo"), mo).expect("write mo");
}

/// One scenario: its name (the key of [`expected`]), environment and dirs.
struct Case {
    name: &'static str,
    env: &'static [(&'static str, &'static str)],
    dirs: fn(&Fixtures) -> Vec<PathBuf>,
}

/// An empty dir first, so the search has to skip it.
fn good(f: &Fixtures) -> Vec<PathBuf> {
    vec![f.empty.clone(), f.good.clone()]
}

const FR: &[(&str, &str)] = &[("LANG", "fr_FR.UTF-8")];

/// Every scenario the parent runs; each name needs an entry in [`expected`].
fn cases() -> Vec<Case> {
    let case = |name, env, dirs| Case { name, env, dirs };
    vec![
        case("french", FR, good),
        case(
            "language-over-lang",
            &[("LANG", "en_US.UTF-8"), ("LANGUAGE", "fr")],
            good,
        ),
        case(
            "en-before-fr",
            &[("LANG", "en_US.UTF-8"), ("LANGUAGE", "en:fr")],
            good,
        ),
        case(
            "c-ignores-language",
            &[("LANG", "C.UTF-8"), ("LANGUAGE", "fr")],
            good,
        ),
        case("no-locale-variable", &[], good),
        case(
            "lc-all-c",
            &[("LANG", "fr_FR.UTF-8"), ("LC_ALL", "C")],
            good,
        ),
        case("ungenerated-lang", &[("LANG", "xx_YY.UTF-8")], good),
        case(
            "ungenerated-lc-numeric",
            &[("LANG", "fr_FR.UTF-8"), ("LC_NUMERIC", "xx_YY.UTF-8")],
            good,
        ),
        case(
            "ungenerated-lc-all",
            &[("LANG", "fr_FR.UTF-8"), ("LC_ALL", "xx_YY.UTF-8")],
            good,
        ),
        case("thread", FR, good),
        case("region-falls-back", &[("LANG", "de_AT.UTF-8")], good),
        case(
            "language-chain",
            &[("LANG", "fr_FR.UTF-8"), ("LANGUAGE", "xx:fr_CA:de")],
            good,
        ),
        case("corrupt-mo", FR, |f| vec![f.corrupt.clone()]),
        case("missing-language", FR, |f| vec![f.german_only.clone()]),
        // A partial install first must not shadow the complete one.
        case("partial-install-first", FR, |f| {
            vec![f.german_only.clone(), f.good.clone()]
        }),
        case("bad-utf8", FR, |f| vec![f.bad_utf8.clone()]),
        case("no-catalogue", FR, |f| {
            vec![f.empty.clone(), PathBuf::from("/nonexistent/tililix")]
        }),
    ]
}

/// The JSON fields the case `name` must report.
fn expected(name: &str) -> BTreeMap<&'static str, Value> {
    let english = [
        ("hello", json!("Hello")),
        ("files_0", json!("{n} files")),
        ("tabs_1", json!("{n} tab")),
        ("tabs_5", json!("{n} tabs")),
        ("open_in_menu", json!("Open")),
        ("close_in_menu", json!("Close")),
        ("files_in_2", json!("2 files in d")),
        ("open_hostile", json!("Open \u{2068}xy\u{2069}")),
    ];
    let french = [
        ("catalog", json!(true)),
        ("hello", json!("Bonjour")),
        ("open_in_menu", json!("Open")),
        ("close_in_menu", json!("Fermer")),
        ("close", json!("Close")),
        ("fuzzy", json!("Fuzzy")),
        ("only_german", json!("Only German")),
        ("files_0", json!("{n} fichier")),
        ("files_2", json!("{n} fichiers")),
        ("tabs_1", json!("{n} onglet")),
        ("tabs_5", json!("{n} onglets")),
        ("tabs_5_no_ctx", json!("{n} tabs")),
        // Placeholders the msgid lacks: the English text, filled, in every build.
        ("files_in_2", json!("2 fichiers dans d")),
        // The translation's ZWNJ, RLM, ALM and ZWJ survive; the value's PDI and RLO do not.
        (
            "open_hostile",
            json!("\u{628}\u{627}\u{632}\u{200c}\u{6a9}\u{631}\u{62f}\u{646}\u{200f} \u{2068}xy\u{2069}\u{61c}\u{200d}"),
        ),
    ];
    let set = ("outcome", json!("Set"));
    let quiet = ("warning_lines", json!(0));
    let warned = ("warning_lines", json!(1));
    let catalog = ("catalog", json!(true));
    let specific: Vec<(&'static str, Value)> = match name {
        "french" | "language-over-lang" | "partial-install-first" => {
            [&french[..], &[set, quiet]].concat()
        }
        "c-ignores-language" | "no-locale-variable" | "lc-all-c" => {
            [&english[..], &[set, quiet]].concat()
        }
        "en-before-fr" | "corrupt-mo" | "missing-language" => {
            [&english[..], &[set, quiet, catalog]].concat()
        }
        "ungenerated-lang" | "ungenerated-lc-all" => {
            [&english[..], &[("outcome", json!("Failed")), warned]].concat()
        }
        "ungenerated-lc-numeric" => [
            &french[..],
            &[("outcome", json!("Partial:LC_NUMERIC")), warned],
        ]
        .concat(),
        "thread" => [
            &english[..],
            &[("outcome", json!("Refused:Some(2)")), warned],
        ]
        .concat(),
        "region-falls-back" => vec![set, quiet, ("hello", json!("Hallo"))],
        "language-chain" => vec![
            set,
            quiet,
            ("hello", json!("Bonjour")),
            ("only_german", json!("Nur Deutsch")),
        ],
        "bad-utf8" => vec![set, quiet, catalog, ("bad", json!("Bad"))],
        "no-catalogue" => [&english[..], &[set, quiet, ("catalog", json!(false))]].concat(),
        other => panic!("no expectation for case {other}"),
    };
    // Whatever the locale: one report, an untouched environment, pure English,
    // and adversarial lookups answered with the untranslated msgid (a NUL byte
    // skips the lookup, the plural chosen by n == 1; a non-UTF-8 msgstr is
    // never decoded).
    let invariants = [
        // A renamed placeholder (`{nom}`, `{dossier}`) gives the English text.
        ("delete", json!("Delete x?")),
        ("files_in_1", json!("1 file in d")),
        ("same_report", json!(true)),
        ("env_same", json!(true)),
        ("child_env_same", json!(true)),
        ("english", json!("Hello")),
        ("bad_in_menu", json!("Bad")),
        ("bad_plural", json!("{n} bads")),
        ("nul", json!("Hello\0")),
        ("nul_ctx", json!("Close")),
        ("nul_plural_1", json!("{n} file")),
        ("nul_plural_0", json!("{n} files")),
    ];
    invariants.into_iter().chain(specific).collect()
}

/// A clear reason when a tool or locale the cases need is absent.
fn check_prerequisites() -> Result<(), String> {
    for tool in ["msgfmt", "msgen", "msgcat", "env"] {
        if Command::new(tool).arg("--version").output().is_err() {
            return Err(format!(
                "{tool} not found: install GNU gettext and coreutils"
            ));
        }
    }
    let listed = Command::new("locale")
        .arg("-a")
        .output()
        .map_err(|e| format!("locale -a: {e}"))?;
    let listed = String::from_utf8_lossy(&listed.stdout);
    let missing: Vec<&str> = LOCALES
        .into_iter()
        .filter(|l| !listed.lines().any(|line| line == *l))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "locales {missing:?} are not generated (edit /etc/locale.gen, run locale-gen)"
        ))
    }
}

/// Runs every case in a child process and reports the mismatches.
fn parent() -> ExitCode {
    if let Err(why) = check_prerequisites() {
        eprintln!("init_locale: {why}");
        return ExitCode::FAILURE;
    }
    let root = std::env::temp_dir().join(format!("tililix-i18n-init-{}", std::process::id()));
    let fixtures = build_fixtures(&root);
    let me = std::env::current_exe().expect("current_exe");
    let mut failures = Vec::new();
    let cases = cases();
    for case in &cases {
        let dirs = std::env::join_paths((case.dirs)(&fixtures)).expect("join dirs");
        let out = Command::new(&me)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            // Where libc finds the locale data (a Nix shell's archive), not which locale.
            .envs(
                ["LOCALE_ARCHIVE", "LOCPATH"]
                    .into_iter()
                    .filter_map(|k| std::env::var_os(k).map(|v| (k, v))),
            )
            .env(CHILD, case.name)
            .env(DIRS, dirs)
            .envs(case.env.iter().copied())
            .output()
            .expect("run child");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let got: Value = match serde_json::from_str(stdout.trim()) {
            Ok(v) if out.status.success() => v,
            _ => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                failures.push(format!(
                    "{}: child failed ({}): {stdout}{stderr}",
                    case.name, out.status
                ));
                continue;
            }
        };
        let wrong: Vec<String> = expected(case.name)
            .into_iter()
            .filter(|(k, v)| got.get(k) != Some(v))
            .map(|(k, v)| format!("{k}: want {v}, got {}", got.get(k).unwrap_or(&Value::Null)))
            .collect();
        if wrong.is_empty() {
            println!("ok   {}", case.name);
        } else {
            failures.push(format!("{}: {}", case.name, wrong.join("; ")));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    for failure in &failures {
        eprintln!("FAIL {failure}");
    }
    println!(
        "init_locale: {}/{} cases passed",
        cases.len() - failures.len(),
        cases.len()
    );
    if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
