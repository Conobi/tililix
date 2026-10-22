//! Per-pane terminal runtime: the terminal behind its lock, the parse thread
//! that feeds it, the events it raises and the wake hand-off to the UI; plus
//! the per-window pacing of unfocused panes' draws and the per-pane search
//! worker.
//!
//! GTK-free, so every piece is tested without a display. No `unsafe`: FFI
//! stays in `tililix-vt` and `tililix-pty`.

#![forbid(unsafe_code)]

pub mod events;
pub mod hold;
pub mod pacing;
pub mod parse;
pub mod reaper;
pub mod search;
pub mod shared;
pub mod visibility;
pub mod wake;
