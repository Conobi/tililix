//! `tililix-engine`: a pure-Rust VT engine for Tililix (no `unsafe`, no C).
//!
//! Layering, bottom up. Every directory is owned by one spec; nothing here is
//! added or removed except through the coordinator.
//!
//! - [`storage`]: cells, styles, grids, frozen scrollback, history, anchors.
//! - [`unicode`]: width and grapheme segmentation, generated tables.
//! - [`parser`]: bytes to actions; [`effects`]: what the host must do or answer.
//! - [`input`]: key, mouse, paste and focus encoders.
//! - [`engine`]: terminal state, printer, modes and the `Engine` facade.
//! - [`readers`]: frame capture, selection, copy and viewport reads.
//! - [`graphics`] and [`clipboard`]: Kitty graphics and OSC 52 / 1337 / 5522.
//! - [`sync`]: the one door to thread primitives (`std`, or `shuttle` under `--cfg shuttle`).
#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![deny(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_types,
    clippy::disallowed_methods
)]
#![cfg_attr(
    test,
    allow(
        clippy::arithmetic_side_effects,
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic
    )
)]

pub mod clipboard;
pub mod effects;
pub mod engine;
pub mod graphics;
pub mod input;
pub mod parser;
pub mod readers;
pub mod storage;
#[doc(hidden)]
pub mod sync;
pub mod unicode;
