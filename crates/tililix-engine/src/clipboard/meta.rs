//! The OSC 5522 metadata section: `key=value:key=value`, parsed without regard to the payload.

use super::id::ClipboardId;
use super::limits::{MIME_B64_MAX, MIME_MAX};
use crate::graphics::base64::B64Stream;

/// The packet type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    /// Opens a write transaction.
    Write,
    /// Appends data to a MIME, or commits when it names none.
    WData,
    /// Names aliases of a MIME.
    WAlias,
    /// A read: always refused.
    Read,
}

/// The `id` key.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IdField {
    /// No id, or an empty one.
    Absent,
    /// A valid id.
    Valid(ClipboardId),
    /// Too long or with a character outside the alphabet: refused, never truncated.
    Refused,
}

/// The `mime` key, decoded.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MimeField {
    /// No MIME, or an empty one.
    Absent,
    /// A decoded MIME of 1 to 255 bytes.
    Value(String),
    /// Not padded base64, or not UTF-8.
    Invalid,
    /// Longer than 255 bytes.
    TooLong,
}

/// A packet's metadata.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Meta {
    pub(crate) op: Op,
    pub(crate) loc_primary: bool,
    pub(crate) id: IdField,
    pub(crate) mime: MimeField,
}

/// Parses `raw`, or `None` when the packet is dropped without a reply: a record without `=`
/// (an empty section included), and a missing or unknown `type`. The last duplicate key wins and
/// unknown keys are ignored.
pub(crate) fn parse(raw: &[u8]) -> Option<Meta> {
    let mut op: Option<&[u8]> = None;
    let mut loc_primary = false;
    let mut id: &[u8] = &[];
    let mut mime: &[u8] = &[];
    for record in raw.split(|&b| b == b':') {
        let eq = record.iter().position(|&b| b == b'=')?;
        let key = record.get(..eq)?;
        let value = record.get(eq.saturating_add(1)..)?;
        match key {
            b"type" => op = Some(value),
            b"loc" => loc_primary = value == b"primary",
            b"id" => id = value,
            b"mime" => mime = value,
            _ => {}
        }
    }
    let op = match op? {
        b"write" => Op::Write,
        b"wdata" => Op::WData,
        b"walias" => Op::WAlias,
        b"read" => Op::Read,
        _ => return None,
    };
    Some(Meta {
        op,
        loc_primary,
        id: id_field(id),
        mime: decode_mime(mime),
    })
}

fn id_field(value: &[u8]) -> IdField {
    if value.is_empty() {
        return IdField::Absent;
    }
    match ClipboardId::from_bytes(value) {
        Some(id) => IdField::Valid(id),
        None => IdField::Refused,
    }
}

/// Base64 with required padding, as Ghostty decodes metadata values.
fn decode_mime(value: &[u8]) -> MimeField {
    if value.is_empty() {
        return MimeField::Absent;
    }
    if value.len() > MIME_B64_MAX {
        return MimeField::TooLong;
    }
    if !value.len().is_multiple_of(4) {
        return MimeField::Invalid;
    }
    let mut raw = Vec::with_capacity(B64Stream::max_decoded(value.len()));
    let mut stream = B64Stream::new();
    if stream.feed(value, &mut raw).is_err() || stream.finish(&mut raw).is_err() {
        return MimeField::Invalid;
    }
    match String::from_utf8(raw) {
        Ok(text) if text.len() <= MIME_MAX => MimeField::Value(text),
        Ok(_) => MimeField::TooLong,
        Err(_) => MimeField::Invalid,
    }
}
