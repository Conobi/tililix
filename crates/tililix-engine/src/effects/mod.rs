//! What the host must do or answer: effects, replies, the reply queue and the request table.

mod account;
mod base64;
mod host_text;
// `clippy.toml` flags `crate::sync::{Arc, atomic}` too, because the re-export resolves to the `std`
// originals; only `sync.rs` may name them. These provisional stubs need the cancel flag's type.
#[allow(clippy::disallowed_types)]
mod kitty_stubs;
mod list;
#[cfg(test)]
mod list_tests;
mod queue;
mod reply;
mod request;
mod table;
mod types;
mod writer;

pub use account::{account, drain_reset, Accounted};
pub use host_text::{HostText, HostTextError, HOST_TEXT_MAX};
pub use kitty_stubs::*;
pub use list::{
    DrainBudget, Effect, EffectRef, EffectStats, Effects, NOTIFICATION_MAX, PWD_MAX, TITLE_MAX,
};
pub use queue::{Dropped, ReplyQueue, ReplyStats, REPLY_QUEUE_CAP, SLOT_OVERHEAD};
pub use reply::Reply;
pub use request::{
    Answer, EmptyAnswer, Request, RequestId, RequestKind, Resolution, KITTY_REPLY_MAX,
    READ_MAX_BYTES,
};
pub use table::{RequestTable, TableStats, Taken, DEFAULT_MAX_READS, SUSPEND_CHAIN_MAX};
pub use types::*;
pub use writer::{reply_bytes, write_reply};
