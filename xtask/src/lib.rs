//! Developer tasks behind `cargo xtask`: Unicode table generation, test-data fetching and
//! the Kitty diacritics table.
//!
//! Adding a command is one `pub mod` line here and one row in `main.rs`.
#![forbid(unsafe_code)]

pub mod cache;
pub mod cli;
pub mod diacritics;
pub mod fetch_test_data;
pub mod gen_unicode;
pub mod refresh_emoji_vs;
