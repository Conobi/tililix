//! Terminal behaviour: state, modes, cursor, printer, erase, scroll, resize, reports and the `Engine` facade.

mod apply;
mod charset;
mod clear;
mod colours;
mod coord;
mod cursor;
mod edit;
mod erase;
mod facade;
mod feed;
mod meta;
mod modes;
mod pen;
mod print;
mod region;
mod reports;
mod reset;
mod resize;
#[cfg(any(test, feature = "harness"))]
#[doc(hidden)]
pub mod rig;
mod screens;
mod scroll;
mod state;
mod tabs;

pub use facade::{
    Engine, EngineConfig, HostConfig, HostError, HostInfo, HostLive, ScreenAnchorEvent, ViewScroll,
    WiringStats,
};
pub use feed::Fed;
pub use modes::{Mode, ModeDefaults, ModeError};
pub use state::{Colours, CursorDefault, CursorView, DefaultColours};

#[cfg(test)]
mod tests;
