//! Kitty graphics: command parsing, image store, placements, animation and the shared memory budget.

pub mod kernels;

pub mod limits;

pub mod base64;

pub mod command;
pub mod response;

pub mod budget;

pub mod decode;
pub mod request;
pub mod streams;
pub mod transfer;

#[doc(hidden)]
pub mod rig;

#[cfg(kani)]
#[path = "../../kani/kitty_foundations.rs"]
mod proofs;

#[cfg(kani)]
#[path = "../../kani/kitty_loader.rs"]
mod loader_proofs;
