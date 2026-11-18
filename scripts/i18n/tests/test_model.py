from i18nlib.model import entry_key, machine_tag, note_hash, out_hash, parse_tag, remove_tag, replace_tag


def test_entry_key_vectors():
    assert entry_key(None, "New Tab", None) == "20913a622bb16ad0"
    assert entry_key(None, "{n} unread notification", "{n} unread notifications") == "ddd25507f1eb2ce9"
    assert entry_key("tab-menu", "Close", None) == "84749ca7bf6b7b74"
    assert entry_key("", "New Tab", "") == entry_key(None, "New Tab", None)


def test_note_hash_depends_on_every_note():
    assert note_hash(["a"]) != note_hash(["a", "b"])
    assert len(note_hash([])) == 16


def test_out_hash_vectors():
    assert out_hash(["Nouvel onglet"]) == "8f87937f263c5399"
    assert out_hash(["{n} fichier", "{n} fichiers"]) == "b373b8565f14f863"
    assert out_hash([""]) == "e3b0c44298fc1c14"
    assert out_hash(["a", "b"]) != out_hash(["b", "a"])
    assert out_hash(["a", "b"]) != out_hash(["ab"])


def test_tag_round_trip_and_replacement():
    tag = machine_tag("anthropic/m-1", "2026-10-19", "20913a622bb16ad0", "0123456789abcdef", ["Nouvel onglet"])
    assert parse_tag(tag) == {"state": "machine", "model": "anthropic/m-1", "date": "2026-10-19",
                              "src": "20913a622bb16ad0", "note": "0123456789abcdef", "out": "8f87937f263c5399"}
    tcomment = replace_tag("keep me\ntililix-mt: state=reviewed by=ann date=2026-01-01", tag)
    assert tcomment == f"keep me\n{tag}"
    assert parse_tag(tcomment)["state"] == "machine"


def test_remove_tag_keeps_other_lines():
    assert remove_tag("keep me\ntililix-mt: state=machine out=zz\nand me") == "keep me\nand me"
    assert remove_tag("tililix-mt: garbage") == ""
    assert remove_tag(None) == ""
    assert remove_tag("no tag here") == "no tag here"


def test_malformed_or_missing_tag_is_none():
    assert parse_tag(None) is None
    assert parse_tag("just a comment") is None
    assert parse_tag("tililix-mt: state machine") is None
    assert parse_tag("tililix-mt:") is None
