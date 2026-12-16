//! DCS payload decoders: DECRQSS and XTGETTCAP.
//!
//! Neither decoder ever carries request bytes into an action that gets a reply: DECRQSS is an enum, and
//! XTGETTCAP names are looked up in the engine's own table, whose strings are what the reply holds.

use std::fmt;

use crate::parser::action::{Action, DecrqssKind, Query, TcapNames};
use crate::parser::event::Dcs;
use crate::parser::registry::{Decoded, Skip};

/// `DCS $ q Pt ST`: `m`, `r`, `s` and ` q` are the settings; any other payload of up to two bytes is
/// `Other`; a longer one is `Malformed` and unanswered, as libghostty drops it.
pub(crate) fn decode_decrqss<'a>(dcs: &Dcs<'a>) -> Decoded<'a> {
    let kind = match dcs.payload {
        [b'm'] => DecrqssKind::Sgr,
        [b'r'] => DecrqssKind::TopBottom,
        [b's'] => DecrqssKind::LeftRight,
        [b' ', b'q'] => DecrqssKind::CursorStyle,
        [] | [_] | [_, _] => DecrqssKind::Other,
        _ => return Err(Skip::Malformed),
    };
    Ok(Action::Query(Query::Decrqss(kind)))
}

/// `DCS + q Pt ST`: the action keeps the payload; [`TcapNames::iter`] decodes the names. An empty payload
/// asks for nothing and is `Malformed`.
pub(crate) fn decode_xtgettcap<'a>(dcs: &Dcs<'a>) -> Decoded<'a> {
    if dcs.payload.is_empty() {
        return Err(Skip::Malformed);
    }
    Ok(Action::Query(Query::XtGetTcap(TcapNames::new(dcs.payload))))
}

/// The longest capability name a request can carry, in decoded bytes; terminfo names are far shorter.
pub const TCAP_NAME_MAX: usize = 32;

/// The longest hex entry that can decode to a name.
const TCAP_HEX_MAX: usize = TCAP_NAME_MAX * 2;

/// A decoded XTGETTCAP name: 1 to [`TCAP_NAME_MAX`] bytes of any value.
///
/// Meant for lookup in the capability table only; the reply holds the table's string, never these bytes.
/// Bytes past `len` are always zero, so equality is by content.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TcapName {
    len: u8,
    bytes: [u8; TCAP_NAME_MAX],
}

impl TcapName {
    /// The decoded bytes.
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or_default()
    }
}

impl fmt::Debug for TcapName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TcapName(b\"{}\")", self.as_bytes().escape_ascii())
    }
}

/// One entry of an XTGETTCAP request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcapRequest {
    /// A well-formed name: look it up in the capability table.
    Name(TcapName),
    /// Empty, of odd length, not hex, or longer than [`TCAP_NAME_MAX`] bytes: answered as a miss.
    Invalid,
}

impl TcapRequest {
    /// The decoded name, or `None` for an invalid entry.
    pub fn name(&self) -> Option<&[u8]> {
        match self {
            TcapRequest::Name(name) => Some(name.as_bytes()),
            TcapRequest::Invalid => None,
        }
    }
}

/// The entries of an XTGETTCAP payload, in order; allocation-free and fused.
#[derive(Clone, Debug)]
pub struct TcapIter<'a> {
    rest: &'a [u8],
    done: bool,
}

impl<'a> TcapNames<'a> {
    /// One [`TcapRequest`] per `;`-separated entry. A final empty piece is not an entry, so `""` has none
    /// and `"54;"` has one, as in libghostty.
    pub fn iter(&self) -> TcapIter<'a> {
        TcapIter {
            rest: self.hex,
            done: false,
        }
    }
}

impl Iterator for TcapIter<'_> {
    type Item = TcapRequest;

    fn next(&mut self) -> Option<TcapRequest> {
        if self.done {
            return None;
        }
        let entry = match self.rest.iter().position(|&b| b == b';') {
            Some(at) => {
                let (entry, tail) = self.rest.split_at_checked(at)?;
                self.rest = tail.get(1..).unwrap_or_default();
                entry
            }
            None => {
                self.done = true;
                let entry = self.rest;
                self.rest = &[];
                if entry.is_empty() {
                    return None;
                }
                entry
            }
        };
        Some(decode_name(entry))
    }
}

impl std::iter::FusedIterator for TcapIter<'_> {}

/// Decodes one hex entry into a stack buffer; the length is checked before any byte is read.
fn decode_name(hex: &[u8]) -> TcapRequest {
    if hex.is_empty() || hex.len() > TCAP_HEX_MAX {
        return TcapRequest::Invalid;
    }
    let pairs = hex.chunks_exact(2);
    if !pairs.remainder().is_empty() {
        return TcapRequest::Invalid;
    }
    let mut bytes = [0u8; TCAP_NAME_MAX];
    let mut len: u8 = 0;
    for (slot, pair) in bytes.iter_mut().zip(pairs) {
        let [hi, lo] = pair else {
            return TcapRequest::Invalid;
        };
        let (Some(hi), Some(lo)) = (nibble(*hi), nibble(*lo)) else {
            return TcapRequest::Invalid;
        };
        *slot = hi.wrapping_mul(16) | lo;
        len = len.saturating_add(1);
    }
    TcapRequest::Name(TcapName { len, bytes })
}

/// The value of one hex digit, either case.
const fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte.saturating_sub(b'0')),
        b'a'..=b'f' => Some(byte.saturating_sub(b'a').saturating_add(10)),
        b'A'..=b'F' => Some(byte.saturating_sub(b'A').saturating_add(10)),
        _ => None,
    }
}
