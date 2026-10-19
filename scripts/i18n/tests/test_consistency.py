from i18nlib.consistency import already_used, collisions, surface

MENU = [{"kind": "menu-item", "location": "Colour menu", "flags": []}]


def known(msgid, msgstr, ctxt=None, where="[menu-item] Colour menu.", key=None):
    return {"key": key, "msgctxt": ctxt, "msgid": msgid, "msgstr": [msgstr], "surface": where}


def request_entry(msgid, ctxt=None):
    return {"msgctxt": ctxt, "msgid": msgid, "msgid_plural": None}


def test_surface_is_the_first_note_kind_and_location():
    assert surface(MENU) == "[menu-item] Colour menu."
    assert surface([]) is None


def test_already_used_lists_identical_msgids_then_related_short_strings():
    memory = [
        known("Long sentence about closing the current tab now", "Phrase longue"),
        known("New Tab", "Nouvel onglet", ctxt="header-bar"),
        known("Close Window", "Fermer la fenêtre"),
        known("Next Tab", "Onglet suivant"),
        known("Pink", "Rose"),
    ]
    used = already_used(memory, [request_entry("New Tab", "main-menu"), request_entry("Close Tab")])
    assert used == [
        {"msgctxt": "header-bar", "msgid": "New Tab", "msgstr": ["Nouvel onglet"]},
        {"msgctxt": None, "msgid": "Close Window", "msgstr": ["Fermer la fenêtre"]},
        {"msgctxt": None, "msgid": "Next Tab", "msgstr": ["Onglet suivant"]},
    ]


def test_already_used_is_capped_and_deduplicated():
    memory = [known(f"Tab {i}", f"Onglet {i}") for i in range(50)] + [known("Tab 1", "Onglet 1", ctxt="x")]
    used = already_used(memory, [request_entry("Tab 1")], limit=5)
    assert len(used) == 5 and used[0]["msgid"] == "Tab 1"
    assert len({(u["msgid"], tuple(u["msgstr"])) for u in used}) == 5


def test_collisions_warn_on_distinct_msgids_with_one_translation_in_a_surface():
    items = [
        known("Pink", "Rose", key="k1"), known("Rose", "rose", key="k2"),
        known("Red", "Rouge", key="k3"),
        known("Pink", "Rose", ctxt="other", key="k4"),
        known("Rose", "Rose", where="[label] Elsewhere.", key="k5"),
        known("Magenta", "Rose"),
    ]
    found = collisions(items)
    assert set(found) == {"k1", "k2", "k4"}
    assert found["k2"] == ["same translation as 'Magenta', 'Pink' in [menu-item] Colour menu."]
