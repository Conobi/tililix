from i18nlib.markup import markup_tags


def test_tags_with_attributes_are_compared_as_a_multiset():
    a = markup_tags('<b>Gras</b> et <span weight="bold" size="large">x</span>')
    b = markup_tags('<span size="large" weight="bold">y</span> <b>z</b>')
    assert a == b


def test_attribute_values_matter():
    assert markup_tags('<span color="red">x</span>') != markup_tags('<span color="blue">x</span>')


def test_malformed_markup_is_none():
    assert markup_tags("<b>x</i>") is None
    assert markup_tags("a & b") is None
    assert markup_tags("&nbsp;") is None
    assert markup_tags("<!DOCTYPE x [<!ENTITY a 'b'>]>") is None


def test_plain_text_and_entities():
    assert markup_tags("a &amp; b &lt;3") == {}
