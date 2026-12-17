//! Properties of `Engine::feed` over random byte streams: the terminal invariants hold after every feed, a
//! program cannot resize the grid, and any cutting of the input gives the same terminal.

use super::*;

/// Escape sequences, text and controls covering every cold arm (RIS, screen switches, DECCOLM, DECALN),
/// the editing and scrolling operations, the reports, strings, and wide and combining text.
const FRAGMENTS: &[&[u8]] = &[
    b"hello",
    b"x",
    b" ",
    b"\r",
    b"\n",
    b"\x08",
    b"\t",
    b"\x0e",
    b"\x0f",
    b"\x07",
    "世界".as_bytes(),
    "e\u{301}".as_bytes(),
    "👨\u{200d}👩".as_bytes(),
    "\u{2764}\u{fe0f}".as_bytes(),
    b"\x1b[H",
    b"\x1b[3;4H",
    b"\x1b[99;99H",
    b"\x1b[2A",
    b"\x1b[3B",
    b"\x1b[5C",
    b"\x1b[7D",
    b"\x1b[2G",
    b"\x1b[0J",
    b"\x1b[1J",
    b"\x1b[2J",
    b"\x1b[3J",
    b"\x1b[0K",
    b"\x1b[1K",
    b"\x1b[2K",
    b"\x1b[3@",
    b"\x1b[2P",
    b"\x1b[2X",
    b"\x1b[2L",
    b"\x1b[3M",
    b"\x1b[2S",
    b"\x1b[2T",
    b"\x1b[9b",
    b"\x1b[1;31m",
    b"\x1b[0m",
    b"\x1b[38;2;1;2;3m",
    b"\x1b[4:3m",
    b"\x1b[7m",
    b"\x1b[2;5r",
    b"\x1b[r",
    b"\x1b[?69h",
    b"\x1b[?69l",
    b"\x1b[2;6s",
    b"\x1b[?6h",
    b"\x1b[?6l",
    b"\x1b[?7l",
    b"\x1b[?7h",
    b"\x1b[4h",
    b"\x1b[4l",
    b"\x1b[?25l",
    b"\x1b[?25h",
    b"\x1b[?45h",
    b"\x1b[?3h",
    b"\x1b[?3l",
    b"\x1b[?40h",
    b"\x1b[?1049h",
    b"\x1b[?1049l",
    b"\x1b[?47h",
    b"\x1b[?47l",
    b"\x1b[?1047h",
    b"\x1b[?1047l",
    b"\x1b[?1048h",
    b"\x1b[?1048l",
    b"\x1b[?2027h",
    b"\x1b[?2027l",
    b"\x1b[?2026h",
    b"\x1b[?2026l",
    b"\x1b[?1000h",
    b"\x1b[?1006h",
    b"\x1b[?1004h",
    b"\x1b[?1004l",
    b"\x1b[?2048h",
    b"\x1b[?2031h",
    b"\x1b[?2033h",
    b"\x1b[?1049s",
    b"\x1b[?1049r",
    b"\x1b[!p",
    b"\x1bc",
    b"\x1b7",
    b"\x1b8",
    b"\x1b#8",
    b"\x1bM",
    b"\x1bD",
    b"\x1bE",
    b"\x1bH",
    b"\x1b[g",
    b"\x1b[3g",
    b"\x1b(0",
    b"\x1b(B",
    b"\x1b[1 q",
    b"\x1b[2\"q",
    b"\x1b[1\"q",
    b"\x1b]0;a title\x07",
    b"\x1b]2;\x1b\\",
    b"\x1b]7;file:///tmp/x\x07",
    b"\x1b]8;id=1;http://a\x07link\x1b]8;;\x07",
    b"\x1b]133;A\x07",
    b"\x1b]52;c;aGk=\x07",
    b"\x1b]52;c;?\x07",
    b"\x1b]9;note\x07",
    b"\x1b]104\x07",
    b"\x1b]10;?\x07",
    b"\x1b]4;1;rgb:ff/00/00\x07",
    b"\x1b]112\x07",
    b"\x1b[c",
    b"\x1b[>c",
    b"\x1b[5n",
    b"\x1b[6n",
    b"\x1b[?6n",
    b"\x1b[?25$p",
    b"\x1b[4$p",
    b"\x1b[>q",
    b"\x1bP$qm\x1b\\",
    b"\x1bP$qr\x1b\\",
    b"\x1bP+q544E\x1b\\",
    b"\x1b[22;0t",
    b"\x1b[23;0t",
    b"\x1b[18t",
    b"\x1b[8;5;9t",
    b"\x1b[?1;2S",
    b"\xff",
    b"\xc3",
    b"\x1b[",
    b"\x1b]0;cut",
    b"\x1b",
    b"\x1b[1;2;3;4;5;6;7;8;9;10;11;12m",
];

/// xorshift64: deterministic and dependency free.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).unwrap_or(1)).unwrap_or(0)
    }
}

/// A stream of `count` fragments, one in ten random bytes.
fn stream(rng: &mut Rng, count: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..count {
        if rng.below(10) == 0 {
            out.extend((0..1 + rng.below(4)).map(|_| u8::try_from(rng.below(256)).unwrap_or(0)));
        } else {
            out.extend_from_slice(FRAGMENTS[rng.below(FRAGMENTS.len())]);
        }
    }
    out
}

fn size_of(rng: &mut Rng) -> (u16, u16) {
    (
        u16::try_from(2 + rng.below(9)).unwrap_or(2),
        u16::try_from(2 + rng.below(25)).unwrap_or(2),
    )
}

#[test]
fn invariants_hold_after_any_bytes() {
    // Key mutation: a cold arm (RIS, `?1049`, DECCOLM, DECALN) leaves the screens or the cursor inconsistent.
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut printed, mut replied, mut alternate) = (0usize, 0usize, 0usize);
    for round in 0..400 {
        let (rows, cols) = size_of(&mut rng);
        let mut e = if round % 2 == 0 {
            engine(rows, cols)
        } else {
            graphics_engine(rows, cols)
        };
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        for step in 0..12 {
            let n = 1 + rng.below(30);
            let bytes = stream(&mut rng, n);
            e.feed(&bytes, &mut fx);
            assert_eq!(
                e.m.term.invariants(&e.m.screens),
                Ok(()),
                "round {round} step {step}: {bytes:?}"
            );
            if rng.below(4) == 0 {
                let (r, c) = size_of(&mut rng);
                e.resize(Size { rows: r, cols: c }, &mut fx)
                    .expect("a small grid");
                assert_eq!(
                    e.m.term.invariants(&e.m.screens),
                    Ok(()),
                    "round {round} after a resize"
                );
            }
            printed += text(&e).iter().map(String::len).sum::<usize>();
            replied += reply_bytes(&e).len();
            alternate += usize::from(e.active_screen() == ScreenKey::Alternate);
            e.consume_replies(reply_bytes(&e).len());
            drop(fx.drain());
        }
    }
    // The streams reach the printer, the report arms and the alternate screen; the property is not vacuous.
    assert!(
        printed > 10_000 && replied > 5_000 && alternate > 100,
        "{printed} {replied} {alternate}"
    );
}

#[test]
fn a_program_cannot_resize_the_grid() {
    // Key mutation: DECCOLM or a window operation changes the grid itself instead of asking the host.
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    for round in 0..200 {
        let (rows, cols) = size_of(&mut rng);
        let mut e = engine(rows, cols);
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        let want = Size { rows, cols };
        for _ in 0..10 {
            let mut bytes = b"\x1b[?40h\x1b[?3h\x1b[?3l\x1b[8;40;120t\x1b[?1049h".to_vec();
            bytes.extend(stream(&mut rng, 20));
            e.feed(&bytes, &mut fx);
            assert_eq!(e.size(), want, "round {round}");
            assert_eq!(e.m.term.size, want);
            for key in [ScreenKey::Primary, ScreenKey::Alternate] {
                assert_eq!(e.m.screens.get(key).grid().size(), want, "{key:?}");
            }
            drop(fx.drain());
        }
    }
}

/// What a viewer can tell apart: both screens' text, every field of the terminal, the replies and the effects.
/// The engine-owned row hint bits are not read, so they cannot differ.
fn observable(e: &mut Engine, fx: &mut Effects) -> String {
    format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
        text_on(e, ScreenKey::Primary),
        text_on(e, ScreenKey::Alternate),
        e.m.term,
        reply_bytes(e),
        fx.drain().collect::<Vec<_>>(),
    )
}

#[test]
fn chunk_invariance_over_engine_feed() {
    // Key mutation: any state that depends on where a feed ends (a cut scalar, a cut sequence, a cold stop
    // resumed, the REP allowance).
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for round in 0..300 {
        let (rows, cols) = size_of(&mut rng);
        let bytes = stream(&mut rng, 40);
        let mut whole = engine(rows, cols);
        let mut fx_whole = Effects::new(DrainBudget::DEFAULT);
        whole.feed(&bytes, &mut fx_whole);
        let want = observable(&mut whole, &mut fx_whole);

        let mut cuts = vec![0, bytes.len()];
        cuts.extend((0..3).map(|_| rng.below(bytes.len() + 1)));
        cuts.sort_unstable();
        let mut by_cuts = engine(rows, cols);
        let mut fx_cuts = Effects::new(DrainBudget::DEFAULT);
        for pair in cuts.windows(2) {
            by_cuts.feed(&bytes[pair[0]..pair[1]], &mut fx_cuts);
        }
        assert_eq!(
            observable(&mut by_cuts, &mut fx_cuts),
            want,
            "round {round}, cuts {cuts:?}"
        );

        let mut bytewise = engine(rows, cols);
        let mut fx_bytes = Effects::new(DrainBudget::DEFAULT);
        for b in &bytes {
            bytewise.feed(std::slice::from_ref(b), &mut fx_bytes);
        }
        assert_eq!(
            observable(&mut bytewise, &mut fx_bytes),
            want,
            "round {round}, byte at a time"
        );
    }
}

#[test]
fn rep_gives_the_same_terminal_under_any_cut_on_small_and_wide_grids() {
    // Key mutation: the REP allowance depends on where the feed was cut. The allowance is carried from one
    // REP to the next and earns its credit from the REP's own bytes, so no cut can change it.
    for (rows, cols) in [(6u16, 20u16), (50, 200)] {
        for count in [1u32, 119, 140, 1001, 65535] {
            let bytes =
                format!("ab\x1b[4h\x1b[{count}b\x1b[4l\x1b[3;3Hz\x1b[{count}b\x1b[{count}b")
                    .into_bytes();
            let mut fx = Effects::new(DrainBudget::DEFAULT);
            let mut whole = engine(rows, cols);
            whole.feed(&bytes, &mut fx);
            let want = observable(&mut whole, &mut fx);
            for cut in 1..bytes.len() {
                let mut e = engine(rows, cols);
                e.feed(&bytes[..cut], &mut fx);
                e.feed(&bytes[cut..], &mut fx);
                assert!(
                    observable(&mut e, &mut fx) == want,
                    "{rows}x{cols} count {count} cut {cut}"
                );
            }
        }
    }
}

#[test]
fn a_reset_and_insert_mode_flood_costs_a_bounded_number_of_cell_moves_per_byte() {
    // Key mutation: RIS refills the allowance, or the cap grows with the width under IRM. Each cycle is
    // `ESC c`, IRM on, one cell, and a REP of 65535 on a 50 x 300 grid: refilled every cycle it would move
    // about rows x cols x cols = 4.5 M cells per 20 bytes. The most all cycles may spend is the cap (one
    // screen and three rows, 15,904) plus 64 per byte of REP sequence (8 bytes each).
    let cycles = 3000u64;
    let cycle = b"\x1bc\x1b[4ha\x1b[65535b";
    let mut e = engine(50, 300);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for _ in 0..cycles {
        e.feed(cycle, &mut fx);
        drop(fx.drain());
    }
    let cap = 50 * 300 + 3 * 300 + 4;
    let earned = 64 * 8 * cycles;
    let spent = e.m.rep.spent();
    assert!(spent <= cap + earned, "{spent} cell moves");
    assert!(
        spent >= earned / 2,
        "{spent} cell moves: the flood did spend its earnings"
    );
    // Per input byte, the whole stream stays under a constant.
    let bytes = cycle.len() as u64 * cycles;
    assert!(
        spent / bytes <= 64 * 8 / 8 + cap / bytes,
        "{} per byte",
        spent / bytes
    );
}
