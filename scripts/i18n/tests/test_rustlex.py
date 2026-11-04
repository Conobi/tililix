from i18nlib.rustlex import cfg_test_ranges, code, tokenize, walk


def strings(src: str) -> list[str]:
    return [t.value for t in tokenize(src) if t.kind == "str"]


def test_raw_byte_and_escaped_strings_decode():
    src = r"""let a = r#"say "hi""#; let b = b"x\n"; let c = "a\"b\u{2026}"; let d = "x\
        y";"""
    assert strings(src) == ['say "hi"', "x\n", 'a"b…', "xy"]


def test_nested_block_comment_hides_strings():
    assert strings('/* a /* "no" */ "still no" */ let x = "yes";') == ["yes"]


def test_char_literals_and_lifetimes_do_not_open_strings():
    toks = tokenize(
        "fn f<'a>(x: &'a str) -> char { let q = '\"'; let s = \"ok\"; 'x' }"
    )
    assert [t.kind for t in toks if t.kind in ("lifetime", "char", "str")] == [
        "lifetime",
        "lifetime",
        "char",
        "str",
        "char",
    ]


def test_frames_name_callee_macro_method_and_attribute():
    located = walk(tokenize('#[error("e")] x.expect("m"); warn!("w"); gettext("g");'))
    by_value = {l.token.value: l.frames[-1] for l in located if l.token.kind == "str"}
    assert by_value["e"].callee == "error" and by_value["e"].attribute
    assert by_value["m"].callee == "expect" and by_value["m"].method
    assert by_value["w"].callee == "warn" and by_value["w"].macro
    assert by_value["g"].callee == "gettext" and not by_value["g"].macro


def test_enum_body_frame_carries_the_item_name():
    located = walk(tokenize('enum Oops { #[error("bad")] Bad }'))
    s = next(l for l in located if l.token.kind == "str")
    assert s.frames[0].item_kind == "enum" and s.frames[0].item == "Oops"


def test_cfg_test_items_are_ranged_but_cfg_not_test_is_not():
    src = (
        '#[cfg(not(test))]\nfn a() {}\n#[cfg(test)]\nmod tests {\n "x"\n}\nfn b() {}\n'
    )
    assert cfg_test_ranges(tokenize(src)) == [(3, 6)]


def test_a_cfg_test_field_or_arm_ends_at_its_comma_or_the_closing_brace():
    src = (
        "struct S {\n    #[cfg(test)]\n    hits: u32,\n}\n"
        'fn f() {\n    let a = "Shown text";\n}\n'
        "struct T {\n    #[cfg(test)]\n    last: u32\n}\n"
        'fn g() {\n    let b = "Also shown";\n}\n'
    )
    assert cfg_test_ranges(tokenize(src)) == [(2, 3), (9, 10)]


def test_comments_are_kept_as_tokens_but_dropped_by_code():
    toks = tokenize('// i18n-ignore: id\nlet a = "A b";')
    assert toks[0].kind == "comment" and all(t.kind != "comment" for t in code(toks))
