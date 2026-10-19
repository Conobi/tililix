//! Translation of Tililix's GUI text through GNU gettext (glibc's libintl).
//!
//! Lookups go to the `tililix` domain and return the msgid until [`init`]
//! has bound a catalogue in a process whose locale is not `C`: CLI processes
//! never call it, so they stay English. `_f` variants substitute named
//! `{name}` placeholders in one pass ([`fill`]); `Lang::English` renders shared
//! messages without consulting any catalogue, for logs, the CLI and D-Bus.

#![deny(unsafe_code)]

mod fill;

pub use fill::{fill, isolate, Args};
