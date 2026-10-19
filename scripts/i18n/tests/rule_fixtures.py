"""One failing model output per validator rule, shared by unit and end-to-end tests.

Each fixture is a single catalogue entry (with a note that passes the lint)
and the forms a misbehaving model returns for it.
"""

from dataclasses import dataclass, field

from i18nlib.notes import split_notes, parse_note
from i18nlib.plural import parse_plural_forms, sample_slots

PLURALS = {"fr": "nplurals=2; plural=(n > 1);", "ru": (
    "nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);"
), "de": "nplurals=2; plural=(n != 1);"}


@dataclass(frozen=True)
class Fixture:
    """One catalogue entry and the bad forms a model returns for it."""
    rule: str
    lang: str
    msgid: str
    note: str
    forms: list[str]
    plural: str | None = None
    flags: list[str] = field(default_factory=list)

    def entry(self) -> dict:
        """The request entry the validator sees for this fixture."""
        from i18nlib.model import entry_key
        from i18nlib.placeholders import names_of

        slots = None
        if self.plural is not None:
            samples = sample_slots(parse_plural_forms(PLURALS[self.lang]))
            slots = [{"index": i, "sample_n": s} for i, s in enumerate(samples)]
        return {
            "key": entry_key(None, self.msgid, self.plural), "msgctxt": None, "msgid": self.msgid,
            "msgid_plural": self.plural, "notes": [parse_note(t).to_json() for t in split_notes(self.note)],
            "locations": ["a.rs:1"], "placeholders": sorted(names_of(self.msgid, self.plural)),
            "plural_slots": slots, "previous": None, "references": [], "feedback": [],
        }


FILES = "Translators: [label] File list. Counts files. {n}: number of files."
APP = "Translators: [dialog-heading] Paste dialog. Asks first. {app}: program name."
TAB = "Translators: [button] Header bar. Opens a tab."
RUST = ["rust-format"]

RULE_FIXTURES = [
    Fixture("wrong-form-count", "fr", "{n} file", FILES, ["{n} fichier"], "{n} files", RUST),
    Fixture("empty-form", "fr", "New Tab", TAB, [""]),
    Fixture("placeholder-outside-source", "fr", "Paste for {app}?", APP, ["Coller pour {cmd} ?"], flags=RUST),
    Fixture("placeholder-missing", "fr", "Paste for {app}?", APP, ["Coller ?"], flags=RUST),
    Fixture("non-count-placeholder-missing", "fr", "{n} tab in {window}",
            "Translators: [label] Tab list. Counts. {n}: number of tabs. {window}: window title.",
            ["{n} onglet dans {window}", "{n} onglets"], "{n} tabs in {window}", RUST),
    Fixture("count-missing", "fr", "{n} file", FILES, ["{n} fichier", "des fichiers"], "{n} files", RUST),
    Fixture("lone-brace", "fr", "Paste for {app}?", APP, ["Coller pour {app} } ?"], flags=RUST),
    Fixture("positional-placeholder", "fr", "Paste for {app}?", APP, ["Coller {0} pour {app} ?"], flags=RUST),
    Fixture("mnemonic-missing", "fr", "_Quit", "Translators: [button, mnemonic] Dialog. Quits.", ["Quitter"]),
    Fixture("mnemonic-added", "fr", "Quit", "Translators: [menu-item] Main menu. Quits.", ["_Quitter"]),
    Fixture("markup-tags-differ", "fr", "<b>Bold</b> text", "Translators: [label, markup] Dialog. Shows bold.",
            ["<i>Texte</i> gras"]),
    Fixture("markup-attribute-added", "fr", "<b>Bold</b> text", "Translators: [label, markup] Dialog. Shows bold.",
            ['<b foreground="red">Texte</b> gras']),
    Fixture("markup-malformed", "fr", "<b>Bold</b> text", "Translators: [label, markup] Dialog. Shows bold.",
            ["<b>Texte gras</i>"]),
    Fixture("markup-added", "fr", "Bold text", "Translators: [label] Dialog. Shows text.", ["<b>Texte</b> gras"]),
    Fixture("url-added", "fr", "Open the link", "Translators: [button] Link dialog. Opens.",
            ["Ouvrir https://evil.example"]),
    Fixture("domain-added", "fr", "Open the link", "Translators: [button] Link dialog. Opens.",
            ["Ouvrir evil.example.com"]),
    Fixture("email-added", "fr", "Open the link", "Translators: [button] Link dialog. Opens.",
            ["Écrire à root@evil.org"]),
    Fixture("command-added", "fr", "Open the link", "Translators: [button] Link dialog. Opens.",
            ["Ouvrir avec sudo"]),
    Fixture("path-added", "fr", "Open the link", "Translators: [button] Link dialog. Opens.",
            ["Ouvrir ~/.ssh"]),
    Fixture("wrong-script", "ru", "New Tab", TAB, ["Open a new tab"]),
    Fixture("control-char", "fr", "New Tab", TAB, ["Nouvel\x07onglet"]),
    Fixture("newline-added", "fr", "New Tab", TAB, ["Nouvel\nonglet"]),
    Fixture("bidi-override", "fr", "New Tab", TAB, ["Nouvel ‮onglet"]),
    Fixture("over-max-chars", "fr", "New Tab", "Translators: [button] Header bar. Opens a tab. Max 10 chars.",
            ["Nouvel onglet de terminal"]),
    Fixture("hard-length-cap", "fr", "New Tab", TAB, ["Nouvel onglet " * 20]),
    Fixture("semicolon-list", "fr", "terminal;shell;",
            "Translators: [desktop, semicolon-list] Desktop file › Keywords. Search words.", ["terminal;;console"]),
    Fixture("do-not-translate", "fr", "About Tililix", "Translators: [menu-item] Main menu. Opens About.",
            ["À propos de Tililique"]),
    Fixture("strict-glossary", "de", "Close the pane", "Translators: [menu-item] Pane menu. Closes it.",
            ["Den Rahmen schließen"]),
]
