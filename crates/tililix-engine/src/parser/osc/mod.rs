//! OSC sub-parsers. The registry rows call these functions by name; each module owns one family.
//!
//! `meta` (title, working directory, hyperlink), `notify` (OSC 9 and its ConEmu forms, progress, OSC 777),
//! `prompt` (OSC 133) and `colour` (OSC 4, 10 to 19, 104, 110 to 119, with the lazy item iterators), over
//! `spec` (one colour specification) and `x11` (colour names).

pub mod colour;
mod meta;
mod notify;
mod prompt;
mod spec;
#[cfg(test)]
mod tests;
mod x11;
mod x11_names;

pub(crate) use colour::{dynamic, dynamic_reset, palette, palette_reset};
pub(crate) use meta::{hyperlink, pwd, title};
pub(crate) use notify::{conemu, rxvt_notify};
pub(crate) use prompt::prompt;

/// Splits at the first `sep`; `None` when it is absent.
fn split_once(bytes: &[u8], sep: u8) -> Option<(&[u8], &[u8])> {
    let at = bytes.iter().position(|&b| b == sep)?;
    Some((bytes.get(..at)?, bytes.get(at.saturating_add(1)..)?))
}
