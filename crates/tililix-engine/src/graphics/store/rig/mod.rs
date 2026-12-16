//! Test support for the store: a fake screen. Hidden from the docs; one lint island: it is fed
//! only by tests, never by program input.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    missing_docs
)]

pub mod screen;

pub use screen::FakeScreen;
