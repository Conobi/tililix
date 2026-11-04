from i18nlib.backends import BackendError
from i18nlib.export import Export, Target
from i18nlib.languages import Language
from i18nlib.merge import MergeResult
from i18nlib.pipeline import Job, Options, run_language
from i18nlib.validate import Policy
from rule_fixtures import APP, TAB, Fixture

FR = Language("fr", "French", "formal", "normal", "ltr", "", 2.0, False, "", ())
BASE = {"schema": "tililix-i18n-request/1", "language": {"code": "fr", "name": "French", "nplurals": 2}}


class Stub:
    """Answers translate calls from a list of handlers (request → reply), recording requests."""

    def __init__(self, *handlers, verdict="same"):
        self.handlers, self.requests = list(handlers), []
        self.verdicts = [verdict] if isinstance(verdict, str) else list(verdict)

    def call(self, task):
        """Reviews answer the next verdict (the last one repeats) for every entry,
        back-translating as "Back: <msgstr>"; translate calls pop the next handler."""
        if task.name == "review":
            self.requests.append(("review", task.payload))
            verdict = self.verdicts.pop(0) if len(self.verdicts) > 1 else self.verdicts[0]
            return {"schema": "tililix-i18n-review-response/1", "language": "fr", "reviews": [
                {"key": e["key"], "back_translation": [f"Back: {m}" for m in e["msgstr"]], "verdict": verdict,
                 "difference": "" if verdict == "same" else "names another program"}
                for e in task.payload["entries"]]}
        self.requests.append(("translate", task.payload))
        return self.handlers.pop(0)(task.payload)


def ok(prefix="≈ "):
    """A handler translating every entry as `prefix + msgid`."""
    def handler(request):
        return {"schema": "tililix-i18n-response/1", "language": "fr", "translations": [
            {"key": e["key"], "msgstr": [prefix + e["msgid"]]} for e in request["entries"]]}
    return handler


def job(*fixtures):
    """A French Job exporting `fixtures`, with Tililix as do-not-translate."""
    entries = [f.entry() for f in fixtures]
    targets = {e["key"]: Target(e["key"], None, e["msgid"], None, "n") for e in entries}
    return Job(FR, Policy("fr", 2, ("Tililix",)), BASE, Export(entries, targets))


def committer(log):
    """A commit callback that applies everything and records each accepted batch in `log`."""
    def commit(accepted):
        log.append(dict(accepted))
        return MergeResult(applied=list(accepted))
    return commit


A = Fixture("a", "fr", "New Tab", TAB, [])
B = Fixture("b", "fr", "About Tililix", "Translators: [menu-item] Main menu. Opens About.", [])
S = Fixture("s", "fr", "Paste for {app}?", APP.replace("[dialog-heading]", "[dialog-heading, security]"), [],
            flags=["rust-format"])


def test_all_accepted_in_one_batch():
    commits = []
    report = run_language(job(A, B), Stub(ok()), Options(), committer(commits))
    assert len(commits) == 1 and report.translated == list(commits[0]) and not report.untranslated


def test_rejected_entry_is_retried_alone_with_feedback():
    def drop_name(request):
        reply = ok()(request)
        for t in reply["translations"]:
            t["msgstr"] = [t["msgstr"][0].replace("Tililix", "Tililique")]
        return reply
    stub, commits = Stub(drop_name, ok()), []
    report = run_language(job(A, B), stub, Options(retries=1), committer(commits))
    second = stub.requests[1][1]
    assert [e["msgid"] for e in second["entries"]] == ["About Tililix"]
    assert any("Tililix" in f for f in second["entries"][0]["feedback"])
    assert not report.untranslated and len(report.translated) == 2


def test_failures_after_retries_are_reported_untranslated():
    def broken(request):
        raise BackendError("HTTP 503")
    report = run_language(job(A), Stub(broken, broken, broken), Options(retries=2), committer([]))
    assert report.untranslated[A.entry()["key"]] == {
        "msgid": "New Tab", "reasons": ["backend: HTTP 503"], "rejected": None, "back_translation": None}


def test_a_backend_failure_is_retried_without_feedback_to_the_model():
    def truncated(request):
        raise BackendError("reply truncated (finish_reason 'length'; content array ['thinking'])")
    stub, commits = Stub(truncated, ok()), []
    report = run_language(job(A), stub, Options(retries=1), committer(commits))
    assert stub.requests[1][1]["entries"][0]["feedback"] == []
    assert report.translated == [A.entry()["key"]] and not report.untranslated


def test_batch_size_halves_on_retry():
    def missing_all(request):
        return {"schema": "tililix-i18n-response/1", "language": "fr", "translations": []}
    entries = [Fixture(str(i), "fr", f"Tab {chr(65 + i)}", TAB, []) for i in range(4)]
    stub = Stub(*[missing_all] * 7)
    run_language(job(*entries), stub, Options(batch_size=4, retries=2), committer([]))
    assert [len(r[1]["entries"]) for r in stub.requests] == [4, 2, 2, 1, 1, 1, 1]


def test_security_entry_rejected_by_review_stays_english():
    commits = []
    report = run_language(job(A, S), Stub(ok(), ok(), ok(), verdict="different"), Options(), committer(commits))
    s_key = S.entry()["key"]
    assert all(s_key not in c for c in commits)
    item = report.untranslated[s_key]
    assert "different" in item["reasons"][0] and "names another program" in item["reasons"][0]
    assert item["rejected"] == ["≈ Paste for {app}\u00a0?"] and item["back_translation"] == ["Back: ≈ Paste for {app}\u00a0?"]


def test_security_rejection_is_retried_with_the_back_translation_as_feedback():
    commits = []
    stub = Stub(ok(), ok(), verdict=["different", "same"])
    report = run_language(job(S), stub, Options(retries=1), committer(commits))
    retry = [p for name, p in stub.requests if name == "translate"][1]
    feedback = " ".join(retry["entries"][0]["feedback"])
    assert "names another program" in feedback and "≈ Paste for {app}\u00a0?" in feedback
    assert "Back: ≈ Paste for {app}\u00a0?" in feedback
    assert report.translated == [S.entry()["key"]] and not report.untranslated


def test_feedback_quotes_the_rejected_answer():
    def drop_name(request):
        reply = ok()(request)
        reply["translations"][0]["msgstr"] = ["À propos de Tililique"]
        return reply
    stub = Stub(drop_name, drop_name)
    report = run_language(job(B), stub, Options(retries=1), committer([]))
    feedback = stub.requests[1][1]["entries"][0]["feedback"]
    assert 'previous answer (rejected): ["À propos de Tililique"]' in feedback
    item = report.untranslated[B.entry()["key"]]
    assert item["rejected"] == ["À propos de Tililique"] and item["back_translation"] is None


def test_warnings_of_a_rejected_attempt_do_not_outlive_the_accepted_one():
    long = Fixture("long", "fr", "Paste the clipboard", "Translators: [button] Header bar. Pastes.", [])

    def bad_with_warning(request):
        return {"schema": "tililix-i18n-response/1", "language": "fr", "translations": [
            {"key": request["entries"][0]["key"], "msgstr": ["Coller le presse-papiers avec sudo maintenant"]}]}
    stub = Stub(bad_with_warning, ok())
    report = run_language(job(long), stub, Options(retries=1), committer([]))
    assert report.translated == [long.entry()["key"]] and report.warnings == {}


def test_security_entry_accepted_when_review_agrees():
    commits = []
    stub = Stub(ok(), verdict="same")
    run_language(job(S), stub, Options(), committer(commits))
    assert stub.requests[1][0] == "review" and S.entry()["key"] in commits[0]


def test_merge_failure_retries_the_batch():
    calls = []

    def flaky(accepted):
        calls.append(accepted)
        if len(calls) == 1:
            raise OSError("disk full")
        return MergeResult(applied=list(accepted))
    report = run_language(job(A), Stub(ok(), ok()), Options(retries=1), flaky)
    assert len(calls) == 2 and report.translated == [A.entry()["key"]]


def test_later_batches_see_earlier_translations_and_collisions_are_reported():
    pink = Fixture("p", "fr", "Pink", "Translators: [menu-item] Colour menu. Picks pink.", [])
    rose = Fixture("r", "fr", "Rose", "Translators: [menu-item] Colour menu. Picks rose.", [])
    other = Fixture("o", "fr", "Pink Tab", TAB, [])

    def rose_for_all(request):
        return {"schema": "tililix-i18n-response/1", "language": "fr", "translations": [
            {"key": e["key"], "msgstr": ["Rose" if e["msgid"] != "Pink Tab" else "Onglet rose"]}
            for e in request["entries"]]}
    stub = Stub(rose_for_all, rose_for_all, rose_for_all)
    report = run_language(job(pink, rose, other), stub, Options(batch_size=1), committer([]))
    third = stub.requests[2][1]
    assert {"msgctxt": None, "msgid": "Pink", "msgstr": ["Rose"]} in third["already_used"]
    assert "same translation as 'Rose'" in report.warnings[pink.entry()["key"]]["messages"][-1]
    assert other.entry()["key"] not in report.warnings


def _unencodable_for(key):
    """A commit callback that fails like `write_text` on a lone surrogate for `key`'s batch."""
    calls = []

    def commit(accepted):
        calls.append(dict(accepted))
        if key in accepted:
            raise UnicodeEncodeError("utf-8", "\ud800", 0, 1, "surrogates not allowed")
        return MergeResult(applied=list(accepted))
    return commit, calls


def test_an_unencodable_merge_fails_only_its_batch():
    a, b = A.entry()["key"], B.entry()["key"]
    commit, calls = _unencodable_for(a)
    report = run_language(job(A, B), Stub(ok(), ok()), Options(batch_size=1, retries=0), commit)
    assert len(calls) == 2 and report.translated == [b]
    assert report.untranslated[a]["reasons"][0].startswith("merge failed:")


def test_a_rejected_lone_surrogate_is_fed_back_as_encodable_text():
    from i18nlib.prompt import stdin_text

    def surrogate(request):
        reply = ok()(request)
        reply["translations"][0]["msgstr"] = ["Nouvel onglet \ud800"]
        return reply
    stub = Stub(surrogate, ok())
    run_language(job(A), stub, Options(retries=1), committer([]))
    retry = stub.requests[1][1]
    assert any("\\ud800" in f for f in retry["entries"][0]["feedback"])
    for mode in ("prompt", "request-json"):
        stdin_text(mode, "Translate.", retry).encode("utf-8")


def test_a_merge_msgfmt_rejects_fails_only_the_offending_entries():
    from i18nlib.pofile import ToolError
    a, b, s = A.entry()["key"], B.entry()["key"], S.entry()["key"]
    calls = []

    def commit(accepted):
        calls.append(sorted(accepted))
        if a in accepted:
            raise ToolError("msgfmt failed: msgstr lacks the keyboard accelerator mark")
        return MergeResult(applied=list(accepted))
    report = run_language(job(A, B, S), Stub(ok()), Options(retries=0), commit)
    assert sorted(report.translated) == sorted([b, s]) and list(report.untranslated) == [a]
    assert report.untranslated[a]["reasons"] == ["merge failed: msgfmt failed: msgstr lacks the keyboard accelerator mark"]
    assert report.untranslated[a]["rejected"] == ["≈ New Tab"]
    assert len(calls) <= 5


def test_a_disk_failure_still_fails_the_whole_batch_at_once():
    calls = []

    def commit(accepted):
        calls.append(accepted)
        raise OSError("disk full")
    report = run_language(job(A, B), Stub(ok()), Options(retries=0), commit)
    assert len(calls) == 1 and len(report.untranslated) == 2
