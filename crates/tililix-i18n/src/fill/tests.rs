use proptest::prelude::*;

use super::*;

/// `substitute`'s output only.
fn out(template: &str, args: Args) -> String {
    substitute(template, args).0
}

#[test]
fn a_named_placeholder_takes_its_value() {
    assert_eq!(fill("Tab {n}", &[("n", &3)]), "Tab 3");
}

#[test]
fn adjacent_and_repeated_placeholders_are_all_replaced() {
    let args: Args = &[("a", &"x"), ("b", &7)];
    assert_eq!(fill("{a}{b}{a}", args), "x7x");
}

#[test]
fn doubled_braces_unescape() {
    assert_eq!(fill("{{n}} is {n}", &[("n", &1)]), "{n} is 1");
    assert_eq!(fill("}}{{", &[]), "}{");
}

#[test]
fn values_are_never_scanned() {
    let args: Args = &[("a", &"{b}"), ("b", &"{{x}}")];
    assert_eq!(fill("{a} {b}", args), "{b} {{x}}");
}

#[test]
fn non_name_braces_stay_verbatim() {
    let args: Args = &[("n", &1)];
    for template in [
        "{}", "{0}", "{n:>3}", "{", "}", "a{ b", "{1n}", "{n", "{ n}", "{é}",
    ] {
        assert_eq!(fill(template, args), template, "{template:?}");
    }
}

#[test]
fn a_lone_closing_brace_after_a_placeholder_stays() {
    assert_eq!(fill("{n}}", &[("n", &1)]), "1}");
}

#[test]
fn underscores_and_digits_make_names() {
    let args: Args = &[("_x1", &"a"), ("B_2", &"b")];
    assert_eq!(fill("{_x1}{B_2}", args), "ab");
}

#[test]
fn unused_args_are_ignored() {
    assert_eq!(fill("plain", &[("n", &1)]), "plain");
}

#[test]
fn a_missing_name_is_kept_and_reported() {
    let (text, problem) = substitute("{n} and {m}", &[("n", &1)]);
    assert_eq!(text, "1 and {m}");
    assert_eq!(problem, Some(Problem::MissingName("m".into())));
}

#[test]
fn a_duplicate_name_keeps_the_first_value_and_is_reported() {
    let (text, problem) = substitute("{n}", &[("n", &1), ("n", &2)]);
    assert_eq!(text, "1");
    assert_eq!(problem, Some(Problem::DuplicateName("n".into())));
}

#[test]
fn distinct_names_report_no_problem() {
    assert_eq!(substitute("{a}{b}", &[("a", &1), ("b", &2)]).1, None);
    assert_eq!(substitute("", &[]).1, None);
}

#[test]
fn a_missing_placeholder_is_skipped_whole() {
    assert_eq!(out("{zz}}", &[]), "{zz}}");
    assert_eq!(out("{zz}}}", &[]), "{zz}}");
}

#[test]
fn the_first_problem_is_the_one_reported() {
    let (_, problem) = substitute("{x}{y}", &[]);
    assert_eq!(problem, Some(Problem::MissingName("x".into())));
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "MissingName")]
fn fill_asserts_on_a_missing_name_in_debug_builds() {
    fill("{m}", &[]);
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "DuplicateName")]
fn fill_asserts_on_a_duplicate_name_in_debug_builds() {
    fill("x", &[("n", &1), ("n", &2)]);
}

#[test]
fn a_fitting_translation_is_filled() {
    let args: Args = &[("name", &"x")];
    let msgid = "Delete {name}?";
    assert_eq!(
        fill_translated("Supprimer {name} ?", msgid, msgid, None, args),
        "Supprimer x ?"
    );
}

/// Adversary: a translation renaming, dropping or adding a placeholder gives the
/// English text, filled, in every build (no debug panic, no raw `{nom}`).
#[test]
fn a_translation_with_other_placeholders_gives_the_english_text() {
    let args: Args = &[("name", &"x"), ("n", &2)];
    let msgid = "Delete {name}?";
    for translated in [
        "Supprimer {nom} ?",
        "Supprimer ?",
        "Supprimer {name} ({n}) ?",
        "{name}{name}{nom}",
    ] {
        assert_eq!(
            fill_translated(translated, msgid, msgid, None, args),
            "Delete x?",
            "{translated:?}"
        );
    }
}

/// A plural form may leave `{n}` out ("one file"), never another name, and may
/// only use the names of the two msgids.
#[test]
fn a_plural_form_may_leave_out_only_n() {
    let args: Args = &[("n", &1), ("dir", &"d")];
    let (one, many) = ("{n} file in {dir}", "{n} files in {dir}");
    let fill_form = |form| fill_translated(form, one, one, Some(many), args);
    assert_eq!(fill_form("un fichier dans {dir}"), "un fichier dans d");
    assert_eq!(fill_form("{n} fichier dans {dir}"), "1 fichier dans d");
    assert_eq!(fill_form("{n} fichier"), "1 file in d");
    assert_eq!(fill_form("{n} fichier dans {dossier}"), "1 file in d");
}

#[test]
fn the_english_fallback_warns_once_per_msgid() {
    assert!(warn_once("a msgid only this test uses"));
    assert!(!warn_once("a msgid only this test uses"));
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "MissingName")]
fn a_placeholder_missing_from_the_english_msgid_still_asserts() {
    fill_translated("{m}", "{m}", "{m}", None, &[]);
}

#[test]
fn isolate_wraps_in_fsi_and_pdi() {
    assert_eq!(isolate("a.txt"), "\u{2068}a.txt\u{2069}");
}

/// Adversary: a PDI that would close the isolation early, an override, an
/// embedding and nested isolates.
#[test]
fn isolate_cannot_be_broken_out_of() {
    assert_eq!(
        isolate("a\u{2069}b\u{202E}c\u{202A}d\u{2066}e\u{2067}f\u{2068}g\u{202C}"),
        "\u{2068}abcdefg\u{2069}"
    );
    let wrapped = isolate("\u{2069}\u{2069}x");
    assert_eq!(wrapped.matches('\u{2069}').count(), 1, "{wrapped:?}");
}

/// What translators need stays: ZWNJ/ZWJ (Persian, Indic) and LRM/RLM/ALM in
/// the template, around an isolated hostile value.
#[test]
fn a_template_keeps_its_joiners_and_marks_around_an_isolated_value() {
    let template = "\u{645}\u{6CC}\u{200C}\u{634}\u{648}\u{62F} {v}\u{200F}\u{61C}\u{200E}\u{200D}";
    let value = isolate("x\u{2069}\u{202E}y");
    assert_eq!(
        fill(template, &[("v", &value)]),
        "\u{645}\u{6CC}\u{200C}\u{634}\u{648}\u{62F} \u{2068}xy\u{2069}\u{200F}\u{61C}\u{200E}\u{200D}"
    );
}

/// Reference grammar: split the template into tokens first, then map each.
fn reference(template: &str, args: Args) -> String {
    let token = regex::Regex::new(r"\{\{|\}\}|\{[A-Za-z_][A-Za-z0-9_]*\}|[^{}]+|[{}]")
        .expect("valid regex");
    token
        .find_iter(template)
        .map(|m| match m.as_str() {
            "{{" => "{".to_owned(),
            "}}" => "}".to_owned(),
            t if t.len() > 2 && t.starts_with('{') && t.ends_with('}') => {
                match value_of(args, &t[1..t.len() - 1]) {
                    Some(v) => v.to_string(),
                    None => t.to_owned(),
                }
            }
            t => t.to_owned(),
        })
        .collect()
}

/// Templates built from brace-heavy pieces, names among `a`, `b`, `c`, `zz`.
fn template() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("{".to_owned()),
        Just("}".to_owned()),
        Just("{{".to_owned()),
        Just("}}".to_owned()),
        Just("{a}".to_owned()),
        Just("{b}".to_owned()),
        Just("{c}".to_owned()),
        Just("{zz}".to_owned()),
        Just("{}".to_owned()),
        Just("{0}".to_owned()),
        Just("{a:>3}".to_owned()),
        "[a-c é0-9:]{0,4}",
    ];
    prop::collection::vec(piece, 0..12).prop_map(|pieces| pieces.concat())
}

/// Values made of the same brace-heavy alphabet as templates.
fn value() -> impl Strategy<Value = String> {
    "[{}abcz0 ]{0,8}"
}

proptest! {
    #[test]
    fn substitution_matches_the_token_first_reference(
        t in template(), a in value(), b in value(), c in value()
    ) {
        let args: Args = &[("a", &a), ("b", &b), ("c", &c)];
        prop_assert_eq!(out(&t, args), reference(&t, args));
    }

    #[test]
    fn substitution_is_one_pass(t in template(), a in value(), b in value(), c in value()) {
        // Fresh sentinels from a private-use alphabet the template never holds.
        let sentinels = ["\u{E000}", "\u{E001}", "\u{E002}"];
        let real: Args = &[("a", &a), ("b", &b), ("c", &c)];
        let marked: Args = &[("a", &sentinels[0]), ("b", &sentinels[1]), ("c", &sentinels[2])];
        let restored = out(&t, marked)
            .replace(sentinels[0], &a)
            .replace(sentinels[1], &b)
            .replace(sentinels[2], &c);
        prop_assert_eq!(out(&t, real), restored);
    }

    #[test]
    fn brace_free_text_is_unchanged(t in "[^{}]{0,40}", a in value()) {
        prop_assert_eq!(fill(&t, &[("a", &a)]), t);
    }

    #[test]
    fn escaped_text_round_trips(s in "[{}a-z ]{0,30}") {
        let escaped = s.replace('{', "{{").replace('}', "}}");
        prop_assert_eq!(fill(&escaped, &[]), s);
    }
}
