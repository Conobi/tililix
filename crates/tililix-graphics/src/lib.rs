//! Kitty graphics protocol engine for Tililix.
//!
//! Intercepts Kitty graphics APC sequences from a PTY byte stream, parses
//! commands, decodes images to Cairo-ready ARGB32 pixels, and manages
//! image storage with placement tracking and FIFO eviction.

pub mod command;
pub mod exec;
pub mod image;
pub mod intercept;
pub mod response;
pub mod storage;

pub use command::{parse_command, Command, ParseError};
pub use exec::execute;
pub use intercept::{ApcInterceptor, InterceptResult};
pub use response::Response;
pub use storage::{ImageStorage, Placement, PlacementKey, SourceRect, StoredImage};
