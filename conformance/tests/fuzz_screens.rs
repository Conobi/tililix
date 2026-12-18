//! Fuzz target for the screens, replies, colours, meta and resize handlers: arbitrary programs and resizes keep
//! the terminal invariants, replies stay well-formed, and splitting the input never changes the result.

mod fuzz_support;

use fuzz_support::{screens_input, Step};
use tililix_engine::engine::rig::{reply_grammar_error, Rig};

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
        let (rows, cols, steps) = screens_input(data);
        let (whole, replies) = run(rows, cols, &steps, false);
        assert_eq!(whole.invariants(), Ok(()), "{rows}x{cols}");
        assert_eq!(reply_grammar_error(&replies), None, "{rows}x{cols}");
        let (split, split_replies) = run(rows, cols, &steps, true);
        assert_eq!(split.snapshot(), whole.snapshot(), "{rows}x{cols}");
        assert_eq!(split_replies, replies, "{rows}x{cols}");
    });
}
