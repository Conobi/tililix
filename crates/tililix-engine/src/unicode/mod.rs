//! Character width, grapheme segmentation and the generated property tables.

#[doc(hidden)]
#[rustfmt::skip]
pub mod emoji_vs;
mod cluster;
mod grapheme_break;
mod props;
mod text;
#[rustfmt::skip]
mod tables;

pub use cluster::{
    breaks_after_scalar, cluster_width, ClusterLimits, ClusterScan, ClusterWidth, ScanStep,
};
pub use grapheme_break::{grapheme_break, width_effect, BreakState, WidthEffect};
pub use props::{print_width, props, Gb, Props};
pub use text::{
    clusters, is_lone_narrow, is_simple_width, legacy_attaches, narrow_lone,
    printable_ascii_prefix, scan, starts_with_seven_printable, str_width, Clusters, Printable,
    Scanned, Text, WidthMode,
};
