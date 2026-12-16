//! Every `Action` variant is produced by a row or classified, and every capability name exists.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use std::collections::BTreeSet;
use tililix_engine::parser::{Action, REGISTRY};

mod decode_support;

#[test]
fn every_action_variant_has_a_row_or_is_internal() {
    const INTERNAL_ONLY: &[(&str, &str)] = &[
        ("Print", "made from text events"),
        ("Stream", "made from stream events"),
    ];
    // Adding a variant breaks this match until it is classified.
    fn name(a: &Action<'_>) -> &'static str {
        match a {
            Action::Print(_) => "Print",
            Action::Bell => "Bell",
            Action::Backspace => "Backspace",
            Action::LineFeed => "LineFeed",
            Action::CarriageReturn => "CarriageReturn",
            Action::Enquiry => "Enquiry",
            Action::ShiftOut => "ShiftOut",
            Action::ShiftIn => "ShiftIn",
            Action::Tab(_) => "Tab",
            Action::Cursor(_) => "Cursor",
            Action::Erase(_) => "Erase",
            Action::Edit(_) => "Edit",
            Action::Scroll(_) => "Scroll",
            Action::TabStop(_) => "TabStop",
            Action::Margins(_) => "Margins",
            Action::Mode(_) => "Mode",
            Action::Charset(_) => "Charset",
            Action::SaveCursor => "SaveCursor",
            Action::RestoreCursor => "RestoreCursor",
            Action::Sgr(_) => "Sgr",
            Action::CursorStyle(_) => "CursorStyle",
            Action::Keypad { .. } => "Keypad",
            Action::Protection(_) => "Protection",
            Action::StatusDisplay(_) => "StatusDisplay",
            Action::ModifyOtherKeys(_) => "ModifyOtherKeys",
            Action::KittyKeyboard(_) => "KittyKeyboard",
            Action::MouseShiftCapture(_) => "MouseShiftCapture",
            Action::Reset(_) => "Reset",
            Action::ScreenAlignment => "ScreenAlignment",
            Action::Window(_) => "Window",
            Action::Query(_) => "Query",
            Action::Title(_) => "Title",
            Action::Hyperlink(_) => "Hyperlink",
            Action::Pwd(_) => "Pwd",
            Action::Notify(_) => "Notify",
            Action::Progress(_) => "Progress",
            Action::Colour(_) => "Colour",
            Action::Prompt(_) => "Prompt",
            Action::Stream(_) => "Stream",
        }
    }
    const ALL: &[&str] = &[
        "Print",
        "Bell",
        "Backspace",
        "LineFeed",
        "CarriageReturn",
        "Enquiry",
        "ShiftOut",
        "ShiftIn",
        "Tab",
        "Cursor",
        "Erase",
        "Edit",
        "Scroll",
        "TabStop",
        "Margins",
        "Mode",
        "Charset",
        "SaveCursor",
        "RestoreCursor",
        "Sgr",
        "CursorStyle",
        "Keypad",
        "Protection",
        "StatusDisplay",
        "ModifyOtherKeys",
        "KittyKeyboard",
        "MouseShiftCapture",
        "Reset",
        "ScreenAlignment",
        "Window",
        "Query",
        "Title",
        "Hyperlink",
        "Pwd",
        "Notify",
        "Progress",
        "Colour",
        "Prompt",
        "Stream",
    ];
    let mut produced: BTreeSet<&str> = REGISTRY
        .iter()
        .filter_map(|d| d.expect.as_ref())
        .map(name)
        .collect();
    // No row's `expect` produces these: XTWINOPS probes `ESC[18t` and OSC 9 probes a notification.
    const SUB_FORMS: &[(&[u8], &str)] = &[
        (b"\x1b[22;0t", "Window"),
        (b"\x1b]9;4;1;50\x07", "Progress"),
    ];
    for (sample, variant) in SUB_FORMS {
        assert!(
            decode_support::one(sample).starts_with(&format!("Ok({variant}(")),
            "{variant} sample does not decode to it"
        );
        produced.insert(variant);
    }
    for variant in ALL {
        let internal = INTERNAL_ONLY.iter().any(|(n, _)| n == variant);
        assert!(
            produced.contains(variant) || internal,
            "no row produces {variant}"
        );
    }
}

#[test]
fn caps_name_capabilities_the_terminfo_file_defines() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packaging/terminfo/xterm-tililix-256color.terminfo"
    );
    let file = std::fs::read_to_string(path)
        .expect("packaging/terminfo/xterm-tililix-256color.terminfo must be readable");
    let defined: BTreeSet<&str> = file
        .lines()
        .filter_map(|l| l.strip_prefix('\t'))
        .filter_map(|l| l.split(['=', '#', ',']).next())
        .collect();
    for def in REGISTRY {
        for cap in def.caps {
            assert!(
                defined.contains(cap),
                "{}: unknown capability {cap}",
                def.id
            );
        }
    }
}
