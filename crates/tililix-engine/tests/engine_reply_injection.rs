//! Replies never carry program-controlled escape sequences: a hostile corpus goes in, every reply byte stream
//! must still be a well-formed sequence stream with none of the hostile text in it.

use tililix_engine::engine::rig::{reply_grammar_error, Rig};

const MARKER: &str = "PWNED";

fn hostile() -> Vec<Vec<u8>> {
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02X}")).collect::<String>();
    let mut cases: Vec<Vec<u8>> = vec![
        format!("\x1bP+q{}\x1b\\", hex(&format!("{MARKER}\x1b[31m"))).into_bytes(),
        format!("\x1bP+q{}\x1b\\", hex(&format!("{MARKER}\u{9b}31m"))).into_bytes(),
        format!("\x1bP$q{MARKER}\x1b[31m\x1b\\").into_bytes(),
        format!("\x1bP$q\x1b[31m{MARKER}\x1b\\").into_bytes(),
        format!("\x1b]2;{MARKER}\x1b[31m\x07\x1b[21t\x1b[6n").into_bytes(),
        format!("\x1b]4;1;?{MARKER}\x07\x1b]10;?\x1b[31m\x07").into_bytes(),
        format!("\x1b]8;;{MARKER}\x1b[31m\x1b\\\x1b[6n").into_bytes(),
        format!("\x1b]7;file:///{MARKER}\x1b[31m\x07\x1b[c").into_bytes(),
        format!("\x1b]133;A;redraw={MARKER}\x1b[31m\x07\x1b[5n").into_bytes(),
        b"\x1b[?996n\x1b[?998n\x1b[18t\x1b[19t\x1b[?u\x1b[>c\x1b[=c\x1bZ\x05".to_vec(),
        b"\x1b[999999999999;999999999999R\x1b[?999999999999$p\x1b[999999999999$p".to_vec(),
    ];
    let mut flood = b"\x1b[6n".repeat(5000);
    flood.extend_from_slice(b"\x1b[c");
    cases.push(flood);
    cases
}

#[test]
fn hostile_requests_never_put_program_text_or_escapes_in_a_reply() {
    for case in hostile() {
        let mut rig = Rig::new(6, 20);
        rig.feed(&case);
        let reply = rig.reply_bytes();
        assert_eq!(
            reply_grammar_error(&reply),
            None,
            "{:?}",
            String::from_utf8_lossy(&case)
        );
        assert!(
            !String::from_utf8_lossy(&reply).contains(MARKER),
            "reply echoed hostile text for {:?}",
            String::from_utf8_lossy(&case)
        );
    }
}

#[test]
fn a_reply_flood_is_bounded_by_the_queue_and_leaves_the_terminal_valid() {
    let mut rig = Rig::new(6, 20);
    for _ in 0..200 {
        rig.feed(&b"\x1b[6n".repeat(2000));
    }
    let reply = rig.reply_bytes();
    assert!(
        reply.len() <= 1 << 20,
        "queue cap respected, got {}",
        reply.len()
    );
    assert_eq!(reply_grammar_error(&reply), None);
    assert_eq!(rig.invariants(), Ok(()));
}

#[test]
fn the_scanner_rejects_what_it_should() {
    assert!(reply_grammar_error(b"\x1b[31m\x1b[1;1R").is_none());
    assert!(reply_grammar_error(b"\x1b[1;1\x1bR").is_some());
    assert!(reply_grammar_error(b"\x1bP1+r\x1b[31m\x1b\\").is_some());
    assert!(reply_grammar_error(b"\x1b]4;1;rgb:0/0/0\x9c").is_some());
    assert!(reply_grammar_error(b"\x1b[6").is_some());
}
