//! Pango side of the renderer: font table, shaping, features, metrics, rasterisation,
//! sprites, atlases and the per-thread `FontSystem`. No GL.

pub mod atlas;
pub mod catalog;
pub mod features;
pub mod fit;
pub mod fonts;
pub mod metrics;
mod nerd_constraints;
pub mod raster;
pub mod registry;
pub mod shape;
pub mod sprite;
pub mod symbols;
pub mod system;
pub mod weight;
