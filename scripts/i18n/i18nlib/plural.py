"""Plural-Forms parsing and evaluation without `eval`.

A recursive-descent parser for gettext's expression grammar (`n`, integers,
`! % * / + - < <= > >= == != && || ?: ( )`), evaluated in wrapping u64 like
glibc; division by zero is an error. `sample_slots` picks the `n` values the
prompt shows for each plural slot.

Headers come from po files and languages.toml, so input is bounded before it
reaches the recursive parser: real headers stay under 200 characters and a
few levels of nesting.
"""

import re
from dataclasses import dataclass

U64 = (1 << 64) - 1
SAMPLE_CANDIDATES = (*range(1, 1001), 0, 1_000_000)
MAX_HEADER = 512  # also bounds the AST depth `evaluate` recurses through
MAX_DEPTH = 32  # nested `( )`, `!` and `?:`
_MAX_DIGITS = len(str(U64))
_HEADER_RE = re.compile(r"\s*nplurals\s*=\s*(\d+)\s*;\s*plural\s*=\s*(.+?)\s*;?\s*")
_TOKEN_RE = re.compile(r"\s*(?:(\d+)|(n)|(&&|\|\||==|!=|<=|>=|[!%*/+\-<>?:()]))")
_BINARY = (  # lowest to highest precedence, all left-associative
    ("||",),
    ("&&",),
    ("==", "!="),
    ("<", ">", "<=", ">="),
    ("+", "-"),
    ("*", "/", "%"),
)


class PluralError(ValueError):
    """A Plural-Forms value that cannot be parsed or evaluated."""


@dataclass(frozen=True)
class PluralForms:
    """A parsed `Plural-Forms` header; `expr` is the AST `evaluate` walks."""

    nplurals: int
    source: str
    expr: tuple

    def slot(self, n: int) -> int:
        """The msgstr index glibc picks for `n`; raises if it is out of range."""
        value = evaluate(self.expr, n)
        if value >= self.nplurals:
            raise PluralError(f"plural({n}) = {value}, but nplurals = {self.nplurals}")
        return value


def _tokenize(text: str) -> list[tuple[str, str]]:
    """Split an expression into (kind, text) tokens; refuses anything outside the grammar."""
    tokens, pos = [], 0
    text = text.rstrip()
    while pos < len(text):
        match = _TOKEN_RE.match(text, pos)
        if not match:
            raise PluralError(f"unexpected character at {pos}: {text[pos:pos + 10]!r}")
        number, var, op = match.groups()
        if number is not None:
            if len(number.lstrip("0")) > _MAX_DIGITS or int(number) > U64:
                raise PluralError(f"integer too large: {number}")
            tokens.append(("num", number))
        elif var:
            tokens.append(("n", var))
        else:
            tokens.append(("op", op))
        pos = match.end()
    return tokens


class _Parser:
    """Recursive descent over gettext's precedence levels (`?:` lowest, `!` highest)."""
    def __init__(self, tokens: list[tuple[str, str]]):
        """Starts at the first token."""
        self.tokens, self.pos, self.depth = tokens, 0, 0

    def nest(self) -> None:
        """Count one more level of nesting; refuse past MAX_DEPTH."""
        self.depth += 1
        if self.depth > MAX_DEPTH:
            raise PluralError(f"plural expression nested deeper than {MAX_DEPTH}")

    def peek(self) -> str | None:
        """The next token's text, or None at the end."""
        return self.tokens[self.pos][1] if self.pos < len(self.tokens) else None

    def take(self, expected: str | None = None) -> tuple[str, str]:
        """Consume the next token, checking it equals operator `expected` when given."""
        if self.pos >= len(self.tokens):
            raise PluralError("unexpected end of expression")
        token = self.tokens[self.pos]
        if expected is not None and token != ("op", expected):
            raise PluralError(f"expected {expected!r}, found {token[1]!r}")
        self.pos += 1
        return token

    def ternary(self) -> tuple:
        """`cond ? a : b`, right-associative."""
        cond = self.binary(0)
        if self.peek() == "?" and self.tokens[self.pos][0] == "op":
            self.take("?")
            self.nest()
            then = self.ternary()
            self.take(":")
            node = ("?:", cond, then, self.ternary())
            self.depth -= 1
            return node
        return cond

    def binary(self, level: int) -> tuple:
        """Left-associative operators of precedence `level` and above."""
        if level == len(_BINARY):
            return self.unary()
        node = self.binary(level + 1)
        while self.pos < len(self.tokens) and self.tokens[self.pos] in {("op", o) for o in _BINARY[level]}:
            op = self.take()[1]
            node = (op, node, self.binary(level + 1))
        return node

    def unary(self) -> tuple:
        """`!x`, a number, `n`, or a parenthesised expression."""
        if self.pos < len(self.tokens) and self.tokens[self.pos] == ("op", "!"):
            self.take()
            self.nest()
            node = ("!", self.unary())
            self.depth -= 1
            return node
        kind, value = self.take()
        if kind == "num":
            return ("num", int(value))
        if kind == "n":
            return ("n",)
        if value == "(":
            self.nest()
            node = self.ternary()
            self.take(")")
            self.depth -= 1
            return node
        raise PluralError(f"unexpected {value!r}")


def parse_expression(text: str) -> tuple:
    """Parse a plural expression of at most MAX_HEADER characters into a nested-tuple AST."""
    if len(text) > MAX_HEADER:
        raise PluralError(f"plural expression longer than {MAX_HEADER} characters")
    parser = _Parser(_tokenize(text))
    node = parser.ternary()
    if parser.pos != len(parser.tokens):
        raise PluralError(f"trailing input after {parser.tokens[parser.pos - 1][1]!r}")
    return node


def evaluate(node: tuple, n: int) -> int:
    """Evaluate an AST for `n` in wrapping u64 with C short-circuit rules."""
    op = node[0]
    if op == "n":
        return n & U64
    if op == "num":
        return node[1]
    if op == "!":
        return int(evaluate(node[1], n) == 0)
    if op == "?:":
        return evaluate(node[2] if evaluate(node[1], n) else node[3], n)
    if op == "&&":
        return int(bool(evaluate(node[1], n)) and bool(evaluate(node[2], n)))
    if op == "||":
        return int(bool(evaluate(node[1], n)) or bool(evaluate(node[2], n)))
    a, b = evaluate(node[1], n), evaluate(node[2], n)
    if op in ("/", "%") and b == 0:
        raise PluralError("division by zero in plural expression")
    match op:
        case "+": return (a + b) & U64
        case "-": return (a - b) & U64
        case "*": return (a * b) & U64
        case "/": return a // b
        case "%": return a % b
        case "<": return int(a < b)
        case ">": return int(a > b)
        case "<=": return int(a <= b)
        case ">=": return int(a >= b)
        case "==": return int(a == b)
        case "!=": return int(a != b)
    raise PluralError(f"unknown operator {op!r}")


def parse_plural_forms(header: str | None) -> PluralForms:
    """Parse a `Plural-Forms` header value such as `nplurals=2; plural=(n > 1);`."""
    if header is not None and len(header) > MAX_HEADER:
        raise PluralError(f"Plural-Forms longer than {MAX_HEADER} characters")
    match = _HEADER_RE.fullmatch(header or "")
    if not match or len(match.group(1)) > 2:
        raise PluralError(f"unparsable Plural-Forms {header!r}")
    nplurals = int(match.group(1))
    if not 1 <= nplurals <= 10:
        raise PluralError(f"nplurals out of range: {nplurals}")
    return PluralForms(nplurals, header.strip(), parse_expression(match.group(2)))


def sample_slots(forms: PluralForms) -> list[list[int]]:
    """Up to three `n` per slot, taken in `1..=1000, 0, 10**6` order, then sorted.

    A one-element list means exactly one candidate maps to that slot, the only
    case where a translation may omit `{n}`. A slot no candidate reaches is a
    configuration error.
    """
    slots: list[list[int]] = [[] for _ in range(forms.nplurals)]
    for n in SAMPLE_CANDIDATES:
        bucket = slots[forms.slot(n)]
        if len(bucket) < 3:
            bucket.append(n)
    for index, bucket in enumerate(slots):
        if not bucket:
            raise PluralError(f"no n in 0..=1000 or 10**6 selects plural slot {index}")
        bucket.sort()
    return slots
