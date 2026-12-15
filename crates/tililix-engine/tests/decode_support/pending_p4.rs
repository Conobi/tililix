//! Row ids whose decoder the SGR/DCS/window plan still has to write. Delete an id when its decoder lands.

/// Rows that must still answer `Unsupported`.
pub const IDS: &[&str] = &["XTWINOPS", "DECRQSS", "XTGETTCAP"];
