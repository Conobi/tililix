//! The search's copy of a pane's text: ASCII-lowercased history rows in
//! sealed chunks, plus the screen rows (the tail). Every row has a number,
//! `base + screen row`, that never changes while the copy's epoch lives.

use std::collections::VecDeque;
use std::ops::Range;

use tililix_vt::reader::RowText;

/// Our row number: base + screen y. Never reused while the epoch is the same.
pub type AbsRow = u64;

/// A history chunk seals at the first line end past this many bytes.
pub const CHUNK_TARGET: usize = 64 * 1024;
/// A line longer than this is cut at a row boundary; the chunk then continues.
pub const CHUNK_MAX: usize = 256 * 1024;

/// Consecutive rows as one lowercase text: a row that ends a line is
/// followed by `\n`, a soft-wrapped row runs into the next. At most
/// [`CHUNK_MAX`] bytes plus one row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chunk {
    text: Vec<u8>,
    /// Start of each row in `text`.
    starts: Vec<u32>,
    first: AbsRow,
    /// The last row is soft-wrapped: the text continues in the next chunk.
    continues: bool,
    /// Rows trimmed off the front; matches starting in them do not count.
    skip: u32,
}

/// One row of the copy, for tests and models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexRow<'a> {
    pub row: AbsRow,
    pub text: &'a [u8],
    pub wrapped: bool,
}

impl Chunk {
    fn starting_at(first: AbsRow) -> Self {
        Self {
            first,
            ..Self::default()
        }
    }

    /// A history chunk: reserves [`CHUNK_TARGET`] so its growth leaves
    /// little slack.
    fn history_at(first: AbsRow) -> Self {
        Self {
            text: Vec::with_capacity(CHUNK_TARGET),
            ..Self::starting_at(first)
        }
    }

    /// The lowercase text, trimmed rows included.
    pub fn text(&self) -> &[u8] {
        &self.text
    }

    /// The first live row (after a front trim).
    pub fn first_row(&self) -> AbsRow {
        self.first + u64::from(self.skip)
    }

    /// One past the last row.
    pub fn end_row(&self) -> AbsRow {
        self.first + self.starts.len() as u64
    }

    /// The last row is soft-wrapped: the line runs on into the next chunk.
    pub fn continues(&self) -> bool {
        self.continues
    }

    /// Where the live rows start in `text`.
    pub fn live_start(&self) -> usize {
        self.starts
            .get(self.skip as usize)
            .map_or(self.text.len(), |&s| s as usize)
    }

    /// Byte where row `row` starts: the live start for a row before the
    /// chunk, the text's end for a row after it.
    pub fn row_start(&self, row: AbsRow) -> usize {
        if row < self.first_row() {
            return self.live_start();
        }
        usize::try_from(row - self.first)
            .ok()
            .and_then(|i| self.starts.get(i))
            .map_or(self.text.len(), |&s| s as usize)
    }

    /// The row holding byte `at` and the byte's offset in it (clamped to
    /// the chunk's rows; a `\n` belongs to the row it ends).
    pub fn locate(&self, at: usize) -> (AbsRow, u32) {
        let i = self
            .starts
            .partition_point(|&s| s as usize <= at)
            .saturating_sub(1);
        let start = self.starts.get(i).map_or(0, |&s| s as usize);
        (
            self.first + i as u64,
            u32::try_from(at.saturating_sub(start)).unwrap_or(u32::MAX),
        )
    }

    /// Row `row`'s text without its `\n`, and whether it is soft-wrapped.
    fn row(&self, row: AbsRow) -> Option<(&[u8], bool)> {
        let i = usize::try_from(row.checked_sub(self.first)?).ok()?;
        let start = *self.starts.get(i)? as usize;
        let end = self
            .starts
            .get(i + 1)
            .map_or(self.text.len(), |&s| s as usize);
        let bytes = self.text.get(start..end)?;
        Some(match bytes.split_last() {
            Some((b'\n', text)) => (text, false),
            _ => (bytes, true),
        })
    }

    fn push_row(&mut self, text: &[u8], wrapped: bool) {
        self.starts
            .push(u32::try_from(self.text.len()).unwrap_or(u32::MAX));
        let from = self.text.len();
        self.text.extend_from_slice(text);
        self.text[from..].make_ascii_lowercase();
        if !wrapped {
            self.text.push(b'\n');
        }
        self.continues = wrapped;
    }

    /// The sealing rule: past the target at a line end, or at the limit.
    fn full(&self, limits: ChunkLimits) -> bool {
        (self.text.len() >= limits.target && !self.continues) || self.text.len() >= limits.max
    }

    /// Drops the rows before `row` from the live range (bytes stay).
    fn skip_to(&mut self, row: AbsRow) {
        let live = row.clamp(self.first, self.end_row()) - self.first;
        self.skip = self.skip.max(u32::try_from(live).unwrap_or(u32::MAX));
    }

    fn rows(&self) -> impl Iterator<Item = IndexRow<'_>> {
        (self.first_row()..self.end_row()).filter_map(move |row| {
            self.row(row)
                .map(|(text, wrapped)| IndexRow { row, text, wrapped })
        })
    }
}

/// The copy: history chunks oldest first (the back one may still take rows)
/// and the tail (the screen rows), all in one numbering for one epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    history: VecDeque<Chunk>,
    /// The back history chunk still takes appended rows.
    open: bool,
    tail: Chunk,
    epoch: u32,
    grid: (u16, u16),
    base: AbsRow,
    limits: ChunkLimits,
}

/// Where chunks seal: [`CHUNK_TARGET`] and [`CHUNK_MAX`], smaller in tests
/// so small inputs cross many chunk seams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChunkLimits {
    target: usize,
    max: usize,
}

impl Default for ChunkLimits {
    fn default() -> Self {
        Self {
            target: CHUNK_TARGET,
            max: CHUNK_MAX,
        }
    }
}

impl Index {
    /// An empty copy of epoch `epoch`, read on a `cols × rows` grid, base 0.
    pub fn new(epoch: u32, cols: u16, rows: u16) -> Self {
        Self {
            history: VecDeque::new(),
            open: false,
            tail: Chunk::default(),
            epoch,
            grid: (cols, rows),
            base: 0,
            limits: ChunkLimits::default(),
        }
    }

    /// This copy with chunks sealing past `target` bytes at a line end and
    /// cut at `max` (tests: many seams from little text).
    #[cfg(test)]
    pub(crate) fn with_chunk_limits(mut self, target: usize, max: usize) -> Self {
        self.limits = ChunkLimits { target, max };
        self
    }

    /// The copy's epoch: row numbers hold only within it.
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// `(cols, rows)` the copy was read on; another size rewrites every row.
    pub fn grid(&self) -> (u16, u16) {
        self.grid
    }

    /// Screen row `y` is row `base + y`.
    pub fn base(&self) -> AbsRow {
        self.base
    }

    /// After a prune: rows keep their numbers, screen rows map to new ones.
    pub fn set_base(&mut self, base: AbsRow) {
        self.base = base;
    }

    /// The history rows the copy holds (ends where the tail starts once the
    /// tail is current).
    pub fn history_rows(&self) -> Range<AbsRow> {
        let end = self
            .history
            .back()
            .map_or(self.tail.first_row(), Chunk::end_row);
        let start = self.history.front().map_or(end, Chunk::first_row);
        start..end
    }

    /// The screen rows the copy holds.
    pub fn tail_rows(&self) -> Range<AbsRow> {
        self.tail.first_row()..self.tail.end_row()
    }

    /// Appends history rows starting at row `first`; a `first` that does not
    /// follow the history starts the history over there. Tail rows the new
    /// history now covers leave the tail.
    pub fn append_history(&mut self, first: AbsRow, rows: &RowText) {
        if first != self.history_rows().end {
            self.history.clear();
        }
        if self.history.is_empty() {
            self.open = false;
        }
        let mut next = first;
        for i in 0..rows.rows() {
            if !self.open {
                self.history.push_back(Chunk::history_at(next));
                self.open = true;
            }
            let Some(chunk) = self.history.back_mut() else {
                break;
            };
            chunk.push_row(rows.row(i), rows.wrapped.get(i).copied().unwrap_or(false));
            next = chunk.end_row();
            if chunk.full(self.limits) {
                self.open = false;
            }
        }
        let end = self.history_rows().end;
        if self.tail.first_row() < end {
            if self.tail.end_row() <= end {
                self.tail = Chunk::starting_at(end);
            } else {
                self.tail.skip_to(end);
            }
        }
    }

    /// Replaces the screen rows, the first being row `first`.
    pub fn set_tail(&mut self, first: AbsRow, rows: &RowText) {
        let mut tail = Chunk::starting_at(first);
        for i in 0..rows.rows() {
            tail.push_row(rows.row(i), rows.wrapped.get(i).copied().unwrap_or(false));
        }
        self.tail = tail;
    }

    /// Prepends history rows that end where the copy's history starts (the
    /// fill, oldest rows last). A slice that does not end there is dropped.
    /// Its chunks are sealed; the last continues when its last row is wrapped.
    pub fn prepend_history(&mut self, first: AbsRow, rows: &RowText) {
        let end = first + rows.rows() as u64;
        if rows.rows() == 0 || end != self.history_rows().start {
            return;
        }
        let was_empty = self.history.is_empty();
        let mut chunks = Vec::new();
        let mut chunk = Chunk::starting_at(first);
        for i in 0..rows.rows() {
            chunk.push_row(rows.row(i), rows.wrapped.get(i).copied().unwrap_or(false));
            if chunk.full(self.limits) {
                let next = Chunk::starting_at(chunk.end_row());
                chunks.push(std::mem::replace(&mut chunk, next));
            }
        }
        if !chunk.starts.is_empty() {
            chunks.push(chunk);
        }
        for chunk in chunks.into_iter().rev() {
            self.history.push_front(chunk);
        }
        if was_empty {
            self.open = false;
        }
    }

    /// Forgets rows older than `first_live` (pruned by the terminal): whole
    /// chunks drop, a cut chunk skips its rows; the tail too if it starts
    /// before `first_live`.
    pub fn trim_front(&mut self, first_live: AbsRow) {
        while self
            .history
            .front()
            .is_some_and(|c| c.end_row() <= first_live)
        {
            self.history.pop_front();
        }
        if let Some(front) = self.history.front_mut() {
            front.skip_to(first_live);
        }
        if self.history.is_empty() {
            self.open = false;
            if self.tail.first_row() < first_live {
                self.tail.skip_to(first_live);
            }
        }
    }

    /// The newest history row's text, for the anchor check.
    pub fn newest_history_row(&self) -> Option<(AbsRow, &[u8])> {
        let chunk = self.history.back()?;
        let row = chunk
            .end_row()
            .checked_sub(1)
            .filter(|&r| r >= chunk.first_row())?;
        chunk.row(row).map(|(text, _)| (row, text))
    }

    /// Bytes held: text plus row starts, by length. Allocated capacity can
    /// exceed this by Vec growth; a history chunk reserves [`CHUNK_TARGET`]
    /// when it opens so that slack stays small.
    pub fn bytes(&self) -> usize {
        self.history
            .iter()
            .chain(std::iter::once(&self.tail))
            .map(|c| c.text.len() + 4 * c.starts.len())
            .sum()
    }

    /// The longest chunk's text, in bytes (adversary tests).
    pub fn largest_chunk(&self) -> usize {
        self.history.iter().map(|c| c.text.len()).max().unwrap_or(0)
    }

    /// Every live row, history then tail.
    pub fn rows(&self) -> impl Iterator<Item = IndexRow<'_>> {
        self.history
            .iter()
            .chain(std::iter::once(&self.tail))
            .flat_map(Chunk::rows)
    }

    /// History chunks, then the tail as the last one.
    pub fn chunk_count(&self) -> usize {
        self.history.len() + 1
    }

    /// Chunk `i` in [`Index::chunk_count`] order (the tail is the last).
    pub fn chunk(&self, i: usize) -> Option<&Chunk> {
        match i.cmp(&self.history.len()) {
            std::cmp::Ordering::Less => self.history.get(i),
            std::cmp::Ordering::Equal => Some(&self.tail),
            std::cmp::Ordering::Greater => None,
        }
    }

    /// The chunk holding row `row` and the byte where the row starts; a row
    /// just past the history maps to the tail's start.
    pub fn position(&self, row: AbsRow) -> Option<(usize, usize)> {
        let i = self.history.partition_point(|c| c.end_row() <= row);
        match self.history.get(i) {
            Some(chunk) if chunk.first_row() <= row => Some((i, chunk.row_start(row))),
            _ if row >= self.tail.first_row() && row <= self.tail.end_row() => {
                Some((self.history.len(), self.tail.row_start(row)))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;
    use tililix_vt::reader::RowText;

    /// `(text, wrapped)` rows as `read_rows` writes them.
    pub(crate) fn text(rows: &[(&str, bool)]) -> RowText {
        RowText::from_rows(rows.iter().map(|&(t, w)| (t.as_bytes(), w)))
    }

    /// The copy's rows as (number, text, wrapped).
    pub(crate) fn dump(index: &Index) -> Vec<(AbsRow, String, bool)> {
        index
            .rows()
            .map(|r| {
                (
                    r.row,
                    String::from_utf8_lossy(r.text).into_owned(),
                    r.wrapped,
                )
            })
            .collect()
    }

    #[test]
    fn soft_wrapped_rows_join_without_a_newline() {
        let mut index = Index::new(1, 10, 3);
        index.append_history(
            0,
            &text(&[("abcdefghij", true), ("klm", false), ("n", false)]),
        );
        assert_eq!(
            index.chunk(0).map(Chunk::text),
            Some(&b"abcdefghijklm\nn\n"[..])
        );
        assert_eq!(index.history_rows(), 0..3);
        assert_eq!(
            dump(&index),
            vec![
                (0, "abcdefghij".into(), true),
                (1, "klm".into(), false),
                (2, "n".into(), false)
            ]
        );
    }

    #[test]
    fn chunks_seal_at_a_hard_line_end_past_the_target() {
        let mut index = Index::new(1, 80, 3);
        let row = "x".repeat(70);
        let rows: Vec<(&str, bool)> = (0..1000).map(|_| (row.as_str(), false)).collect();
        index.append_history(0, &text(&rows));
        let sizes: Vec<usize> = (0..index.chunk_count() - 1)
            .filter_map(|i| index.chunk(i))
            .map(|c| c.text().len())
            .collect();
        assert!(sizes.len() >= 2, "{sizes:?}");
        for size in &sizes[..sizes.len() - 1] {
            assert!(
                *size >= CHUNK_TARGET && *size < CHUNK_TARGET + 71,
                "sealed just past the target: {size}"
            );
        }
        assert_eq!(index.history_rows(), 0..1000);
    }

    #[test]
    fn a_line_longer_than_the_chunk_limit_is_cut_at_a_row_and_continues() {
        let mut index = Index::new(1, 100, 3);
        let row = "y".repeat(100);
        let rows: Vec<(&str, bool)> = (0..6000).map(|i| (row.as_str(), i < 5999)).collect();
        index.append_history(0, &text(&rows));
        let history = index.chunk_count() - 1;
        assert!(history >= 2);
        for i in 0..history {
            let chunk = index.chunk(i).expect("chunk");
            assert!(
                chunk.text().len() <= CHUNK_MAX + 100,
                "at most the limit plus one row"
            );
            assert_eq!(
                chunk.continues(),
                i + 1 < history,
                "every cut chunk continues; the line ends in the last"
            );
        }
        assert!(index.largest_chunk() <= CHUNK_MAX + 100);
    }

    #[test]
    fn the_tail_follows_the_history_and_appends_drop_its_stale_rows() {
        let mut index = Index::new(1, 10, 2);
        index.set_tail(0, &text(&[("one", false), ("two", false)]));
        assert_eq!(index.history_rows(), 0..0);
        assert_eq!(index.tail_rows(), 0..2);
        // "one" scrolled into history before the tail was read again.
        index.append_history(0, &text(&[("one", false)]));
        assert_eq!(index.history_rows(), 0..1);
        assert_eq!(
            index.tail_rows(),
            1..2,
            "the stale tail keeps only rows after the history"
        );
        index.set_tail(1, &text(&[("two", false), ("three", false)]));
        assert_eq!(dump(&index).len(), 3);
        assert_eq!(index.newest_history_row(), Some((0, &b"one"[..])));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn the_copy_is_ascii_lowercased_with_lengths_and_utf8_kept(rows in proptest::collection::vec(("[A-Za-zÉé中😀 ]{0,12}", any::<bool>()), 1..40)) {
            let rows: Vec<(&str, bool)> = rows.iter().map(|(t, w)| (t.as_str(), *w && !t.is_empty())).collect();
            let mut index = Index::new(1, 12, 2);
            index.append_history(0, &text(&rows));
            for (row, (want, wrapped)) in dump(&index).iter().zip(&rows) {
                prop_assert_eq!(row.1.len(), want.len());
                prop_assert_eq!(&row.1, &want.to_ascii_lowercase());
                prop_assert_eq!(row.2, *wrapped);
            }
        }

        #[test]
        fn every_byte_maps_to_its_row(rows in proptest::collection::vec(("[a-z]{0,9}", any::<bool>()), 1..60)) {
            let rows: Vec<(&str, bool)> = rows.iter().map(|(t, w)| (t.as_str(), *w && !t.is_empty())).collect();
            let mut index = Index::new(1, 9, 2);
            index.append_history(5, &text(&rows));
            let chunk = index.chunk(0).expect("one chunk");
            let mut at = 0usize;
            for (i, (t, wrapped)) in rows.iter().enumerate() {
                for b in 0..t.len() {
                    prop_assert_eq!(chunk.locate(at + b), (5 + i as u64, b as u32));
                }
                at += t.len() + usize::from(!wrapped);
            }
        }
    }

    #[test]
    fn a_filled_slice_ending_in_a_wrapped_row_continues() {
        let mut index = Index::new(1, 4, 2);
        index.set_tail(10, &text(&[("tail", false)]));
        index.prepend_history(8, &text(&[("abcd", true), ("ef", true)]));
        assert_eq!(index.history_rows(), 8..10);
        assert!(
            index.chunk(0).expect("chunk").continues(),
            "its last row runs into the tail"
        );
        index.prepend_history(6, &text(&[("x", false), ("yz", false)]));
        assert!(!index.chunk(0).expect("chunk").continues());
        assert_eq!(index.history_rows(), 6..10);
        index.prepend_history(3, &text(&[("gap", false)]));
        assert_eq!(
            index.history_rows(),
            6..10,
            "a slice that does not end where the copy starts is dropped"
        );
    }

    #[test]
    fn a_trimmed_chunk_starts_its_rows_at_the_first_live_one() {
        let mut index = Index::new(1, 4, 2);
        index.append_history(10, &text(&[("aa", false), ("bb", false), ("cc", false)]));
        index.set_tail(13, &text(&[("tt", false)]));
        index.trim_front(12);
        let chunk = index.chunk(0).expect("the cut chunk");
        assert_eq!(chunk.first_row(), 12);
        assert_eq!(
            chunk.row_start(11),
            chunk.live_start(),
            "a skipped row starts where the live rows do"
        );
        assert_eq!(chunk.row_start(10), chunk.live_start());
        assert_eq!(index.position(11), None, "a trimmed row has no position");
        assert_eq!(index.position(12), Some((0, chunk.live_start())));
        assert_eq!(index.position(13), Some((1, 0)), "the tail's first row");
        assert_eq!(
            index.position(14),
            Some((1, 3)),
            "just past the tail maps to its end"
        );
        assert_eq!(index.position(15), None, "past the tail");
    }

    #[test]
    fn trimming_past_an_empty_history_cuts_the_tail() {
        let mut index = Index::new(1, 4, 4);
        index.set_tail(
            10,
            &text(&[("a", false), ("b", false), ("c", false), ("d", false)]),
        );
        index.trim_front(12);
        assert_eq!(index.tail_rows(), 12..14);
        assert_eq!(dump(&index).first().map(|r| r.0), Some(12));
    }

    #[test]
    fn trim_front_drops_whole_chunks_and_skips_rows_of_a_cut_one() {
        let mut index = Index::new(1, 80, 2);
        let row = "z".repeat(70);
        let rows: Vec<(&str, bool)> = (0..2000).map(|_| (row.as_str(), false)).collect();
        index.append_history(0, &text(&rows));
        let chunks = index.chunk_count();
        let second = index.chunk(1).expect("chunk").first_row();
        index.trim_front(second + 3);
        assert_eq!(index.chunk_count(), chunks - 1, "the first chunk dropped");
        assert_eq!(
            index.history_rows().start,
            second + 3,
            "the cut chunk skips three rows"
        );
        assert_eq!(dump(&index).first().map(|r| r.0), Some(second + 3));
        index.trim_front(5_000);
        assert_eq!(
            index.history_rows(),
            index.history_rows().end..index.history_rows().end,
            "all trimmed"
        );
    }

    /// Rows of the model: `(text, wrapped)`.
    type Rows = Vec<(String, bool)>;

    /// One edit of the copy and of its row model.
    #[derive(Debug, Clone)]
    enum Edit {
        Append(Vec<(String, bool)>),
        Prepend(Vec<(String, bool)>),
        Tail(Vec<(String, bool)>),
        Trim(u64),
    }

    fn rows_strategy() -> impl Strategy<Value = Vec<(String, bool)>> {
        proptest::collection::vec(("[a-zA-Z ]{0,6}", any::<bool>()), 0..8).prop_map(|rows| {
            rows.into_iter()
                .map(|(t, w)| {
                    let w = w && !t.is_empty();
                    (t, w)
                })
                .collect()
        })
    }

    fn edit() -> impl Strategy<Value = Edit> {
        prop_oneof![
            3 => rows_strategy().prop_map(Edit::Append),
            2 => rows_strategy().prop_map(Edit::Prepend),
            2 => rows_strategy().prop_map(Edit::Tail),
            1 => (0u64..6).prop_map(Edit::Trim),
        ]
    }

    fn as_text(rows: &[(String, bool)]) -> RowText {
        RowText::from_rows(rows.iter().map(|(t, w)| (t.as_bytes(), *w)))
    }

    proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]

            #[test]
            fn the_copy_equals_a_fresh_read_after_any_sequence(edits in proptest::collection::vec(edit(), 1..30)) {
                // Model: history rows from `first`, then the tail rows.
                let mut index = Index::new(1, 6, 3);
    let (mut first, mut history, mut tail): (u64, Rows, Rows) = (100, vec![], vec![]);
                index.set_tail(100, &as_text(&[]));
                for edit in edits {
                    match edit {
                        Edit::Append(rows) => {
                            let at = first + history.len() as u64;
                            index.append_history(at, &as_text(&rows));
                            history.extend(rows.iter().cloned());
                            // The tail's rows the history now covers are gone.
                            let covered = rows.len().min(tail.len());
                            tail.drain(..covered);
                            index.set_tail(first + history.len() as u64, &as_text(&tail));
                        }
                        Edit::Prepend(rows) => {
                            let n = rows.len() as u64;
                            if n > first { continue; }
                            index.prepend_history(first - n, &as_text(&rows));
                            first -= n;
                            let mut all = rows.clone();
                            all.append(&mut history);
                            history = all;
                        }
                        Edit::Tail(rows) => {
                            index.set_tail(first + history.len() as u64, &as_text(&rows));
                            tail = rows;
                        }
                        Edit::Trim(k) => {
                            let k = k.min(history.len() as u64);
                            index.trim_front(first + k);
                            history.drain(..k as usize);
                            first += k;
                        }
                    }
                    let want: Vec<(AbsRow, String, bool)> = history
                        .iter()
                        .chain(tail.iter())
                        .enumerate()
                        .map(|(i, (t, w))| (first + i as u64, t.to_ascii_lowercase(), *w))
                        .collect();
                    prop_assert_eq!(dump(&index), want);
                }
            }
        }
}
