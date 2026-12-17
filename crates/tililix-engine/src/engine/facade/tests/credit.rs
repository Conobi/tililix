use super::loading::{feed, loading, FIRST_CHUNK};
use super::*;
use crate::graphics::transfer::LOAD_STALE_BYTES;

/// A command the loader skips: it spends nothing and leaves a loading transfer alone.
const SKIPPED_APC: &[u8] = b"\x1b_G?;AAAA\x1b\\";

fn credit(e: &Engine, slot: usize) -> u64 {
    e.m.graphics.states[slot]
        .as_ref()
        .map_or(0, |s| s.transfers().credit())
}

fn input_seen(e: &Engine, slot: usize) -> u64 {
    e.m.graphics.states[slot]
        .as_ref()
        .map_or(0, |s| s.transfers().input_seen())
}

fn stale_loads(e: &Engine) -> u64 {
    e.m.graphics.states[0]
        .as_ref()
        .map_or(0, |s| s.transfers().stats().stale_loads)
}

#[test]
fn plain_text_earns_no_loader_credit() {
    let mut e = graphics_engine(4, 10);
    let before = (credit(&e, 0), credit(&e, 1));
    feed(&mut e, &vec![b'a'; 65_536]);
    assert_eq!((credit(&e, 0), credit(&e, 1)), before);
}

#[test]
fn an_apc_earns_its_own_bytes_once_on_the_active_screen_only() {
    // Spend nothing, so the credit moves only by what the bytes earn.
    let mut e = graphics_engine(4, 10);
    let (p, a) = (credit(&e, 0), credit(&e, 1));
    feed(&mut e, SKIPPED_APC);
    let earned = credit(&e, 0) - p;
    assert_eq!(credit(&e, 1), a, "the inactive screen earns nothing");
    // "?;AAAA": the 6 bytes after the introducer `ESC _ G`, before the terminator.
    assert_eq!(
        earned,
        6 * e
            .m
            .graphics
            .config
            .as_ref()
            .expect("on")
            .limits
            .work_per_byte()
    );
}

#[test]
fn the_credit_does_not_depend_on_how_the_stream_is_cut() {
    let stream = [SKIPPED_APC, SKIPPED_APC, b"text", SKIPPED_APC].concat();
    let mut whole = graphics_engine(4, 10);
    feed(&mut whole, &stream);
    for cut in 1..stream.len() {
        let mut two = graphics_engine(4, 10);
        feed(&mut two, &stream[..cut]);
        feed(&mut two, &stream[cut..]);
        assert_eq!(credit(&two, 0), credit(&whole, 0), "cut {cut}");
        assert_eq!(input_seen(&two, 0), input_seen(&whole, 0), "cut {cut}");
    }
}

#[test]
fn every_fed_byte_ages_the_loading_transfer_once() {
    let mut e = graphics_engine(4, 10);
    let stream = [&b"ab"[..], SKIPPED_APC, b"cd"].concat();
    feed(&mut e, &stream);
    assert_eq!(input_seen(&e, 0), stream.len() as u64);
}

#[test]
fn a_suspended_feed_ages_only_what_it_consumed() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let input = [READ, b"abcdef"].concat();
    let fed = e.feed(&input, &mut fx);
    assert_eq!(fed.consumed, READ.len());
    assert_eq!(input_seen(&e, 0), READ.len() as u64);
}

#[test]
fn a_stale_loading_transfer_is_dropped() {
    let mut e = graphics_engine(4, 10);
    feed(&mut e, FIRST_CHUNK);
    let filler = vec![b'a'; 1 << 20];
    for _ in 0..3 {
        feed(&mut e, &filler);
    }
    feed(&mut e, b"\x1b_Gm=1;AAAA\x1b\\");
    assert_eq!(stale_loads(&e), 0, "3 MiB of other input is young");
    assert!(loading(&e, 0));
    for _ in 0..4 {
        feed(&mut e, &filler);
    }
    feed(&mut e, b"a");
    feed(&mut e, b"\x1b_Gm=1;AAAA\x1b\\");
    assert_eq!(LOAD_STALE_BYTES, 4 << 20);
    assert_eq!(stale_loads(&e), 1, "4 MiB and a byte of other input");
}

#[test]
fn drop_loads_forgets_the_transfer_and_a_half_read_apc() {
    let mut e = graphics_engine(4, 10);
    feed(&mut e, FIRST_CHUNK);
    assert!(loading(&e, 0));
    e.drop_loads();
    assert!(!loading(&e, 0));
    // Mid-APC: the introducer and the control section are in, the terminator is not.
    feed(&mut e, b"\x1b_Ga=t,f=32,s=1,v=1,i=9;AA");
    e.drop_loads();
    feed(&mut e, b"AAAA\x1b\\");
    assert_eq!(
        e.m.graphics.states[0].as_ref().map(|s| s.store().len()),
        Some(0),
        "the rest of the abandoned command stores nothing"
    );
    assert_eq!(reply_bytes(&e), b"", "and answers nothing");
}

#[test]
fn toggling_the_alternate_screen_does_not_refresh_either_work_meter() {
    // Each screen keeps its own meter, so a program that toggles gets no new burst per round:
    // the two meters together are bounded by two caps, however often it switches.
    let mut e = graphics_engine(4, 10);
    let before = (credit(&e, 0), credit(&e, 1));
    for _ in 0..50 {
        feed(&mut e, b"\x1b[?1049h");
        feed(&mut e, b"\x1b[?1049l");
    }
    assert_eq!((credit(&e, 0), credit(&e, 1)), before);
}
