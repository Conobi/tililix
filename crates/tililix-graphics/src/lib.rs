//! Kitty graphics protocol engine for Tililix.
//!
//! Intercepts, parses, and executes Kitty graphics protocol commands,
//! managing image storage and producing protocol responses.

pub mod command;
pub mod exec;
pub mod image;
pub mod intercept;
pub mod response;
pub mod storage;
