//! Field paths are the contract divergence entries are written against.

use tililix_conformance::diff::{covers, diff};
use tililix_conformance::dump::{CellDump, Colour, ModeProbe, ProbeDump, RowDump, StateDump};

fn dump() -> StateDump {
    let cell = CellDump {
        text: "a".into(),
        ..CellDump::default()
    };
    StateDump {
        screen: vec![RowDump {
            text: "a".into(),
            wrapped: false,
            cells: vec![cell],
        }],
        history: vec!["old".into()],
        probes: Some(ProbeDump {
            modes: vec![ModeProbe {
                number: 7,
                ansi: false,
                state: Some(1),
            }],
            ..ProbeDump::default()
        }),
        ..StateDump::default()
    }
}

fn paths(a: &StateDump, b: &StateDump) -> Vec<String> {
    diff(a, b).into_iter().map(|d| d.path).collect()
}

#[test]
fn equal_dumps_have_no_difference() {
    assert!(diff(&dump(), &dump()).is_empty());
}

#[test]
fn a_colour_and_a_cursor_column_are_named_by_family() {
    let mut other = dump();
    other.screen[0].cells[0].fg = Colour::Rgb(1, 2, 3);
    other.cursor.col = Some(4);
    assert_eq!(
        paths(&dump(), &other),
        vec!["cells.fg".to_owned(), "cursor.col".to_owned()]
    );
    let first = diff(&dump(), &other).remove(0);
    assert_eq!(first.at, "row 0 col 0");
}

#[test]
fn history_and_probe_modes_are_named() {
    let mut other = dump();
    other.history[0] = "new".into();
    other.probes.as_mut().unwrap().modes[0].state = Some(2);
    assert_eq!(
        paths(&dump(), &other),
        vec!["history".to_owned(), "probes.modes.7".to_owned()]
    );
}

#[test]
fn an_entry_field_covers_itself_and_its_children_only() {
    assert!(covers("cells", "cells.fg"));
    assert!(covers("cells.fg", "cells.fg"));
    assert!(!covers("cells.fg", "cells"));
    assert!(!covers("cell", "cells.fg"));
    assert!(covers("probes.modes", "probes.modes.1049"));
}
