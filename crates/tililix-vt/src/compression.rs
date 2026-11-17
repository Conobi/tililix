//! Idle scrollback compression: one bounded step, the activity token that says
//! when another pass is worth running, and the memory a terminal holds.
//!
//! libghostty-vt compresses cold primary-screen history (never the viewport, the
//! active rows or the alternate screen), keeps the logical limits unchanged and
//! restores a page transparently when anything reads it. It starts no timer or
//! thread: the embedder decides when to step, under its terminal lock.

use crate::ffi;
use crate::terminal::Terminal;

/// What one incremental step asks of the scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressionStep {
    /// More work remains: step again while the terminal stays idle.
    Pending,
    /// The pass is finished (not every page necessarily shrank); nothing more to do
    /// until the activity token changes.
    Complete,
    /// This target cannot reclaim memory, or the library refused the call; never step again.
    Unsupported,
}

/// Memory held by a terminal's pages, both screens summed.
///
/// `resident_bytes` is physical memory and the figure to budget against; a compressed
/// page counts only its compressed size. `virtual_bytes` never shrinks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    pub supported: bool,
    pub pages: u64,
    pub virtual_bytes: u64,
    pub resident_bytes: u64,
    pub compressed_pages: u64,
    pub compressed_bytes: u64,
    pub image_bytes: u64,
    /// What the primary screen's pages count against a stored cap; excludes node
    /// structs and allocator overhead (about 4% at 100k nodes).
    pub stored_bytes: u64,
}

impl Terminal {
    /// libghostty's compression activity token: equality is the only meaningful
    /// operation (it wraps; direction means nothing). It moves on output that grows
    /// history, viewport scrolls, resizes and row erasure, not on a compression step
    /// or on a read that decompresses a page. 0 if the library refuses.
    pub fn compression_token(&self) -> u64 {
        ffi::terminal_compression_activity(self.raw_handle()).unwrap_or(0)
    }

    /// Runs one bounded incremental step (at most one page encoded, eight inspected).
    /// The caller holds the terminal exclusively, which `&mut self` states.
    pub fn compress_step(&mut self) -> CompressionStep {
        match ffi::terminal_compress(
            self.raw_handle_mut(),
            ffi::GHOSTTY_TERMINAL_COMPRESSION_MODE_INCREMENTAL,
        ) {
            Some(ffi::GHOSTTY_TERMINAL_COMPRESSION_RESULT_PENDING) => CompressionStep::Pending,
            Some(ffi::GHOSTTY_TERMINAL_COMPRESSION_RESULT_COMPLETE) => CompressionStep::Complete,
            _ => CompressionStep::Unsupported,
        }
    }

    /// Memory held now. Visits every page (never decompresses one): call it once per
    /// pass, not per write.
    pub fn memory_usage(&self) -> MemoryUsage {
        let Ok(raw) = ffi::terminal_data_memory_usage(
            self.raw_handle(),
            ffi::GhosttyTerminalMemoryUsage::init_sized(),
        ) else {
            return MemoryUsage::default();
        };
        MemoryUsage {
            supported: raw.compression_supported,
            pages: raw.primary_pages.saturating_add(raw.alternate_pages),
            virtual_bytes: raw
                .primary_virtual_bytes
                .saturating_add(raw.alternate_virtual_bytes),
            resident_bytes: raw
                .primary_resident_bytes
                .saturating_add(raw.alternate_resident_bytes),
            compressed_pages: raw
                .primary_compressed_pages
                .saturating_add(raw.alternate_compressed_pages),
            compressed_bytes: raw
                .primary_compressed_bytes
                .saturating_add(raw.alternate_compressed_bytes),
            image_bytes: raw
                .primary_image_bytes
                .saturating_add(raw.alternate_image_bytes),
            stored_bytes: ffi::terminal_scrollback_stored_bytes(self.raw_handle()) as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_lines(term: &mut Terminal, range: std::ops::Range<usize>) {
        let mut text = String::new();
        for n in range {
            text.push_str(&format!(
                "line {n:07}: the quick brown fox jumps over the lazy dog\r\n"
            ));
        }
        term.feed(text.as_bytes());
    }

    fn drain(term: &mut Terminal) {
        for _ in 0..200_000 {
            if term.compress_step() != CompressionStep::Pending {
                return;
            }
        }
        panic!("a pass never ended");
    }

    /// Compression must not let a terminal keep more history than its byte cap: the cap
    /// counts uncompressed size, so a compressing and a plain terminal prune identically.
    #[test]
    fn a_byte_cap_prunes_identically_with_and_without_compression() {
        const CAP: usize = 4 << 20;
        let make = || {
            let term = Terminal::new(24, 80, 0).expect("terminal");
            let rc =
                ffi::terminal_set_scrollback_limits(term.raw_handle(), Some(CAP), Some(usize::MAX));
            assert!(rc.is_ok(), "the cap was refused: {rc:?}");
            // A zero scrollback counts stored bytes; this test is about the logical cap.
            let mode = ffi::terminal_set_scrollback_bytes_mode(
                term.raw_handle(),
                ffi::GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_LOGICAL,
            );
            assert!(mode.is_ok(), "the mode was refused: {mode:?}");
            term
        };
        let (mut plain, mut packed) = (make(), make());
        for start in (0..60_000).step_by(3_000) {
            feed_lines(&mut plain, start..start + 3_000);
            feed_lines(&mut packed, start..start + 3_000);
            drain(&mut packed);
        }
        assert!(plain.scrollback_rows() < 57_000, "the cap pruned nothing");
        assert_eq!(packed.scrollback_rows(), plain.scrollback_rows());
        assert!(packed.memory_usage().compressed_pages > 0);
    }
}

#[cfg(test)]
mod stored_cap_tests {
    use super::*;
    use crate::terminal::scrollback_page_margin;

    /// Small enough to reach in a test, large enough to hold several pages.
    const CAP: usize = 24 << 20;

    fn line(n: usize) -> String {
        format!("line {n:07}: the quick brown fox jumps over the lazy dog\r\n")
    }

    fn feed(t: &mut Terminal, range: std::ops::Range<usize>) {
        let mut chunk = String::new();
        for n in range {
            chunk.push_str(&line(n));
            if chunk.len() > (1 << 20) {
                t.feed(chunk.as_bytes());
                chunk.clear();
            }
        }
        t.feed(chunk.as_bytes());
    }

    /// A zero-scrollback terminal under a `CAP` byte cap counted in `mode`, compressing
    /// while it grows from a third of the cap (the default budget is above `CAP`).
    fn capped(mode: i32) -> Terminal {
        let t = Terminal::new(24, 80, 0).expect("terminal");
        ffi::terminal_set_scrollback_limits(t.raw_handle(), Some(CAP), Some(usize::MAX))
            .expect("limits");
        ffi::terminal_set_scrollback_bytes_mode(t.raw_handle(), mode).expect("mode");
        ffi::terminal_set_scrollback_resident_budget(t.raw_handle(), Some(CAP / 3))
            .expect("budget");
        t
    }

    #[test]
    fn the_stored_cap_keeps_several_times_the_lines_of_the_logical_cap() {
        let mut stored = capped(ffi::GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_STORED);
        let mut logical = capped(ffi::GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_LOGICAL);
        let n = 900_000;
        feed(&mut stored, 0..n);
        feed(&mut logical, 0..n);
        assert!(ffi::terminal_scrollback_stored_bytes(stored.raw_handle()) <= CAP + (1 << 20));
        assert!(
            stored.scrollback_rows() > 3 * logical.scrollback_rows(),
            "stored kept {} rows, logical {}",
            stored.scrollback_rows(),
            logical.scrollback_rows()
        );
    }

    fn read_everything(t: &Terminal) {
        let total = t.total_rows();
        let mut rows = crate::reader::RowText::new();
        let mut y = 0;
        while y < total {
            let end = (y + 4_096).min(total);
            t.read_rows(y..end, &mut rows).expect("rows");
            y = end;
        }
    }

    #[test]
    fn reads_never_lose_history() {
        let mut control = capped(ffi::GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_STORED);
        let mut read = capped(ffi::GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_STORED);
        feed(&mut control, 0..700_000);
        feed(&mut read, 0..700_000);
        read_everything(&read); // the search fill and a whole copy
        read_everything(&read);
        feed(&mut control, 700_000..1_000_000);
        feed(&mut read, 700_000..1_000_000);
        assert_eq!(read.scrollback_rows(), control.scrollback_rows());
    }

    #[test]
    fn a_resize_there_and_back_loses_at_most_a_page_of_history() {
        let mut control = capped(ffi::GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_STORED);
        let mut resized = capped(ffi::GHOSTTY_TERMINAL_SCROLLBACK_BYTES_MODE_STORED);
        feed(&mut control, 0..700_000);
        feed(&mut resized, 0..700_000);
        resized.resize(24, 100).expect("resize");
        resized.resize(24, 80).expect("resize back");
        feed(&mut control, 700_000..1_000_000);
        feed(&mut resized, 700_000..1_000_000);
        let (a, b) = (control.scrollback_rows(), resized.scrollback_rows());
        let margin = scrollback_page_margin(80) as u64;
        assert!(
            a.abs_diff(b) <= margin,
            "{a} rows against {b} (margin {margin})"
        );
    }
}
