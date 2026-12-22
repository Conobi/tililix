//! Search highlights as functions of a frame: matches, as positions, become cell runs.

mod cells;
mod feed;
mod marks;

pub use cells::{locate_joined_byte, row_byte_columns, SearchCells, SearchRun};
pub use feed::{FeedEvent, FeedLimits, FeedStep, HistoryFeed, Restart};
pub use marks::{LineMarks, MarkResolver, ResolveLimits, ResolveStep};
