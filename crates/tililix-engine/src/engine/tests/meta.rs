//! Title and its stack, working directory, notifications, hyperlinks and prompt marks.

use crate::effects::Effect;
use crate::engine::rig::Rig;

fn titles(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Title(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_title_is_stored_and_emitted() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]2;one\x07");
    assert_eq!(rig.title(), "one");
    assert_eq!(titles(&rig.effects()), ["one"]);
}

#[test]
fn push_and_pop_restore_the_title_and_emit_it() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]2;one\x07\x1b[22;0t\x1b]2;two\x07");
    rig.effects();
    rig.feed(b"\x1b[23;0t");
    assert_eq!(rig.title(), "one");
    assert_eq!(titles(&rig.effects()), ["one"]);
}

#[test]
fn a_pop_on_an_empty_stack_is_ignored() {
    // Key mutation: an empty pop sets an empty title.
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]2;keep\x07");
    rig.effects();
    rig.feed(b"\x1b[23;0t");
    assert_eq!(rig.title(), "keep");
    assert!(titles(&rig.effects()).is_empty());
}

#[test]
fn the_stack_is_a_ring_of_ten_that_drops_the_oldest() {
    let mut rig = Rig::new(4, 10);
    for i in 0..12 {
        rig.feed(format!("\x1b]2;t{i}\x07\x1b[22;0t").as_bytes());
    }
    for expect in (2..12).rev() {
        rig.feed(b"\x1b[23;0t");
        assert_eq!(rig.title(), format!("t{expect}"));
    }
    rig.feed(b"\x1b[23;0t");
    assert_eq!(rig.title(), "t2", "the eleventh pop finds the stack empty");
}

#[test]
fn an_oversized_title_is_cut_on_a_char_boundary() {
    let mut rig = Rig::new(4, 10);
    let mut bytes = b"\x1b]2;".to_vec();
    bytes.extend("é".repeat(2000).as_bytes());
    bytes.push(7);
    rig.feed(&bytes);
    assert!(rig.title().len() <= 1024);
    assert!(rig.title().chars().all(|c| c == 'é'));
}

#[test]
fn the_working_directory_is_stored_cut_at_the_cap_and_emitted() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]7;file:///tmp/x\x07");
    assert!(rig.effects().iter().any(|e| matches!(e, Effect::Pwd(_))));
    let mut long = b"\x1b]7;file:///".to_vec();
    long.extend(std::iter::repeat_n(b'a', 10_000));
    long.push(7);
    rig.feed(&long);
    assert!(rig.term().pwd.len() <= 4096);
}

#[test]
fn a_notification_is_emitted_with_its_own_copy() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]9;hello\x07");
    assert!(rig.effects().iter().any(|e| matches!(e, Effect::Notify(_))));
}

#[test]
fn printed_cells_carry_the_open_link_and_closing_it_stops_that() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]8;id=a;https://x.example/\x1b\\ab\x1b]8;;\x1b\\c");
    assert_eq!(rig.link_at(0, 0).as_deref(), Some("https://x.example/"));
    assert_eq!(rig.link_at(0, 1).as_deref(), Some("https://x.example/"));
    assert_eq!(rig.link_at(0, 2), None);
}

#[test]
fn the_link_survives_sgr_zero_and_is_not_saved_by_decsc() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]8;;https://x.example/\x1b\\\x1b7\x1b[0ma\x1b8b");
    assert!(rig.link_at(0, 0).is_some());
    rig.feed(b"\x1b8\x1b[1;5Hc");
    assert!(rig.link_at(0, 4).is_some(), "DECRC does not close the link");
}

#[test]
fn a_screen_switch_and_a_full_reset_end_the_link() {
    // Key mutation: the switch leaves the link open on the screen left.
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]8;;https://x.example/\x1b\\\x1b[?1049h\x1b[?1049lz");
    assert_eq!(rig.link_at(0, 0), None);
}

#[test]
fn a_hostile_uri_is_stored_as_data_and_never_replied() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]8;;https://x.example/\x1b[31m\x1b\\a\x1b[6n");
    assert_eq!(rig.reply_bytes(), b"\x1b[1;2R");
}

use crate::storage::RowPrompt;

#[test]
fn prompt_start_marks_the_row_and_starts_on_a_fresh_line() {
    let mut rig = Rig::new(4, 12);
    rig.feed(b"out\x1b]133;A\x07$ ");
    assert_eq!(rig.row_prompt(0), RowPrompt::None);
    assert_eq!(rig.row_prompt(1), RowPrompt::Prompt);
    assert!(rig.rows_text()[1].starts_with('$'));
}

#[test]
fn a_prompt_at_column_zero_does_not_add_a_line() {
    let mut rig = Rig::new(4, 12);
    rig.feed(b"\x1b]133;A\x07");
    assert_eq!(rig.row_prompt(0), RowPrompt::Prompt);
    assert_eq!(rig.term().screen_state().cursor.row, 0);
}

#[test]
fn continuation_kinds_mark_continuation_rows() {
    let mut rig = Rig::new(4, 12);
    rig.feed(b"\x1b]133;A\x07$ \r\n\x1b]133;A;k=c\x07> ");
    assert_eq!(rig.row_prompt(0), RowPrompt::Prompt);
    assert_eq!(rig.row_prompt(1), RowPrompt::Continuation);
}

#[test]
fn the_p_letter_marks_without_a_fresh_line() {
    let mut rig = Rig::new(4, 12);
    rig.feed(b"abc\x1b]133;P\x07");
    assert_eq!(rig.term().screen_state().cursor.row, 0);
    assert_eq!(rig.row_prompt(0), RowPrompt::Prompt);
}

#[test]
fn input_output_and_command_end_set_the_pen_content() {
    use crate::storage::Semantic;
    let mut rig = Rig::new(4, 12);
    rig.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    assert_eq!(rig.term().screen_state().pen.semantic, Semantic::Input);
    rig.feed(b"\x1b]133;C\x07");
    assert_eq!(rig.term().screen_state().pen.semantic, Semantic::Output);
    rig.feed(b"\x1b]133;D;0\x07");
    assert_eq!(rig.term().screen_state().pen.semantic, Semantic::Output);
}

#[test]
fn output_start_at_column_zero_on_a_prompt_row_removes_the_mark() {
    // Key mutation: C does not clear the row flag.
    let mut rig = Rig::new(4, 12);
    rig.feed(b"\x1b]133;A\x07\x1b]133;C\x07");
    assert_eq!(rig.row_prompt(0), RowPrompt::None);
    let mut rig = Rig::new(4, 12);
    rig.feed(b"\x1b]133;A\x07$ \x1b]133;C\x07");
    assert_eq!(
        rig.row_prompt(0),
        RowPrompt::Prompt,
        "not at column 0: the mark stays"
    );
}

#[test]
fn input_to_the_end_of_line_is_closed_by_the_line_feed() {
    let mut rig = Rig::new(4, 12);
    rig.feed(b"\x1b]133;A\x07$ \x1b]133;I\x07ls\n");
    assert!(!rig.term().screen_state().pen.semantic_clear_eol);
}

#[test]
fn the_redraw_option_is_stored_by_a_and_n_only() {
    use crate::parser::Redraw;
    let mut rig = Rig::new(4, 12);
    rig.feed(b"\x1b]133;A;redraw=0\x07");
    assert_eq!(rig.term().shell_redraws_prompt, Redraw::False);
    rig.feed(b"\x1b]133;P;redraw=last\x07");
    assert_eq!(rig.term().shell_redraws_prompt, Redraw::False);
    rig.feed(b"\x1b]133;N;redraw=last\x07");
    assert_eq!(rig.term().shell_redraws_prompt, Redraw::Last);
}

#[test]
fn fresh_line_scrolls_at_the_bottom_margin() {
    let mut rig = Rig::new(2, 12);
    rig.feed(b"a\r\nb\x1b]133;L\x07");
    assert_eq!(rig.rows_text(), ["b", ""]);
    assert_eq!(rig.term().screen_state().cursor.row, 1);
}

#[test]
fn fresh_line_from_left_of_the_left_margin_still_moves_down() {
    let mut rig = Rig::new(4, 12);
    rig.feed(b"\x1b[?69h\x1b[5;10s\x1b[1;3H\x1b]133;L\x07");
    let c = rig.term().screen_state().cursor;
    assert_eq!((c.row, c.col), (1, 0));
}
