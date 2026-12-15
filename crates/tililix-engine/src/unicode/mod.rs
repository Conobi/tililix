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

pub use cluster::{cluster_width, ClusterLimits, ClusterScan, ClusterWidth, ScanStep};
pub use grapheme_break::{grapheme_break, width_effect, BreakState, WidthEffect};
pub use props::{print_width, props, Gb, Props};
pub use text::{clusters, is_simple_width, legacy_attaches, str_width, Clusters, WidthMode};

#[cfg(kani)]
#[path = "../../kani/unicode_cluster.rs"]
mod proofs;
