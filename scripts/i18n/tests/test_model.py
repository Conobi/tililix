from i18nlib.model import entry_key, machine_tag, note_hash, parse_tag, replace_tag


def test_entry_key_vectors():
    assert entry_key(None, "New Tab", None) == "20913a622bb16ad0"
    assert entry_key(None, "{n} unread notification", "{n} unread notifications") == "ddd25507f1eb2ce9"
    assert entry_key("tab-menu", "Close", None) == "84749ca7bf6b7b74"
    assert entry_key("", "New Tab", "") == entry_key(None, "New Tab", None)


def test_note_hash_depends_on_every_note():
    assert note_hash(["a"]) != note_hash(["a", "b"])
    assert len(note_hash([])) == 16


def test_tag_round_trip_and_replacement():
    tag = machine_tag("anthropic/m-1", "2026-10-19", "20913a622bb16ad0", "0123456789abcdef")
    assert parse_tag(tag) == {"state": "machine", "model": "anthropic/m-1", "date": "2026-10-19",
                              "src": "20913a622bb16ad0", "note": "0123456789abcdef"}
    tcomment = replace_tag("keep me\ntililix-mt: state=reviewed by=ann date=2026-01-01", tag)
    assert tcomment == f"keep me\n{tag}"
    assert parse_tag(tcomment)["state"] == "machine"


def test_malformed_or_missing_tag_is_none():
    assert parse_tag(None) is None
    assert parse_tag("just a comment") is None
    assert parse_tag("tililix-mt: state machine") is None
    assert parse_tag("tililix-mt:") is None
