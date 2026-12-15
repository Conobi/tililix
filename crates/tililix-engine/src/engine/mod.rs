//! Terminal behaviour: state, modes, cursor, printer, erase, scroll, resize, reports and the `Engine` facade.
// Every item here is first used by the printer, screen and facade layers; the change that makes the
// last one used deletes this line.
#![allow(dead_code)]

mod charset;
mod clear;
mod coord;
mod cursor;
mod modes;
mod region;
mod reset;
mod state;
mod tabs;

pub use state::{Colours, CursorView};

#[cfg(test)]
mod tests;

#[cfg(kani)]
#[path = "../../kani/behaviour_state.rs"]
mod proofs;
