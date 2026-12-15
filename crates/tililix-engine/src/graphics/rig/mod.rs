//! Test fixtures shared by the engine's integration tests and the conformance fuzz targets
//! (`conformance` cannot see this crate's `tests/`). Hidden from the docs; one lint island:
//! it is fed only by tests, never by program input.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    missing_docs
)]

pub mod driver;
pub mod fakes;
pub mod png;

pub use driver::{Host, Rig};
