mod copy_support;
mod selection_support;

use copy_support::*;
use proptest::prelude::*;
use selection_support::Pane;

const COLS: u16 = 12;

/// The reference: logical lines as fed, per-line trim, cut at cell offsets (ASCII: cell == byte),
/// joined, trailing newlines dropped.
fn reference(lines: &[String], a: (usize, u32), b: (usize, u32)) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    for k in a.0..=b.0 {
        let l = lines.get(k).map_or("", String::as_str);
        let lo = if k == a.0 { a.1 as usize } else { 0 };
        let hi = if k == b.0 { b.1 as usize + 1 } else { l.len() };
        let s = l.get(lo.min(l.len())..hi.min(l.len())).unwrap_or("");
        out.push(s.trim_end_matches(' ').to_owned());
    }
    let t = out.join("\n");
    let t = t.trim_end_matches('\n');
    (!t.is_empty()).then(|| t.to_owned())
}

fn line_strategy() -> impl Strategy<Value = String> {
    "[a-c ]{0,30}"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn copy_equals_reference_text(
        lines in prop::collection::vec(line_strategy(), 3..40),
        pick in (any::<prop::sample::Index>(), any::<prop::sample::Index>(), 0_u32..40, 0_u32..40),
        small in any::<bool>(),
    ) {
        let mut lines = lines;
        lines.push("tail".to_owned()); // the cursor line is never blank
        let mut p = Pane::new(5, COLS);
        if small { p = p.small_blocks(); }
        p.feed(&lines.join("\r\n"));
        p.settle();
        let n = lines.len();
        let (i, j) = (pick.0.index(n), pick.1.index(n));
        let (a, b) = if (i, pick.2) <= (j, pick.3) { ((i, pick.2), (j, pick.3)) } else { ((j, pick.3), (i, pick.2)) };
        select(&mut p, (a.0 as u64, a.1), (b.0 as u64, b.1));
        let got = copy_text(&mut p).unwrap();
        prop_assert_eq!(got, reference(&lines, a, b));
    }
}

#[test]
fn selection_text_is_width_free() {
    let mut p = Pane::new(6, 20).small_blocks();
    p.feed("one two three four five six seven\r\neight nine ten\r\n\r\neleven");
    p.settle();
    select(&mut p, (0, 4), (3, 3));
    let want = copy_text(&mut p).unwrap();
    for (rows, cols) in [(6, 7), (6, 40), (4, 13), (8, 5), (6, 20)] {
        p.rig.resize(rows, cols).unwrap();
        p.sync();
        assert_eq!(copy_text(&mut p).unwrap(), want, "{rows}x{cols}");
    }
}

/// A start past the end of a row takes nothing from that row, whether the line is still in the
/// live grid or already stored.
#[test]
fn a_position_past_the_end_of_a_full_row_takes_nothing_from_it() {
    let lines = ["", "", "", "", "", "aaa  aa  a a", "", "tail"];
    for stored in [false, true] {
        let mut p = Pane::new(5, COLS).small_blocks();
        let mut text = lines.join("\r\n");
        if stored {
            text.push_str("\r\n1\r\n2\r\n3\r\n4\r\n5");
        }
        p.feed(&text);
        p.settle();
        select(&mut p, (5, 39), (6, 3));
        assert_eq!(copy_text(&mut p).unwrap(), None, "stored {stored}");
    }
}
