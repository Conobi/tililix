"""The per-language catalogue review: request building, splitting, and the
untrusted handling of the corrections a model proposes."""

import json

import pytest

from i18nlib.backends import BackendError
from i18nlib.catalogue_review import review_catalogue, review_entries, review_parts, review_request
from i18nlib.export import Export, Target
from i18nlib.languages import Language
from i18nlib.merge import MergeResult
from i18nlib.model import entry_key, machine_tag, note_hash
from i18nlib.notes import split_notes
from i18nlib.pipeline import Job
from i18nlib.pofile import load_po
from i18nlib.plural import parse_plural_forms
from i18nlib.schema import CATALOGUE_REVIEW_REQUEST, CATALOGUE_REVIEW_RESPONSE_ID
from i18nlib.validate import Policy
from rule_fixtures import APP, TAB, Fixture

FR = Language("fr", "French", "formal", "normal", "ltr", "", 2.0, False, "Say « onglet ».", ())
BASE = {"schema": "tililix-i18n-request/1",
        "language": {"code": "fr", "name": "French", "formality": "formal", "direction": "ltr",
                     "confidence": "normal", "plural_forms": "nplurals=2; plural=(n > 1);", "nplurals": 2,
                     "notes": "Say « onglet »."},
        "style_guide": "Be brief.", "glossary": [{"source": "tab", "target": "onglet"}],
        "do_not_translate": ["Tililix"], "already_used": [], "entries": []}
COLOUR = "Translators: [menu-item] Colour menu. Picks a colour."


def entry(fixture: Fixture, *forms: str) -> dict:
    """The fixture's request entry with its current translation."""
    return {**fixture.entry(), "msgstr": list(forms)}


A = entry(Fixture("a", "fr", "New Tab", TAB, []), "Nouvel onglet")
B = entry(Fixture("b", "fr", "About Tililix", "Translators: [menu-item] Main menu. Opens About.", []),
          "À propos de Tililix")
S = entry(Fixture("s", "fr", "Paste for {app}?", APP.replace("[dialog-heading]", "[dialog-heading, security]"),
                  [], flags=["rust-format"]), "Coller pour {app} ?")
PINK = entry(Fixture("p", "fr", "Pink", COLOUR, []), "Rose")
ROSE = entry(Fixture("r", "fr", "Rose", COLOUR, []), "Rose")


def job(*entries) -> Job:
    """A French review job over `entries`."""
    targets = {e["key"]: Target(e["key"], None, e["msgid"], None, "n") for e in entries}
    return Job(FR, Policy("fr", 2, ("Tililix",)), BASE, Export(list(entries), targets))


class Stub:
    """Answers catalogue reviews from `replies` (request → reply) and security reviews with `verdict`."""

    def __init__(self, *replies, verdict="same"):
        self.replies, self.verdict, self.tasks = list(replies), verdict, []

    def call(self, task):
        """Records the task, then answers it."""
        self.tasks.append(task)
        if task.name == "review":
            return {"schema": "tililix-i18n-review-response/1", "language": "fr", "reviews": [
                {"key": e["key"], "back_translation": e["msgstr"], "verdict": self.verdict,
                 "difference": "" if self.verdict == "same" else "names another program"}
                for e in task.payload["entries"]]}
        assert task.name == "catalogue-review"
        return self.replies.pop(0)(task.payload)


def corrections(*items):
    """A reply proposing `items` as (key, forms, reason)."""
    def reply(request):
        return {"schema": CATALOGUE_REVIEW_RESPONSE_ID, "language": "fr",
                "corrections": [{"key": k, "forms": f, "reason": r} for k, f, r in items]}
    return reply


def committer(log):
    """Applies every accepted correction, recording each call."""
    def commit(accepted):
        log.append(dict(accepted))
        return MergeResult(applied=list(accepted))
    return commit


def test_request_holds_every_entry_with_its_translation_and_the_trusted_guidance():
    request = review_request(BASE, [A, S])
    assert CATALOGUE_REVIEW_REQUEST.errors(request) == []
    assert request["language"]["notes"] == "Say « onglet »." and request["style_guide"] == "Be brief."
    assert request["glossary"] == [{"source": "tab", "target": "onglet"}]
    assert [e["msgstr"] for e in request["entries"]] == [["Nouvel onglet"], ["Coller pour {app} ?"]]
    assert request["entries"][1]["notes"][0]["flags"] == ["security"]
    assert "raw" not in request["entries"][1]["notes"][0]
    assert set(request["entries"][0]) == {"key", "msgctxt", "msgid", "msgid_plural", "notes", "plural_slots",
                                          "msgstr"}


def test_a_catalogue_under_the_cap_is_one_request():
    assert review_parts([A, B, PINK, ROSE], 1_000_000) == [[A, B, PINK, ROSE]]


def test_splitting_keeps_entries_of_one_location_together():
    other = entry(Fixture("o", "fr", "Close Tab", TAB, []), "Fermer l’onglet")
    size = len(json.dumps(review_request(BASE, [PINK, ROSE])["entries"], ensure_ascii=False))
    parts = review_parts([PINK, A, ROSE, other], size + 10)
    assert [PINK, ROSE] in parts and [A, other] in parts


def test_a_location_larger_than_the_cap_is_split_by_entries():
    assert review_parts([PINK, ROSE], 10) == [[PINK], [ROSE]]


def test_review_entries_take_translated_entries_only(tmp_path):
    po_path = tmp_path / "fr.po"
    po_path.write_text('''msgid ""
msgstr ""
"Content-Type: text/plain; charset=UTF-8\\n"
"Plural-Forms: nplurals=2; plural=(n > 1);\\n"

#. Translators: [button] Header bar. Opens a tab.
msgid "New Tab"
msgstr "Nouvel onglet"

#. Translators: [button] Header bar. Closes a tab.
msgid "Close Tab"
msgstr ""

#. Translators: [button] Header bar. Moves a tab.
#, fuzzy
msgid "Move Tab"
msgstr "Déplacer"

#. Translators: [label] Tab list. Counts tabs. {n}: number of tabs.
#, rust-format
msgid "{n} tab"
msgid_plural "{n} tabs"
msgstr[0] "{n} onglet"
msgstr[1] "{n} onglets"

#. Translators: [about] About dialog. Credits.
msgid "translator-credits"
msgstr "Moi"
''', encoding="utf-8")
    exported = review_entries(load_po(po_path), parse_plural_forms("nplurals=2; plural=(n > 1);"), include_human=True)
    assert [(e["msgid"], e["msgstr"]) for e in exported.entries] == [
        ("New Tab", ["Nouvel onglet"]), ("{n} tab", ["{n} onglet", "{n} onglets"])]
    assert set(exported.targets) == {e["key"] for e in exported.entries}


def test_valid_corrections_are_typeset_merged_and_reported():
    log = []
    stub = Stub(corrections((ROSE["key"], ["Rose pâle?"], "collision")))
    report = review_catalogue(job(PINK, ROSE), stub, committer(log), 1_000_000)
    assert log == [{ROSE["key"]: ["Rose pâle\u00a0?"]}]
    assert report.to_json() == {
        "requests": 1, "errors": [], "proposed": 1, "rejected": [],
        "applied": [{"key": ROSE["key"], "msgid": "Rose", "old": ["Rose"], "new": ["Rose pâle\u00a0?"],
                     "reason": "collision"}]}
    assert stub.tasks[0].payload["entries"][0]["msgid"] == "Pink"


@pytest.mark.parametrize("item, cause", [
    (("ffffffffffffffff", ["x"], "grammar"), "unknown key"),
    ((B["key"], ["À propos de Tililique"], "grammar"), "form 0: must keep 'Tililix' untranslated"),
    ((A["key"], ["Nouvel onglet"], "grammar"), "no change"),
    ((A["key"], ["Nouvel", "onglet"], "grammar"), "expected 1 form(s), got 2"),
])
def test_invalid_corrections_are_rejected_and_the_translation_stays(item, cause):
    log = []
    report = review_catalogue(job(A, B), Stub(corrections(item)), committer(log), 1_000_000)
    assert log == [] and report.applied == []
    assert [r["cause"] for r in report.rejected] == [cause]
    assert report.rejected[0]["new"] == item[1] and report.rejected[0]["reason"] == item[2]


def test_a_second_correction_of_one_entry_is_rejected():
    log = []
    stub = Stub(corrections((A["key"], ["Nouvel onglet vide"], "wrong-word"), (A["key"], ["Onglet"], "grammar")))
    report = review_catalogue(job(A), stub, committer(log), 1_000_000)
    assert log == [{A["key"]: ["Nouvel onglet vide"]}]
    assert [(r["new"], r["cause"]) for r in report.rejected] == [
        (["Onglet"], "another correction already changes this entry")]


def test_a_security_correction_needs_the_back_translation_review():
    item = (S["key"], ["Coller pour {app} maintenant ?"], "wrong-word")
    log = []
    report = review_catalogue(job(S), Stub(corrections(item), verdict="different"), committer(log), 1_000_000)
    assert log == [] and "names another program" in report.rejected[0]["cause"]
    log = []
    stub = Stub(corrections(item), verdict="same")
    report = review_catalogue(job(S), stub, committer(log), 1_000_000)
    assert [t.name for t in stub.tasks] == ["catalogue-review", "review"]
    assert log == [{S["key"]: ["Coller pour {app} maintenant\u00a0?"]}]


@pytest.mark.parametrize("reply, error", [
    (lambda request: {"schema": CATALOGUE_REVIEW_RESPONSE_ID, "language": "de", "corrections": []},
     "request 1: reply language 'de' != 'fr'"),
    (lambda request: {"schema": CATALOGUE_REVIEW_RESPONSE_ID, "language": "fr", "corrections": [
        {"key": A["key"], "forms": ["x"], "reason": "taste"}]}, "request 1: reply does not match the schema"),
])
def test_a_malformed_reply_changes_nothing(reply, error):
    log = []
    report = review_catalogue(job(A), Stub(reply), committer(log), 1_000_000)
    assert log == [] and report.errors[0].startswith(error)


def test_a_backend_failure_is_reported_per_request():
    def broken(request):
        raise BackendError("HTTP 503")
    report = review_catalogue(job(A), Stub(broken), committer([]), 1_000_000)
    assert report.errors == ["request 1: backend: HTTP 503"] and report.failed


def test_an_entry_gone_before_the_merge_is_rejected_as_stale():
    def stale(accepted):
        return MergeResult(stale=list(accepted))
    report = review_catalogue(job(A), Stub(corrections((A["key"], ["Onglet neuf"], "wrong-word"))), stale,
                              1_000_000)
    assert report.rejected[0]["cause"] == "entry no longer in the catalogue"


def test_an_empty_catalogue_sends_nothing():
    stub = Stub()
    report = review_catalogue(job(), stub, committer([]), 1_000_000)
    assert stub.tasks == [] and report.requests == 0 and not report.failed


def test_an_unencodable_merge_fails_only_its_request():
    calls = []

    def commit(accepted):
        calls.append(dict(accepted))
        if A["key"] in accepted:
            raise UnicodeEncodeError("utf-8", "\ud800", 0, 1, "surrogates not allowed")
        return MergeResult(applied=list(accepted))
    stub = Stub(corrections((A["key"], ["Onglet neuf"], "wrong-word")),
                corrections((B["key"], ["À propos du terminal Tililix"], "wrong-word")))
    report = review_catalogue(job(A, B), stub, commit, 10)
    assert len(calls) == 2 and [item["key"] for item in report.applied] == [B["key"]]
    assert report.rejected[0]["key"] == A["key"] and report.rejected[0]["cause"].startswith("merge failed:")


HUMAN_AND_MACHINE = '''msgid ""
msgstr ""
"Content-Type: text/plain; charset=UTF-8\\n"
"Plural-Forms: nplurals=2; plural=(n > 1);\\n"

#. Translators: [button] Header bar. Opens a tab.
msgid "New Tab"
msgstr "Nouvel onglet"

#. Translators: [button] Header bar. Closes a tab.
msgid "Close Tab"
msgstr "Fermer l’onglet"

# tililix-mt: state=human
#. Translators: [button] Header bar. Moves a tab.
msgid "Move Tab"
msgstr "Déplacer l’onglet"

# tililix-mt: garbage
#. Translators: [button] Header bar. Pins a tab.
msgid "Pin Tab"
msgstr "Épingler l’onglet"
'''


def test_review_entries_skip_translations_not_tagged_machine(tmp_path):
    po_path = tmp_path / "fr.po"
    po_path.write_text(HUMAN_AND_MACHINE, encoding="utf-8")
    po = load_po(po_path)
    tab = po.find("New Tab")
    tab.tcomment = machine_tag("m", "2026-10-19", entry_key(None, "New Tab", None), note_hash(split_notes(tab.comment)),
                               ["Nouvel onglet"])
    plural = parse_plural_forms("nplurals=2; plural=(n > 1);")
    assert [e["msgid"] for e in review_entries(po, plural).entries] == ["New Tab"]
    assert [e["msgid"] for e in review_entries(po, plural, include_human=True).entries] == [
        "New Tab", "Close Tab", "Move Tab", "Pin Tab"]


def test_review_entries_skip_an_edit_that_kept_its_tag(tmp_path):
    po_path = tmp_path / "fr.po"
    po_path.write_text(HUMAN_AND_MACHINE, encoding="utf-8")
    po = load_po(po_path)
    plural = parse_plural_forms("nplurals=2; plural=(n > 1);")
    for msgid in ("New Tab", "Close Tab"):
        e = po.find(msgid)
        e.tcomment = machine_tag("m", "2026-10-19", entry_key(None, msgid, None), note_hash(split_notes(e.comment)),
                                 [e.msgstr])
    assert [e["msgid"] for e in review_entries(po, plural).entries] == ["New Tab", "Close Tab"]
    po.find("Close Tab").msgstr = "Clore l’onglet"
    assert [e["msgid"] for e in review_entries(po, plural).entries] == ["New Tab"]
    assert "Close Tab" in [e["msgid"] for e in review_entries(po, plural, include_human=True).entries]


def test_review_entries_keep_only_the_given_keys(tmp_path):
    po_path = tmp_path / "fr.po"
    po_path.write_text(HUMAN_AND_MACHINE, encoding="utf-8")
    po = load_po(po_path)
    plural = parse_plural_forms("nplurals=2; plural=(n > 1);")
    only = {entry_key(None, "Move Tab", None), entry_key(None, "Gone", None)}
    exported = review_entries(po, plural, include_human=True, only=only)
    assert [e["msgid"] for e in exported.entries] == ["Move Tab"]
    assert list(exported.targets) == [entry_key(None, "Move Tab", None)]
    assert review_entries(po, plural, include_human=True, only=set()).entries == []


def test_a_correction_msgfmt_rejects_fails_alone():
    from i18nlib.pofile import ToolError

    def commit(accepted):
        if A["key"] in accepted:
            raise ToolError("msgfmt failed: msgstr lacks the keyboard accelerator mark")
        return MergeResult(applied=list(accepted))
    stub = Stub(corrections((A["key"], ["Onglet neuf"], "wrong-word"),
                            (B["key"], ["À propos du terminal Tililix"], "wrong-word")))
    report = review_catalogue(job(A, B), stub, commit, 1_000_000)
    assert [item["key"] for item in report.applied] == [B["key"]]
    assert [(r["key"], r["cause"]) for r in report.rejected] == [
        (A["key"], "merge failed: msgfmt failed: msgstr lacks the keyboard accelerator mark")]
