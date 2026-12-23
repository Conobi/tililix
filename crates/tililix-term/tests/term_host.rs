//! The pane's engine host: what `Term` answers, raises and keeps, driven through `feed`.

use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use tililix_engine::clipboard::{ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{Answer, FileAnswer, HostText, ProgressState, Request, RequestId};
use tililix_engine::engine::DefaultColours;
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::store::GraphicsConfig;
use tililix_engine::parser::Rgb;
use tililix_term::events::TerminalEvent;
use tililix_term::term::{Replies, Term, TermConfig};

fn term() -> Term {
    Term::new(TermConfig::test(24, 80)).expect("term")
}

/// Every reply queued so far, as one byte string; they are consumed.
fn reply_bytes(term: &mut Term) -> Vec<u8> {
    let mut replies = Replies::default();
    term.take_replies(&mut replies);
    replies.iter().flatten().copied().collect()
}

fn events(term: &mut Term) -> Vec<TerminalEvent> {
    let mut out = Vec::new();
    term.drain_events_into(&mut out);
    out
}

/// A Kitty file read of `/tmp/x` (`t=f`), image 1.
const READ: &[u8] = b"\x1b_Ga=t,t=f,f=32,s=1,v=1,i=1;L3RtcC94\x1b\\";
/// A Kitty PNG transmission, which the engine hands to the host to decode.
const PNG: &[u8] = b"\x1b_Ga=t,f=100,i=2;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==\x1b\\";

/// A pane with Kitty graphics and file media on, so a transmission suspends the feed.
fn graphics_term() -> Term {
    let limits = GraphicsLimits::default().validated().expect("limits");
    let config = TermConfig {
        graphics: Some(
            GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
                .expect("graphics"),
        ),
        file_mediums: FileMediums::On,
        cell_px: (10, 20),
        ..TermConfig::test(24, 80)
    };
    Term::new(config).expect("term")
}

#[test]
fn device_attributes_answer_the_product_firmware() {
    let mut t = term();
    t.feed(b"\x1b[c\x1b[>c");
    assert_eq!(reply_bytes(&mut t), b"\x1b[?62;1;6;22c\x1b[>1;1;0c");

    let allow_writes = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Deny,
    };
    let mut t = Term::new(TermConfig {
        clipboard: allow_writes,
        ..TermConfig::test(24, 80)
    })
    .expect("term");
    t.feed(b"\x1b[c");
    assert_eq!(reply_bytes(&mut t), b"\x1b[?62;1;6;22;52c");
}

#[test]
fn xtversion_is_the_configured_text() {
    let mut t = term();
    t.feed(b"\x1b[>q");
    let reply = reply_bytes(&mut t);
    assert!(reply.starts_with(b"\x1bP>|"), "{reply:?}");
    assert!(
        reply.windows(14).any(|w| w == b"tililix-test 1"),
        "{reply:?}"
    );
}

#[test]
fn a_size_report_follows_resize() {
    let mut t = term();
    t.feed(b"\x1b[18t");
    assert_eq!(reply_bytes(&mut t), b"\x1b[8;24;80t");
    t.resize(10, 40).expect("resize");
    t.feed(b"\x1b[18t");
    assert_eq!(reply_bytes(&mut t), b"\x1b[8;10;40t");
}

/// The engine's delivery order (`effects/list.rs`): effects in byte order (notifications, requests),
/// then bell, title, pwd, progress.
#[test]
fn title_bell_progress_notification_and_pwd_arrive_as_events_in_order() {
    let mut t = term();
    t.feed(b"\x07\x1b]2;t\x07\x1b]9;4;1;50\x07\x1b]9;hello\x07\x1b]7;file://testhost/tmp\x07");
    assert_eq!(
        events(&mut t),
        [
            TerminalEvent::DesktopNotification {
                title: String::new(),
                body: "hello".into()
            },
            TerminalEvent::Bell,
            TerminalEvent::TitleChanged("t".into()),
            TerminalEvent::PwdReported(b"file://testhost/tmp".to_vec()),
            TerminalEvent::Progress(ProgressState::Set(50)),
        ]
    );
    assert!(events(&mut t).is_empty(), "a drain empties the list");
}

#[test]
fn a_program_cannot_resize_the_host() {
    let mut t = term();
    t.feed(b"\x1b[8;100;200t");
    assert_eq!(t.engine().size().rows, 24);
    assert_eq!(t.engine().size().cols, 80);
    assert!(events(&mut t).is_empty());
}

#[test]
fn sync_output_sets_the_flag_and_one_event() {
    let mut t = term();
    t.feed(b"\x1b[?2026h");
    assert!(t.sync_output());
    assert_eq!(events(&mut t), [TerminalEvent::SyncModeChanged]);
    t.feed(b"\x1b[?2026l\x1b[?2026h");
    assert!(t.sync_output());
    assert_eq!(events(&mut t), [TerminalEvent::SyncModeChanged]);
    t.end_sync_hold();
    assert!(!t.sync_output());
    assert_eq!(events(&mut t), [TerminalEvent::SyncModeChanged]);
    assert!(events(&mut t).is_empty());
}

fn piece() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        "[ -~]{1,12}".prop_map(String::into_bytes),
        Just(b"\r\n".to_vec()),
        Just(b"\x1b[1;31m".to_vec()),
        Just(b"\x1b[5;7H".to_vec()),
        Just(b"\x1b]2;a title\x07".to_vec()),
        Just(b"\x1b[c".to_vec()),
        Just(b"\x1b[18t".to_vec()),
        Just("é世\u{1f469}".as_bytes().to_vec()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn feed_in_slices_equals_one_feed(
        pieces in proptest::collection::vec(piece(), 1..24),
        cuts in proptest::collection::vec(1usize..=257, 1..16),
    ) {
        let bytes: Vec<u8> = pieces.concat();
        let mut whole = term();
        whole.feed(&bytes);
        let whole_replies = reply_bytes(&mut whole);

        let mut sliced = term();
        let mut sliced_replies = Vec::new();
        let (mut at, mut cut) = (0usize, cuts.iter().cycle());
        while at < bytes.len() {
            let end = (at + cut.next().copied().unwrap_or(1)).min(bytes.len());
            sliced.feed(&bytes[at..end]);
            sliced_replies.extend(reply_bytes(&mut sliced));
            at = end;
        }
        prop_assert_eq!(whole.engine().cursor(), sliced.engine().cursor());
        prop_assert_eq!(whole.title(), sliced.title());
        prop_assert_eq!(whole_replies, sliced_replies);
    }
}

#[test]
fn a_suspending_request_is_cancelled_when_nothing_supervises_it() {
    let mut t = graphics_term();
    let report = t.feed(&[READ, b"AB"].concat());
    let id = report.suspended.expect("the file read suspends the feed");
    assert_eq!(report.consumed, READ.len());
    assert!(t.cancel_request(id));
    assert!(!t.cancel_request(id), "a request resolves once");
    assert_eq!(t.feed(b"AB").consumed, 2);
}

#[test]
fn the_parse_step_cancels_a_request_nothing_serves() {
    use tililix_term::parse::{feed_locked, FeedScratch};
    let mut t = graphics_term();
    let mut scratch = FeedScratch::default();
    feed_locked(&mut t, &[READ, b"hi"].concat(), "h", &mut scratch);
    assert_eq!(t.engine().outstanding().count(), 0);
    t.feed(b"\x1b[6n");
    assert!(reply_bytes(&mut t).ends_with(b"R"), "input flows again");
}

#[test]
fn answer_resolves_a_suspended_request_and_the_parked_rest_refeeds() {
    let mut t = graphics_term();
    let report = t.feed(&[READ, b"Z"].concat());
    let id = report.suspended.expect("suspended");
    t.park(b"Z", id);
    assert!(t.answer(id, Answer::File(FileAnswer::Failed)));
    let parked = t.take_parked().expect("parked rest").bytes;
    assert_eq!(parked, b"Z");
    assert!(t.take_parked().is_none());
    assert_eq!(t.feed(&parked).consumed, 1);
}

#[test]
fn cancel_request_unparks_and_feeding_resumes() {
    let mut t = graphics_term();
    let id = t
        .feed(&[READ, b"yy"].concat())
        .suspended
        .expect("suspended");
    t.park(b"y", id);
    t.park(b"y", id);
    assert!(t.cancel_request(id));
    assert_eq!(
        t.take_parked().map(|p| p.bytes).as_deref(),
        Some(&b"yy"[..]),
        "order kept"
    );
    assert_eq!(t.feed(b"yy").consumed, 2);
}

#[test]
fn the_request_sink_receives_decode_and_readfile_requests() {
    let seen: Arc<Mutex<Vec<(RequestId, &'static str)>>> = Arc::default();
    let mut t = graphics_term();
    let sink = Arc::clone(&seen);
    t.set_request_sink(Box::new(move |id, request| {
        let kind = match request {
            Request::ReadFile(_) => "read",
            Request::Decode(_) => "decode",
            _ => "other",
        };
        sink.lock().expect("sink").push((id, kind));
    }));
    let read = t.feed(READ).suspended.expect("suspended");
    events(&mut t);
    assert!(t.answer(read, Answer::File(FileAnswer::Failed)));
    let decode = t.feed(PNG).suspended.expect("the PNG suspends the feed");
    events(&mut t);
    assert_eq!(
        *seen.lock().expect("sink"),
        [(read, "read"), (decode, "decode")]
    );
    assert!(t.cancel_request(decode));
}

#[test]
fn patchers_keep_colours_and_cell_size() {
    let mut t = term();
    let colours = DefaultColours {
        foreground: Rgb { r: 1, g: 2, b: 3 },
        background: Rgb { r: 4, g: 5, b: 6 },
        ..DefaultColours::default()
    };
    t.set_default_colours(colours).expect("colours");
    t.set_cell_px((10, 20)).expect("cell");
    t.set_file_mediums(FileMediums::On).expect("mediums");
    t.set_clipboard(ClipboardPolicy::DENY_ALL)
        .expect("clipboard");
    assert_eq!(t.engine().colours().fg, Rgb { r: 1, g: 2, b: 3 });
    assert_eq!(t.engine().colours().bg, Rgb { r: 4, g: 5, b: 6 });
    t.feed(b"\x1b[16t");
    assert_eq!(reply_bytes(&mut t), b"\x1b[6;20;10t");
}

#[test]
fn the_real_xtversion_fits_the_engine_text_limit() {
    assert!(HostText::new(&tililix_core::version::xtversion()).is_ok());
}

#[test]
fn a_size_query_in_the_same_read_as_a_deccolm_sees_the_new_width() {
    let mut t = term();
    t.feed(b"\x1b[?40h\x1b[?3h\x1b[18t");
    assert_eq!(t.engine().size().rows, 24);
    assert_eq!(t.engine().size().cols, 132);
    assert_eq!(reply_bytes(&mut t), b"\x1b[8;24;132t");
}

#[test]
fn a_split_deccolm_still_resizes_before_the_query() {
    let mut t = term();
    t.feed(b"\x1b[?40h\x1b[?3");
    t.feed(b"h\x1b[18t");
    assert_eq!(reply_bytes(&mut t), b"\x1b[8;24;132t");
}

#[test]
fn deccolm_without_mode_40_changes_nothing() {
    let mut t = term();
    t.feed(b"\x1b[?3h\x1b[18t");
    assert_eq!(t.engine().size().cols, 80);
    assert_eq!(reply_bytes(&mut t), b"\x1b[8;24;80t");
}

#[test]
fn deccolm_back_to_80_columns_applies_too() {
    let mut t = term();
    t.feed(b"\x1b[?40h\x1b[?3h\x1b[?3l\x1b[18t");
    assert_eq!(t.engine().size().cols, 80);
    assert_eq!(reply_bytes(&mut t), b"\x1b[8;24;80t");
}

#[test]
fn a_text_area_resize_request_is_refused_even_while_mode_3_is_on() {
    let mut t = term();
    t.feed(b"\x1b[?40h\x1b[?3h");
    assert_eq!(t.engine().size().cols, 132);
    t.feed(b"\x1b[8;24;80t");
    assert_eq!(t.engine().size().cols, 132, "only DECCOLM resizes the grid");
}

/// A pane that asks before answering an OSC 52 read.
fn asking_term() -> Term {
    Term::new(TermConfig {
        clipboard: ClipboardPolicy {
            write: true,
            read: ReadPolicy::Ask,
        },
        ..TermConfig::test(24, 80)
    })
    .expect("term")
}

const OSC52_READ: &[u8] = b"\x1b]52;c;?\x07";

fn raised_read(events: &[TerminalEvent]) -> RequestId {
    events
        .iter()
        .find_map(|e| match e {
            TerminalEvent::ClipboardRead(read) => Some(read.id),
            _ => None,
        })
        .expect("the read is raised")
}

#[test]
fn a_cancelled_clipboard_read_is_an_event_whenever_it_was_delivered() {
    let mut t = asking_term();
    t.feed(OSC52_READ);
    let id = raised_read(&events(&mut t));
    assert!(t.cancel_request(id));
    assert!(events(&mut t).contains(&TerminalEvent::ClipboardReadCancelled(id)));
}

#[test]
fn an_answered_clipboard_read_raises_no_cancel_later() {
    let mut t = asking_term();
    t.feed(OSC52_READ);
    let id = raised_read(&events(&mut t));
    assert!(t.answer_clipboard(id, None));
    t.resize(24, 100).expect("resize");
    assert!(!events(&mut t)
        .iter()
        .any(|e| matches!(e, TerminalEvent::ClipboardReadCancelled(_))));
}

#[test]
fn a_kitty_request_cancelled_by_a_resize_raises_no_clipboard_cancel() {
    let mut t = graphics_term();
    t.set_request_sink(Box::new(|_, _| {}));
    t.feed(READ).suspended.expect("suspended");
    events(&mut t);
    t.resize(24, 100).expect("resize");
    assert!(!events(&mut t)
        .iter()
        .any(|e| matches!(e, TerminalEvent::ClipboardReadCancelled(_))));
}

#[test]
fn an_unresolved_osc_52_ask_holds_later_replies_back() {
    let mut t = asking_term();
    t.feed(&[OSC52_READ, b"\x1b[c"].concat());
    assert!(
        reply_bytes(&mut t).is_empty(),
        "the answer to DA waits its turn"
    );
    let id = raised_read(&events(&mut t));
    assert!(t.answer_clipboard(id, None));
    let replies = reply_bytes(&mut t);
    assert!(replies.ends_with(b"c"), "{replies:?}");
}

#[test]
fn input_parked_behind_an_unanswered_request_is_kept_in_order_and_capped() {
    use tililix_term::parse::{feed_locked, FeedScratch};
    use tililix_term::term::MAX_PARKED_BYTES;
    let mut t = graphics_term();
    t.set_request_sink(Box::new(|_, _| {}));
    let mut scratch = FeedScratch::default();
    feed_locked(&mut t, &[READ, b"ab"].concat(), "h", &mut scratch);
    let slice = vec![b'x'; 64 << 10];
    for _ in 0..4 {
        feed_locked(&mut t, &slice, "h", &mut scratch);
    }
    let parked = t.take_parked().expect("parked");
    assert_eq!(parked.bytes.len(), 2 + 4 * slice.len());
    assert!(parked.bytes.starts_with(b"abxx"), "arrival order");
    t.restore_parked(parked);
    for _ in 0..(MAX_PARKED_BYTES / slice.len()) {
        feed_locked(&mut t, &slice, "h", &mut scratch);
    }
    assert!(
        t.take_parked().is_none(),
        "the cap cancels the request and the input flows"
    );
    assert_eq!(t.engine().outstanding().count(), 0);
}

#[test]
fn back_to_back_requests_against_a_silent_sink_cannot_grow_the_parked_input() {
    use tililix_term::parse::{feed_locked, FeedScratch, FEED_SLICE};
    use tililix_term::term::MAX_PARKED_BYTES;
    let mut t = graphics_term();
    t.set_request_sink(Box::new(|_, _| {}));
    let mut scratch = FeedScratch::default();
    // Many tiny suspending requests per slice, so each cancel frees little of what waits.
    let mut slice = Vec::new();
    while slice.len() + READ.len() <= FEED_SLICE {
        slice.extend_from_slice(READ);
    }
    let mut fed = 0usize;
    while fed < 3 * MAX_PARKED_BYTES {
        feed_locked(&mut t, &slice, "h", &mut scratch);
        fed += slice.len();
        if let Some(p) = t.take_parked() {
            assert!(
                p.bytes.len() <= MAX_PARKED_BYTES,
                "{} bytes parked",
                p.bytes.len()
            );
            t.restore_parked(p);
        }
    }
    // Once nothing suspends, the program's other output is applied.
    t.take_parked();
    let held: Vec<RequestId> = t.engine().outstanding().collect();
    for id in held {
        t.cancel_request(id);
    }
    t.feed(b"\x1b]2;after\x07");
    assert_eq!(t.title(), "after");
}

#[test]
fn a_long_line_flood_stays_bounded_without_the_idle_timer() {
    let mut t = Term::new(TermConfig {
        scrollback_lines: usize::MAX,
        ..TermConfig::test(24, 80)
    })
    .expect("term");
    // Poorly compressible text in 3000-byte lines (wrapped many times), fed with no idle maintenance.
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut line = Vec::with_capacity(3002);
    let mut peak_raw = 0u64;
    for _ in 0..(12 << 20) / 3000 {
        line.clear();
        for _ in 0..3000 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            line.push(b'!' + u8::try_from((x >> 33) % 90).expect("range"));
        }
        line.extend_from_slice(b"\r\n");
        t.feed(&line);
        let u = t.engine().screens().usage();
        peak_raw = peak_raw.max(u.raw_bytes + u.pending_bytes);
    }
    assert!(
        peak_raw <= 16 << 20,
        "raw and pending history stays near the raw cap with no idle step: {peak_raw}"
    );
}

#[test]
fn a_profile_with_no_line_limit_keeps_history() {
    use tililix_engine::storage::ScreenKey;
    let mut t = Term::new(TermConfig {
        scrollback_lines: 0,
        ..TermConfig::test(24, 80)
    })
    .expect("term");
    for i in 0..300 {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
    let lines = t
        .engine()
        .screens()
        .get(ScreenKey::Primary)
        .history_state()
        .lines;
    assert!(
        lines >= 270,
        "300 lines on 24 rows keep their history: {lines}"
    );
}
