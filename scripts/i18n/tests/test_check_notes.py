from i18nlib import check_notes

HEADER = 'msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"\n\n'


def run(repo, entries: str, src: str = ""):
    root = repo(
        {"po/tililix.pot": HEADER + entries, "crates/tililix-gtk/src/a.rs": src}
    )
    return [f.message.split(": ", 1)[1] for f in check_notes.check_template(root, root / "po/tililix.pot")]


def entry(
    note: str | None,
    msgid: str,
    ref: str = "crates/tililix-gtk/src/a.rs:1",
    extra: str = "",
) -> str:
    comment = "".join(f"#. {line}\n" for line in note.split("\n")) if note else ""
    return f'{comment}#: {ref}\n{extra}msgid "{msgid}"\nmsgstr ""\n\n'


def test_good_entry_passes(repo):
    e = entry(
        "Translators: [button] Preferences › Profiles. Adds a profile.", "Add Profile"
    )
    assert run(repo, e) == []


def test_missing_note_and_bad_grammar(repo):
    assert run(repo, entry(None, "Add Profile")) == ["no translator note"]
    assert run(repo, entry("Translators: [knob] X. Y.", "Add"))[0].startswith(
        "unknown kind"
    )


# xgettext flags every braced msgid rust-format, whatever the keyword.
RUST = "#, rust-format\n"


def test_placeholders_must_be_documented_exactly(repo):
    note = "Translators: [default-title] Tab bar. A new tab's title. {n}: tab number, e.g. `3`."
    src = 'gettext_f("Tab {n}", &[("n", &n)]);\n'
    assert run(repo, entry(note, "Tab {n}", extra=RUST), src) == []
    assert run(
        repo,
        entry(
            "Translators: [default-title] Tab bar. A new tab's title.",
            "Tab {n}",
            extra=RUST,
        ),
        src,
    ) == ["documents [] but the msgid uses ['n']"]


def test_braces_in_a_plain_keyword_msgid_are_rejected(repo):
    note = "Translators: [label] X. Y. {n}: a count."
    assert run(repo, entry(note, "Tab {n}", extra=RUST), 'gettext("Tab {n}");\n') == [
        "braces in a msgid passed to a non-_f keyword at crates/tililix-gtk/src/a.rs:1"
    ]


def test_positional_and_spec_braces_and_c_format(repo):
    out = run(
        repo,
        entry("Translators: [label] X. Y.", "+{} more", extra="#, c-format\n"),
        'gettext_f("+{} more", &[]);\n',
    )
    assert any("c-format" in o for o in out) and any("brace" in o for o in out)


def test_mnemonic_and_markup_flags_must_match(repo):
    assert run(repo, entry("Translators: [button] GL alert. Quits.", "_Quit")) == [
        "mnemonic flag must be present iff the msgid has a '_' mnemonic"
    ]
    assert (
        run(repo, entry("Translators: [button, mnemonic] GL alert. Quits.", "_Quit"))
        == []
    )
    assert run(repo, entry("Translators: [label] X. Y.", "<b>Bold</b>")) == [
        "markup flag must be present iff the msgid has a tag or entity"
    ]


def test_plural_count_must_be_n_and_kinds_need_contexts(repo):
    plural = (
        "#. Translators: [tooltip] Tab bar › Tab. Why it is marked. {count}: number.\n"
        "#: crates/tililix-gtk/src/a.rs:1\n"
        'msgid "{count} unread"\nmsgid_plural "{count} unread"\nmsgstr[0] ""\nmsgstr[1] ""\n\n'
    )
    assert "plural msgid must name its count {n}" in run(
        repo, plural, 'ngettext_f("{count} unread", "{count} unread", n, &[]);\n'
    )
    two = entry("Translators: [button] A. B.\nTranslators: [tooltip] C. D.", "Close")
    assert run(repo, two) == [
        "notes of different kinds ['button', 'tooltip']: give each role its own msgctxt"
    ]


def test_bad_msgctxt(repo):
    e = entry("Translators: [button] A. B.", "Close", extra='msgctxt "Tab Menu"\n')
    assert run(repo, e) == ["msgctxt 'Tab Menu' must match [a-z][a-z0-9-]*"]
