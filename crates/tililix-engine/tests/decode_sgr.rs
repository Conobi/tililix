//! SGR attribute iteration: the libghostty cases, the colon forms, the stop rule and the parser path.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::parser::{
    Action, Decoder, Event, Flow, Parser, SepSet, SgrParams, Sink, ValidatedLimits,
};

/// `Debug` text of the attributes of `params`; bit `i` of `colons` is a colon after parameter `i`.
/// Capped, so an iterator that never ends fails the comparison instead of hanging the test.
fn attrs(params: &[u16], colons: u32) -> String {
    let all: Vec<_> = SgrParams::new(params, SepSet(colons))
        .iter()
        .take(200)
        .collect();
    format!("{all:?}")
}

/// Collects the attribute text of every action the parser produces.
#[derive(Default)]
struct SgrSink {
    decoder: Decoder,
    seen: Vec<String>,
}

impl Sink for SgrSink {
    fn event(&mut self, event: Event<'_>) -> Flow {
        let text = match self.decoder.decode(event) {
            Some(Action::Sgr(p)) => format!("{:?}", p.iter().take(200).collect::<Vec<_>>()),
            other => format!("not an SGR action: {other:?}"),
        };
        self.seen.push(text);
        Flow::Continue
    }
}

/// Attribute text of the one SGR sequence in `bytes`, fed whole through parser and decoder.
fn wire(bytes: &[u8]) -> String {
    let mut parser = Parser::new();
    let mut sink = SgrSink::default();
    let used = parser.feed(bytes, &ValidatedLimits::DEFAULT, &mut sink);
    assert_eq!(used, bytes.len());
    assert_eq!(sink.seen.len(), 1, "{bytes:?}: {:?}", sink.seen);
    sink.seen.remove(0)
}

#[test]
fn an_empty_list_is_one_reset_and_a_list_of_unknowns_is_nothing() {
    // Catches: the empty-list arm forgetting to set `idx` (an endless run of resets).
    assert_eq!(attrs(&[], 0), "[Reset]");
    assert_eq!(wire(b"\x1b[m"), "[Reset]");
    assert_eq!(attrs(&[99], 0), "[]");
    assert_eq!(attrs(&[0, 0], 0), "[Reset, Reset]");
    assert_eq!(wire(b"\x1b[;1m"), "[Reset, Bold(true)]");
}

#[test]
fn simple_codes_each_give_one_attribute() {
    // Catches: a swapped or missing arm of `simple` (22 mapped to `Faint`, 6 dropped).
    let table: &[(u16, &str)] = &[
        (0, "Reset"),
        (1, "Bold(true)"),
        (2, "Faint"),
        (3, "Italic(true)"),
        (4, "Underline(Single)"),
        (5, "Blink(true)"),
        (6, "Blink(true)"),
        (7, "Inverse(true)"),
        (8, "Invisible(true)"),
        (9, "Strikethrough(true)"),
        (21, "Underline(Double)"),
        (22, "Bold(false)"),
        (23, "Italic(false)"),
        (24, "Underline(None)"),
        (25, "Blink(false)"),
        (27, "Inverse(false)"),
        (28, "Invisible(false)"),
        (29, "Strikethrough(false)"),
        (39, "DefaultFg"),
        (49, "DefaultBg"),
        (53, "Overline(true)"),
        (55, "Overline(false)"),
        (59, "DefaultUnderlineColour"),
    ];
    for (code, want) in table {
        assert_eq!(attrs(&[*code], 0), format!("[{want}]"), "SGR {code}");
    }
}

#[test]
fn the_sixteen_colours_and_their_edges() {
    // Catches: a wrong offset for 90-97 or 100-107.
    assert_eq!(
        attrs(&[31, 43, 90, 103], 0),
        "[Fg(Indexed(1)), Bg(Indexed(3)), Fg(Indexed(8)), Bg(Indexed(11))]"
    );
    assert_eq!(
        attrs(&[30, 37, 40, 47], 0),
        "[Fg(Indexed(0)), Fg(Indexed(7)), Bg(Indexed(0)), Bg(Indexed(7))]"
    );
    assert_eq!(
        attrs(&[90, 97, 100, 107], 0),
        "[Fg(Indexed(8)), Fg(Indexed(15)), Bg(Indexed(8)), Bg(Indexed(15))]"
    );
    for code in [
        10, 11, 20, 26, 50, 51, 52, 54, 56, 57, 60, 89, 98, 99, 108, 109, 200, 65535,
    ] {
        assert_eq!(attrs(&[code], 0), "[]", "SGR {code} is unknown");
    }
}

#[test]
fn unknown_codes_in_the_middle_are_skipped_and_the_rest_applies() {
    // Catches: an unknown code that ends the walk (the `_ => return None` arm of `simple` becomes a stop).
    assert_eq!(attrs(&[1, 99, 3], 0), "[Bold(true), Italic(true)]");
    assert_eq!(wire(b"\x1b[1;31m"), "[Bold(true), Fg(Indexed(1))]");
}

#[test]
fn indexed_and_direct_colours_with_semicolons() {
    // Catches: wrong slot, wrong consumed count (3 or 5), a channel swap (swap `g` and `b`).
    assert_eq!(
        attrs(&[38, 5, 161, 48, 5, 236], 0),
        "[Fg(Indexed(161)), Bg(Indexed(236))]"
    );
    assert_eq!(attrs(&[58, 5, 9], 0), "[UnderlineColour(Indexed(9))]");
    assert_eq!(attrs(&[38, 2, 40, 44, 52], 0), "[Fg(Rgb(40, 44, 52))]");
    assert_eq!(attrs(&[48, 2, 40, 44, 52], 0), "[Bg(Rgb(40, 44, 52))]");
    assert_eq!(
        attrs(&[58, 2, 1, 2, 3], 0),
        "[UnderlineColour(Rgb(1, 2, 3))]"
    );
    // The semicolon form has no colour-space slot: the fourth value is a channel, the sixth a new code.
    assert_eq!(
        attrs(&[38, 2, 0, 1, 2, 3], 0),
        "[Fg(Rgb(0, 1, 2)), Italic(true)]"
    );
    assert_eq!(
        attrs(&[4, 38, 2, 255, 247, 219, 48, 2, 242, 93, 147, 4], 0),
        "[Underline(Single), Fg(Rgb(255, 247, 219)), Bg(Rgb(242, 93, 147)), Underline(Single)]"
    );
    assert_eq!(wire(b"\x1b[38;5;196m"), "[Fg(Indexed(196))]");
}

#[test]
fn truncated_extended_colour_stops_the_list() {
    // Catches: a cut colour that skips only its own code (libghostty's behaviour).
    for list in [
        &[38u16][..],
        &[38, 5],
        &[38, 2],
        &[38, 2, 1],
        &[38, 2, 1, 2],
        &[48, 5],
        &[58, 2, 1, 2],
    ] {
        assert_eq!(attrs(list, 0), "[]", "{list:?}");
    }
    assert_eq!(attrs(&[1, 38, 2, 1, 2], 0), "[Bold(true)]");
    assert_eq!(attrs(&[1, 48, 5], 0), "[Bold(true)]");
}

#[test]
fn unknown_extended_selector_stops_where_libghostty_goes_on() {
    // Catches: the unknown-selector arm returning `(1, None)` or reading the leftovers as attributes.
    // libghostty skips the `38` and then reads `7`, `1`, `3` as inverse, bold, italic. The engine drops them.
    assert_eq!(attrs(&[38, 7, 1, 3], 0), "[]");
    assert_eq!(attrs(&[1, 48, 9, 3], 0), "[Bold(true)]");
}

#[test]
fn channels_above_255_keep_the_low_byte() {
    // Catches: clamping or saturating instead of truncating (the differential follows libghostty).
    assert_eq!(attrs(&[38, 2, 300, 0, 0], 0), "[Fg(Rgb(44, 0, 0))]");
    assert_eq!(attrs(&[38, 2, 65535, 256, 257], 0), "[Fg(Rgb(255, 0, 1))]");
    assert_eq!(attrs(&[48, 5, 999], 0), "[Bg(Indexed(231))]");
}

#[test]
fn underline_styles() {
    // Catches: a wrong style map, or an unknown style `n` that is not `Single` (`_ => UnderlineStyle::None`).
    for (style, want) in [
        (0u16, "None"),
        (1, "Single"),
        (2, "Double"),
        (3, "Curly"),
        (4, "Dotted"),
        (5, "Dashed"),
        (6, "Single"),
        (255, "Single"),
    ] {
        assert_eq!(
            attrs(&[4, style], 0b1),
            format!("[Underline({want})]"),
            "4:{style}"
        );
    }
    assert_eq!(wire(b"\x1b[4:3m"), "[Underline(Curly)]");
}

#[test]
fn underline_style_with_more() {
    // Catches: a group that does not stop at its colons or a `4:n` with extra members taken as a style.
    // Ported: `4:2;1` is a double underline then bold; `4:2:3;1` has too many sub-parameters and is skipped whole.
    assert_eq!(attrs(&[4, 2, 1], 0b1), "[Underline(Double), Bold(true)]");
    assert_eq!(attrs(&[4, 2, 3, 1], 0b11), "[Bold(true)]");
    // A colon after the last parameter leaves a group of one: `4:` is unknown.
    assert_eq!(attrs(&[4], 0b1), "[]");
    assert_eq!(attrs(&[1, 4], 0b10), "[Bold(true)]");
}

#[test]
fn colon_colours() {
    // Catches: a group that never joins (every colon form would fall to the semicolon reading).
    assert_eq!(attrs(&[38, 2, 1, 2, 3], 0b1111), "[Fg(Rgb(1, 2, 3))]");
    // The optional colour-space slot is skipped (verified against xterm in libghostty's tests).
    assert_eq!(attrs(&[38, 2, 0, 1, 2, 3], 0b11111), "[Fg(Rgb(1, 2, 3))]");
    assert_eq!(attrs(&[48, 2, 0, 1, 2, 3], 0b11111), "[Bg(Rgb(1, 2, 3))]");
    assert_eq!(
        attrs(&[58, 2, 0, 1, 2, 3], 0b11111),
        "[UnderlineColour(Rgb(1, 2, 3))]"
    );
    assert_eq!(attrs(&[38, 5, 9], 0b11), "[Fg(Indexed(9))]");
    assert_eq!(attrs(&[48, 5, 999], 0b11), "[Bg(Indexed(231))]");
    // A group is followed by whatever comes after it.
    assert_eq!(
        attrs(&[38, 2, 0, 1, 2, 3, 1], 0b11111),
        "[Fg(Rgb(1, 2, 3)), Bold(true)]"
    );
    assert_eq!(
        attrs(&[38, 2, 1, 2, 3, 1], 0b1111),
        "[Fg(Rgb(1, 2, 3)), Bold(true)]"
    );
    assert_eq!(wire(b"\x1b[38:2::255:128:0m"), "[Fg(Rgb(255, 128, 0))]");
    assert_eq!(
        wire(b"\x1b[4:3;38;2;51;51;51m"),
        "[Underline(Curly), Fg(Rgb(51, 51, 51))]"
    );
}

#[test]
fn a_colon_group_of_the_wrong_shape_is_skipped_whole() {
    // Catches: a colour accepted from a group of the wrong size (`joined_colour` accepts any group that starts `38:5`).
    // libghostty reads `38:5:1:2` as `Indexed(1)` then `2` (faint); the engine skips the group. For `38:5` alone
    // libghostty skips the `38` and reads `5` as blink.
    assert_eq!(attrs(&[38, 5, 1, 2], 0b111), "[]");
    assert_eq!(attrs(&[38, 2, 1, 2], 0b111), "[]");
    assert_eq!(attrs(&[38, 5], 0b1), "[]");
    assert_eq!(attrs(&[38, 7, 1], 0b11), "[]");
    // Seven members: one too many for the colour-space form.
    assert_eq!(attrs(&[38, 2, 0, 1, 2, 3, 4, 1], 0b111111), "[Bold(true)]");
    // The group ends where the colons end; a semicolon item after it still applies.
    assert_eq!(attrs(&[38, 2, 1, 2, 1], 0b111), "[Bold(true)]");
}

#[test]
fn colon_on_other_codes_skips_the_group() {
    // Catches: a colon on a plain code read as the plain code (the `_ => None` arm of the colon `match` becomes `simple(code)`).
    assert_eq!(attrs(&[0, 4, 1], 0b1), "[Bold(true)]");
    assert_eq!(attrs(&[0, 4, 2, 1], 0b11), "[Bold(true)]");
    assert_eq!(attrs(&[1, 2, 3], 0b11), "[]");
    assert_eq!(attrs(&[1, 2, 3], 0b1), "[Italic(true)]");
}

#[test]
fn kakoune_and_fuzz_inputs() {
    // Catches: colon bits shifted by one or a group that reads past the list.
    // Ported: sent by Kakoune, once crashed libghostty. Colons after parameters 1 and 8 to 12.
    assert_eq!(
        attrs(
            &[0, 4, 3, 38, 2, 175, 175, 215, 58, 2, 0, 190, 80, 70],
            (1 << 1) | (0b11111 << 8)
        ),
        "[Reset, Underline(Curly), Fg(Rgb(175, 175, 215)), UnderlineColour(Rgb(190, 80, 70))]"
    );
    // Ported: everything in one sequence, only the first gap a colon.
    assert_eq!(
        attrs(
            &[4, 3, 38, 2, 51, 51, 51, 48, 2, 170, 170, 170, 58, 2, 255, 97, 136],
            0b1
        ),
        "[Underline(Curly), Fg(Rgb(51, 51, 51)), Bg(Rgb(170, 170, 170)), UnderlineColour(Rgb(255, 97, 136))]"
    );
    // Ported: AFL crash `ESC [ 5 8 : 4 : m`, a trailing colon on the last parameter.
    assert_eq!(attrs(&[58, 4], 0b11), "[]");
    assert_eq!(attrs(&[58, 4], 0b1), "[]");
    // The parser keeps the empty parameter after a trailing colon, so this arrives as `[58, 4, 0]`: one group of three.
    assert_eq!(wire(b"\x1b[58:4:m"), "[]");
}

#[test]
fn a_two_member_colour_group_is_skipped_whole() {
    // Catches: a two-member group read as `38` plus a lone attribute (libghostty reads `38:5` as blink).
    assert_eq!(wire(b"\x1b[38:5m"), "[]");
    assert_eq!(wire(b"\x1b[38:2m"), "[]");
    assert_eq!(wire(b"\x1b[48:7m"), "[]");
    assert_eq!(wire(b"\x1b[58:4m"), "[]");
    assert_eq!(wire(b"\x1b[1;38:5m"), "[Bold(true)]");
}

#[test]
fn trailing_empty_parameters_are_parameters() {
    // Catches: dropping the parser's trailing 0 inside the decoder (the engine keeps it, libghostty does not).
    assert_eq!(wire(b"\x1b[1;m"), "[Bold(true), Reset]");
    assert_eq!(wire(b"\x1b[4:m"), "[Underline(None)]");
    assert_eq!(wire(b"\x1b[;m"), "[Reset, Reset]");
}
