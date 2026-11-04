//! Translation of Tililix's GUI text through GNU gettext (glibc's libintl).
//!
//! Lookups go to the `tililix` domain and return the msgid until [`init`]
//! has bound a catalogue in a process whose locale is not `C`: CLI processes
//! never call it, so they stay English. `_f` variants substitute named
//! `{name}` placeholders in one pass ([`fill`]), falling back to the English
//! text when a translation's placeholders differ; `Lang::English` renders shared
//! messages without consulting any catalogue, for logs, the CLI and D-Bus.

#![deny(unsafe_code)]

#[allow(unsafe_code)]
mod ffi;
mod fill;
mod init;
mod lookup;

pub use fill::{fill, isolate, Args};
pub use init::{default_candidates, init, init_with, InitReport, LocaleOutcome};
pub use lookup::{
    gettext, gettext_f, gettext_in, gettext_in_f, gettext_noop, ngettext, ngettext_f,
    ngettext_in_f, npgettext, npgettext_f, pgettext, pgettext_f, pgettext_noop, Lang, Msg, DOMAIN,
};
