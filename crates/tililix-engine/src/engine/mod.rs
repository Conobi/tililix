//! Terminal behaviour: state, modes, cursor, printer, erase, scroll, resize, reports and the `Engine` facade.
// Every item here is first used by the printer, screen and facade layers; the change that makes the
// last one used deletes this line.
#![allow(dead_code)]

mod charset;
mod clear;
mod coord;
mod cursor;
mod edit;
mod erase;
mod facade;
mod feed;
mod modes;
mod pen;
mod print;
mod region;
mod reset;
#[cfg(any(test, feature = "harness"))]
#[doc(hidden)]
pub mod rig;
mod scroll;
mod state;
mod tabs;

pub use facade::{Engine, EngineConfig, WiringStats};
pub use feed::Fed;
pub use state::{Colours, CursorView};

#[cfg(test)]
mod tests;
