//! The mode snapshot the host's key, mouse and wheel encoders read.

use tililix_vt::{InputModes, Terminal};

fn after(sequence: &[u8]) -> InputModes {
    let mut terminal = Terminal::without_scrollback(24, 80).expect("terminal");
    terminal.feed(sequence);
    terminal.input_modes()
}

#[test]
fn a_fresh_terminal_has_ghostty_s_defaults() {
    assert_eq!(
        after(b""),
        InputModes {
            ignore_keypad_with_numlock: true,
            alt_esc_prefix: true,
            alternate_scroll: true,
            ..InputModes::default()
        }
    );
}

#[test]
fn each_boolean_mode_follows_its_sequence() {
    type Read = fn(&InputModes) -> bool;
    let cases: [(&str, &[u8], &[u8], Read); 6] = [
        ("DECCKM", b"\x1b[?1h", b"\x1b[?1l", |m| m.cursor_keys),
        ("DECKPAM", b"\x1b[?66h", b"\x1b[?66l", |m| m.keypad_keys),
        ("DECBKM", b"\x1b[?67h", b"\x1b[?67l", |m| m.backarrow_key),
        ("1035", b"\x1b[?1035h", b"\x1b[?1035l", |m| {
            m.ignore_keypad_with_numlock
        }),
        ("1036", b"\x1b[?1036h", b"\x1b[?1036l", |m| m.alt_esc_prefix),
        ("1007", b"\x1b[?1007h", b"\x1b[?1007l", |m| {
            m.alternate_scroll
        }),
    ];
    for (name, on, off, read) in cases {
        assert!(read(&after(on)), "{name} on");
        assert!(!read(&after(off)), "{name} off");
    }
}

#[test]
fn kitty_flags_follow_the_push_pop_and_set_sequences() {
    assert_eq!(after(b"\x1b[>5u").kitty_flags, 5);
    assert_eq!(after(b"\x1b[>5u\x1b[>8u").kitty_flags, 8);
    assert_eq!(after(b"\x1b[>5u\x1b[>8u\x1b[<u").kitty_flags, 5);
    assert_eq!(after(b"\x1b[>5u\x1b[<5u").kitty_flags, 0);
    assert_eq!(after(b"\x1b[=31;1u").kitty_flags, 31);
}

#[test]
fn the_alternate_screen_has_its_own_kitty_flags() {
    let on_main = after(b"\x1b[>1u");
    assert_eq!(on_main.kitty_flags, 1);
    assert!(!on_main.alternate_screen);
    let on_alternate = after(b"\x1b[>1u\x1b[?1049h");
    assert!(on_alternate.alternate_screen);
    assert_eq!(
        on_alternate.kitty_flags, 0,
        "the alternate screen starts empty"
    );
    assert_eq!(
        after(b"\x1b[>1u\x1b[?1049h\x1b[>8u\x1b[?1049l").kitty_flags,
        1
    );
}

#[test]
fn mouse_tracking_is_true_only_while_a_tracking_mode_is_on() {
    assert!(!after(b"").mouse_tracking);
    assert!(after(b"\x1b[?1000h").mouse_tracking);
    assert!(after(b"\x1b[?9h").mouse_tracking);
    assert!(!after(b"\x1b[?1000h\x1b[?1000l").mouse_tracking);
    assert!(
        !after(b"\x1b[?1006h").mouse_tracking,
        "a format alone is not tracking"
    );
}
