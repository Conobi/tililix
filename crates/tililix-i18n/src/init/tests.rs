use std::path::{Path, PathBuf};

use super::*;

/// A scratch directory, removed with everything in it when dropped, so a
/// failing test cleans up too.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fresh scratch dir for one test.
fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("tililix-i18n-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    Scratch(dir)
}

/// Writes an empty `<dir>/<lang>/LC_MESSAGES/tililix.mo`.
fn catalogue(dir: &Path, lang: &str) {
    let messages = dir.join(lang).join("LC_MESSAGES");
    std::fs::create_dir_all(&messages).expect("create LC_MESSAGES");
    std::fs::write(messages.join("tililix.mo"), b"").expect("write mo");
}

#[test]
fn candidates_are_exe_relative_then_prefix_then_dev() {
    let got = default_candidates(
        Some(Path::new("/opt/t/bin/tililix")),
        Some(Path::new("/build/out/locale")),
    );
    assert_eq!(
        got,
        [
            PathBuf::from("/opt/t/share/locale"),
            PathBuf::from(PREFIX_LOCALEDIR),
            PathBuf::from("/build/out/locale"),
        ]
    );
}

#[test]
fn without_exe_or_dev_only_the_prefix_remains() {
    assert_eq!(
        default_candidates(None, None),
        [PathBuf::from(PREFIX_LOCALEDIR)]
    );
    assert_eq!(
        default_candidates(Some(Path::new("/tililix")), None),
        [PathBuf::from(PREFIX_LOCALEDIR)]
    );
}

#[test]
fn the_prefix_defaults_to_usr_share_locale() {
    if option_env!("TILILIX_LOCALEDIR").is_none() {
        assert_eq!(PREFIX_LOCALEDIR, "/usr/share/locale");
    }
}

/// `message_languages` over a fixed environment.
fn languages(vars: &[(&str, &str)]) -> Vec<String> {
    message_languages(|name| {
        vars.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| (*v).to_owned())
    })
}

#[test]
fn the_message_languages_follow_glibcs_precedence() {
    assert_eq!(languages(&[("LANG", "fr_FR.UTF-8")]), ["fr_FR.UTF-8"]);
    assert_eq!(
        languages(&[("LANG", "fr_FR.UTF-8"), ("LC_MESSAGES", "de_AT.UTF-8")]),
        ["de_AT.UTF-8"]
    );
    assert_eq!(
        languages(&[("LC_MESSAGES", "de_AT.UTF-8"), ("LC_ALL", "it_IT.UTF-8")]),
        ["it_IT.UTF-8"]
    );
    assert_eq!(
        languages(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "xx::fr_CA:de")]),
        ["xx", "fr_CA", "de"],
        "LANGUAGE wins, empty entries skipped"
    );
    assert_eq!(
        languages(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "")]),
        ["en_US.UTF-8"]
    );
}

#[test]
fn the_c_locale_has_no_message_language() {
    for c in ["C", "POSIX", "C.UTF-8", "C.utf8"] {
        assert!(
            languages(&[("LANG", c), ("LANGUAGE", "fr")]).is_empty(),
            "{c}"
        );
    }
    assert!(languages(&[("LANGUAGE", "fr")]).is_empty(), "no locale: C");
    assert!(languages(&[("LANG", "fr_FR.UTF-8"), ("LC_ALL", "C")]).is_empty());
}

#[test]
fn a_language_is_tried_from_most_to_least_specific() {
    assert_eq!(
        language_dirs("sr_RS.UTF-8@latin"),
        [
            "sr_RS.UTF-8@latin",
            "sr_RS.utf8@latin",
            "sr_RS@latin",
            "sr.UTF-8@latin",
            "sr.utf8@latin",
            "sr@latin",
            "sr_RS.UTF-8",
            "sr_RS.utf8",
            "sr_RS",
            "sr.UTF-8",
            "sr.utf8",
            "sr",
        ]
    );
    assert_eq!(language_dirs("fr"), ["fr"]);
    assert_eq!(language_dirs("de_AT"), ["de_AT", "de"]);
    assert_eq!(
        language_dirs("ja_JP.eucJP"),
        [
            "ja_JP.eucJP",
            "ja_JP.eucjp",
            "ja_JP",
            "ja.eucJP",
            "ja.eucjp",
            "ja"
        ]
    );
    assert_eq!(
        language_dirs("ru_RU.8859-5"),
        [
            "ru_RU.8859-5",
            "ru_RU.iso88595",
            "ru_RU",
            "ru.8859-5",
            "ru.iso88595",
            "ru"
        ]
    );
}

/// Adversary: a `LANGUAGE` entry naming a path never reaches a file lookup.
#[test]
fn a_language_naming_a_path_is_ignored() {
    for hostile in ["../../tmp/x", "/etc", "fr/../de", "..", "."] {
        assert!(language_dirs(hostile).is_empty(), "{hostile}");
    }
}

/// A partial install first must not shadow a complete one for the language in use.
#[test]
fn the_first_dir_with_the_language_in_use_wins() {
    let root = scratch("per-language");
    let (partial, full) = (root.join("partial"), root.join("full"));
    catalogue(&partial, "de");
    catalogue(&full, "de");
    catalogue(&full, "fr");
    let candidates = [partial.clone(), full.clone()];
    let langs = |list: &[&str]| list.iter().map(|l| (*l).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        find_catalog_dir(&candidates, &langs(&["fr"])),
        Some(full.clone())
    );
    assert_eq!(
        find_catalog_dir(&candidates, &langs(&["fr_FR.UTF-8"])),
        Some(full.clone()),
        "the region and codeset fall back to the bare language"
    );
    assert_eq!(
        find_catalog_dir(&candidates, &langs(&["de"])),
        Some(partial.clone()),
        "both have it: the earlier candidate"
    );
    assert_eq!(
        find_catalog_dir(&candidates, &langs(&["xx", "fr", "de"])),
        Some(full.clone()),
        "LANGUAGE order first, then candidate order"
    );
    assert_eq!(
        find_catalog_dir(&candidates, &langs(&["xx"])),
        Some(partial.clone()),
        "no candidate has the language: the first with any catalogue"
    );
    assert_eq!(
        find_catalog_dir(&candidates, &[]),
        Some(partial),
        "the C locale: the first with any catalogue"
    );
}

#[test]
fn the_first_dir_holding_a_catalogue_wins() {
    let root = scratch("first-wins");
    let (empty, missing, second, third) = (
        root.join("empty"),
        root.join("missing"),
        root.join("second"),
        root.join("third"),
    );
    std::fs::create_dir_all(empty.join("fr/LC_MESSAGES")).expect("mkdir");
    catalogue(&second, "de");
    catalogue(&third, "fr");
    let candidates = [missing, empty, second.clone(), third];
    assert_eq!(find_catalog_dir(&candidates, &[]), Some(second));
}

#[test]
fn another_domains_catalogue_does_not_count() {
    let root = scratch("other-domain");
    let messages = root.join("fr/LC_MESSAGES");
    std::fs::create_dir_all(&messages).expect("mkdir");
    std::fs::write(messages.join("gtk40.mo"), b"").expect("write");
    assert_eq!(
        find_catalog_dir(&[root.to_path_buf()], &["fr".to_owned()]),
        None
    );
}

#[test]
fn no_candidate_means_no_catalogue() {
    assert_eq!(find_catalog_dir(&[], &["fr".to_owned()]), None);
}

#[test]
fn the_thread_count_is_read_from_the_status_text() {
    assert_eq!(
        parse_threads("Name:\tx\nThreads:\t3\nSigQ:\t0/1\n"),
        Some(3)
    );
    assert_eq!(parse_threads("Name:\tx\n"), None);
    assert_eq!(parse_threads("Threads:\tmany\n"), None);
}

#[test]
fn this_process_reports_a_thread_count() {
    assert!(thread_count().is_some_and(|n| n >= 1));
}

fn report(locale: LocaleOutcome, bind_error: Option<&str>) -> InitReport {
    InitReport {
        locale,
        catalog_dir: None,
        bind_error: bind_error.map(str::to_owned),
    }
}

#[test]
fn a_clean_init_has_no_warning() {
    assert_eq!(report(LocaleOutcome::Set, None).warning(), None);
}

#[test]
fn every_problem_gives_exactly_one_line() {
    let cases = [
        report(
            LocaleOutcome::Partial {
                failed: vec!["LC_NUMERIC", "LC_TIME"],
            },
            None,
        ),
        report(LocaleOutcome::Failed, None),
        report(LocaleOutcome::Refused { threads: Some(2) }, None),
        report(LocaleOutcome::Refused { threads: None }, None),
        report(LocaleOutcome::Set, Some("bindtextdomain: No such file")),
        report(LocaleOutcome::Failed, Some("bindtextdomain: No such file")),
    ];
    for case in cases {
        let line = case.warning().expect("a warning");
        assert!(
            line.starts_with("i18n: ") && !line.contains('\n'),
            "{line:?}"
        );
    }
}

#[test]
fn a_partial_warning_names_the_categories() {
    let line = report(
        LocaleOutcome::Partial {
            failed: vec!["LC_NUMERIC"],
        },
        None,
    )
    .warning()
    .expect("a warning");
    assert!(line.contains("LC_NUMERIC"), "{line}");
}
