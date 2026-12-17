use crate::effects::{Answer, DrainBudget, Effect, Effects, FileAnswer, Request, RequestId};
use crate::engine::facade::tests::{
    graphics_engine, kitty_reply, reply_bytes, take_request, text, DA1, READ,
};
use crate::engine::feed::Fed;
use crate::engine::Engine;
use crate::graphics::response::KittyMessage;

fn rig() -> (Engine, Effects) {
    (graphics_engine(4, 10), Effects::new(DrainBudget::DEFAULT))
}

fn replies(e: &mut Engine) -> Vec<u8> {
    let all = reply_bytes(e);
    e.consume_replies(all.len());
    all
}

fn at_end(stream: &[u8]) -> Vec<u8> {
    [b"ab".as_slice(), stream, b"cd"].concat()
}

#[test]
fn a_suspending_command_stops_the_feed_after_its_last_byte() {
    let (mut e, mut fx) = rig();
    let f = e.feed(&at_end(READ), &mut fx);
    assert_eq!(
        f,
        Fed {
            consumed: 2 + READ.len(),
            suspended: Some(RequestId(1))
        }
    );
    assert_eq!(text(&e)[0], "ab");
    assert_eq!(e.wiring_stats().spurious_stops, 0);
}

#[test]
fn suspended_feed_consumes_nothing() {
    // Catches: a feed that parses input while a request is outstanding.
    let (mut e, mut fx) = rig();
    e.feed(READ, &mut fx);
    for input in [&b"zzz"[..], b"", READ] {
        let f = e.feed(input, &mut fx);
        assert_eq!(
            f,
            Fed {
                consumed: 0,
                suspended: Some(RequestId(1))
            }
        );
    }
    assert_eq!(text(&e)[0], "", "nothing was parsed or applied");
}

#[test]
fn a_stop_on_the_last_byte_still_reports_the_suspension() {
    let (mut e, mut fx) = rig();
    let f = e.feed(&[b"ab".as_slice(), READ].concat(), &mut fx);
    assert_eq!(
        f,
        Fed {
            consumed: 2 + READ.len(),
            suspended: Some(RequestId(1))
        }
    );
}

#[test]
fn cancel_resumes_suspended_feed() {
    let (mut e, mut fx) = rig();
    let kept = [at_end(READ), b"\x1b[c".to_vec()].concat();
    let f = e.feed(&kept, &mut fx);
    assert!(e.m.cancel(f.suspended.expect("suspended"), &mut fx));
    assert!(matches!(
        fx.drain().last(),
        Some(Effect::RequestCancelled(RequestId(1)))
    ));
    let f = e.feed(&kept[f.consumed..], &mut fx);
    assert_eq!(f.suspended, None);
    assert_eq!(text(&e)[0], "abcd");
    // The typed error sits in the read's slot, before the DA1 answer.
    let mut want = kitty_reply(KittyMessage::Cancelled);
    want.extend_from_slice(DA1);
    assert_eq!(replies(&mut e), want);
    assert_eq!(e.wiring_stats().spurious_stops, 0);
}

#[test]
fn an_answer_resolves_the_slot_and_resumes() {
    let (mut e, mut fx) = rig();
    let input = [READ, b"\x1b[c"].concat();
    let f = e.feed(&input, &mut fx);
    let id = f.suspended.expect("suspended");
    assert!(e.answer(id, Answer::File(FileAnswer::Failed), &mut fx));
    assert_eq!(
        e.feed(&input[f.consumed..], &mut fx),
        Fed {
            consumed: 3,
            suspended: None
        }
    );
    let mut want = kitty_reply(KittyMessage::BadFile);
    want.extend_from_slice(DA1);
    assert_eq!(replies(&mut e), want);
}

#[test]
fn a_cold_stop_never_drops_bytes() {
    // Catches: a loop that treats a stop with no request as the end of the input.
    let (mut e, mut fx) = rig();
    let input = b"a\x1b[?1049hb\x1b[?1049lc\x1bcd";
    let f = e.feed(input, &mut fx);
    assert_eq!(
        f,
        Fed {
            consumed: input.len(),
            suspended: None
        }
    );
    assert_eq!(text(&e)[0], "d");
    assert_eq!(e.wiring_stats().spurious_stops, 0);
}

const PNG_READ: &[u8] = b"\x1b_Ga=t,t=f,f=100,i=1;L3RtcC94\x1b\\";

/// Reads the file request raised by `PNG_READ`, answers it with a 1x1 PNG, returns the chained decode id.
fn answer_png_read(e: &mut Engine, fx: &mut Effects, id: RequestId) -> RequestId {
    let Some((rid, Request::ReadFile(read))) = take_request(fx) else {
        panic!("a file read was requested");
    };
    assert_eq!(rid, id);
    let buf = crate::graphics::rig::png::solid(1, 1, [1, 2, 3, 255]);
    assert!(e.answer(
        id,
        Answer::File(FileAnswer::Bytes {
            buf,
            lease: read.lease
        }),
        fx
    ));
    e.outstanding().next().expect("the decode link")
}

#[test]
fn request_table_chain_resolves_one_slot() {
    let (mut e, mut fx) = rig();
    let input = [PNG_READ, b"\x1b[c"].concat();
    let f = e.feed(&input, &mut fx);
    let did = answer_png_read(&mut e, &mut fx, f.suspended.expect("link 1"));
    assert_eq!(did, RequestId(2));
    assert!(
        replies(&mut e).is_empty(),
        "the slot stays pending until the last link"
    );
    assert_eq!(
        e.feed(&input[f.consumed..], &mut fx).consumed,
        0,
        "still suspended"
    );
    let Some((_, Request::Decode(job))) = take_request(&mut fx) else {
        panic!("a decode job was requested");
    };
    assert!(e.answer(
        did,
        Answer::Decode(crate::graphics::decode::run(job)),
        &mut fx
    ));
    assert_eq!(e.outstanding().count(), 0);
    e.feed(&input[f.consumed..], &mut fx);
    let mut want = kitty_reply(KittyMessage::Ok);
    want.extend_from_slice(DA1);
    assert_eq!(replies(&mut e), want, "one response, then the DA1 answer");
}

#[test]
fn chain_cancel_resolves_slot_once() {
    let (mut e, mut fx) = rig();
    let f = e.feed(PNG_READ, &mut fx);
    let second = answer_png_read(&mut e, &mut fx, f.suspended.expect("link 1"));
    assert!(e.m.cancel(second, &mut fx));
    assert_eq!(replies(&mut e), kitty_reply(KittyMessage::Cancelled));
    assert!(!e.m.cancel(second, &mut fx));
}

#[test]
fn ris_and_resize_cancel_the_suspending_request() {
    let (mut e, mut fx) = rig();
    e.feed(READ, &mut fx);
    e.m.on_resize(&mut fx);
    assert_eq!(e.outstanding().count(), 0);
    e.feed(READ, &mut fx);
    e.m.ris(&mut fx);
    assert_eq!(e.outstanding().count(), 0);
    let mut want = kitty_reply(KittyMessage::Cancelled);
    want.extend(kitty_reply(KittyMessage::Cancelled));
    assert_eq!(replies(&mut e), want);
}
