"""Pseudo-locale transform: altered text, identical structure."""

import subprocess
import sys
from pathlib import Path

import polib
from hypothesis import given
from hypothesis import strategies as st

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from i18nlib.pseudo import pseudo, pseudo_catalogue, tokens  # noqa: E402


def test_accents_wrap_and_pad():
    assert pseudo("Main Menu") == "⟦Ṁåîñ Ṁéñû···⟧"


def test_brackets_style_keeps_the_letters():
    assert pseudo("Main Menu", "brackets") == "⟦Main Menu···⟧"


def test_placeholders_are_kept():
    assert pseudo("{n} tabs") == "⟦{n} ţåƀš··⟧"


def test_the_mnemonic_letter_is_kept():
    assert pseudo("_Quit") == "⟦_Qûîţ··⟧"


def test_brace_escapes_are_kept():
    assert pseudo("{{x}}") == "⟦{{ẋ}}·⟧"


def test_markup_and_entities_are_kept():
    assert pseudo("<b>Bold</b> &amp; x") == "⟦<b>Ɓöļđ</b> &amp; ẋ···⟧"


def test_edge_newlines_stay_outside_the_brackets():
    assert pseudo("\nLine\n") == "\n⟦Ļîñé··⟧\n"


def test_inner_newlines_are_kept():
    assert pseudo("a\nb") == "⟦å\nƀ·⟧"


def test_padding_uses_integer_arithmetic():
    assert pseudo("abcdefghij", "brackets") == "⟦abcdefghij···⟧"


def test_empty_and_newline_only_text_is_unchanged():
    assert pseudo("") == ""
    assert pseudo("\n") == "\n"


@given(st.text(alphabet="aZq _{}<>/&;#x\n1é", max_size=40), st.sampled_from(["accents", "brackets"]))
def test_structure_is_preserved(text, style):
    out = pseudo(text, style)
    assert tokens(out) == tokens(text)
    assert out.count("\n") == text.count("\n")
    assert out.count("_") == text.count("_")


def _pot():
    pot = polib.POFile()
    pot.metadata = {"Content-Type": "text/plain; charset=UTF-8"}
    pot.append(polib.POEntry(msgid="translator-credits", msgstr=""))
    pot.append(polib.POEntry(msgctxt="tab-menu", msgid="Close", msgstr="", occurrences=[("crates/x.rs", "3")]))
    pot.append(
        polib.POEntry(
            msgid="{n} tab", msgid_plural="{n} tabs", msgstr_plural={0: "", 1: ""}, flags=["rust-format", "fuzzy"]
        )
    )
    pot.append(polib.POEntry(msgid="Old", msgstr="", obsolete=True))
    return pot


def test_catalogue_translates_every_live_entry_but_credits():
    po = pseudo_catalogue(_pot())
    assert [e.msgid for e in po] == ["Close", "{n} tab"]
    assert po.find("Close", msgctxt="tab-menu").msgstr == pseudo("Close")
    plural = po.find("{n} tab")
    assert plural.msgstr_plural == {0: pseudo("{n} tab"), 1: pseudo("{n} tabs")}
    assert plural.flags == ["rust-format"]
    assert po.metadata["Language"] == "en@pseudo"
    assert po.metadata["Plural-Forms"] == "nplurals=2; plural=(n != 1);"


def test_catalogue_passes_msgfmt_check(tmp_path):
    path = tmp_path / "en@pseudo.po"
    pseudo_catalogue(_pot()).save(str(path))
    proc = subprocess.run(
        ["msgfmt", "-c", "--check-accelerators=_", "-o", str(tmp_path / "x.mo"), str(path)],
        capture_output=True, text=True, env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
    )
    assert proc.returncode == 0, proc.stderr
