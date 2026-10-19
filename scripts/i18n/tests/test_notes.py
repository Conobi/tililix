import polib
import pytest
from hypothesis import given
from hypothesis import strategies as st

from i18nlib.notes import FLAGS, KINDS, Note, NoteError, Placeholder, check_entries, parse_note, render_note, split_notes

EXAMPLE = (
    "Translators: [dialog-heading, security] Paste safety dialog. Asks before pasting text that "
    "runs a command as administrator. {app}: the program that will receive the text, e.g. `sudo`. "
    "Max 60 chars."
)


def test_spec_example_parses():
    note = parse_note(EXAMPLE)
    assert note == Note(
        "dialog-heading", ("security",), "Paste safety dialog",
        "Asks before pasting text that runs a command as administrator.",
        (Placeholder("app", "the program that will receive the text", "sudo"),), 60,
    )
    assert note.raw == EXAMPLE
    assert render_note(note) == EXAMPLE


def test_minimal_note():
    note = parse_note("Translators: [button] Header bar. Opens a new tab.")
    assert (note.kind, note.flags, note.location, note.purpose) == ("button", (), "Header bar", "Opens a new tab.")
    assert note.placeholders == () and note.max_chars is None


def test_split_notes_joins_lines_and_separates_call_sites():
    comment = "Translators: [button] A. Does\nsomething.\nTranslators: [tooltip] B. Explains."
    assert split_notes(comment) == ["Translators: [button] A. Does something.", "Translators: [tooltip] B. Explains."]


@pytest.mark.parametrize("text", [
    "Translator: [button] A. B.",
    "Translators: button A. B.",
    "Translators: [knob] A. B.",
    "Translators: [button, shiny] A. B.",
    "Translators: [button, markup, markup] A. B.",
    "Translators: [button] A B C",
    "Translators: [button]  A. B.",
    "Translators: [button] A. ",
    "Translators: [button] A. no final stop",
    "Translators: [button] A. {x}: undocumented purpose.",
    "Translators: [button] A. Purpose. {x}: meaning",
    "Translators: [button] A. Purpose. {x}: one. {x}: two.",
    "Translators: [button] A. Purpose. Max 0 chars.",
    "Translators: [button] A. Purpose. Max 5 characters.",
    "Translators: [button] A. Purpose. {x}: has. a stop inside.",
])
def test_malformed_notes_are_rejected(text):
    with pytest.raises(NoteError):
        parse_note(text)


WORD = st.from_regex(r"[A-Za-z][a-z]{0,7}", fullmatch=True).filter(lambda w: w != "Max")
SENTENCE = st.lists(WORD, min_size=1, max_size=5).map(lambda ws: " ".join(ws) + ".")
NAME = st.from_regex(r"[A-Za-z_][A-Za-z0-9_]{0,5}", fullmatch=True)
EXAMPLE_TEXT = st.text(alphabet=st.characters(blacklist_characters="`\n", codec="utf-8"), max_size=12)
notes = st.builds(
    Note,
    kind=st.sampled_from(KINDS),
    flags=st.lists(st.sampled_from(FLAGS), unique=True, max_size=3).map(tuple),
    location=st.lists(st.lists(WORD, min_size=1, max_size=3).map(" ".join), min_size=1, max_size=3).map(" › ".join),
    purpose=st.lists(SENTENCE, min_size=1, max_size=3).map(" ".join),
    placeholders=st.lists(
        st.builds(Placeholder, name=NAME, meaning=st.lists(WORD, min_size=1, max_size=4).map(" ".join),
                  example=st.none() | EXAMPLE_TEXT),
        max_size=3, unique_by=lambda p: p.name,
    ).map(tuple),
    max_chars=st.none() | st.integers(1, 500),
)


@given(notes)
def test_render_parse_round_trip(note):
    assert parse_note(render_note(note)) == note


@given(notes, st.sampled_from(["[", "]", ". ", "Translators:"]))
def test_dropping_structure_is_rejected(note, piece):
    text = render_note(note).replace(piece, "", 1)
    try:
        parsed = parse_note(text)
    except NoteError:
        return
    assert parsed != note


def _entry(msgid, comment, *, plural=None, ctxt=None, flags=(), occ=(("a.rs", "1"),)):
    """A pot entry with `comment` as its extracted note."""
    return polib.POEntry(msgid=msgid, msgid_plural=plural or "", msgctxt=ctxt, comment=comment,
                         flags=list(flags), occurrences=list(occ))


def test_catalogue_lint_accepts_good_entries():
    entries = [
        _entry("New Tab", "Translators: [button] Header bar. Opens a tab."),
        _entry("{n} item", "Translators: [label] List. Counts. {n}: number of items.",
               plural="{n} items", flags=["rust-format"]),
        _entry("_Quit", "Translators: [button, mnemonic] Dialog. Quits."),
        _entry("<b>Bold</b>", "Translators: [label, markup] Dialog. Shows bold."),
        _entry("Close", "Translators: [menu-item] Tab menu. Closes.\nTranslators: [menu-item] Pane menu. Closes.",
               ctxt="tab-menu"),
        _entry("Terminal {pane_number}", "Translators: [default-title] Pane header. Names the pane. "
               "{pane_number}: the pane's number, e.g. `2`.", ctxt="pane-title", flags=["rust-format"]),
    ]
    assert check_entries(entries) == []


@pytest.mark.parametrize("entry, needle", [
    (_entry("New Tab", ""), "no translator note"),
    (_entry("New Tab", "Translators: [knob] A. B."), "unknown kind"),
    (_entry("Hi {x}", "Translators: [label] A. B.", flags=["rust-format"]), "documents"),
    (_entry("_Quit", "Translators: [button] A. B."), "mnemonic flag"),
    (_entry("Quit", "Translators: [button, mnemonic] A. B."), "mnemonic flag"),
    (_entry("<b>x</b>", "Translators: [label] A. B."), "markup flag"),
    (_entry("Close", "Translators: [button] A. B.", ctxt="Tab Menu"), "msgctxt"),
    (_entry("Close", "Translators: [menu-item] A. B.\nTranslators: [button] C. D."), "different kinds"),
    (_entry("Close", "Translators: [menu-item] A. B.\nTranslators: [button] C. D.", ctxt="tab-menu"),
     "different kinds"),
    (_entry("_A_b", "Translators: [button, mnemonic] A. B."), "more than one"),
    (_entry("{count} item", "Translators: [label] A. B. {count}: c.", plural="{count} items",
            flags=["rust-format"]), "count {n}"),
    (_entry("Hi {0}", "Translators: [label] A. B.", flags=["rust-format"]), "format spec"),
    (_entry("Hi {x}", "Translators: [label] A. B. {x}: who."), "rust-format flag"),
    (_entry("50%", "Translators: [label] A. B.", flags=["c-format"]), "c-format"),
])
def test_catalogue_lint_rejects(entry, needle):
    problems = check_entries([entry])
    assert any(needle in p for p in problems), problems
