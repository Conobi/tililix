//! Replies built from typed values: attributes, status, cursor position, mode reports, version, answerback.

use crate::effects::HostText;
use crate::engine::rig::Rig;

fn ask(rows: u16, cols: u16, bytes: &[u8]) -> String {
    let mut rig = Rig::new(rows, cols);
    rig.feed(bytes);
    String::from_utf8(rig.reply_bytes()).unwrap()
}

#[test]
fn da1_da2_da3_come_from_the_host_facts() {
    assert_eq!(ask(4, 10, b"\x1b[c"), "\x1b[?62;1;6;22;52c");
    assert_eq!(ask(4, 10, b"\x1bZ"), "\x1b[?62;1;6;22;52c");
    assert_eq!(ask(4, 10, b"\x1b[>c"), "\x1b[>1;0;0c");
    assert_eq!(ask(4, 10, b"\x1b[=c"), "\x1bP!|00000000\x1b\\");
}

#[test]
fn operating_status_is_ok() {
    assert_eq!(ask(4, 10, b"\x1b[5n"), "\x1b[0n");
}

#[test]
fn cpr_is_origin_relative_and_decxcpr_reports_page_1() {
    // Key mutation: CPR ignores the margin corner under origin mode.
    let mut rig = Rig::new(6, 10);
    rig.feed(b"\x1b[3;4H\x1b[6n\x1b[?6n");
    assert_eq!(rig.reply_bytes(), b"\x1b[3;4R\x1b[?3;4;1R");
    rig.feed(b"\x1b[3;5r\x1b[?6h\x1b[2;3H\x1b[6n");
    assert_eq!(rig.reply_bytes(), b"\x1b[2;3R");
}

#[test]
fn decrqm_reports_each_state_and_unknown() {
    assert_eq!(ask(4, 10, b"\x1b[?25$p"), "\x1b[?25;1$y");
    assert_eq!(ask(4, 10, b"\x1b[?6$p"), "\x1b[?6;2$y");
    assert_eq!(ask(4, 10, b"\x1b[?9999$p"), "\x1b[?9999;0$y");
    assert_eq!(ask(4, 10, b"\x1b[4$p"), "\x1b[4;2$y");
    assert_eq!(ask(4, 10, b"\x1b[?3$p"), "\x1b[?3;2$y");
}

#[test]
fn xtversion_comes_from_the_host_facts() {
    assert_eq!(ask(4, 10, b"\x1b[>0q"), "\x1bP>|tililix-test 1\x1b\\");
}

#[test]
fn enquiry_answers_the_answerback_and_stays_quiet_when_it_is_empty() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x05");
    assert!(rig.reply_bytes().is_empty());
    rig.facts_mut().answerback = HostText::new("hi").unwrap();
    rig.feed(b"\x05");
    assert_eq!(rig.reply_bytes(), b"hi");
}

#[test]
fn replies_keep_the_order_of_the_questions() {
    assert_eq!(
        ask(4, 10, b"\x1b[5n\x1b[c\x1b[6n"),
        "\x1b[0n\x1b[?62;1;6;22;52c\x1b[1;1R"
    );
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02X}")).collect()
}

#[test]
fn decrqss_reports_the_pen_the_margins_and_the_cursor_style() {
    assert_eq!(
        ask(6, 10, b"\x1b[1;3;4;9;31m\x1bP$qm\x1b\\"),
        "\x1bP1$r0;1;3;4;9;31m\x1b\\"
    );
    assert_eq!(ask(6, 10, b"\x1b[2;3r\x1bP$qr\x1b\\"), "\x1bP1$r2;3r\x1b\\");
    assert_eq!(ask(6, 10, b"\x1bP$q q\x1b\\"), "\x1bP1$r1 q\x1b\\");
    assert_eq!(ask(6, 10, b"\x1b[4 q\x1bP$q q\x1b\\"), "\x1bP1$r4 q\x1b\\");
}

#[test]
fn decrqss_left_right_needs_mode_69() {
    // Key mutation: `s` answered as valid while mode 69 is off.
    assert_eq!(ask(6, 10, b"\x1bP$qs\x1b\\"), "\x1bP0$r\x1b\\");
    assert_eq!(
        ask(6, 10, b"\x1b[?69h\x1b[2;5s\x1bP$qs\x1b\\"),
        "\x1bP1$r2;5s\x1b\\"
    );
}

#[test]
fn decrqss_with_an_unknown_selector_is_invalid_and_never_echoed() {
    assert_eq!(ask(6, 10, b"\x1bP$qZ\x1b\\"), "\x1bP0$r\x1b\\");
    // A payload of more than two bytes is dropped by the decoder: no reply at all.
    assert_eq!(ask(6, 10, b"\x1bP$qHOSTILE\x1b\\"), "");
}

#[test]
fn xtgettcap_answers_tn_from_the_table_and_misses_the_rest() {
    let tn = format!("\x1bP1+r544E={}\x1b\\", hex("xterm-tililix-256color"));
    assert_eq!(ask(4, 10, b"\x1bP+q544E\x1b\\"), tn);
    assert_eq!(ask(4, 10, b"\x1bP+q4142\x1b\\"), "\x1bP0+r\x1b\\");
    assert_eq!(
        ask(4, 10, b"\x1bP+q544E;4142\x1b\\"),
        format!("{tn}\x1bP0+r\x1b\\")
    );
}

#[test]
fn xtgettcap_answers_every_name_of_a_request() {
    // Key mutation: a per-request name cap. The DCS budget (4 KiB) allows about 800 names of this shape.
    for names in [100usize, 700] {
        let mut request = b"\x1bP+q".to_vec();
        for _ in 0..names {
            request.extend_from_slice(b"4142;");
        }
        request.extend_from_slice(b"\x1b\\");
        assert!(request.len() <= 4096, "{} bytes", request.len());
        let reply = ask(4, 10, &request);
        assert_eq!(reply.matches("\x1bP0+r\x1b\\").count(), names);
    }
}

#[test]
fn a_hostile_capability_name_is_never_echoed() {
    let mut rig = Rig::new(4, 10);
    rig.feed(format!("\x1bP+q{}\x1b\\", hex("HOSTILE\x1b[31m")).as_bytes());
    let reply = String::from_utf8(rig.reply_bytes()).unwrap();
    assert_eq!(reply, "\x1bP0+r\x1b\\");
}

#[test]
fn the_capability_table_is_bounded_and_refuses_duplicates() {
    use crate::effects::{HostText, TcapValue};
    use crate::engine::reports::{TcapTable, MAX_TCAP_ENTRIES};
    let mut table = TcapTable::new(&HostText::new("x").unwrap());
    assert!(!table.insert("TN", TcapValue::Flag));
    while table.len() < MAX_TCAP_ENTRIES {
        let name: &'static str = Box::leak(format!("N{}", table.len()).into_boxed_str());
        assert!(table.insert(name, TcapValue::Flag));
    }
    assert!(!table.insert("LAST", TcapValue::Flag));
    assert_eq!(table.lookup(b"TN").map(|(n, _)| n), Some("TN"));
}

use crate::effects::Scheme;
use crate::engine::modes::Mode;

#[test]
fn size_reports_14_16_18_19() {
    let mut rig = Rig::new(4, 10);
    rig.set_cell_px(8, 16);
    rig.feed(b"\x1b[14t\x1b[16t\x1b[18t\x1b[19t");
    assert_eq!(
        rig.reply_bytes(),
        b"\x1b[4;64;80t\x1b[6;16;8t\x1b[8;4;10t\x1b[9;4;10t"
    );
}

#[test]
fn pixel_size_reports_stay_silent_while_the_cell_size_is_unknown() {
    // Key mutation: a zero cell size answered.
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[14t\x1b[16t");
    assert!(rig.reply_bytes().is_empty());
    rig.feed(b"\x1b[18t");
    assert_eq!(rig.reply_bytes(), b"\x1b[8;4;10t");
}

#[test]
fn kitty_keyboard_query_push_pop_set_act_on_the_active_stack() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[?u");
    assert_eq!(rig.reply_bytes(), b"\x1b[?0u");
    rig.feed(b"\x1b[>5u\x1b[=2;2u\x1b[=1;3u\x1b[?u");
    assert_eq!(rig.reply_bytes(), b"\x1b[?6u");
    rig.feed(b"\x1b[<1u\x1b[?u");
    assert_eq!(rig.reply_bytes(), b"\x1b[?0u");
}

#[test]
fn a_kitty_set_with_an_empty_or_missing_mode_replaces_like_libghostty() {
    // libghostty drops a trailing empty parameter, so `=5;` has one parameter and the mode is 1.
    // `=5;0` has two, and mode 0 is refused.
    let cases: [(&[u8], &[u8]); 8] = [
        (b"\x1b[=5u", b"\x1b[?5u"),
        (b"\x1b[=5;u", b"\x1b[?5u"),
        (b"\x1b[=5;0u", b"\x1b[?3u"),
        (b"\x1b[=5;;u", b"\x1b[?3u"),
        (b"\x1b[=;u", b"\x1b[?0u"),
        (b"\x1b[=u", b"\x1b[?0u"),
        (b"\x1b[=5;2u", b"\x1b[?7u"),
        (b"\x1b[=;5u", b"\x1b[?3u"),
    ];
    for (set, reply) in cases {
        let mut rig = Rig::new(4, 10);
        rig.feed(b"\x1b[=3u");
        rig.feed(set);
        rig.feed(b"\x1b[?u");
        assert_eq!(rig.reply_bytes(), reply, "{set:?}");
    }
}

#[test]
fn a_pop_flood_costs_nothing_and_leaves_the_stack_empty() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[>31u");
    for _ in 0..1000 {
        rig.feed(b"\x1b[<65535u");
    }
    rig.feed(b"\x1b[?u");
    assert_eq!(rig.reply_bytes(), b"\x1b[?0u");
}

#[test]
fn the_996_and_998_questions_are_always_answered_from_the_host_facts() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[?996n\x1b[?998n");
    assert_eq!(rig.reply_bytes(), b"\x1b[?997;1n\x1b[?999;1n");
    rig.color_scheme_changed(Scheme::Light);
    rig.set_visible(false);
    rig.feed(b"\x1b[?996n\x1b[?998n");
    assert_eq!(rig.reply_bytes(), b"\x1b[?997;2n\x1b[?999;2n");
}

#[test]
fn scheme_changes_report_once_and_only_while_mode_2031_is_set() {
    // Key mutation: a report with the mode off, or a repeat for an unchanged scheme.
    let mut rig = Rig::new(4, 10);
    rig.color_scheme_changed(Scheme::Light);
    assert!(rig.reply_bytes().is_empty());
    rig.term_mut().modes.set(Mode::ReportColourScheme, true);
    rig.color_scheme_changed(Scheme::Light);
    assert!(rig.reply_bytes().is_empty());
    rig.color_scheme_changed(Scheme::Dark);
    assert_eq!(rig.reply_bytes(), b"\x1b[?997;1n");
}

#[test]
fn visibility_changes_report_once_and_only_while_mode_2033_is_set() {
    let mut rig = Rig::new(4, 10);
    rig.set_visible(false);
    assert!(rig.reply_bytes().is_empty());
    rig.term_mut().modes.set(Mode::ReportVisibility, true);
    rig.set_visible(false);
    assert!(rig.reply_bytes().is_empty());
    rig.set_visible(true);
    assert_eq!(rig.reply_bytes(), b"\x1b[?999;1n");
}
