//! Mouse selection rules on a logical line's characters: words, lines, the reading-order union
//! a word or line drag selects, and the drag threshold. Deterministic; no terminal.

use std::ops::RangeInclusive;

/// Characters that belong to a word besides alphanumerics: Tilix's default
/// `select-by-word-chars`, so a URL or path is one word and `=` or `@` split one.
const WORD_PUNCTUATION: &str = "-,./?%&#:_";

/// Whether `c` belongs to a word: alphanumeric (accented letters and CJK ideographs included)
/// or in [`WORD_PUNCTUATION`]; quotes, brackets, spaces and empty cells (`'\0'`) end words.
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || WORD_PUNCTUATION.contains(c)
}

/// The maximal run of word characters around index `i` of `line`, or `i..=i` when `line[i]` is
/// not one (or `i` is past the end). Runs cross soft wraps: `line` is a whole logical line.
pub fn word_bounds(line: &[char], i: usize) -> RangeInclusive<usize> {
    if !line.get(i).is_some_and(|&c| is_word_char(c)) {
        return i..=i;
    }
    let start = line[..i]
        .iter()
        .rposition(|&c| !is_word_char(c))
        .map_or(0, |p| p + 1);
    let end = line[i..]
        .iter()
        .position(|&c| !is_word_char(c))
        .map_or(line.len(), |p| i + p);
    start..=end - 1
}

/// Every cell of `line`, indentation and trailing blanks included (copy trims the blanks).
pub fn line_bounds(line: &[char]) -> RangeInclusive<usize> {
    0..=line.len().saturating_sub(1)
}

/// The smallest reading-order range holding `a` and `b`, each given in either order: what a
/// word or line drag selects from its anchor to the word or line under the pointer.
pub fn hull<T: Ord + Copy>(a: (T, T), b: (T, T)) -> (T, T) {
    (
        a.0.min(a.1).min(b.0).min(b.1),
        a.0.max(a.1).max(b.0).max(b.1),
    )
}

/// Whether a char drag has started: the pointer moved `dx` across from the press by at least
/// half of `cell_width` (same unit), or entered another row (Ghostty's rule).
pub fn drag_started(dx: f64, other_row: bool, cell_width: f64) -> bool {
    other_row || 2.0 * dx.abs() >= cell_width
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn a_word_is_a_run_of_word_characters() {
        let line = chars("ls -la ~/src/a.rs|grep x");
        assert_eq!(word_bounds(&line, 1), 0..=1);
        assert_eq!(word_bounds(&line, 4), 3..=5);
        assert_eq!(
            word_bounds(&line, 10),
            8..=16,
            "a tilde is not a word character"
        );
        assert_eq!(word_bounds(&line, 17), 17..=17, "a pipe is its own cell");
        assert_eq!(word_bounds(&line, 2), 2..=2, "a space alone");
    }

    #[test]
    fn a_url_is_one_word_and_equals_and_at_split_words() {
        let line = chars("see https://host/x?a=1&b#c now");
        assert_eq!(word_bounds(&line, 8), 4..=19, "up to the `=`");
        let line = chars("https://host/x");
        assert_eq!(word_bounds(&line, 3), 0..=13);
        let line = chars("a=b user@host");
        assert_eq!(word_bounds(&line, 0), 0..=0);
        assert_eq!(word_bounds(&line, 2), 2..=2);
        assert_eq!(word_bounds(&line, 4), 4..=7);
        assert_eq!(word_bounds(&line, 10), 9..=12);
    }

    #[test]
    fn quotes_and_symbols_end_words_and_letters_do_not() {
        let line = chars("“héllo” 日本語→x…");
        assert_eq!(
            word_bounds(&line, 2),
            1..=5,
            "quotes are not word characters"
        );
        assert_eq!(word_bounds(&line, 8), 8..=10, "ideographs are");
        assert_eq!(word_bounds(&line, 11), 11..=11, "an arrow ends a word");
        assert_eq!(word_bounds(&line, 13), 13..=13, "so does an ellipsis");
    }

    #[test]
    fn empty_cells_are_one_cell_words_and_a_line_is_every_cell() {
        let line = chars("  ab\0\0");
        assert_eq!(word_bounds(&line, 4), 4..=4);
        assert_eq!(line_bounds(&line), 0..=5, "indentation and blanks included");
    }

    #[test]
    fn the_hull_takes_either_order() {
        assert_eq!(hull((5, 2), (9, 7)), (2, 9));
        assert_eq!(hull((1, 1), (0, 0)), (0, 1));
    }

    #[test]
    fn half_a_cell_starts_a_drag() {
        assert!(!drag_started(4.9, false, 10.0));
        assert!(drag_started(-5.0, false, 10.0));
        assert!(drag_started(0.0, true, 10.0));
    }

    fn line() -> impl Strategy<Value = Vec<char>> {
        let cells = vec![
            'a', 'Z', '7', 'é', '日', '-', '/', '_', '·', ' ', '\0', '"', '|', '→', '(',
        ];
        prop::collection::vec(prop::sample::select(cells), 1..60)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn word_bounds_hold_the_index_and_a_maximal_run(line in line(), pick in any::<prop::sample::Index>()) {
            let i = pick.index(line.len());
            let range = word_bounds(&line, i);
            prop_assert!(range.contains(&i));
            if is_word_char(line[i]) {
                let (start, end) = (*range.start(), *range.end());
                prop_assert!(line[start..=end].iter().all(|&c| is_word_char(c)));
                prop_assert!(start == 0 || !is_word_char(line[start - 1]));
                prop_assert!(end + 1 == line.len() || !is_word_char(line[end + 1]));
            } else {
                prop_assert_eq!(range, i..=i);
            }
        }

        #[test]
        fn line_bounds_cover_the_line(line in line()) {
            prop_assert_eq!(line_bounds(&line), 0..=line.len() - 1);
        }

        #[test]
        fn the_hull_holds_both_ranges_and_nothing_outside(
            a in (0u32..100, 0u32..100),
            b in (0u32..100, 0u32..100),
        ) {
            let (lo, hi) = hull(a, b);
            let ends = [a.0, a.1, b.0, b.1];
            prop_assert!(ends.iter().all(|&x| lo <= x && x <= hi));
            prop_assert!(ends.contains(&lo) && ends.contains(&hi));
        }

        #[test]
        fn the_drag_threshold_is_monotonic(
            d in 0.0f64..50.0,
            more in 0.0f64..50.0,
            width in 1.0f64..40.0,
            other_row in any::<bool>(),
        ) {
            if drag_started(d, other_row, width) {
                prop_assert!(drag_started(d + more, other_row, width));
                prop_assert!(drag_started(-(d + more), other_row, width));
            }
            prop_assert!(drag_started(d, true, width));
        }
    }
}
