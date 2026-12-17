//! Fuzz target for the screens, replies, colours, meta and resize handlers: arbitrary programs and resizes keep
//! the terminal invariants, replies stay well-formed, and splitting the input never changes the result.

use tililix_engine::engine::rig::{reply_grammar_error, Rig};

const PIECES: &[&str] = &[
    "a",
    "hello",
    "\r\n",
    "\t",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?47h",
    "\x1b[?47l",
    "\x1b[?1047h",
    "\x1b[?1047l",
    "\x1b7",
    "\x1b8",
    "\x1b[c",
    "\x1b[>c",
    "\x1b[=c",
    "\x1b[5n",
    "\x1b[6n",
    "\x1b[?6n",
    "\x1b[?25$p",
    "\x1b[4$p",
    "\x1bP$qm\x1b\\",
    "\x1bP$qr\x1b\\",
    "\x1bP$q q\x1b\\",
    "\x1bP$qs\x1b\\",
    "\x1bP+q544E\x1b\\",
    "\x1bP+q4142;4344\x1b\\",
    "\x1b[>0q",
    "\x05",
    "\x1b[18t",
    "\x1b[19t",
    "\x1b[14t",
    "\x1b[?u",
    "\x1b[>3u",
    "\x1b[<u",
    "\x1b[=1;2u",
    "\x1b[?996n",
    "\x1b[?998n",
    "\x1b[?2031h",
    "\x1b[?2033h",
    "\x1b[?2048h",
    "\x1b[?2048l",
    "\x1b[?40h",
    "\x1b[?3h",
    "\x1b[?3l",
    "\x1b]4;1;?\x07",
    "\x1b]4;2;rgb:1/2/3\x07",
    "\x1b]10;?\x07",
    "\x1b]11;rgb:01/02/03\x1b\\",
    "\x1b]12;?\x07",
    "\x1b]104\x07",
    "\x1b]110\x07",
    "\x1b]2;title\x07",
    "\x1b[22;0t",
    "\x1b[23;0t",
    "\x1b]7;file:///a\x07",
    "\x1b]8;;https://x.example/\x1b\\",
    "\x1b]8;;\x1b\\",
    "\x1b]133;A;redraw=1\x07",
    "\x1b]133;A;k=c\x07",
    "\x1b]133;B\x07",
    "\x1b]133;C\x07",
    "\x1b]133;D;0\x07",
    "\x1b]133;L\x07",
    "\x1bc",
    "\x1b[!p",
    "\x1b[2J",
    "\x1b[3;5r",
    "\x1b[?69h",
    "\x1b[2;6s",
    "\x1b[3g",
    "\x1bH",
];

/// Splits the input into a program and a resize schedule: every byte whose high bit is set becomes a resize.
fn build(data: &[u8]) -> (u16, u16, Vec<Step>) {
    let (rows, cols) = match data {
        [r, c, ..] => (1 + u16::from(*r % 8), 1 + u16::from(*c % 12)),
        _ => (2, 4),
    };
    let mut steps = Vec::new();
    let mut iter = data.get(2..).unwrap_or_default().iter();
    while let Some(&b) = iter.next() {
        if b & 0x80 != 0 {
            let r = 1 + u16::from(iter.next().copied().unwrap_or(2) % 9);
            let c = 1 + u16::from(iter.next().copied().unwrap_or(4) % 14);
            steps.push(Step::Resize(r, c));
        } else if let Some(p) = PIECES.get(usize::from(b) % (PIECES.len() + 4)) {
            steps.push(Step::Bytes(p.as_bytes().to_vec()));
        }
    }
    (rows, cols, steps)
}

enum Step {
    Bytes(Vec<u8>),
    Resize(u16, u16),
}

fn run(rows: u16, cols: u16, steps: &[Step], split: bool) -> (Rig, Vec<u8>) {
    let mut rig = Rig::new(rows, cols);
    rig.set_history(false);
    let mut replies = Vec::new();
    for step in steps {
        match step {
            Step::Bytes(b) if split && b.len() > 1 => {
                rig.feed(&b[..b.len() / 2]);
                rig.feed(&b[b.len() / 2..]);
            }
            Step::Bytes(b) => rig.feed(b),
            Step::Resize(r, c) => {
                let _ = rig.resize(*r, *c);
            }
        }
        replies.extend(rig.reply_bytes());
    }
    (rig, replies)
}

#[test]
fn any_program_keeps_the_terminal_valid_replies_well_formed_and_is_split_invariant() {
    bolero::check!().with_type::<Vec<u8>>().for_each(|data| {
        let (rows, cols, steps) = build(data);
        let (whole, replies) = run(rows, cols, &steps, false);
        assert_eq!(whole.invariants(), Ok(()), "{rows}x{cols}");
        assert_eq!(reply_grammar_error(&replies), None, "{rows}x{cols}");
        let (split, split_replies) = run(rows, cols, &steps, true);
        assert_eq!(split.snapshot(), whole.snapshot(), "{rows}x{cols}");
        assert_eq!(split_replies, replies, "{rows}x{cols}");
    });
}
