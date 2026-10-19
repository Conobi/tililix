"""Pango-markup well-formedness and tag comparison for `markup`-flagged entries."""

import xml.etree.ElementTree as ET
from collections import Counter


def markup_tags(text: str) -> Counter | None:
    """Multiset of (tag, sorted attributes) in `text`, or None if it is not
    well-formed markup. The fragment is wrapped in one element, so no DTD (and
    no entity expansion beyond XML's five) can occur."""
    try:
        root = ET.fromstring(f"<markup>{text}</markup>")
    except ET.ParseError:
        return None
    return Counter((el.tag, tuple(sorted(el.attrib.items()))) for el in root.iter() if el is not root)
