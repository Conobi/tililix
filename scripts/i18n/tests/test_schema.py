import json

import jsonschema
from hypothesis import given
from hypothesis import strategies as st

from i18nlib.schema import (
    CATALOGUE_REVIEW_REQUEST, CATALOGUE_REVIEW_RESPONSE, REQUEST, RESPONSE, REVIEW_REQUEST, REVIEW_RESPONSE, Arr,
    Enum, Int, Node, Nullable, Obj, Str,
)

SHAPES = [REQUEST, RESPONSE, REVIEW_REQUEST, REVIEW_RESPONSE, CATALOGUE_REVIEW_REQUEST, CATALOGUE_REVIEW_RESPONSE]
VALID_RESPONSE = {
    "schema": "tililix-i18n-response/1", "language": "fr",
    "translations": [{"key": "abababababababab", "msgstr": ["{n} notification non lue", "{n} notifications non lues"]}],
}


def test_valid_response_passes():
    assert RESPONSE.errors(VALID_RESPONSE) == []


def test_unknown_missing_and_mistyped_fields_are_reported():
    bad = {**VALID_RESPONSE, "extra": 1, "translations": [{"key": "XYZ", "msgstr": []}]}
    del bad["language"]
    errors = RESPONSE.errors(bad)
    assert "$: unknown field 'extra'" in errors
    assert "$: missing field 'language'" in errors
    assert any("$.translations[0].key" in e for e in errors)
    assert any("$.translations[0].msgstr" in e for e in errors)


def test_generated_schema_is_strict_json_schema():
    for shape in SHAPES:
        schema = shape.json_schema()
        jsonschema.Draft202012Validator.check_schema(schema)
        assert schema["additionalProperties"] is False
        json.dumps(schema)


def valid(node: Node):
    """A strategy producing values `node` accepts."""
    if isinstance(node, Str):
        if node.pattern == "[0-9a-f]{16}":
            return st.from_regex(r"[0-9a-f]{16}", fullmatch=True)
        if node.pattern:
            return st.sampled_from(["fr", "pt_BR", "sr@latin"])
        return st.text(max_size=5)
    if isinstance(node, Int):
        return st.integers(min_value=node.minimum or 0, max_value=50)
    if isinstance(node, Enum):
        return st.sampled_from(node.values)
    if isinstance(node, Arr):
        return st.lists(valid(node.item), min_size=node.min_items, max_size=2)
    if isinstance(node, Nullable):
        return st.none() | valid(node.inner)
    if isinstance(node, Obj):
        return st.fixed_dictionaries({k: valid(v) for k, v in node.fields.items()})
    raise TypeError(node)


json_values = st.recursive(
    st.none() | st.booleans() | st.integers(-3, 3) | st.sampled_from([1.0, 1.5, -0.0]) | st.text(max_size=4),
    lambda sub: st.lists(sub, max_size=3) | st.dictionaries(st.text(max_size=6), sub, max_size=3),
    max_leaves=10,
)


def mutate(value, data):
    """Replace one random node of `value` by an arbitrary JSON value, or drop/add a key."""
    if isinstance(value, dict) and value and data.draw(st.booleans()):
        key = data.draw(st.sampled_from(sorted(value)))
        choice = data.draw(st.sampled_from(["drop", "add", "replace", "recurse"]))
        copy = dict(value)
        if choice == "drop":
            del copy[key]
        elif choice == "add":
            copy[data.draw(st.text(max_size=6))] = data.draw(json_values)
        elif choice == "replace":
            copy[key] = data.draw(json_values)
        else:
            copy[key] = mutate(copy[key], data)
        return copy
    if isinstance(value, list) and value and data.draw(st.booleans()):
        index = data.draw(st.integers(0, len(value) - 1))
        copy = list(value)
        copy[index] = mutate(copy[index], data)
        return copy
    return data.draw(json_values) if data.draw(st.booleans()) else value


@given(st.data())
def test_generated_schema_agrees_with_the_strict_validator(data):
    shape = data.draw(st.sampled_from(SHAPES))
    value = mutate(data.draw(valid(shape)), data)
    oracle = jsonschema.Draft202012Validator(shape.json_schema())
    assert oracle.is_valid(value) == (shape.errors(value) == [])


@given(st.data())
def test_valid_documents_pass_both(data):
    shape = data.draw(st.sampled_from(SHAPES))
    value = data.draw(valid(shape))
    assert shape.errors(value) == []
    assert jsonschema.Draft202012Validator(shape.json_schema()).is_valid(value)


def test_a_trailing_newline_does_not_satisfy_a_pattern():
    response = {**VALID_RESPONSE, "language": "fr\n"}
    response["translations"] = [{"key": "abababababababab\n", "msgstr": ["x"]}]
    errors = RESPONSE.errors(response)
    assert any("$.language" in e for e in errors) and any("$.translations[0].key" in e for e in errors)


def test_catalogue_review_shapes_are_distinct_from_the_security_review():
    request_id = CATALOGUE_REVIEW_REQUEST.fields["schema"].values[0]
    response_id = CATALOGUE_REVIEW_RESPONSE.fields["schema"].values[0]
    assert request_id == "tililix-i18n-catalogue-review-request/1"
    assert response_id == "tililix-i18n-catalogue-review-response/1"
    item = CATALOGUE_REVIEW_RESPONSE.fields["corrections"].item
    assert list(item.fields) == ["key", "forms", "reason"]
    assert item.fields["reason"].values == ("terminology-inconsistency", "collision", "meaning-mismatch",
                                            "wrong-word", "notes-violation", "grammar")
