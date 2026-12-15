//! Builders, a runner and an independent reference model for the mouse tests.

#![allow(dead_code)]

mod model;

#[allow(unused_imports)] // only some test crates use the model
pub use model::Model;

use tililix_engine::input::mouse::{
    encode_mouse, MouseButton, MouseEvent, MouseFormat, MouseGeometry, MouseKind, MouseModes,
    MouseState, MouseTracking,
};
use tililix_engine::input::Mods;

pub const TRACKINGS: [MouseTracking; 5] = [
    MouseTracking::None,
    MouseTracking::X10,
    MouseTracking::Normal,
    MouseTracking::Button,
    MouseTracking::Any,
];

pub const FORMATS: [MouseFormat; 5] = [
    MouseFormat::X10,
    MouseFormat::Utf8,
    MouseFormat::Sgr,
    MouseFormat::Urxvt,
    MouseFormat::SgrPixels,
];

pub const BUTTONS: [MouseButton; 12] = [
    MouseButton::Unknown,
    MouseButton::Left,
    MouseButton::Middle,
    MouseButton::Right,
    MouseButton::Four,
    MouseButton::Five,
    MouseButton::Six,
    MouseButton::Seven,
    MouseButton::Eight,
    MouseButton::Nine,
    MouseButton::Ten,
    MouseButton::Eleven,
];

/// A geometry from non-zero sizes.
pub fn geo(sw: u32, sh: u32, cw: u32, ch: u32) -> MouseGeometry {
    MouseGeometry::new(sw, sh, cw, ch).expect("non-zero cells")
}

/// 1000 x 1000 pixels of 1 x 1 cells: Ghostty's own test size.
pub fn unit() -> MouseGeometry {
    geo(1000, 1000, 1, 1)
}

/// The geometry of the GTK tests: 640 x 384 pixels, 8 x 16 cells (80 x 24).
pub fn gtk() -> MouseGeometry {
    geo(640, 384, 8, 16)
}

pub fn modes(tracking: MouseTracking, format: MouseFormat) -> MouseModes {
    MouseModes { tracking, format }
}

pub fn mods(shift: bool, alt: bool, ctrl: bool) -> Mods {
    let mut m = Mods::default();
    if shift {
        m |= Mods::SHIFT;
    }
    if alt {
        m |= Mods::ALT;
    }
    if ctrl {
        m |= Mods::CTRL;
    }
    m
}

pub fn event(kind: MouseKind, x: f32, y: f32) -> MouseEvent {
    MouseEvent {
        kind,
        mods: Mods::default(),
        x,
        y,
    }
}

pub fn with_mods(mut e: MouseEvent, mods: Mods) -> MouseEvent {
    e.mods = mods;
    e
}

/// Encodes and copies the bytes out.
pub fn run(e: &MouseEvent, m: MouseModes, g: MouseGeometry, s: &mut MouseState) -> Vec<u8> {
    encode_mouse(e, m, g, s).as_slice().to_vec()
}

/// One event on a fresh state.
pub fn once(kind: MouseKind, x: f32, y: f32, m: MouseModes, g: MouseGeometry) -> Vec<u8> {
    run(&event(kind, x, y), m, g, &mut MouseState::default())
}
