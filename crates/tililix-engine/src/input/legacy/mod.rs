//! Key types, the function-key table and the legacy keyboard encoder.
//!
//! The types every key path shares (`Key`, `KeyEvent`, `KeyModes`, `KeyBytes`, `encode_key`)
//! live here because `encode_key` must exist before the Kitty encoder does; the Kitty path
//! plugs in through `seam`.

pub(crate) mod bytes;
mod ctrl;
mod encode;
mod event;
mod key;
mod seam;
mod tables;

pub use bytes::KeyBytes;
pub use encode::encode_key;
pub use event::{KeyError, KeyEvent, KeyModes, KEY_OUT_MAX, MAX_KEY_TEXT};
pub use key::{Key, KeyAction};

#[cfg(kani)]
#[path = "../../../kani/legacy_keys.rs"]
mod proofs;
