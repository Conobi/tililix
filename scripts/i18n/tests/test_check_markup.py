from i18nlib import check_markup

GTK = "crates/tililix-gtk/src/x.rs"


def findings(repo, src):
    return [
        (f.line, f.message.split(";")[0]) for f in check_markup.run(repo({GTK: src}))
    ]


def test_builder_without_use_markup_false_is_flagged(repo):
    src = 'fn f() {\n let r = adw::ActionRow::builder()\n  .title(gettext("Font"))\n  .build();\n}\n'
    assert findings(repo, src) == [(2, "ActionRow parses markup by default")]


def test_builder_with_use_markup_false_passes(repo):
    src = "fn f() { let r = adw::SwitchRow::builder().title(t).use_markup(false).build(); }"
    assert findings(repo, src) == []


def test_new_then_setter_in_same_block_passes_and_missing_setter_fails(repo):
    ok = "fn f() { let row = adw::ComboRow::new(); row.set_use_markup(false); row.set_title(&t); }"
    bad = "fn g() { let row = adw::SpinRow::new(None::<&gtk4::Adjustment>, 1.0, 0); row.set_title(&t); }"
    assert findings(repo, ok) == []
    assert findings(repo, bad) == [(1, "SpinRow parses markup by default")]


def test_toast_and_banner_are_covered(repo):
    src = 'fn f() { overlay.add_toast(adw::Toast::new(&msg)); let b = adw::Banner::new(""); }'
    assert sorted(m for _, m in findings(repo, src)) == [
        "Banner parses markup by default",
        "Toast parses markup by default",
    ]


def test_always_markup_group_needs_escaped_arguments(repo):
    src = (
        "fn f() {\n"
        " let g = adw::PreferencesGroup::builder()\n"
        '  .title(glib::markup_escape_text(&gettext("General")).as_str())\n'
        '  .description(&gettext("Shell"))\n'
        "  .build();\n"
        " g.set_description(Some(&reason));\n"
        "}\n"
    )
    assert findings(repo, src) == [
        (4, "PreferencesGroup.description is always markup"),
        (6, "set_description is always markup"),
    ]


def test_i18n_markup_comment_accepts_with_a_reason(repo):
    src = "// i18n-markup: bold product name, msgid flagged markup\nlet r = adw::ActionRow::builder().title(t).build();\n"
    assert findings(repo, src) == []


def test_gtk_label_is_not_a_markup_default_type(repo):
    assert findings(repo, 'let l = gtk4::Label::new(Some("x"));') == []


def test_tab_indicator_tooltip_and_about_comments_need_escaping(repo):
    src = (
        "fn f() {\n"
        " page.set_indicator_tooltip(&tooltip);\n"
        " page.set_indicator_tooltip(&glib::markup_escape_text(&tooltip));\n"
        ' let about = adw::AboutDialog::builder().comments(&gettext("A terminal")).build();\n'
        "}\n"
    )
    assert findings(repo, src) == [
        (2, "set_indicator_tooltip is always markup"),
        (4, "AboutDialog.comments is always markup"),
    ]
