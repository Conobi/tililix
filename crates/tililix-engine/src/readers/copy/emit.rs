//! The emitter seam: the walk calls it with cleaned text and line breaks; formats differ only here.

use crate::storage::{LinkRef, Style};

/// The style and link of a run of text; plain text ignores both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StyleRef<'a> {
    /// What the run looks like.
    pub style: Style,
    /// The hyperlink the run belongs to.
    pub link: Option<LinkRef<'a>>,
}

impl StyleRef<'static> {
    /// No style, no link: what `read_cells` text carries.
    pub fn plain() -> StyleRef<'static> {
        StyleRef {
            style: Style::default(),
            link: None,
        }
    }
}

/// A sink for the walk. `text` never gets an empty run or a `\n`; the walk has already replaced
/// control scalars and trimmed trailing blanks.
pub trait Emitter {
    /// What `finish` hands back.
    type Out;
    /// Appends a run of text.
    fn text(&mut self, s: &str, style: StyleRef<'_>);
    /// A line ends; `soft` is a wrap or a 1 MiB seam, which adds no newline.
    fn line_break(&mut self, soft: bool);
    /// Bytes the output holds or will hold, held breaks included: the figure the byte cap checks.
    fn out_len(&self) -> usize;
    /// Makes room for `extra` more bytes of output without more than 1.25x growth; `false` when
    /// the allocator refuses.
    fn reserve(&mut self, extra: usize) -> bool {
        let _ = extra;
        true
    }
    /// Ends the output.
    fn finish(self) -> Self::Out;
}

/// Plain text: breaks are written lazily so trailing blank lines never exist.
#[derive(Default, Debug)]
pub struct PlainEmitter {
    out: String,
    held: usize,
}

impl Emitter for PlainEmitter {
    type Out = String;

    fn text(&mut self, s: &str, _style: StyleRef<'_>) {
        if s.is_empty() {
            return;
        }
        for _ in 0..self.held {
            self.out.push('\n');
        }
        self.held = 0;
        self.out.push_str(s);
    }

    fn line_break(&mut self, soft: bool) {
        if !soft {
            self.held = self.held.saturating_add(1);
        }
    }

    fn out_len(&self) -> usize {
        self.out.len().saturating_add(self.held)
    }

    fn reserve(&mut self, extra: usize) -> bool {
        let need = self.out_len().saturating_add(extra);
        if need <= self.out.capacity() {
            return true;
        }
        let target = need.saturating_add(need / 4);
        self.out
            .try_reserve_exact(target.saturating_sub(self.out.len()))
            .is_ok()
    }

    fn finish(self) -> String {
        self.out
    }
}
