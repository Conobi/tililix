//! Lookups without `init`: the test process stays in the `C` locale, so every
//! lookup must answer the msgid (catalogue behaviour is covered by
//! `tests/init_locale.rs`, which needs a process of its own).

use proptest::prelude::*;

use super::*;

#[test]
fn without_init_lookups_return_the_msgid() {
    assert_eq!(gettext("New Tab"), "New Tab");
    assert_eq!(pgettext("main-menu", "New Tab"), "New Tab");
    assert_eq!(ngettext("{n} pane", "{n} panes", 1), "{n} pane");
    assert_eq!(ngettext("{n} pane", "{n} panes", 2), "{n} panes");
    assert_eq!(npgettext("tab", "{n} pane", "{n} panes", 0), "{n} panes");
}

#[test]
fn f_variants_fill_the_msgid() {
    assert_eq!(gettext_f("Tab {n}", &[("n", &4)]), "Tab 4");
    assert_eq!(pgettext_f("ctx", "Tab {n}", &[("n", &4)]), "Tab 4");
    assert_eq!(
        ngettext_f("{n} pane", "{n} panes", 3, &[("n", &3)]),
        "3 panes"
    );
    assert_eq!(
        npgettext_f("c", "{n} pane", "{n} panes", 1, &[("n", &1)]),
        "1 pane"
    );
}

#[test]
fn interior_nul_is_returned_without_lookup() {
    assert_eq!(gettext("a\0b"), "a\0b");
    assert_eq!(pgettext("c\0", "x"), "x");
    assert_eq!(ngettext("a\0", "b", 1), "a\0");
    assert_eq!(ngettext("a", "b\0", 2), "b\0");
}

#[test]
#[cfg_attr(debug_assertions, should_panic(expected = "empty msgid"))]
fn an_empty_msgid_is_never_looked_up() {
    assert_eq!(gettext(""), "");
    assert_eq!(ngettext("", "x", 2), "");
}

#[test]
fn markers_keep_their_msgid() {
    const LABEL: &str = gettext_noop("Bell");
    const MSG: Msg = pgettext_noop("pane-menu", "Close");
    assert_eq!(LABEL, "Bell");
    assert_eq!(MSG.english(), "Close");
    assert_eq!(MSG.tr(), "Close");
}

#[test]
fn the_domain_matches_the_ffi_constant() {
    assert_eq!(crate::ffi::DOMAIN_C.to_str(), Ok(DOMAIN));
}

/// Templates whose only placeholder is `{v}`, with escapes and letters.
fn template() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("{v}".to_owned()),
        Just("{{".to_owned()),
        Just("}}".to_owned()),
        "[A-Za-z ]{1,5}",
    ];
    prop::collection::vec(piece, 1..6).prop_map(|pieces| pieces.concat())
}

proptest! {
    #[test]
    fn english_never_consults_a_catalogue(
        msgid in template(), plural in template(), n in any::<u32>(), v in "[a-z{}]{0,5}"
    ) {
        let args: Args = &[("v", &v)];
        let form = if n == 1 { &msgid } else { &plural };
        prop_assert_eq!(gettext_in(Lang::English, &msgid), msgid.clone());
        prop_assert_eq!(gettext_in_f(Lang::English, &msgid, args), fill(&msgid, args));
        prop_assert_eq!(ngettext_in_f(Lang::English, &msgid, &plural, n, args), fill(form, args));
    }
}
