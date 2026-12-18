//! The hostile print workloads of the worst-case gate, shared with the readers digest.

/// Every mode name `workload` knows.
#[allow(dead_code)] // read by the readers digest; the speed gate links the module without it
pub const MODES: [&str; 7] = [
    "ascii",
    "head",
    "pair01",
    "disq",
    "wide_ok",
    "sgr_between",
    "mode_flip",
];

/// `bytes` bytes of the repeated unit of `mode`; empty for an unknown mode.
pub fn workload(mode: &str, bytes: usize) -> Vec<u8> {
    let ascii = [vec![b'x'; 78], b"\r\n".to_vec()].concat();
    let unit: Vec<u8> = match mode {
        "ascii" => ascii,
        // Every row ends with a spacer head and the wide scalar opens the next row.
        "head" => ["世".as_bytes(), &[b'a'; 77]].concat(),
        // A narrow run overwrites the pair at columns 0 and 1 of every row.
        "pair01" => ["世\r".as_bytes(), &[b'a'; 80]].concat(),
        // A scalar that never joins a run after every run member.
        "disq" => "世\u{10EEEE}".as_bytes().to_vec(),
        "wide_ok" => "世世a".as_bytes().to_vec(),
        "sgr_between" => b"\x1b[31mab\x1b[32mab".to_vec(),
        "mode_flip" => b"ab\x1b[?7l\x1b[?7h".to_vec(),
        _ => return Vec::new(),
    };
    unit.iter().copied().cycle().take(bytes).collect()
}
