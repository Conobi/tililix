//! Cell geometry from Pango font metrics, in whole device px.

use crate::types::{CellMetrics, FontError, FontSpec};

impl CellMetrics {
    /// Widest printable-ASCII advance, rounded ascent + descent, Pango underline and
    /// strikethrough metrics; deterministic for equal inputs on any context, so another
    /// thread measures the same cell. Not implemented yet: returns `FontError::Unavailable`.
    pub fn measure(_ctx: &pango::Context, _spec: &FontSpec) -> Result<CellMetrics, FontError> {
        Err(FontError::Unavailable("cell metrics"))
    }
}
