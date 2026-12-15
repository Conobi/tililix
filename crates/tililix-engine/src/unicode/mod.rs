//! Character width, grapheme segmentation and the generated property tables.

#[doc(hidden)]
#[rustfmt::skip]
pub mod emoji_vs;
mod props;
#[rustfmt::skip]
mod tables;

pub use props::{print_width, props, Gb, Props};
