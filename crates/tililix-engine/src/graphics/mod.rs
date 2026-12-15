//! Kitty graphics: command parsing, image store, placements, animation and the shared memory budget.

pub mod kernels;

pub mod limits;

pub mod base64;

pub mod command;
pub mod response;

pub mod budget;

#[cfg(kani)]
#[path = "../../kani/kitty_foundations.rs"]
mod proofs;
