//! The feed contract through the public API: what a host sees from `feed`, `replies`, `answer`,
//! `cancel`, `reset` and `sync_timeout`.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::clipboard::{ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{DrainBudget, Effect, Effects};
use tililix_engine::engine::{Engine, EngineConfig, Fed};
use tililix_engine::storage::{CellAttrs, Size, StyleId};

fn engine(read: ReadPolicy) -> Engine {
    let mut cfg = EngineConfig::new(Size { rows: 24, cols: 80 }, SEED);
    cfg.clipboard = ClipboardPolicy { write: true, read };
    Engine::with_config(cfg).expect("an 80x24 engine")
}

fn fx() -> Effects {
    Effects::new(DrainBudget::DEFAULT)
}

/// Everything readable, taken like the host does.
fn replies(e: &mut Engine) -> Vec<u8> {
    let all: Vec<u8> = e.replies().flatten().copied().collect();
    e.consume_replies(all.len());
    all
}

#[test]
fn a_plain_feed_is_consumed_whole() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    let text = b"hello \xE2\x82\xAC world\r\n\x1b[1;31mred\x1b[0m";
    assert_eq!(
        e.feed(text, &mut fx),
        Fed {
            consumed: text.len(),
            suspended: None
        }
    );
    assert!(fx.is_empty());
    assert!(replies(&mut e).is_empty());
}

#[test]
fn an_empty_feed_is_consumed_whole() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    assert_eq!(
        e.feed(b"", &mut fx),
        Fed {
            consumed: 0,
            suspended: None
        }
    );
}

#[test]
fn da1_is_answered_from_the_state_at_the_query() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(b"\x1b[c", &mut fx);
    assert_eq!(replies(&mut e), b"\x1b[?62;1;6;22;52c");
}

#[test]
fn decrqm_reports_synchronized_output_as_plain_state() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(b"\x1b[?2026$p", &mut fx);
    assert_eq!(replies(&mut e), b"\x1b[?2026;2$y");
    assert!(!e.sync_output());
    e.feed(b"\x1b[?2026h\x1b[?2026$p", &mut fx);
    assert_eq!(replies(&mut e), b"\x1b[?2026;1$y");
    assert!(e.sync_output());
}

use tililix_engine::effects::{ClipboardLocation, ProgressState};

fn drained(fx: &mut Effects) -> Vec<Effect> {
    fx.drain().collect()
}

#[test]
fn osc_effects_reach_the_effect_list() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(
        b"\x1b]2;a title\x07\x1b]7;file:///tmp\x07\x1b]9;hello\x07\x1b]9;4;1;50\x07\x07",
        &mut fx,
    );
    let out = drained(&mut fx);
    assert!(
        matches!(&out[0], Effect::Notify(n) if n.title.is_empty() && n.body == "hello"),
        "{out:?}"
    );
    assert!(matches!(&out[1], Effect::Bell), "{out:?}");
    assert!(
        matches!(&out[2], Effect::Title(t) if t == "a title"),
        "{out:?}"
    );
    assert!(
        matches!(&out[3], Effect::Pwd(p) if p == b"file:///tmp"),
        "{out:?}"
    );
    assert!(
        matches!(&out[4], Effect::Progress(ProgressState::Set(50))),
        "{out:?}"
    );
    assert_eq!(out.len(), 5);
}

#[test]
fn a_clipboard_write_is_one_effect_at_the_terminator() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(b"\x1b]52;c;aGk", &mut fx);
    assert!(fx.is_empty(), "nothing before the terminator");
    e.feed(b"=\x07", &mut fx);
    let out = drained(&mut fx);
    assert!(
        matches!(&out[..], [Effect::ClipboardWrite(w)]
            if w.location == ClipboardLocation::Standard && w.text.as_deref() == Some("hi")),
        "{out:?}"
    );
}

#[test]
fn a_title_flood_keeps_the_last_title() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    for i in 0..1000 {
        e.feed(format!("\x1b]2;t{i}\x07").as_bytes(), &mut fx);
    }
    let out = drained(&mut fx);
    assert!(
        matches!(&out[..], [Effect::Title(t)] if t == "t999"),
        "{out:?}"
    );
}

use tililix_engine::effects::{Answer, ClipboardContents, FileAnswer, RequestId};

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

const READ: &[u8] = b"\x1b]52;c;?\x07";

fn requests(fx: &mut Effects) -> Vec<RequestId> {
    drained(fx)
        .iter()
        .filter_map(|e| match e {
            Effect::Request(id, _) => Some(*id),
            _ => None,
        })
        .collect()
}

#[test]
fn reply_order_kept_across_pending_read() {
    let (mut e, mut fx) = (engine(ReadPolicy::Ask), fx());
    e.feed(READ, &mut fx);
    e.feed(b"\x1b[c", &mut fx);
    let ids = requests(&mut fx);
    assert_eq!(ids.len(), 1);
    assert!(replies(&mut e).is_empty(), "DA1 waits behind the read");
    assert_eq!(e.outstanding().collect::<Vec<_>>(), ids);
    let body = ClipboardContents::new(b"hi".to_vec());
    assert!(e.answer(ids[0], Answer::Clipboard(Some(body)), &mut fx));
    assert_eq!(replies(&mut e), b"\x1b]52;c;aGk=\x07\x1b[?62;1;6;22;52c");
    assert_eq!(e.outstanding().count(), 0);
}

#[test]
fn cancel_yields_the_empty_answer_in_the_slot() {
    let (mut e, mut fx) = (engine(ReadPolicy::Ask), fx());
    e.feed(READ, &mut fx);
    e.feed(b"\x1b[c", &mut fx);
    let id = requests(&mut fx)[0];
    assert!(e.cancel(id, &mut fx));
    assert!(matches!(&drained(&mut fx)[..], [Effect::RequestCancelled(i)] if *i == id));
    assert_eq!(replies(&mut e), b"\x1b]52;c;\x07\x1b[?62;1;6;22;52c");
    assert!(!e.cancel(id, &mut fx), "already resolved");
}

#[test]
fn a_denied_read_is_answered_empty_in_order_with_no_request() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(b"\x1b[c\x1b]52;c;?\x07\x1b[c", &mut fx);
    assert!(requests(&mut fx).is_empty());
    assert_eq!(
        replies(&mut e),
        b"\x1b[?62;1;6;22;52c\x1b]52;c;\x07\x1b[?62;1;6;22;52c"
    );
}

#[test]
fn clipboard_reads_capped_at_eight_rest_empty_in_order() {
    let (mut e, mut fx) = (engine(ReadPolicy::Ask), fx());
    for _ in 0..100 {
        e.feed(READ, &mut fx);
    }
    let ids = requests(&mut fx);
    assert_eq!(ids.len(), 8);
    assert!(
        replies(&mut e).is_empty(),
        "the first read is still unresolved"
    );
    for id in ids {
        assert!(e.answer(id, Answer::Clipboard(None), &mut fx));
    }
    assert_eq!(replies(&mut e), b"\x1b]52;c;\x07".repeat(100));
}

#[test]
fn unknown_or_repeated_answers_change_nothing() {
    let (mut e, mut fx) = (engine(ReadPolicy::Ask), fx());
    e.feed(READ, &mut fx);
    let id = requests(&mut fx)[0];
    for bogus in [RequestId(0), RequestId(99), RequestId(u64::MAX)] {
        assert!(!e.answer(bogus, Answer::Clipboard(None), &mut fx));
    }
    assert_eq!(e.wiring_stats().answers_unknown, 3);
    assert!(e.answer(id, Answer::Clipboard(None), &mut fx));
    assert!(!e.answer(id, Answer::Clipboard(None), &mut fx));
    assert_eq!(replies(&mut e), b"\x1b]52;c;\x07");
}

#[test]
fn an_answer_of_the_wrong_kind_cancels_and_types_nothing() {
    // Catches: an answer taken without the kind check.
    let (mut e, mut fx) = (engine(ReadPolicy::Ask), fx());
    e.feed(READ, &mut fx);
    let id = requests(&mut fx)[0];
    assert!(!e.answer(id, Answer::File(FileAnswer::Failed), &mut fx));
    assert_eq!(e.wiring_stats().answers_mismatched, 1);
    assert!(matches!(&drained(&mut fx)[..], [Effect::RequestCancelled(i)] if *i == id));
    assert_eq!(
        replies(&mut e),
        b"\x1b]52;c;\x07",
        "the empty answer, never content"
    );
    assert_eq!(e.outstanding().count(), 0);
}

#[test]
fn ris_cancels_pending_reads_keeps_held_replies() {
    // Catches: RIS that leaves a pending read unresolved, or cancels the reads out of order.
    let (mut e, mut fx) = (engine(ReadPolicy::Ask), fx());
    e.feed(READ, &mut fx);
    e.feed(b"\x1b[c", &mut fx); // held behind the read
    e.feed(READ, &mut fx);
    let ids = requests(&mut fx);
    e.feed(b"\x1bc", &mut fx);
    let out = drained(&mut fx);
    let cancelled: Vec<RequestId> = out
        .iter()
        .filter_map(|x| match x {
            Effect::RequestCancelled(i) => Some(*i),
            _ => None,
        })
        .collect();
    assert_eq!(cancelled, ids, "every pending read, oldest first");
    assert_eq!(
        replies(&mut e),
        b"\x1b]52;c;\x07\x1b[?62;1;6;22;52c\x1b]52;c;\x07",
        "the held DA1 flushes in its place"
    );
    e.feed(b"\x1b[c", &mut fx);
    assert_eq!(
        replies(&mut e),
        b"\x1b[?62;1;6;22;52c",
        "replies after RIS are ordinary"
    );
}

#[test]
fn the_host_reset_is_ris() {
    let (mut e, mut fx) = (engine(ReadPolicy::Ask), fx());
    e.feed(READ, &mut fx);
    let id = requests(&mut fx)[0];
    e.reset(&mut fx);
    assert!(matches!(&drained(&mut fx)[..], [Effect::RequestCancelled(i)] if *i == id));
    assert_eq!(replies(&mut e), b"\x1b]52;c;\x07");
}

#[test]
fn ris_clears_the_title_and_ends_a_sync_hold() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(b"\x1b]2;t\x07\x1b[?2026h", &mut fx);
    let (screen, tables) = e.screens_mut().split_active();
    for row in 0..24 {
        screen
            .grid_mut()
            .put_ascii(row, 0, b"ab", StyleId::DEFAULT, CellAttrs::NONE);
    }
    screen.clear_screen_into_history(tables);
    screen.settle(tables);
    assert!(screen.history_state().lines > 0, "the history is seeded");
    fx.clear();
    e.feed(b"\x1bc", &mut fx);
    assert_eq!(e.screens_mut().split_active().0.history_state().lines, 0);
    let out = drained(&mut fx);
    assert!(
        out.iter()
            .any(|x| matches!(x, Effect::Title(t) if t.is_empty())),
        "{out:?}"
    );
    assert!(
        out.iter().any(|x| matches!(x, Effect::SyncModeChanged)),
        "{out:?}"
    );
    assert!(!e.sync_output());
}

#[test]
fn cancel_all_with_full_queue_keeps_order() {
    let mut cfg = EngineConfig::new(Size { rows: 24, cols: 80 }, SEED);
    cfg.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    };
    cfg.reply_cap = 400;
    let (mut e, mut fx) = (Engine::with_config(cfg).expect("engine"), fx());
    e.feed(READ, &mut fx);
    for _ in 0..40 {
        e.feed(b"\x1b[c", &mut fx); // fills the queue behind the read, then drops
    }
    e.feed(READ, &mut fx);
    assert!(e.reply_queue().is_dropping());
    let ids = requests(&mut fx);
    e.cancel_all(&mut fx);
    let got = replies(&mut e);
    assert!(
        got.starts_with(b"\x1b]52;c;\x07\x1b[?62;1;6;22;52c"),
        "the first read keeps its place: {got:?}"
    );
    // The second read met a dropping queue: no reservation, so no request was issued for it.
    assert_eq!(ids.len(), 1);
    assert!(e.reply_queue().stats().replies_dropped > 0);
    assert_eq!(e.reply_queue().stats().pendings_refused, 1);
    assert_eq!(e.outstanding().count(), 0);
}

#[test]
fn feed_never_returns_early_for_sync() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    let mut bytes = Vec::new();
    for _ in 0..10_000 {
        bytes.extend_from_slice(b"\x1b[?2026h text \x1b[?2026l\x1b[?2026h");
    }
    let f = e.feed(&bytes, &mut fx);
    assert_eq!(
        f,
        Fed {
            consumed: bytes.len(),
            suspended: None
        }
    );
    assert!(e.sync_output());
}

#[test]
fn sync_changed_bit_coalesced() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(&b"\x1b[?2026h\x1b[?2026l".repeat(1000), &mut fx);
    let out = drained(&mut fx);
    assert_eq!(
        out.iter()
            .filter(|x| matches!(x, Effect::SyncModeChanged))
            .count(),
        1
    );
    assert!(fx.stats().sync_changes_coalesced >= 1999);
    assert!(out.len() == 1, "no other effect: {out:?}");
}

#[test]
fn a_repeated_set_is_not_a_change() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(b"\x1b[?2026h", &mut fx);
    fx.clear();
    e.feed(b"\x1b[?2026h", &mut fx);
    assert!(fx.is_empty());
}

#[test]
fn sync_timeout_resets_mode() {
    // Catches: a timeout that resets the mode without setting the change bit.
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.feed(b"\x1b[?2026h", &mut fx);
    fx.clear();
    e.sync_timeout(&mut fx);
    assert!(!e.sync_output());
    assert!(matches!(&drained(&mut fx)[..], [Effect::SyncModeChanged]));
    e.feed(b"\x1b[?2026$p", &mut fx);
    assert_eq!(replies(&mut e), b"\x1b[?2026;2$y");
    e.feed(b"\x1b[?2026h", &mut fx);
    assert!(e.sync_output(), "a later set holds again");
}

#[test]
fn a_timeout_with_no_hold_is_silent() {
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    e.sync_timeout(&mut fx);
    assert!(fx.is_empty());
}

fn observe(stream: &[u8], cuts: &[usize]) -> (Vec<u8>, String, bool, usize) {
    let (mut e, mut fx) = (engine(ReadPolicy::Ask), fx());
    let mut at = 0;
    for &cut in cuts.iter().chain(std::iter::once(&stream.len())) {
        let end = at.max(cut.min(stream.len()));
        e.feed(&stream[at..end], &mut fx);
        at = end;
    }
    let seen = format!("{:?}", fx.drain().collect::<Vec<_>>());
    (
        replies(&mut e),
        seen,
        e.sync_output(),
        e.outstanding().count(),
    )
}

#[test]
fn text_events_per_megabyte_stay_one_per_run() {
    // 80-byte lines with CRLF: nothing in plain text may reach a decode counter or a replacement.
    let (mut e, mut fx) = (engine(ReadPolicy::Deny), fx());
    let lines = b"x"
        .repeat(80)
        .into_iter()
        .chain(*b"\r\n")
        .collect::<Vec<u8>>()
        .repeat(1000);
    e.feed(&lines, &mut fx);
    assert_eq!(e.decode_stats().unknown, 0);
    assert_eq!(e.parser_stats().replacement_chars, 0);
}

#[test]
fn feed_loop_equals_single_feed_through_the_public_engine() {
    // Any split of a mixed stream gives the same replies, effects and mode.
    let stream = b"\x1b[?2026h\x1b]2;t\x07\x1b[c\x1b]52;c;?\x07 text \x1b[?2026l\x1b[c\x1b]9;n\x07\xE2\x82\xAC";
    let whole = observe(stream, &[]);
    for cut in 0..stream.len() {
        assert_eq!(observe(stream, &[cut]), whole, "cut at {cut}");
    }
}
