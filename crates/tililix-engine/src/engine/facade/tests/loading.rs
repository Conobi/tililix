use super::*;

/// First chunk of a chunked 100x100 upload to image 7: the transfer stays loading.
pub(super) const FIRST_CHUNK: &[u8] = b"\x1b_Ga=t,f=32,s=100,v=100,i=7,m=1;AAAA\x1b\\";

pub(super) fn feed(e: &mut Engine, bytes: &[u8]) {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(bytes, &mut fx);
}

pub(super) fn loading(e: &Engine, slot: usize) -> bool {
    e.m.graphics.states[slot]
        .as_ref()
        .is_some_and(|s| s.transfers().loading())
}

#[test]
fn loading_aborts_on_a_screen_switch() {
    for enter in [&b"\x1b[?1049h"[..], b"\x1b[?47h", b"\x1b[?1047h"] {
        let mut e = graphics_engine(4, 10);
        feed(&mut e, FIRST_CHUNK);
        assert!(loading(&e, 0), "the first chunk is loading");
        feed(&mut e, enter);
        assert!(!loading(&e, 0), "{enter:?} abandons the primary's transfer");
        feed(&mut e, b"\x1b[?1049l");
        // A continuation after the round trip is not a continuation of the abandoned upload.
        feed(&mut e, b"\x1b_Gm=0;AAAA\x1b\\");
        assert_eq!(
            e.m.graphics.states[0].as_ref().map(|s| s.store().len()),
            Some(0)
        );
    }
}

#[test]
fn leaving_the_primary_releases_its_loading_lease() {
    let mut e = graphics_engine(4, 10);
    let pool = e.m.graphics.config.as_ref().expect("on").pool.clone();
    feed(&mut e, FIRST_CHUNK);
    assert!(pool.used() > 0, "the loading transfer holds a lease");
    feed(&mut e, b"\x1b[?1049h");
    assert_eq!(pool.used(), 0);
}
