//! The shared walk: text read by storage, as lines joined by `\n`, to emitter calls.

use super::emit::{Emitter, StyleRef};
use super::scrub::scrub;
use super::{corrupt, map_read, CopyError, CopyLimits};
use crate::storage::ReadError;

const SPACES: &str = "                                ";

/// Walks reads in order. A read may end inside a line: the blanks at its end are held until the line
/// continues (written first) or ends (dropped, or written before a seam).
pub(super) struct Walker<E: Emitter> {
    em: E,
    limits: CopyLimits,
    reorder: bool,
    scratch: String,
    held_spaces: usize,
    lines: u64,
}

impl<E: Emitter> Walker<E> {
    pub(super) fn new(em: E, limits: CopyLimits, reorder: bool) -> Walker<E> {
        Walker {
            em,
            limits,
            reorder,
            scratch: String::new(),
            held_spaces: 0,
            lines: 0,
        }
    }

    fn charge(&mut self, n: usize) -> Result<(), CopyError> {
        let limit = self.limits.max_bytes;
        if self.em.out_len().saturating_add(n) > limit || !self.em.reserve(n) {
            return Err(CopyError::TooLarge { limit });
        }
        Ok(())
    }

    fn put(&mut self, s: &str) -> Result<(), CopyError> {
        if s.is_empty() {
            return Ok(());
        }
        self.charge(s.len())?;
        self.em.text(s, StyleRef::plain());
        Ok(())
    }

    fn put_spaces(&mut self, mut n: usize) -> Result<(), CopyError> {
        while n > 0 {
            let k = n.min(SPACES.len());
            self.put(SPACES.get(..k).unwrap_or(" "))?;
            n = n.saturating_sub(k);
        }
        Ok(())
    }

    /// One piece of a line: cleaned, its trailing blanks held back.
    fn segment(&mut self, seg: &str) -> Result<(), CopyError> {
        let mut scratch = std::mem::take(&mut self.scratch);
        let clean = scrub(seg, self.reorder, &mut scratch);
        let body = clean.trim_end_matches(' ');
        let spaces = clean.len().saturating_sub(body.len());
        let r = if body.is_empty() {
            self.held_spaces = self.held_spaces.saturating_add(spaces);
            Ok(())
        } else {
            let held = std::mem::take(&mut self.held_spaces);
            self.put_spaces(held)
                .and_then(|()| self.put(body))
                .map(|()| {
                    self.held_spaces = spaces;
                })
        };
        self.scratch = scratch;
        r
    }

    fn break_after(
        &mut self,
        line: u64,
        soft: &mut dyn FnMut(u64) -> Result<bool, ReadError>,
    ) -> Result<(), CopyError> {
        self.lines = self.lines.saturating_add(1);
        if self.lines > self.limits.max_lines {
            return Err(CopyError::TooManyLines {
                limit: self.limits.max_lines,
            });
        }
        let soft = soft(line).map_err(map_read)?;
        if soft {
            let held = std::mem::take(&mut self.held_spaces);
            self.put_spaces(held)?;
        } else {
            self.held_spaces = 0;
        }
        self.em.line_break(soft);
        Ok(())
    }

    /// Feeds one read that started on `first_line`: `expect_nl` is the number of line ends storage
    /// reported inside `text`; any other count means the stored text and the stored lines disagree.
    pub(super) fn feed(
        &mut self,
        first_line: u64,
        text: &str,
        expect_nl: usize,
        soft: &mut dyn FnMut(u64) -> Result<bool, ReadError>,
    ) -> Result<(), CopyError> {
        let nl = text.bytes().filter(|&b| b == b'\n').count();
        if nl != expect_nl {
            return Err(corrupt(
                first_line,
                first_line.saturating_add(u64::try_from(expect_nl).unwrap_or(u64::MAX)),
            ));
        }
        let mut parts = text.split('\n');
        let mut line = first_line;
        for _ in 0..nl {
            self.segment(parts.next().unwrap_or(""))?;
            self.break_after(line, soft)?;
            line = line.saturating_add(1);
        }
        self.segment(parts.next().unwrap_or(""))
    }

    /// The line `line` ended with no `\n` in the text (the last line of a part).
    pub(super) fn end_line(
        &mut self,
        line: u64,
        soft: &mut dyn FnMut(u64) -> Result<bool, ReadError>,
    ) -> Result<(), CopyError> {
        self.break_after(line, soft)
    }

    /// Gives up the open line (its rest was pruned): a hard break.
    pub(super) fn abandon(&mut self) {
        self.held_spaces = 0;
        self.em.line_break(false);
    }

    pub(super) fn finish(self) -> E::Out {
        self.em.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readers::copy::{CopyLimits, PlainEmitter};
    use crate::storage::ReadError;

    fn walker(limits: CopyLimits) -> Walker<PlainEmitter> {
        Walker::new(PlainEmitter::default(), limits, false)
    }
    fn hard(_: u64) -> Result<bool, ReadError> {
        Ok(false)
    }

    #[test]
    fn lines_are_joined_by_newlines_and_trailing_blanks_trimmed() {
        let mut w = walker(CopyLimits::default());
        w.feed(10, "ab  \n\ncd\u{9b} \nef", 3, &mut hard).unwrap();
        assert_eq!(w.finish(), "ab\n\ncd\nef");
    }

    #[test]
    fn a_line_cut_across_slices_keeps_its_interior_spaces_and_loses_trailing_ones() {
        let mut w = walker(CopyLimits::default());
        w.feed(0, "ab  ", 0, &mut hard).unwrap();
        w.feed(0, "  ", 0, &mut hard).unwrap();
        w.feed(0, "cd  ", 0, &mut hard).unwrap();
        w.end_line(0, &mut hard).unwrap();
        w.feed(1, "x", 0, &mut hard).unwrap();
        assert_eq!(w.finish(), "ab    cd\nx");
    }

    #[test]
    fn a_seam_joins_two_lines_and_keeps_the_spaces_before_it() {
        let mut soft = |l: u64| Ok(l == 4);
        let mut w = walker(CopyLimits::default());
        w.feed(4, "head\u{85}\ntail", 1, &mut soft).unwrap();
        assert_eq!(w.finish(), "head tail");
    }

    #[test]
    fn a_newline_count_that_disagrees_is_corrupt() {
        let mut w = walker(CopyLimits::default());
        let err = w.feed(7, "a\nb\nc", 1, &mut hard).unwrap_err();
        assert!(matches!(err, CopyError::Corrupt { .. }), "{err:?}");
        let mut w = walker(CopyLimits::default());
        assert!(w.feed(7, "a\nb", 1, &mut hard).is_ok());
    }

    #[test]
    fn the_byte_cap_is_exact() {
        let lim = CopyLimits {
            max_bytes: 5,
            ..CopyLimits::default()
        };
        let mut w = walker(lim);
        w.feed(0, "abcde", 0, &mut hard).unwrap();
        assert_eq!(w.finish(), "abcde");
        let mut w = walker(lim);
        assert_eq!(
            w.feed(0, "abcdef", 0, &mut hard),
            Err(CopyError::TooLarge { limit: 5 })
        );
        let mut w = walker(lim);
        // held breaks count: "ab", two breaks, "c" is 5 bytes; one more byte is refused
        w.feed(0, "ab\n\nc", 2, &mut hard).unwrap();
        assert_eq!(
            w.feed(2, "d", 0, &mut hard),
            Err(CopyError::TooLarge { limit: 5 })
        );
    }

    #[test]
    fn the_line_cap_counts_empty_lines() {
        let lim = CopyLimits {
            max_lines: 3,
            ..CopyLimits::default()
        };
        let mut w = walker(lim);
        w.feed(0, "\n\n\n", 3, &mut hard).unwrap();
        assert_eq!(
            w.feed(3, "\n", 1, &mut hard),
            Err(CopyError::TooManyLines { limit: 3 })
        );
    }

    #[test]
    fn an_abandoned_line_ends_hard() {
        let mut w = walker(CopyLimits::default());
        w.feed(0, "ab  ", 0, &mut hard).unwrap();
        w.abandon();
        w.feed(9, "cd", 0, &mut hard).unwrap();
        assert_eq!(w.finish(), "ab\ncd");
    }

    #[test]
    fn a_revoked_continues_call_is_a_retry() {
        let mut w = walker(CopyLimits::default());
        let mut revoked = |_: u64| Err(ReadError::Revoked);
        assert_eq!(w.feed(0, "a\nb", 1, &mut revoked), Err(CopyError::Retry));
    }

    #[test]
    fn reorder_controls_follow_the_flag() {
        let mut w = Walker::new(PlainEmitter::default(), CopyLimits::default(), true);
        w.feed(0, "a\u{202e}b", 0, &mut hard).unwrap();
        assert_eq!(w.finish(), "a b");
        let mut w = Walker::new(PlainEmitter::default(), CopyLimits::default(), false);
        w.feed(0, "a\u{202e}b", 0, &mut hard).unwrap();
        assert_eq!(w.finish(), "a\u{202e}b");
    }
}
