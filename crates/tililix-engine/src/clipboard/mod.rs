//! Clipboard protocols: OSC 52, OSC 1337 and OSC 5522 writes, reads and policy.
//!
//! Pure: the machines see bytes, a [`ClipboardPolicy`] and a [`ClipboardHost`], and never touch
//! a clock, a file or the system clipboard. The host decides who may write; the engine only
//! raises one [`ClipboardWrite`] per valid write.

mod decode;
mod host;
mod id;
mod kitty5522;
mod limits;
mod location;
mod meta;
mod osc1337;
mod osc52;
mod policy;
mod reply;
mod streams;
mod write;

#[cfg(test)]
mod internals_tests;

pub use host::{ClipboardHost, QueueHost, ReadOutcome};
pub use id::ClipboardId;
pub use limits::{
    ALIASES_MAX, ALIAS_PAYLOAD_MAX, ID_MAX, METADATA_MAX, MIMES_MAX, MIME_MAX, OSC52_HEADER_MAX,
    OSC52_RAW_MAX, WRITE_MAX_BYTES,
};
pub use location::{ClipboardLocation, ClipboardTarget};
pub use policy::{ClipboardPolicy, ReadPolicy};
pub use reply::{Osc5522Kind, Osc5522Reply, Status5522};
pub use streams::{ClipboardCx, ClipboardStreams};
pub use write::{is_text_mime, ClipboardWrite};
