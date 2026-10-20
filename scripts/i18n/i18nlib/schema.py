"""Request, response, security-review and catalogue-review shapes, declared once.

Each node both validates a decoded JSON value (strictly: every field required,
no unknown field) and renders itself as JSON Schema, so the validator and the
schema sent to providers with structured output cannot drift apart.
"""

import re
from dataclasses import dataclass

from .codes import CODE_PATTERN
from .notes import FLAGS, KINDS

FORMALITIES = ("formal", "informal", "impersonal", "neutral")
REQUEST_ID = "tililix-i18n-request/1"
RESPONSE_ID = "tililix-i18n-response/1"
REVIEW_REQUEST_ID = "tililix-i18n-review-request/1"
REVIEW_RESPONSE_ID = "tililix-i18n-review-response/1"
VERDICTS = ("same", "different", "unsure")
CATALOGUE_REVIEW_REQUEST_ID = "tililix-i18n-catalogue-review-request/1"
CATALOGUE_REVIEW_RESPONSE_ID = "tililix-i18n-catalogue-review-response/1"
CORRECTION_REASONS = ("terminology-inconsistency", "collision", "meaning-mismatch", "wrong-word",
                      "notes-violation", "grammar")
_MAX_ERRORS = 20


class Node:
    """A schema node: `errors` walks a value, `json_schema` renders the node."""

    def errors(self, value, path: str = "$") -> list[str]:
        """Problems with `value` as `path: message` lines; empty when it is valid."""
        raise NotImplementedError

    def json_schema(self) -> dict:
        """This node as JSON Schema (draft 2020-12 subset providers accept)."""
        raise NotImplementedError


@dataclass(frozen=True)
class Str(Node):
    """A string, optionally matching `pattern` as a whole.

    The pattern is written unanchored; Python checks it with fullmatch and the
    JSON Schema gets `^(?:…)$`, which in ECMA-262 also ends only at the end of
    the string (Python's `$` would accept a trailing newline).
    """

    pattern: str | None = None

    def errors(self, value, path="$"):
        """Problems with `value` as `path: message` lines; empty when it is valid."""
        if not isinstance(value, str):
            return [f"{path}: expected a string"]
        if self.pattern and not re.fullmatch(self.pattern, value):
            return [f"{path}: does not match {self.pattern}"]
        return []

    def json_schema(self):
        """This node as JSON Schema (draft 2020-12 subset providers accept)."""
        return {"type": "string", **({"pattern": f"^(?:{self.pattern})$"} if self.pattern else {})}


@dataclass(frozen=True)
class Int(Node):
    """An integer (JSON Schema also accepts 1.0) not below `minimum`."""

    minimum: int | None = None

    def errors(self, value, path="$"):
        """Problems with `value` as `path: message` lines; empty when it is valid."""
        is_int = (isinstance(value, int) and not isinstance(value, bool)) or (
            isinstance(value, float) and value.is_integer()
        )
        if not is_int:
            return [f"{path}: expected an integer"]
        if self.minimum is not None and value < self.minimum:
            return [f"{path}: below {self.minimum}"]
        return []

    def json_schema(self):
        """This node as JSON Schema (draft 2020-12 subset providers accept)."""
        return {"type": "integer", **({"minimum": self.minimum} if self.minimum is not None else {})}


@dataclass(frozen=True)
class Enum(Node):
    """One of a fixed set of strings."""

    values: tuple[str, ...]

    def errors(self, value, path="$"):
        """Problems with `value` as `path: message` lines; empty when it is valid."""
        if not isinstance(value, str) or value not in self.values:
            return [f"{path}: expected one of {list(self.values)}"]
        return []

    def json_schema(self):
        """This node as JSON Schema (draft 2020-12 subset providers accept)."""
        return {"type": "string", "enum": list(self.values)}


def Const(value: str) -> Enum:
    """A single allowed string (rendered as a one-value enum for provider support)."""
    return Enum((value,))


@dataclass(frozen=True)
class Arr(Node):
    """A list of `item`s, at least `min_items` long."""

    item: Node
    min_items: int = 0

    def errors(self, value, path="$"):
        """Problems with `value` as `path: message` lines; empty when it is valid."""
        if not isinstance(value, list):
            return [f"{path}: expected an array"]
        if len(value) < self.min_items:
            return [f"{path}: fewer than {self.min_items} items"]
        found = []
        for index, element in enumerate(value):
            found.extend(self.item.errors(element, f"{path}[{index}]"))
            if len(found) >= _MAX_ERRORS:
                break
        return found

    def json_schema(self):
        """This node as JSON Schema (draft 2020-12 subset providers accept)."""
        schema = {"type": "array", "items": self.item.json_schema()}
        return {**schema, "minItems": self.min_items} if self.min_items else schema


@dataclass(frozen=True)
class Nullable(Node):
    """`inner` or JSON null."""

    inner: Node

    def errors(self, value, path="$"):
        """Problems with `value` as `path: message` lines; empty when it is valid."""
        return [] if value is None else self.inner.errors(value, path)

    def json_schema(self):
        """This node as JSON Schema (draft 2020-12 subset providers accept)."""
        return {"anyOf": [self.inner.json_schema(), {"type": "null"}]}


class Obj(Node):
    """An object whose fields are all required and which allows no other field."""

    def __init__(self, **fields: Node):
        """Fields in declaration order; all are required."""
        self.fields = fields

    def errors(self, value, path="$"):
        """Problems with `value` as `path: message` lines; empty when it is valid."""
        if not isinstance(value, dict):
            return [f"{path}: expected an object"]
        found = [f"{path}: unknown field {key!r}" for key in value if key not in self.fields]
        for key, node in self.fields.items():
            if key not in value:
                found.append(f"{path}: missing field {key!r}")
            else:
                found.extend(node.errors(value[key], f"{path}.{key}"))
            if len(found) >= _MAX_ERRORS:
                break
        return found

    def json_schema(self):
        """This node as JSON Schema (draft 2020-12 subset providers accept)."""
        return {
            "type": "object",
            "properties": {key: node.json_schema() for key, node in self.fields.items()},
            "required": list(self.fields),
            "additionalProperties": False,
        }


CODE = Str(pattern=CODE_PATTERN)
KEY = Str(pattern="[0-9a-f]{16}")
_PARSED_NOTE_FIELDS = dict(
    kind=Enum(KINDS),
    flags=Arr(Enum(FLAGS)),
    location=Str(),
    purpose=Str(),
    placeholders=Arr(Obj(name=Str(), meaning=Str(), example=Nullable(Str()))),
    max_chars=Nullable(Int(minimum=1)),
)
NOTE = Obj(**_PARSED_NOTE_FIELDS, raw=Str())
# A note without its source text, which repeats the parsed fields (catalogue reviews send every note).
PARSED_NOTE = Obj(**_PARSED_NOTE_FIELDS)
PLURAL_SLOTS = Nullable(Arr(Obj(index=Int(minimum=0), sample_n=Arr(Int(minimum=0), min_items=1))))
GLOSSARY = Arr(Obj(source=Str(), target=Str()))
ENTRY = Obj(
    key=KEY,
    msgctxt=Nullable(Str()),
    msgid=Str(),
    msgid_plural=Nullable(Str()),
    notes=Arr(NOTE),
    locations=Arr(Str()),
    placeholders=Arr(Str()),
    plural_slots=PLURAL_SLOTS,
    previous=Nullable(Obj(msgid=Str(), msgid_plural=Nullable(Str()), msgstr=Arr(Str()))),
    references=Arr(Obj(domain=Str(), msgid=Str(), msgstr=Str())),
    feedback=Arr(Str()),
)
LANGUAGE = Obj(
    code=CODE,
    name=Str(),
    formality=Enum(FORMALITIES),
    direction=Enum(("ltr", "rtl")),
    confidence=Enum(("normal", "low")),
    plural_forms=Str(),
    nplurals=Int(minimum=1),
    notes=Str(),
)
REQUEST = Obj(
    schema=Const(REQUEST_ID),
    language=LANGUAGE,
    style_guide=Str(),
    glossary=GLOSSARY,
    do_not_translate=Arr(Str()),
    already_used=Arr(Obj(msgctxt=Nullable(Str()), msgid=Str(), msgstr=Arr(Str()))),
    entries=Arr(ENTRY),
)
RESPONSE = Obj(
    schema=Const(RESPONSE_ID),
    language=CODE,
    translations=Arr(Obj(key=KEY, msgstr=Arr(Str(), min_items=1))),
)
REVIEW_REQUEST = Obj(
    schema=Const(REVIEW_REQUEST_ID),
    language=Obj(code=CODE, name=Str()),
    entries=Arr(Obj(key=KEY, msgid=Str(), msgid_plural=Nullable(Str()), msgstr=Arr(Str()), notes=Arr(NOTE))),
)
REVIEW_RESPONSE = Obj(
    schema=Const(REVIEW_RESPONSE_ID),
    language=CODE,
    reviews=Arr(Obj(key=KEY, back_translation=Arr(Str()), verdict=Enum(VERDICTS), difference=Str())),
)
# The whole translated catalogue of one language (or one part of it), checked at once.
CATALOGUE_REVIEW_REQUEST = Obj(
    schema=Const(CATALOGUE_REVIEW_REQUEST_ID),
    language=LANGUAGE,
    style_guide=Str(),
    glossary=GLOSSARY,
    do_not_translate=Arr(Str()),
    entries=Arr(Obj(key=KEY, msgctxt=Nullable(Str()), msgid=Str(), msgid_plural=Nullable(Str()),
                    notes=Arr(PARSED_NOTE), plural_slots=PLURAL_SLOTS, msgstr=Arr(Str()))),
)
# Only the entries the model would change: every form of the corrected translation, and why.
CATALOGUE_REVIEW_RESPONSE = Obj(
    schema=Const(CATALOGUE_REVIEW_RESPONSE_ID),
    language=CODE,
    corrections=Arr(Obj(key=KEY, forms=Arr(Str(), min_items=1), reason=Enum(CORRECTION_REASONS))),
)
