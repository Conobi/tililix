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

/// Work counters of the current thread, for the hard bounds of the worst-case gates (feature `work-counters`).
#[cfg(feature = "work-counters")]
pub mod work {
    /// Zeroes every counter.
    pub fn reset() {
        super::print::MEMBER_CALLS.with(|c| c.set(0));
    }

    /// Times the printer asked whether a scalar may join a run since `reset`.
    pub fn member_calls() -> usize {
        super::print::MEMBER_CALLS.with(std::cell::Cell::get)
    }
}

pub use facade::{
    ChecksumFlags, Engine, EngineConfig, HostConfig, HostError, HostInfo, HostLive, Rect,
    ScreenAnchorEvent, ScrolledBy, ViewScroll, WiringStats,
};
pub use feed::Fed;
pub use modes::{Mode, ModeDefaults, ModeError};
pub use state::{Colours, CursorDefault, CursorView, DefaultColours};

#[cfg(test)]
mod tests;
