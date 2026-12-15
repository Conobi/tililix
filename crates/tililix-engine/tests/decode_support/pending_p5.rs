//! Row ids whose decoder the OSC plan still has to write. Delete an id when its decoder lands.

/// Rows that must still answer `Unsupported`.
pub const IDS: &[&str] = &[
    "OSC0", "OSC2", "OSC4", "OSC7", "OSC8", "OSC9", "OSC10", "OSC11", "OSC12", "OSC13", "OSC14",
    "OSC15", "OSC16", "OSC17", "OSC18", "OSC19", "OSC104", "OSC110", "OSC111", "OSC112", "OSC113",
    "OSC114", "OSC115", "OSC116", "OSC117", "OSC118", "OSC119", "OSC133", "OSC777",
];
