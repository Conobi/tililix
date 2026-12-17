//! Hostile programs and hosts against the whole front end.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::clipboard::{ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{
    Answer, ClipboardContents, DrainBudget, Effect, Effects, FileAnswer, RequestId, READ_MAX_BYTES,
    REPLY_QUEUE_CAP,
};
use tililix_engine::engine::{Engine, EngineConfig, Fed};
use tililix_engine::parser::PARSER_MAX_BYTES;
use tililix_engine::storage::Size;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

/// The product DA1 answer.
const DA1: &[u8] = b"\x1b[?62;1;6;22;52c";

fn engine() -> Engine {
    let mut cfg = EngineConfig::new(Size { rows: 24, cols: 80 }, SEED);
    cfg.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    };
    Engine::with_config(cfg).expect("engine")
}

fn fx() -> Effects {
    Effects::new(DrainBudget::DEFAULT)
}

fn readable(e: &Engine) -> usize {
    e.replies().map(<[u8]>::len).sum()
}

#[test]
fn a_query_flood_is_capped_and_answers_stay_a_prefix() {
    let (mut e, mut fx) = (engine(), fx());
    let flood = b"\x1b[c".repeat(1_000_000);
    assert_eq!(e.feed(&flood, &mut fx).consumed, flood.len());
    assert!(readable(&e) <= REPLY_QUEUE_CAP);
    assert!(e.reply_stats().replies_dropped > 0);
    let got: Vec<u8> = e.replies().flatten().copied().collect();
    assert!(
        got.chunks(DA1.len()).all(|c| c == DA1),
        "no shifted or partial answer"
    );
    e.consume_replies(got.len());
    assert!(!e.reply_queue().is_dropping(), "drained: replies resume");
    e.feed(b"\x1b[c", &mut fx);
    assert_eq!(
        e.replies().flatten().copied().collect::<Vec<u8>>(),
        b"\x1b[?62;1;6;22;52c"
    );
}

#[test]
fn a_hundred_thousand_clipboard_reads_stay_bounded() {
    let (mut e, mut fx) = (engine(), fx());
    let reads = b"\x1b]52;c;?\x07".repeat(100_000);
    e.feed(&reads, &mut fx);
    assert_eq!(e.outstanding().count(), 8);
    assert!(readable(&e) <= REPLY_QUEUE_CAP);
    let requests = fx
        .drain()
        .filter(|x| matches!(x, Effect::Request(..)))
        .count();
    assert_eq!(requests, 8);
    e.cancel_all(&mut fx);
    let n = readable(&e);
    e.consume_replies(n);
    e.feed(b"\x1b[c", &mut fx);
    assert_eq!(readable(&e), DA1.len());
}

#[test]
fn hostile_ids_change_nothing() {
    let (mut e, mut fx) = (engine(), fx());
    e.feed(b"\x1b]52;c;?\x07", &mut fx);
    let before = e.outstanding().collect::<Vec<_>>();
    for id in [0, 2, 1 << 40, u64::MAX] {
        assert!(!e.answer(RequestId(id), Answer::Clipboard(None), &mut fx));
        assert!(!e.cancel(RequestId(id), &mut fx));
    }
    assert_eq!(e.outstanding().collect::<Vec<_>>(), before);
    assert_eq!(readable(&e), 0);
}

#[test]
fn a_file_answer_never_resolves_a_clipboard_read_with_content() {
    // Catches: an answer taken without the kind check.
    let (mut e, mut fx) = (engine(), fx());
    e.feed(b"\x1b]52;c;?\x07", &mut fx);
    let id = e.outstanding().next().expect("read");
    assert!(!e.answer(id, Answer::File(FileAnswer::Failed), &mut fx));
    let got: Vec<u8> = e.replies().flatten().copied().collect();
    assert_eq!(got, b"\x1b]52;c;\x07");
}

#[test]
fn unflushed_clipboard_bodies_are_capped_at_eight_mib() {
    let (mut e, mut fx) = (engine(), fx());
    e.feed(&b"\x1b]52;c;?\x07".repeat(2), &mut fx);
    let ids: Vec<RequestId> = e.outstanding().collect();
    let six = vec![b'x'; 6 << 20];
    assert!(e.answer(
        ids[0],
        Answer::Clipboard(Some(ClipboardContents::new(six.clone()))),
        &mut fx
    ));
    assert!(e.answer(
        ids[1],
        Answer::Clipboard(Some(ClipboardContents::new(six))),
        &mut fx
    ));
    assert!(e.reply_queue().body_bytes() <= READ_MAX_BYTES);
    assert_eq!(e.reply_stats().bodies_refused, 1);
    let got: Vec<u8> = e.replies().flatten().copied().collect();
    assert!(
        got.ends_with(b"\x1b]52;c;\x07"),
        "the second answer became the empty one"
    );
}

#[test]
fn max_size_clipboard_answer_reaches_pty_in_order() {
    let (mut e, mut fx) = (engine(), fx());
    e.feed(b"\x1b]52;c;?\x07\x1b[c", &mut fx);
    let id = e.outstanding().next().expect("read");
    let body = vec![b'z'; READ_MAX_BYTES];
    assert!(e.answer(
        id,
        Answer::Clipboard(Some(ClipboardContents::new(body))),
        &mut fx
    ));
    let mut got = Vec::new();
    // The host writes in 64 KiB pieces, never reordering.
    loop {
        let piece: Vec<u8> = e.replies().flatten().copied().take(65_536).collect();
        if piece.is_empty() {
            break;
        }
        e.consume_replies(piece.len());
        got.extend_from_slice(&piece);
    }
    assert!(got.starts_with(b"\x1b]52;c;"));
    assert!(
        got.ends_with([b"\x07".as_slice(), DA1].concat().as_slice()),
        "DA1 follows the body"
    );
    assert!(got.len() > READ_MAX_BYTES * 4 / 3);
}

#[test]
fn a_sync_flood_costs_one_bit_and_never_stops_the_feed() {
    let (mut e, mut fx) = (engine(), fx());
    let toggles = b"\x1b[?2026h\x1b[?2026l".repeat(500_000);
    assert_eq!(
        e.feed(&toggles, &mut fx),
        Fed {
            consumed: toggles.len(),
            suspended: None
        }
    );
    assert_eq!(fx.drain().count(), 1);
}

#[test]
fn a_title_and_notification_flood_is_bounded_per_drain() {
    let (mut e, mut fx) = (engine(), fx());
    e.feed(&b"\x1b]9;hello\x07\x1b]2;t\x07".repeat(100_000), &mut fx);
    let out: Vec<Effect> = fx.drain().collect();
    assert_eq!(
        out.iter()
            .filter(|x| matches!(x, Effect::Notify(_)))
            .count(),
        16
    );
    assert_eq!(
        out.iter().filter(|x| matches!(x, Effect::Title(_))).count(),
        1
    );
}

#[test]
fn an_apc_flood_is_skipped_without_buffering() {
    // Catches: Kitty graphics payloads streamed through the stand-in instead of skipped at their start.
    let (mut e, mut fx) = (engine(), fx());
    let mut apc = b"\x1b_Ga=t,f=100,i=1;".to_vec();
    apc.extend(std::iter::repeat_n(b'A', 8 << 20));
    apc.extend_from_slice(b"\x1b\\");
    assert_eq!(e.feed(&apc, &mut fx).consumed, apc.len());
    assert!(e.parser_stats().buffer_peak <= PARSER_MAX_BYTES);
    assert_eq!(
        e.parser_stats().streams_aborted_by_sink,
        1,
        "skipped at `Begin`, not streamed"
    );
    assert!(fx.is_empty());
}

#[test]
fn a_cut_clipboard_write_never_reaches_the_host() {
    for cut in [&b"\x1b[0m"[..], b"\x1b]2;x\x07", b"\x1bQ", b"\x18", b"\x1a"] {
        let (mut e, mut fx) = (engine(), fx());
        let mut bytes = b"\x1b]52;c;aGk=".to_vec();
        bytes.extend_from_slice(cut);
        e.feed(&bytes, &mut fx);
        assert!(
            fx.drain().all(|x| !matches!(x, Effect::ClipboardWrite(_))),
            "cut by {cut:?}"
        );
    }
}

#[test]
fn abort_before_end_has_no_effect() {
    let (mut e, mut fx) = (engine(), fx());
    // Begin then Abort at once (CAN right after the number), and over-budget.
    e.feed(b"\x1b]52;\x18", &mut fx);
    let mut huge = b"\x1b]52;c;".to_vec();
    huge.extend(std::iter::repeat_n(b'A', 9 << 20));
    huge.push(0x07);
    e.feed(&huge, &mut fx);
    assert!(fx.drain().all(|x| !matches!(x, Effect::ClipboardWrite(_))));
}

#[test]
fn feed_any_length_correct() {
    let (mut e, mut fx) = (engine(), fx());
    let text = b"line of text 1234567890\r\n".repeat(1 << 16);
    assert_eq!(e.feed(&text, &mut fx).consumed, text.len());
    assert_eq!(e.feed(&[], &mut fx).consumed, 0);
}

#[test]
#[ignore = "64 MiB: run with --release"]
fn feed_any_length_correct_64_mib() {
    let (mut e, mut fx) = (engine(), fx());
    let text = b"\x1b[1;31mred text\x1b[0m 0123456789\r\n".repeat((64 << 20) / 32);
    assert_eq!(e.feed(&text, &mut fx).consumed, text.len());
}
