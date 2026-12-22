//! Per-pane terminal runtime: the terminal behind its lock, the parse thread
//! that feeds it, the events it raises and the wake hand-off to the UI; plus
//! the per-window pacing of unfocused panes' draws, the per-pane search
//! maintainer and the timing of Kitty animation ticks and of idle history maintenance.
//!
//! GTK-free, so every piece is tested without a display. No `unsafe`: FFI
//! stays in `tililix-vt` and `tililix-pty`.

#![forbid(unsafe_code)]

pub mod animation;
pub mod asker_guard;
pub mod codec;
pub mod compression;
pub mod events;
pub mod fair_queue;
pub mod hold;
pub mod kitty_host;
pub mod maintain;
pub mod maintainer;
pub mod medium_file;
pub mod medium_gate;
pub mod pacing;
pub mod pane_port;
pub mod parse;
pub mod reaper;
pub mod shared;
pub mod supervisor;
pub mod term;
pub mod visibility;
pub mod wake;
