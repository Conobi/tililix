//! Kitty graphics: command parsing, image store, placements, animation and the shared memory budget.

pub mod kernels;

pub mod limits;

pub mod base64;

pub mod animation;
pub mod command;
pub mod compose;
pub mod display;
pub mod response;

pub mod budget;

pub mod decode;
mod delete;
pub mod placement;
pub mod request;
pub mod resolve;
pub mod scanner;
pub mod store;
pub mod streams;
pub mod transfer;

#[doc(hidden)]
pub mod rig;
