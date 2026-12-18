//! Fuzz target for the printer, erase, edit and scroll handlers: arbitrary bytes on arbitrary small grids keep
//! the terminal invariants, and splitting the input never changes the result.

mod fuzz_support;

use fuzz_support::printer_input;
use tililix_engine::engine::rig::Rig;

#[test]
fn any_program_keeps_the_terminal_valid_and_split_invariant() {
    bolero::check!().with_type::<Vec<u8>>().for_each(|data| {
        let (rows, cols, bytes) = printer_input(data);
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
