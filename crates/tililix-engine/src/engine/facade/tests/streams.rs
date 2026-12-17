use super::*;
use crate::clipboard::{ClipboardPolicy, ReadPolicy};
use crate::effects::{Answer, FileAnswer};
use crate::graphics::response::KittyMessage;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

const PNG_READ: &[u8] = b"\x1b_Ga=t,t=f,f=100,i=1;L3RtcC94\x1b\\";

#[test]
fn kitty_apc_never_reaches_the_clipboard_machine() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(
        b"\x1b]52;c;aGk=\x07\x1b_Ga=q,i=1,s=1,v=1,f=24;AAAA\x1b\\\x1b]52;c;aGk=\x07",
        &mut fx,
    );
    // The clipboard keeps the last write per location: both arrived as one effect, none was cancelled.
    let writes = fx
        .drain()
        .filter(|f| matches!(f, Effect::ClipboardWrite(_)))
        .count();
    assert_eq!(
        writes, 0,
        "writes are denied by default: the APC did not turn them into reads"
    );
    assert_eq!(reply_bytes(&e), ok_reply(1));
}

#[test]
fn a_kitty_query_is_answered_with_ok() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b_Ga=q,i=1,s=1,v=1,f=24;AAAA\x1b\\", &mut fx);
    assert_eq!(reply_bytes(&e), ok_reply(1));
}

#[test]
fn graphics_off_skips_the_stream_and_the_text_after_it_prints() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b_Gq=2,a=q,i=1,s=1,v=1,f=24;AAAA\x1b\\ab", &mut fx);
    assert_eq!(text(&e)[0], "ab");
    assert_eq!(e.wiring_stats().graphics_off_skips, 1);
    assert_eq!(reply_bytes(&e), b"");
}

#[test]
fn a_file_read_suspends_feed_and_the_unfed_remainder_is_the_hosts() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let input = [READ, b"ab"].concat();
    let fed = e.feed(&input, &mut fx);
    assert_eq!((fed.consumed, fed.suspended.is_some()), (READ.len(), true));
    assert!(fx
        .drain()
        .any(|f| matches!(f, Effect::Request(_, Request::ReadFile(_)))));
    assert_eq!(
        e.feed(b"ab", &mut fx).consumed,
        0,
        "a feed while suspended consumes nothing"
    );
}

#[test]
fn answer_with_a_file_failure_finishes_the_command_with_bad_file() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let id = e.feed(READ, &mut fx).suspended.expect("suspended");
    e.answer(id, Answer::File(FileAnswer::Failed), &mut fx);
    assert_eq!(reply_bytes(&e), kitty_reply(KittyMessage::BadFile));
    assert_eq!(e.outstanding().count(), 0);
}

#[test]
fn a_png_file_chains_through_a_decode_request_and_resolves_with_ok() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let id = e.feed(PNG_READ, &mut fx).suspended.expect("suspended");
    let Some((rid, Request::ReadFile(read))) = take_request(&mut fx) else {
        panic!("a file read");
    };
    assert_eq!(rid, id);
    let buf = crate::graphics::rig::png::solid(1, 1, [1, 2, 3, 255]);
    assert!(e.answer(
        id,
        Answer::File(FileAnswer::Bytes {
            buf,
            lease: read.lease
        }),
        &mut fx
    ));
    assert_eq!(e.m.queue.stats().pendings_refused, 0);
    let did = e.outstanding().next().expect("the decode link");
    let Some((_, Request::Decode(job))) = take_request(&mut fx) else {
        panic!("a decode job");
    };
    assert!(e.answer(
        did,
        Answer::Decode(crate::graphics::decode::run(job)),
        &mut fx
    ));
    assert_eq!(reply_bytes(&e), ok_reply(1));
}

#[test]
fn cancel_resolves_with_the_typed_reply_and_emits_request_cancelled() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let id = e.feed(READ, &mut fx).suspended.expect("suspended");
    fx.clear();
    e.cancel(id, &mut fx);
    assert_eq!(reply_bytes(&e), kitty_reply(KittyMessage::Cancelled));
    assert!(fx
        .drain()
        .any(|f| matches!(f, Effect::RequestCancelled(i) if i == id)));
}

#[test]
fn a_stream_split_at_every_byte_equals_one_feed() {
    let cmd = b"\x1b_Ga=T,f=32,s=1,v=1,i=1,q=2;AAAAAA==\x1b\\x";
    let mut whole = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    whole.feed(cmd, &mut fx);
    assert_eq!(placements_on(&whole, 0), 1);
    for cut in 1..cmd.len() {
        let mut two = graphics_engine(4, 10);
        two.feed(&cmd[..cut], &mut fx);
        two.feed(&cmd[cut..], &mut fx);
        assert_eq!(text(&two), text(&whole), "cut {cut}");
        assert_eq!(
            placements_on(&two, 0),
            placements_on(&whole, 0),
            "cut {cut}"
        );
    }
}

#[test]
fn the_inactive_screens_images_are_evicted_when_the_pane_limit_needs_room() {
    let mut e = graphics_engine_with_pool(4, 10, one_pixel_image_charge() + 1);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(
        b"\x1b_Ga=T,f=32,s=1,v=1,i=1,q=2;AAAAAA==\x1b\\\x1b[?1049h\x1b_Ga=T,f=32,s=1,v=1,i=2,q=2;AAAAAA==\x1b\\",
        &mut fx,
    );
    assert_eq!((placements_on(&e, 0), placements_on(&e, 1)), (0, 1));
}

#[test]
fn a_kitty_apc_between_two_allowed_clipboard_writes_leaves_both_intact() {
    let limits = GraphicsLimits::default().validated().expect("limits");
    let mut cfg = HostConfig::product_seeded(Size { rows: 4, cols: 10 }, SEED);
    cfg.graphics = Some(
        GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
            .expect("valid limits"),
    );
    cfg.live.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Deny,
    };
    let mut e = Engine::new(HostInfo::new(cfg).expect("host"), ValidatedLimits::DEFAULT);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(
        b"\x1b]52;c;aGk=\x07\x1b_Ga=q,i=1,s=1,v=1,f=24;AAAA\x1b\\\x1b]52;c;aGk=\x07",
        &mut fx,
    );
    let writes: Vec<_> = fx
        .drain()
        .filter_map(|f| match f {
            Effect::ClipboardWrite(w) => Some(w.text),
            _ => None,
        })
        .collect();
    assert_eq!(
        writes,
        vec![Some("hi".to_owned())],
        "one coalesced write, text intact"
    );
    assert_eq!(reply_bytes(&e), ok_reply(1));
}
