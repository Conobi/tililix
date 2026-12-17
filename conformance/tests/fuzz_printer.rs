//! Fuzz target for the printer, erase, edit and scroll handlers: arbitrary bytes on arbitrary small grids keep
//! the terminal invariants, and splitting the input never changes the result.

use tililix_engine::engine::rig::Rig;

const PIECES: &[&str] = &[
    "a",
    "hello",
    "世",
    "e\u{301}",
    "\u{2764}\u{FE0F}",
    "\u{1F468}\u{200D}\u{1F469}",
    "\r\n",
    "\x08",
    "\t",
    "\x1b[@",
    "\x1b[3@",
    "\x1b[P",
    "\x1b[65535P",
    "\x1b[X",
    "\x1b[65535X",
    "\x1b[K",
    "\x1b[1K",
    "\x1b[2K",
    "\x1b[J",
    "\x1b[1J",
    "\x1b[2J",
    "\x1b[L",
    "\x1b[65535L",
    "\x1b[M",
    "\x1b[S",
    "\x1b[65535T",
    "\x1b[b",
    "\x1b[65535b",
    "\x1b[4h",
    "\x1b[4l",
    "\x1b[?7l",
    "\x1b[?7h",
    "\x1b[7m",
    "\x1b[44m",
    "\x1b[0m",
    "\x1b[3;5r",
    "\x1b[?69h",
    "\x1b[?69l",
    "\x1b[2;6s",
    "\x1b[2;3H",
    "\x1b[H",
    "\x1b[3A",
    "\x1b[3B",
    "\x1b[3C",
    "\x1b[3D",
    "\x1b[1\"q",
    "\x1b[0\"q",
    "\x1b[?2K",
    "\x1b[2'}",
    "\x1b[3'~",
    "\x1bM",
    "\x1bE",
    "\x1b6",
    "\x1b9",
    "\x1b(0",
    "\x1b(B",
    "\x0e",
    "\x0f",
    "\x1b7",
    "\x1b8",
    "\x1b[!p",
    "\x1b#8",
    "\x1b[?2027h",
];

fn build(data: &[u8]) -> (u16, u16, Vec<u8>) {
    let (rows, cols) = match data {
        [r, c, ..] => (1 + u16::from(*r % 8), 1 + u16::from(*c % 12)),
        _ => (2, 4),
    };
    let mut bytes = Vec::new();
    for pair in data.get(2..).unwrap_or_default().chunks(1) {
        let i = usize::from(pair[0]) % (PIECES.len() + 8);
        match PIECES.get(i) {
            Some(p) => bytes.extend_from_slice(p.as_bytes()),
            None => bytes.push(pair[0]),
        }
    }
    (rows, cols, bytes)
}

#[test]
fn any_program_keeps_the_terminal_valid_and_split_invariant() {
    bolero::check!().with_type::<Vec<u8>>().for_each(|data| {
        let (rows, cols, bytes) = build(data);
        let mut whole = Rig::new(rows, cols);
        whole.set_history(false);
        whole.feed(&bytes);
        assert_eq!(whole.invariants(), Ok(()), "{rows}x{cols} {bytes:?}");
        let cut = bytes.len() / 2;
        let mut split = Rig::new(rows, cols);
        split.set_history(false);
        split.feed(&bytes[..cut]);
        split.feed(&bytes[cut..]);
        assert_eq!(
            split.snapshot(),
            whole.snapshot(),
            "{rows}x{cols} cut at {cut}: {bytes:?}"
        );
    });
}
