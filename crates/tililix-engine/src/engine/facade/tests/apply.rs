use super::*;
use crate::engine::rig::Rig;

const SCRIPTS: &[&[u8]] = &[
    b"hello world\r\nsecond line\x1b[2;3Hxy",
    b"\x1b[1;31mred\x1b[0m plain \x1b[4;5H\x1b[K\x1b[2J\x1b[Habc",
    b"abcdefghij\x1b[3@\x1b[2P\x1b[2L\x1b[M\x1bM\x1bD\x1bE",
    b"\x1b[?69h\x1b[2;5s\x1b[2;3r\x1b[2;1Hqqq\r\n\r\n\r\nwww",
    b"\xe4\xb8\x96\xe7\x95\x8c\x1b[?2027hcafe\xcc\x81 \xf0\x9f\x91\xa8\xe2\x80\x8d\xf0\x9f\x91\xa9",
    b"ab\x1b[9b\x1b[3g\tX\x1bHY\x1b[1Z",
];

#[test]
fn the_engine_prints_what_the_rig_prints() {
    for s in SCRIPTS {
        let (mut e, mut rig, mut fx) = (
            engine(6, 12),
            Rig::new(6, 12),
            Effects::new(DrainBudget::DEFAULT),
        );
        rig.feed(b"\x1b[?2027l");
        e.feed(b"\x1b[?2027l", &mut fx);
        rig.feed(s);
        e.feed(s, &mut fx);
        assert_eq!(
            text(&e),
            rig.rows_text(),
            "{:?}",
            String::from_utf8_lossy(s)
        );
        let c = e.m.term.screen_state().cursor;
        assert_eq!((c.row, c.col), (rig.cursor().0, rig.cursor().1));
    }
}

#[test]
fn a_feed_split_at_every_byte_equals_one_feed() {
    for s in SCRIPTS {
        let (mut whole, mut split, mut fx) = (
            engine(6, 12),
            engine(6, 12),
            Effects::new(DrainBudget::DEFAULT),
        );
        whole.feed(s, &mut fx);
        for b in s.iter() {
            split.feed(std::slice::from_ref(b), &mut fx);
        }
        assert_eq!(
            text(&whole),
            text(&split),
            "{:?}",
            String::from_utf8_lossy(s)
        );
        assert!(split.m.term.invariants(&split.m.screens).is_ok());
    }
}

#[test]
fn text_reaches_the_printer_before_the_decoder() {
    let mut e = engine(4, 20);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(&b"plain ascii only ".repeat(50), &mut fx);
    assert_eq!(e.wiring_stats().decoded, 0, "text bypasses the decoder");
    e.feed(b"\x1b[2J", &mut fx);
    assert_eq!(e.wiring_stats().decoded, 1, "a CSI is decoded once");
}

#[test]
fn a_flow_stop_without_a_suspended_request_is_a_cold_stop_not_a_spurious_one() {
    let mut e = engine(4, 20);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b[?1049h\x1b[?1049l", &mut fx);
    assert_eq!(e.wiring_stats().spurious_stops, 0);
}

#[test]
fn rep_is_budgeted_once_per_feed_across_cold_resumes() {
    // 200x200 grid, one feed of 29 bytes: allowance 40,000 + 64 * 29 cells shared by both REPs.
    let stream = b"x\x1b[65535b\x1b[?1049h\x1b[Hy\x1b[65535b";
    assert_eq!(stream.len(), 29);
    let (mut e, mut fx) = (engine(200, 200), Effects::new(DrainBudget::DEFAULT));
    e.feed(stream, &mut fx);
    let alt = text_on(&e, ScreenKey::Alternate);
    let filled: usize = alt.iter().map(|r| r.len()).sum();
    // A budget rebuilt per loop turn would give the second REP a fresh allowance and fill nearly the whole screen (39,936 cells); the shared one leaves 1,322.
    assert!(
        filled < 5_000,
        "second REP got the leftover, not a fresh allowance: {filled}"
    );
    assert!(filled > 1, "the second REP printed something");
}

#[test]
fn feed_to_resize_stops_right_after_deccolm() {
    let mut e = engine(24, 80);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let fed = e.feed_to_resize(b"\x1b[?40h\x1b[?3hX", &mut fx);
    assert_eq!(fed.consumed, 11);
    assert_eq!(fx.take_resize(), Some((24, 132)));
    assert_eq!(fx.take_resize(), None);
    assert!(!fx.drain().any(|f| matches!(f, Effect::Resize { .. })));
    assert_eq!(e.feed_to_resize(b"X", &mut fx).consumed, 1);
}

#[test]
fn feed_to_resize_without_a_resize_consumes_everything() {
    let mut e = engine(24, 80);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let mut bytes = Vec::new();
    for i in 0..4096u32 {
        bytes.extend_from_slice(format!("\x1b[3{}mline {i}\r\n", i % 8).as_bytes());
    }
    assert_eq!(e.feed_to_resize(&bytes, &mut fx).consumed, bytes.len());
}

#[test]
fn plain_feed_still_consumes_the_whole_read_after_deccolm() {
    let mut e = engine(24, 80);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let fed = e.feed(b"\x1b[?40h\x1b[?3hX", &mut fx);
    assert_eq!(fed.consumed, 12);
    assert!(fx.drain().any(|f| matches!(f, Effect::Resize { .. })));
}
