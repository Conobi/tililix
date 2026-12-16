//! The Kitty keyboard protocol's key path: the functional-key table, the sequence writer and
//! the flow of libghostty's `kitty()`.
//!
//! Private to the crate: hosts reach it only through `encode_key`, which has already refused
//! over-long text and read a control `unshifted` scalar as unknown.

mod encode;
mod entries;
mod sequence;

pub(crate) use encode::encode;
