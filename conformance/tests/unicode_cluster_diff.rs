//! Cluster storage against libghostty: what the printer stores for any text, in both width modes.
//!
//! Needs the oracle (Zig 0.17.x and the Ghostty submodule, see `behaviour_printer_diff.rs`); never skips.
//! Axes. Varied: width mode (2027 on and off), 400 random texts of up to 8 scalars over the 43-scalar alphabet,
//! the adversarial texts below. Fixed: one row, `2 * scalars + 2` columns, so nothing wraps and the width of a
//! cell is the only layout in play.

#[path = "../../crates/tililix-engine/tests/support/mini_printer.rs"]
mod mini_printer;

use mini_printer::ALPHABET;
use tililix_conformance::dump::Width;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::shapes::Rng;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};
use tililix_engine::engine::rig::Rig;
use tililix_engine::storage::{MAX_CLUSTER_BYTES, MAX_CLUSTER_SCALARS};
use tililix_engine::unicode::{ClusterLimits, WidthMode};

const LIMITS: ClusterLimits = ClusterLimits {
    max_scalars: MAX_CLUSTER_SCALARS,
    max_bytes: MAX_CLUSTER_BYTES,
};

fn cols_for(text: &str) -> u16 {
    u16::try_from(text.chars().count() * 2 + 2).unwrap_or(u16::MAX)
}

fn prefix(mode: WidthMode) -> &'static str {
    match mode {
        WidthMode::Grapheme => "\x1b[?2027h",
        WidthMode::Legacy => "\x1b[?2027l",
    }
}

/// `(cluster text, width)` of every stored cell of row 0 as libghostty has it.
fn oracle_cells(text: &str, mode: WidthMode) -> Vec<(String, u8)> {
    let mut o = OracleSubject::new(Size::new(2, cols_for(text)), &SubjectConfig::default());
    o.feed(format!("{}{text}", prefix(mode)).as_bytes());
    let d = o.dump(Level::L1);
    let cells = &d.screen[0].cells;
    // libghostty leaves the wide flag on a cell a VS15 narrowed in place, with no tail after it: a wide
    // head counts as wide only when a spacer tail follows.
    let wide_with_tail = |i: usize| {
        cells
            .get(i + 1)
            .is_some_and(|n| n.width == Width::SpacerTail)
    };
    cells
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            !matches!(c.width, Width::SpacerTail | Width::SpacerHead)
                && !c.text.is_empty()
                && c.text != " "
        })
        .map(|(i, c)| {
            (
                c.text.clone(),
                if c.width == Width::Wide && wide_with_tail(i) {
                    2
                } else {
                    1
                },
            )
        })
        .collect()
}

/// The same from the engine's printer.
fn engine_cells(text: &str, mode: WidthMode) -> Vec<(String, u8)> {
    let cols = cols_for(text);
    let mut rig = Rig::new(2, cols);
    rig.feed(format!("{}{text}", prefix(mode)).as_bytes());
    (0..cols)
        .filter_map(|c| rig.cell_str(0, c).map(|t| (t, rig.cell_width(0, c))))
        .filter(|(t, _)| t != " ")
        .collect()
}

/// The reference printer's cells; blank spaces are left out, as on the other two sides.
fn reference_cells(text: &str, mode: WidthMode) -> Vec<(String, u8)> {
    mini_printer::print(text, mode, LIMITS)
        .into_iter()
        .map(|s| {
            (
                s.scalars
                    .iter()
                    .filter_map(|&c| char::from_u32(c))
                    .collect::<String>(),
                s.width,
            )
        })
        .filter(|(t, _)| t != " ")
        .collect()
}

fn check(text: &str, mode: WidthMode) -> Result<(), String> {
    let (o, e, r) = (
        oracle_cells(text, mode),
        engine_cells(text, mode),
        reference_cells(text, mode),
    );
    if o == e && e == r {
        return Ok(());
    }
    Err(format!(
        "{mode:?} {text:?}\n  oracle    {o:?}\n  engine    {e:?}\n  reference {r:?}"
    ))
}

fn random_texts() -> Vec<String> {
    let mut rng = Rng::new(7);
    (0..400)
        .map(|_| {
            let len = 1 + rng.below(8);
            (0..len)
                .filter_map(|_| {
                    char::from_u32(
                        ALPHABET[usize::try_from(rng.below(ALPHABET.len() as u64)).unwrap_or(0)],
                    )
                })
                .collect()
        })
        .collect()
}

fn adversarial_texts() -> Vec<String> {
    let flood = |base: &str, mark: &str, n: usize| format!("{base}{}", mark.repeat(n));
    vec![
        flood("e", "\u{301}", 200),
        flood("\u{1F468}", "\u{200D}\u{1F469}", 100),
        flood("\u{2764}", "\u{FE0F}", 100),
        flood("a", "\u{FE0F}", 30),
        "\u{301}\u{200D}\u{FE0F}abc".to_string(),
        "\u{1FA70}\u{FE0F}x".to_string(),
        "\u{1FA70}\u{FE0E}\u{FE0F}".to_string(),
        "abc\u{200D}\u{1F600}".to_string(),
    ]
}

#[test]
fn random_texts_store_the_same_cells_as_libghostty() {
    let failures: Vec<String> = random_texts()
        .iter()
        .flat_map(|t| [WidthMode::Grapheme, WidthMode::Legacy].map(|m| check(t, m)))
        .filter_map(Result::err)
        .collect();
    assert!(
        failures.is_empty(),
        "{} differences (first 5):\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn the_adversarial_texts_store_the_same_cells_as_libghostty() {
    let failures: Vec<String> = adversarial_texts()
        .iter()
        .flat_map(|t| [WidthMode::Grapheme, WidthMode::Legacy].map(|m| check(t, m)))
        .filter_map(Result::err)
        .collect();
    assert!(
        failures.is_empty(),
        "{} differences:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn a_full_cluster_receiving_fe0f_matches_the_reference_printer() {
    // The one place the cluster model may differ from libghostty: libghostty widens before its cap refuses the
    // 65th scalar. The engine follows the reference printer; the oracle's answer is printed for the record.
    let text = format!("\u{2764}{}\u{FE0F}", "\u{301}".repeat(70));
    let (e, r) = (
        engine_cells(&text, WidthMode::Grapheme),
        reference_cells(&text, WidthMode::Grapheme),
    );
    assert_eq!(e, r);
    println!("oracle: {:?}", oracle_cells(&text, WidthMode::Grapheme));
}
