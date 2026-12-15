//! Value types: locations, targets, writes, policy.

use tililix_engine::clipboard::{
    is_text_mime, ClipboardLocation, ClipboardPolicy, ClipboardTarget, ClipboardWrite, ReadPolicy,
    ALIASES_MAX, ID_MAX, METADATA_MAX, MIMES_MAX, MIME_MAX, OSC52_HEADER_MAX, OSC52_RAW_MAX,
    WRITE_MAX_BYTES,
};

#[test]
fn locations_have_their_osc52_letters() {
    assert_eq!(ClipboardLocation::Standard.letter(), b'c');
    assert_eq!(ClipboardLocation::Selection.letter(), b's');
    assert_eq!(ClipboardLocation::Primary.letter(), b'p');
}

#[test]
fn unknown_locations_read_as_the_clipboard() {
    for (byte, want) in [
        (b'c', ClipboardLocation::Standard),
        (b's', ClipboardLocation::Selection),
        (b'p', ClipboardLocation::Primary),
        (b'x', ClipboardLocation::Standard),
        (b'0', ClipboardLocation::Standard),
        (b'C', ClipboardLocation::Standard),
        (b'P', ClipboardLocation::Standard),
        (0xFF, ClipboardLocation::Standard),
    ] {
        assert_eq!(ClipboardLocation::from_letter(byte), want, "{byte:#x}");
    }
}

#[test]
fn selection_and_primary_both_target_the_primary_selection() {
    assert_eq!(
        ClipboardLocation::Standard.target(),
        ClipboardTarget::Clipboard
    );
    assert_eq!(
        ClipboardLocation::Selection.target(),
        ClipboardTarget::Primary
    );
    assert_eq!(
        ClipboardLocation::Primary.target(),
        ClipboardTarget::Primary
    );
}

#[test]
fn clipboard_access_starts_denied() {
    let policy = ClipboardPolicy::default();
    assert_eq!(policy, ClipboardPolicy::DENY_ALL);
    assert!(!policy.write);
    assert_eq!(policy.read, ReadPolicy::Deny);
    assert!(!policy.advertises_osc52());
    let writes = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Deny,
    };
    assert!(writes.advertises_osc52());
}

#[test]
fn text_mimes_are_compared_exactly() {
    for mime in [
        "text/plain",
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "TEXT",
        "STRING",
    ] {
        assert!(is_text_mime(mime.as_bytes()), "{mime}");
    }
    for mime in [
        "Text/Plain",
        "text/html",
        "text/plain ",
        "text/plain;charset=UTF-8",
        "utf8_string",
        "",
        "image/png",
    ] {
        assert!(!is_text_mime(mime.as_bytes()), "{mime:?}");
    }
}

#[test]
fn a_write_keeps_its_text_byte_for_byte() {
    let text = "a\u{202E}b\u{200B}c\u{FEFF}\u{2066}\u{7}\u{1b}d".to_owned();
    let write = ClipboardWrite {
        location: ClipboardLocation::Standard,
        text: Some(text.clone()),
    };
    assert_eq!(write.clone().text, Some(text));
    assert_eq!(
        ClipboardWrite {
            location: ClipboardLocation::Primary,
            text: None
        }
        .text,
        None,
        "None is a clear"
    );
}

#[test]
fn the_bounds_are_the_spec_numbers() {
    assert_eq!(OSC52_HEADER_MAX, 16);
    assert_eq!(OSC52_RAW_MAX, 6 * 1024 * 1024);
    assert_eq!(WRITE_MAX_BYTES, 8 * 1024 * 1024);
    assert_eq!(METADATA_MAX, 2_048);
    assert_eq!(ID_MAX, 256);
    assert_eq!(MIME_MAX, 255);
    assert_eq!(MIMES_MAX, 64);
    assert_eq!(ALIASES_MAX, 64);
}

use tililix_engine::clipboard::{ClipboardId, Osc5522Kind, Osc5522Reply, Status5522};
use tililix_engine::effects::{reply_bytes, Reply, Terminator};

#[test]
fn a_clipboard_id_is_at_most_256_bytes_of_the_protocol_alphabet() {
    for ok in ["a", "abc-1.2_x+y", &"A".repeat(256)] {
        assert!(ClipboardId::new(ok).is_some(), "{ok:?}");
    }
    for bad in [
        "",
        "a b",
        "a;b",
        "a:b",
        "a=b",
        "a/b",
        "a\x1bb",
        "a\x07b",
        "é",
        &"x".repeat(257),
    ] {
        assert!(ClipboardId::new(bad).is_none(), "{bad:?}");
    }
    assert_eq!(ClipboardId::new("k+1").expect("valid").as_str(), "k+1");
}

#[test]
fn the_status_words_are_the_wire_words() {
    for (status, word) in [
        (Status5522::Eperm, "EPERM"),
        (Status5522::Einval, "EINVAL"),
        (Status5522::Efbig, "EFBIG"),
        (Status5522::Ebusy, "EBUSY"),
    ] {
        assert_eq!(status.name(), word);
    }
}

#[test]
fn the_clipboard_types_are_the_effects_types() {
    // One definition site: the effects module re-exports these, it does not copy them.
    let a: tililix_engine::effects::ClipboardLocation = ClipboardLocation::Primary;
    let w: tililix_engine::effects::ClipboardWrite = ClipboardWrite {
        location: a,
        text: None,
    };
    let reply = Osc5522Reply {
        kind: Osc5522Kind::WriteStatus(Status5522::Efbig),
        id: ClipboardId::new("a+b"),
        loc_primary: true,
        terminator: Terminator::St,
    };
    assert_eq!(w.location, ClipboardLocation::Primary);
    assert_eq!(
        reply_bytes(&Reply::Clipboard5522(reply)),
        b"\x1b]5522;type=write:status=EFBIG:loc=primary:id=a+b\x1b\\"
    );
}
