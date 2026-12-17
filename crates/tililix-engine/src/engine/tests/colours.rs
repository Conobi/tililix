//! OSC 4, 10 to 12, 104, 110 to 112: set, query, reset, the echoed terminator and the item cap.

use crate::engine::rig::Rig;

fn reply_of(bytes: &[u8]) -> String {
    let mut rig = Rig::new(4, 10);
    rig.feed(bytes);
    String::from_utf8(rig.reply_bytes()).unwrap()
}

#[test]
fn a_palette_entry_is_set_then_queried_with_the_request_terminator() {
    assert_eq!(
        reply_of(b"\x1b]4;5;rgb:12/34/56\x07\x1b]4;5;?\x07"),
        "\x1b]4;5;rgb:1212/3434/5656\x07"
    );
    assert_eq!(
        reply_of(b"\x1b]4;5;rgb:12/34/56\x1b\\\x1b]4;5;?\x1b\\"),
        "\x1b]4;5;rgb:1212/3434/5656\x1b\\"
    );
}

#[test]
fn foreground_background_and_cursor_set_and_query() {
    let got = reply_of(b"\x1b]10;rgb:01/02/03\x07\x1b]11;rgb:04/05/06\x07\x1b]12;rgb:07/08/09\x07\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07");
    assert_eq!(
        got,
        "\x1b]10;rgb:0101/0202/0303\x07\x1b]11;rgb:0404/0505/0606\x07\x1b]12;rgb:0707/0808/0909\x07"
    );
}

#[test]
fn a_cursor_colour_query_answers_with_the_foreground_while_none_is_set() {
    // Key mutation: the unset cursor colour is left unanswered.
    let fg = reply_of(b"\x1b]10;?\x07").replace("]10;", "]12;");
    assert!(fg.starts_with("\x1b]12;rgb:"), "{fg:?}");
    assert_eq!(reply_of(b"\x1b]12;?\x07"), fg);
    assert_eq!(
        reply_of(b"\x1b]10;rgb:01/02/03\x07\x1b]12;?\x07"),
        "\x1b]12;rgb:0101/0202/0303\x07"
    );
}

#[test]
fn resets_restore_the_defaults_and_bump_the_generation_only_on_change() {
    let mut rig = Rig::new(4, 10);
    let before = rig.term().colours.colours_gen;
    rig.feed(b"\x1b]104;7\x07");
    assert_eq!(
        rig.term().colours.colours_gen,
        before,
        "resetting an unset entry changes nothing"
    );
    rig.feed(b"\x1b]4;7;rgb:ff/00/00\x07");
    let set = rig.term().colours.colours_gen;
    assert_ne!(set, before);
    rig.feed(b"\x1b]104;7\x07");
    assert_ne!(rig.term().colours.colours_gen, set);
    rig.feed(b"\x1b]4;1;rgb:ff/00/00\x07\x1b]4;2;rgb:00/ff/00\x07\x1b]104\x07");
    assert!(rig.term().colours.palette_set[0] & 0b110 == 0);
    rig.feed(b"\x1b]10;rgb:01/02/03\x07\x1b]110\x07\x1b]11;rgb:01/02/03\x07\x1b]111\x07\x1b]12;rgb:01/02/03\x07\x1b]112\x07\x1b]12;?\x07");
    let back = String::from_utf8(rig.reply_bytes()).unwrap();
    assert!(back.starts_with("\x1b]12;rgb:"), "{back:?}");
}

#[test]
fn one_operation_answers_at_most_512_items() {
    // Key mutation: the item cap removed.
    let mut bytes = b"\x1b]4".to_vec();
    for _ in 0..1000 {
        bytes.extend_from_slice(b";1;?");
    }
    bytes.push(7);
    let got = reply_of(&bytes);
    assert_eq!(got.matches("\x1b]4;1;rgb:").count(), 512);
}

#[test]
fn a_malformed_spec_changes_nothing_and_answers_nothing() {
    assert_eq!(
        reply_of(b"\x1b]4;1;rgb:zz/00/00\x07\x1b]4;1;?\x07")
            .matches("rgb:")
            .count(),
        1
    );
}
