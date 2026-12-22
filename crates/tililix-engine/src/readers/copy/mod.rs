//! Plain-text copy of a selection: one shared walk over `read_cells` text with seam joining, control
//! replacement and caps, an emitter seam for later rich formats, and a driver that retries once on a clear.

mod cut;
mod driver;
mod emit;
mod scrub;
mod walk;

pub use cut::{CopyCut, CopyLimits};
pub use driver::{copy, copy_with, finish_with};
pub use emit::{Emitter, PlainEmitter, StyleRef};
pub use scrub::{is_replaced, scrub, REPLACE_REORDER_CONTROLS};

use crate::storage::freeze::id_of;
use crate::storage::ReadError;

/// Largest copy delivered; a copy over it fails and delivers nothing.
pub const COPY_MAX_BYTES: usize = 128 << 20;
/// Bytes one off-lock read asks for: one decoded block per call.
pub const COPY_SLICE_BYTES: usize = 1 << 20;
/// Bytes of closed tail lines one lock hold copies (one block's worth); a longer tail is cut again.
pub const CUT_TAIL_BYTES: usize = 1_310_720;
/// Sealed lines above which the host should run `CopyCut::read` on a worker.
pub const COPY_INLINE_LINES: u64 = 4096;
/// Lines one copy may walk; each costs a `continues` call and an emitter call even when empty.
pub const COPY_MAX_LINES: u64 = 1 << 22;
/// Snapshot renewals one copy may spend while the held-memory cap keeps revoking it.
pub const RENEW_MAX: u32 = 16;

/// Why a copy delivered no text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum CopyError {
    /// Text was erased or the history moved under the copy twice: ask again.
    Retry,
    /// A stored block failed to decode, or storage's line structure disagreed with its text.
    Corrupt {
        /// First line of the damaged range.
        first_line: crate::storage::LineId,
        /// One past its last.
        end_line: crate::storage::LineId,
    },
    /// The text would pass `limit` bytes.
    TooLarge {
        /// The cap that was hit.
        limit: usize,
    },
    /// The selection spans more than `limit` lines.
    TooManyLines {
        /// The cap that was hit.
        limit: u64,
    },
    /// A read the engine refused or that made no progress; a bug, never a state of the terminal.
    Unreadable,
}

/// The same type under the name a formatter-only caller uses.
pub type FormatError = CopyError;

/// Maps a read error; `Revoked` becomes `Retry`, which the cut turns back into a renewal decision.
pub(crate) fn map_read(e: ReadError) -> CopyError {
    match e {
        ReadError::Revoked => CopyError::Retry,
        ReadError::Corrupt {
            first_line,
            end_line,
        } => CopyError::Corrupt {
            first_line,
            end_line,
        },
        _ => CopyError::Unreadable,
    }
}

/// The corrupt-structure error for raw line numbers.
pub(crate) fn corrupt(first: u64, end: u64) -> CopyError {
    CopyError::Corrupt {
        first_line: id_of(first),
        end_line: id_of(end),
    }
}
