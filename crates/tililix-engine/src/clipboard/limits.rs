//! Every numeric bound of OSC 52, OSC 1337 and OSC 5522, in one place.

/// Longest OSC 52 header (the `Pc` selection letters), in bytes, before the first `;`.
pub const OSC52_HEADER_MAX: usize = 16;

/// Largest decoded OSC 52 or OSC 1337 write: the parser's 8 MiB base64 budget, decoded.
pub const OSC52_RAW_MAX: usize = 6 * 1024 * 1024;

/// Largest decoded OSC 5522 write transaction, in bytes, across all MIME types.
///
/// Below the 64 MiB the protocol suggests: a deliberate deviation, answered with `EFBIG`.
pub const WRITE_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Longest OSC 5522 metadata section, in bytes; a longer one is skipped without a reply.
pub const METADATA_MAX: usize = 2_048;

/// Longest OSC 5522 transaction id, in bytes.
pub const ID_MAX: usize = 256;

/// Longest decoded MIME type or alias name, in bytes.
pub const MIME_MAX: usize = 255;

/// Most MIME entries in one OSC 5522 transaction.
pub const MIMES_MAX: usize = 64;

/// Most aliases in one OSC 5522 transaction.
pub const ALIASES_MAX: usize = 64;

/// Largest decoded alias list of one `walias` packet, in bytes.
pub const ALIAS_PAYLOAD_MAX: usize = 24 * 1024;

/// Longest base64 text of a 255-byte MIME value: `4 * ceil(255 / 3)`.
pub(crate) const MIME_B64_MAX: usize = 340;

/// Input bytes decoded per step, so the cap is checked at most this far past.
pub(crate) const FEED_STEP: usize = 4_096;
