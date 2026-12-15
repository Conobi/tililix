//! Developer tasks behind `cargo xtask`: Unicode table generation, test-data fetching and
//! the Kitty diacritics table.
//!
//! Adding a command is one `pub mod` line here and one row in `main.rs`.
#![forbid(unsafe_code)]

pub mod cache;
pub mod cli;
pub mod derive;
pub mod diacritics;
pub mod emoji_vs;
pub mod fetch;
pub mod fetch_test_data;
pub mod gen_unicode;
pub mod golden;
pub mod icu;
pub mod pins;
pub mod refresh_emoji_vs;
pub mod tables;
