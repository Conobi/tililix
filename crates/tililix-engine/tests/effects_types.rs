//! Value types, stubs, `HostText` and the request vocabulary.
// `clippy.toml` flags `sync::{Arc, atomic}` even through the re-export (see `src/effects/mod.rs`).
#![allow(clippy::disallowed_types)]

use tililix_engine::effects::{
    Answer, ClipboardId, ClipboardLocation, Da1, DecodeAnswer, DecodeError, DecodeJob, DecodeKind,
    EmptyAnswer, FileAnswer, FileMedium, HostText, HostTextError, KittyMessage, Lease, MediumRead,
    Request, RequestKind, Terminator, KITTY_REPLY_MAX,
};
use tililix_engine::sync::atomic::AtomicBool;
use tililix_engine::sync::Arc;

fn medium() -> MediumRead {
    MediumRead {
        medium: FileMedium::File,
        path: b"/tmp/x".to_vec().into_boxed_slice(),
        offset: 0,
        size: 0,
        max_bytes: 16,
        lease: Lease::new(16),
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

fn job() -> DecodeJob {
    DecodeJob {
        kind: DecodeKind::Png,
        input: vec![1, 2, 3],
        input_lease: Lease::new(3),
        output_lease: Lease::new(64),
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

#[test]
fn host_text_accepts_printable_ascii_up_to_64_bytes() {
    assert_eq!(
        HostText::new("tililix 1.0").expect("valid").as_str(),
        "tililix 1.0"
    );
    assert!(HostText::new(&"a".repeat(64)).is_ok());
}

#[test]
fn host_text_refuses_everything_else() {
    assert_eq!(HostText::new(""), Err(HostTextError::Empty));
    assert_eq!(HostText::new(&"a".repeat(65)), Err(HostTextError::TooLong));
    for bad in ["a\x1bb", "a\x07", "tab\there", "é", "del\x7f", "nl\n"] {
        assert_eq!(
            HostText::new(bad),
            Err(HostTextError::NotPrintableAscii),
            "{bad:?}"
        );
    }
}

#[test]
fn an_answerback_may_be_empty_and_is_still_validated() {
    assert!(HostText::new_or_empty("").expect("empty ok").is_empty());
    assert_eq!(
        HostText::new_or_empty("a\x1b"),
        Err(HostTextError::NotPrintableAscii)
    );
}

#[test]
fn terminators_have_their_wire_bytes() {
    assert_eq!(Terminator::Bel.bytes(), b"\x07");
    assert_eq!(Terminator::St.bytes(), b"\x1b\\");
}

#[test]
fn da1_lists_features_in_ascending_order_and_ignores_codes_of_64_or_more() {
    let da1 = Da1::new(62, &[52, 22, 1, 6, 200]);
    assert_eq!(da1.level, 62);
    assert_eq!(da1.features().collect::<Vec<_>>(), [1, 6, 22, 52]);
}

#[test]
fn every_kitty_message_fits_the_reservation() {
    for m in [
        KittyMessage::Ok,
        KittyMessage::NoEnt,
        KittyMessage::Inval,
        KittyMessage::BadFile,
        KittyMessage::NoSpace,
        KittyMessage::TooBig,
        KittyMessage::Cancelled,
        KittyMessage::NoData,
    ] {
        assert!(m.text().len() <= 64, "{m:?}");
    }
}

#[test]
fn a_clipboard_id_is_a_short_token() {
    assert!(ClipboardId::new("abc-1.2_x").is_some());
    for bad in ["", "a b", "a;b", "a\x1bb", &"x".repeat(65)] {
        assert!(ClipboardId::new(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn clipboard_locations_have_their_osc52_letters() {
    assert_eq!(ClipboardLocation::Standard.letter(), b'c');
    assert_eq!(ClipboardLocation::Selection.letter(), b's');
    assert_eq!(ClipboardLocation::Primary.letter(), b'p');
}

#[test]
fn only_file_and_decode_requests_suspend() {
    let read = Request::ClipboardRead {
        location: ClipboardLocation::Standard,
        terminator: Terminator::Bel,
    };
    assert!(!read.is_suspending());
    assert!(Request::ReadFile(medium()).is_suspending());
    assert!(Request::Decode(job()).is_suspending());
    assert_eq!(Request::ReadFile(medium()).kind(), RequestKind::ReadFile);
    assert_eq!(Request::Decode(job()).kind(), RequestKind::Decode);
}

#[test]
fn a_kind_accepts_only_its_own_answer() {
    let read = RequestKind::ClipboardRead {
        location: ClipboardLocation::Primary,
        terminator: Terminator::St,
    };
    assert!(read.accepts(&Answer::Clipboard(None)));
    assert!(!read.accepts(&Answer::File(FileAnswer::Failed)));
    assert!(RequestKind::ReadFile.accepts(&Answer::File(FileAnswer::Failed)));
    assert!(
        !RequestKind::ReadFile.accepts(&Answer::Decode(DecodeAnswer::Failed(
            DecodeError::Cancelled
        )))
    );
    assert!(RequestKind::Decode.accepts(&Answer::Decode(DecodeAnswer::Failed(DecodeError::BadPng))));
}

#[test]
fn the_empty_answers_and_their_reservations() {
    let bel = EmptyAnswer::ClipboardRead {
        location: ClipboardLocation::Standard,
        terminator: Terminator::Bel,
    };
    let st = EmptyAnswer::ClipboardRead {
        location: ClipboardLocation::Primary,
        terminator: Terminator::St,
    };
    assert_eq!(bel.bytes(), b"\x1b]52;c;\x07");
    assert_eq!(st.bytes(), b"\x1b]52;p;\x1b\\");
    assert_eq!(bel.reserved_len(), 8);
    assert_eq!(st.reserved_len(), 9);
    assert!(EmptyAnswer::KittyPending.bytes().is_empty());
    assert_eq!(EmptyAnswer::KittyPending.reserved_len(), KITTY_REPLY_MAX);
    assert_eq!(
        RequestKind::Decode.empty_answer(),
        EmptyAnswer::KittyPending
    );
}
