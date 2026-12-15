//! The wire forms of Kitty graphics: replies and control sections.

use std::num::NonZeroU32;

use proptest::prelude::*;
use tililix_engine::graphics::command::{
    Action, AnimationAction, Command, Composition, Compression, Control, ControlError, ControlKeys,
    CursorMove, DeleteTarget, Field, Format, Medium, Payload, Quiet, ValueKind, KEYS,
};
use tililix_engine::graphics::response::{
    InvalWhat, KittyMessage, KittyResponse, NoEntWhat, NoSpaceWhat, ParentWhat, KITTY_REPLY_MAX,
    MESSAGE_MAX,
};

fn encoded(response: &KittyResponse) -> Vec<u8> {
    let mut out = Vec::new();
    assert_eq!(response.encode(&mut out), !out.is_empty());
    out
}

fn reply(id: u32, number: u32, placement: u32, frame: u32, message: KittyMessage) -> KittyResponse {
    KittyResponse::new(id, number, placement, frame, message)
}

// The four encode tests of libghostty's `graphics_command.zig`.
#[test]
fn nothing_is_encoded_without_an_id_or_a_number() {
    assert_eq!(encoded(&reply(0, 0, 0, 0, KittyMessage::Ok)), b"");
    assert_eq!(
        encoded(&reply(0, 0, 7, 3, KittyMessage::Ok)),
        b"",
        "p and r alone are not enough"
    );
}

#[test]
fn an_id_alone_is_encoded() {
    assert_eq!(
        encoded(&reply(4, 0, 0, 0, KittyMessage::Ok)),
        b"\x1b_Gi=4;OK\x1b\\"
    );
}

#[test]
fn a_number_alone_is_encoded() {
    assert_eq!(
        encoded(&reply(0, 4, 0, 0, KittyMessage::Ok)),
        b"\x1b_GI=4;OK\x1b\\"
    );
}

#[test]
fn an_id_and_a_number_are_both_encoded() {
    assert_eq!(
        encoded(&reply(12, 4, 0, 0, KittyMessage::Ok)),
        b"\x1b_Gi=12,I=4;OK\x1b\\"
    );
}

#[test]
fn placement_and_frame_follow_in_order() {
    assert_eq!(
        encoded(&reply(1, 2, 3, 4, KittyMessage::NoEnt(NoEntWhat::Image))),
        b"\x1b_Gi=1,I=2,p=3,r=4;ENOENT: image not found\x1b\\"
    );
    assert_eq!(
        encoded(&reply(1, 0, 0, 4, KittyMessage::Ok)),
        b"\x1b_Gi=1,r=4;OK\x1b\\"
    );
}

#[test]
fn the_mutual_exclusion_reply_matches_the_ghostty_test() {
    let response = reply(1, 2, 3, 0, KittyMessage::Inval(InvalWhat::IdAndNumber));
    assert_eq!(
        encoded(&response),
        b"\x1b_Gi=1,I=2,p=3;EINVAL: image ID and number are mutually exclusive\x1b\\"
    );
}

/// Every text libghostty sends, mapped to the variant that carries it.
#[test]
fn reply_wire_forms_match_ghostty() {
    use InvalWhat as I;
    use KittyMessage as M;
    let ghostty: &[(KittyMessage, &str)] = &[
        (M::Cycle, "ECYCLE: parent chain creates a cycle"),
        (M::Inval(I::BaseFrame), "EINVAL: base frame not found"),
        (M::Inval(I::Decompression), "EINVAL: decompression failed"),
        (
            M::Inval(I::DestinationRect),
            "EINVAL: destination rectangle out of bounds",
        ),
        (
            M::Inval(I::DimensionsRequired),
            "EINVAL: dimensions required",
        ),
        (
            M::Inval(I::DimensionsTooLarge),
            "EINVAL: dimensions too large",
        ),
        (M::Inval(I::PathTooLong), "EINVAL: file path too long"),
        (
            M::Inval(I::FrameIncomplete),
            "EINVAL: frame data incomplete",
        ),
        (
            M::Inval(I::FrameDimensions),
            "EINVAL: frame dimensions exceed image",
        ),
        (
            M::Inval(I::ImageIncomplete),
            "EINVAL: image data incomplete",
        ),
        (
            M::Inval(I::IdAndNumber),
            "EINVAL: image ID and number are mutually exclusive",
        ),
        (
            M::Inval(I::IdOrNumberRequired),
            "EINVAL: image ID or number required",
        ),
        (M::Inval(I::IdRequired), "EINVAL: image ID required"),
        (M::Inval(I::InvalidData), "EINVAL: invalid data"),
        (
            M::Inval(I::SelfParent),
            "EINVAL: placement cannot be its own parent",
        ),
        (
            M::Inval(I::RectOverlap),
            "EINVAL: source and destination rectangles overlap",
        ),
        (
            M::Inval(I::SourceRect),
            "EINVAL: source rectangle out of bounds",
        ),
        (
            M::Inval(I::TempNotInTempDir),
            "EINVAL: temporary file not in temp dir",
        ),
        (
            M::Inval(I::TempNotNamed),
            "EINVAL: temporary file not named correctly",
        ),
        (M::Inval(I::UnsupportedFormat), "EINVAL: unsupported format"),
        (M::Inval(I::UnsupportedMedium), "EINVAL: unsupported medium"),
        (
            M::Inval(I::UnsupportedDepth),
            "EINVAL: unsupported pixel depth",
        ),
        (
            M::Inval(I::VirtualParent),
            "EINVAL: virtual placement cannot refer to a parent",
        ),
        (M::NoData, "ENODATA: insufficient data"),
        (
            M::NoEnt(NoEntWhat::DestinationFrame),
            "ENOENT: destination frame not found",
        ),
        (M::NoEnt(NoEntWhat::Image), "ENOENT: image not found"),
        (
            M::NoEnt(NoEntWhat::ParentAncestor),
            "ENOENT: parent chain ancestor not found",
        ),
        (
            M::NoEnt(NoEntWhat::SourceFrame),
            "ENOENT: source frame not found",
        ),
        (M::NoMem, "ENOMEM: out of memory"),
        (
            M::NoParent(ParentWhat::Image),
            "ENOPARENT: parent image not found",
        ),
        (
            M::NoParent(ParentWhat::Placement),
            "ENOPARENT: parent placement not found",
        ),
        (
            M::NoSpace(NoSpaceWhat::Frames),
            "ENOSPC: animation frame storage full",
        ),
        (M::TooDeep, "ETOODEEP: parent chain too deep"),
    ];
    assert_eq!(ghostty.len(), 33);
    for (message, text) in ghostty {
        assert_eq!(message.text(), *text);
        let wire = encoded(&reply(9, 0, 0, 0, *message));
        let want = format!("\x1b_Gi=9;{text}\x1b\\");
        assert_eq!(wire, want.as_bytes());
    }
    let engine_only: &[(KittyMessage, &str)] = &[
        (M::BadFile, "EBADF:file could not be read"),
        (M::Busy, "EBUSY:graphics work limit"),
        (M::Cancelled, "ECANCELED:read cancelled, retry"),
        (M::TooBig, "EFBIG: image data too large"),
        (
            M::NoSpace(NoSpaceWhat::Memory),
            "ENOSPC: graphics memory full",
        ),
        (
            M::NoSpace(NoSpaceWhat::ImageIds),
            "ENOSPC: no free image id",
        ),
        (
            M::NoSpace(NoSpaceWhat::Placements),
            "ENOSPC: placement limit reached",
        ),
        (M::Inval(I::ControlTooLong), "EINVAL: control data too long"),
        (M::Inval(I::RectTooLarge), "EINVAL: rectangle too large"),
        (
            M::Inval(I::UnsupportedCompression),
            "EINVAL: unsupported compression",
        ),
        (M::Ok, "OK"),
    ];
    for (message, text) in engine_only {
        assert_eq!(message.text(), *text);
    }
    for message in KittyMessage::ALL {
        let known = ghostty.iter().chain(engine_only).any(|(m, _)| m == message);
        assert!(known, "{message:?} is in neither table");
    }
    assert_eq!(KittyMessage::ALL.len(), ghostty.len() + engine_only.len());
}

#[test]
fn every_text_is_unique_and_at_most_64_bytes() {
    let mut texts: Vec<&str> = KittyMessage::ALL.iter().map(|m| m.text()).collect();
    assert!(texts.iter().all(|t| t.len() <= MESSAGE_MAX && t.is_ascii()));
    texts.sort_unstable();
    texts.dedup();
    assert_eq!(texts.len(), KittyMessage::ALL.len());
}

#[test]
fn the_longest_possible_reply_fits_the_reserved_slot() {
    let worst = KittyMessage::ALL
        .iter()
        .map(|m| m.text().len())
        .max()
        .unwrap_or(0);
    let mut longest = 0;
    for message in KittyMessage::ALL {
        let wire = encoded(&reply(u32::MAX, u32::MAX, u32::MAX, u32::MAX, *message));
        longest = longest.max(wire.len());
    }
    assert!(longest <= KITTY_REPLY_MAX, "{longest}");
    assert!(longest >= worst, "the bound is exercised");
}

#[test]
fn quiet_hides_replies_as_ghostty_does() {
    let ok = reply(1, 0, 0, 0, KittyMessage::Ok);
    let err = reply(1, 0, 0, 0, KittyMessage::NoEnt(NoEntWhat::Image));
    assert!(ok.visible(Quiet::No) && err.visible(Quiet::No));
    assert!(!ok.visible(Quiet::Ok) && err.visible(Quiet::Ok));
    assert!(!ok.visible(Quiet::Failures) && !err.visible(Quiet::Failures));
}

fn nz(v: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(v)
}

/// A reply is `ESC _ G`, `i/I/p/r` numbers, `;`, one table text, `ESC \`: no other byte.
fn check_reply_bytes(bytes: &[u8], response: &KittyResponse) {
    assert!(bytes.starts_with(b"\x1b_G"));
    assert!(bytes.ends_with(b"\x1b\\"));
    let inner = &bytes[3..bytes.len() - 2];
    let semicolon = inner
        .iter()
        .position(|b| *b == b';')
        .expect("one semicolon");
    let (keys, text) = inner.split_at(semicolon);
    assert_eq!(&text[1..], response.message.text().as_bytes());
    assert!(
        keys.iter().all(|b| b"0123456789=,iIpr".contains(b)),
        "{keys:?}"
    );
    let mut parsed = [None::<u32>; 4];
    for pair in std::str::from_utf8(keys).expect("ascii").split(',') {
        let (key, value) = pair.split_once('=').expect("key=value");
        let slot = match key {
            "i" => 0,
            "I" => 1,
            "p" => 2,
            "r" => 3,
            other => panic!("unexpected key {other}"),
        };
        assert!(!value.starts_with('0'), "no leading zero: {pair}");
        parsed[slot] = Some(value.parse().expect("decimal"));
    }
    assert_eq!(parsed[0], response.id.map(NonZeroU32::get));
    assert_eq!(parsed[1], response.number.map(NonZeroU32::get));
}

proptest! {
    #[test]
    fn no_reply_echoes_request_bytes(
        id in any::<u32>(),
        number in any::<u32>(),
        placement in any::<u32>(),
        frame in any::<u32>(),
        pick in 0..KittyMessage::ALL.len(),
    ) {
        let response = KittyResponse {
            id: nz(id),
            number: nz(number),
            placement: nz(placement),
            frame: nz(frame),
            message: KittyMessage::ALL[pick],
        };
        let mut out = Vec::new();
        if response.encode(&mut out) {
            check_reply_bytes(&out, &response);
        } else {
            prop_assert!(out.is_empty());
            prop_assert!(id == 0 && number == 0);
        }
    }
}

fn keys(control: &str) -> ControlKeys {
    ControlKeys::parse(control.as_bytes()).expect("well-formed control section")
}

#[test]
fn key_table_parses_every_key() {
    let letters: String = KEYS.iter().map(|def| def.key as char).collect();
    assert_eq!(
        letters, "atfomqiIpsvSOxywhXYcrCUPQHVzNd",
        "one row per key, in this order"
    );
    for def in KEYS {
        let key = def.key as char;
        match def.kind {
            ValueKind::U32 => {
                assert_eq!(keys(&format!("{key}=7")).get(def.key), Some(7), "{key}");
                assert_eq!(
                    keys(&format!("{key}=4294967295")).get(def.key),
                    Some(u32::MAX),
                    "{key}"
                );
                assert_eq!(
                    keys(&format!("{key}=4294967296")).get(def.key),
                    None,
                    "{key}: overflow is ignored"
                );
            }
            ValueKind::I32 => {
                assert_eq!(
                    keys(&format!("{key}=-7")).get_i32(def.key),
                    Some(-7),
                    "{key}"
                );
                assert_eq!(
                    keys(&format!("{key}=-2147483648")).get_i32(def.key),
                    Some(i32::MIN),
                    "{key}"
                );
                assert_eq!(
                    keys(&format!("{key}=2147483648")).get_i32(def.key),
                    None,
                    "{key}"
                );
            }
            ValueKind::Char => {
                assert_eq!(
                    keys(&format!("{key}=x")).get(def.key),
                    Some(u32::from(b'x')),
                    "{key}"
                );
            }
        }
        assert!(!def.actions.is_empty(), "{key} is read by some action");
    }
    assert!(KEYS
        .iter()
        .any(|d| d.field == Field::ImageId && d.key == b'i'));
}

#[test]
fn a_single_non_digit_character_is_its_ascii_code() {
    assert_eq!(keys("a=T").get(b'a'), Some(u32::from(b'T')));
    assert_eq!(keys("i=5").get(b'i'), Some(5));
    assert_eq!(keys("i=-").get(b'i'), Some(u32::from(b'-')));
}

#[test]
fn unknown_keys_are_ignored() {
    let parsed = keys("f=24,s=10,v=20,hello=world,!=1,k=3,9=9");
    assert_eq!(parsed.get(b'f'), Some(24));
    assert_eq!(parsed.get(b's'), Some(10));
    assert_eq!(parsed.get(b'v'), Some(20));
    assert_eq!(parsed.get(b'k'), None);
}

#[test]
fn parsing_resumes_after_an_ignored_key_or_value() {
    let parsed = keys("i=1,hello=world,s=10,v=2000000000000000000000000000000000000000,f=24");
    assert_eq!(
        parsed.get(b's'),
        Some(10),
        "libghostty would ignore everything after `hello`"
    );
    assert_eq!(
        parsed.get(b'v'),
        None,
        "a value of more than 11 digits is ignored"
    );
    assert_eq!(parsed.get(b'f'), Some(24));
}

#[test]
fn a_value_that_does_not_parse_is_ignored_not_fatal() {
    assert_eq!(keys("a=p,i=10000000000").get(b'i'), None);
    assert_eq!(keys("a=p,i=abc").get(b'i'), None);
    assert_eq!(keys("a=p,i=").get(b'i'), None);
    assert_eq!(keys("z=-9999999999").get_i32(b'z'), None);
    assert_eq!(
        keys("i=-5").get(b'i'),
        None,
        "a sign is only valid on the signed keys"
    );
    assert_eq!(keys("z=-2000000000").get_i32(b'z'), Some(-2_000_000_000));
}

#[test]
fn the_last_duplicate_wins_and_a_bad_duplicate_does_not_erase() {
    assert_eq!(keys("i=1,i=2").get(b'i'), Some(2));
    assert_eq!(keys("i=1,i=99999999999").get(b'i'), Some(1));
}

#[test]
fn an_empty_control_section_is_valid() {
    assert_eq!(keys("").get(b'a'), None);
}

#[test]
fn a_last_segment_without_a_value_is_malformed() {
    for control in ["a", "a=1,b", "a=1,", "a=1,b,c", ","] {
        assert_eq!(
            ControlKeys::parse(control.as_bytes()).err(),
            Some(ControlError::Malformed),
            "{control}"
        );
    }
    assert!(
        ControlKeys::parse(b"a=1,b,c=3").is_ok(),
        "a middle segment without = is skipped"
    );
}

fn parse(control: &str) -> Command {
    Command::parse(control.as_bytes(), Payload::None).expect("a valid command")
}

fn fails(control: &str) -> ControlError {
    Command::parse(control.as_bytes(), Payload::None).expect_err("an invalid command")
}

fn transmission(command: &Command) -> tililix_engine::graphics::command::Transmission {
    match command.control {
        Control::Transmit(t) | Control::Query(t) => t,
        other => panic!("not a transmission: {other:?}"),
    }
}

fn display(command: &Command) -> tililix_engine::graphics::command::Display {
    match command.control {
        Control::Display(d) => d,
        other => panic!("not a display: {other:?}"),
    }
}

fn delete(control: &str) -> (DeleteTarget, bool) {
    match parse(control).control {
        Control::Delete(d) => (d.target, d.free),
        other => panic!("not a delete: {other:?}"),
    }
}

// The ported tests of libghostty's `graphics_command.zig`, in its order.

#[test]
fn transmission_command() {
    let command = parse("f=24,s=10,v=20");
    let t = transmission(&command);
    assert_eq!(command.action(), Action::Transmit);
    assert_eq!(
        (t.format, t.width, t.height, t.transient),
        (Format::Rgb, 10, 20, false)
    );
}

#[test]
fn transmission_command_with_transient_hint() {
    let t = transmission(&parse("f=24,s=10,v=20,N=1"));
    assert!(t.transient);
}

#[test]
fn the_payload_is_carried_untouched() {
    let command =
        Command::parse(b"f=24,s=10,v=20", Payload::Staged(b"hello world".to_vec())).expect("valid");
    assert_eq!(command.payload, Payload::Staged(b"hello world".to_vec()));
}

#[test]
fn m_is_ignored_unless_the_medium_is_direct() {
    let file = transmission(&parse("a=t,t=t,m=1"));
    assert_eq!(file.medium, Medium::TempFile);
    assert!(!file.more_chunks);
    let direct = transmission(&parse("a=t,t=d,m=1"));
    assert_eq!(direct.medium, Medium::Direct);
    assert!(direct.more_chunks);
    assert!(
        transmission(&parse("a=t,m=1")).more_chunks,
        "direct is the default medium"
    );
}

#[test]
fn query_command() {
    let command = parse("i=31,s=1,v=1,a=q,t=d,f=24");
    assert_eq!(command.action(), Action::Query);
    let t = transmission(&command);
    assert_eq!(
        (t.medium, t.width, t.height, t.image_id),
        (Medium::Direct, 1, 1, 31)
    );
}

#[test]
fn display_command() {
    let d = display(&parse("a=p,U=1,i=31,c=80,r=120"));
    assert_eq!(
        (d.columns, d.rows, d.image_id, d.virtual_placement),
        (80, 120, 31, true)
    );
}

#[test]
fn delete_command() {
    assert_eq!(
        delete("a=d,d=p,x=3,y=4"),
        (DeleteTarget::AtCell { x: 3, y: 4 }, false)
    );
}

#[test]
fn no_control_data_is_a_default_transmission() {
    let command = Command::parse(b"", Payload::Staged(b"AAAA".to_vec())).expect("valid");
    assert_eq!(command.action(), Action::Transmit);
}

#[test]
fn ignore_very_long_values() {
    let t = transmission(&parse(
        "f=24,s=10,v=2000000000000000000000000000000000000000",
    ));
    assert_eq!((t.format, t.width, t.height), (Format::Rgb, 10, 0));
}

#[test]
fn very_large_negative_values_are_kept() {
    assert_eq!(display(&parse("a=p,i=1,z=-2000000000")).z, -2_000_000_000);
}

#[test]
fn overflowing_values_are_ignored_not_fatal() {
    assert_eq!(display(&parse("a=p,i=10000000000")).image_id, 0);
    assert_eq!(display(&parse("a=p,i=1,z=-9999999999")).z, 0);
}

#[test]
fn all_i32_values() {
    assert_eq!(display(&parse("a=p,i=1,z=-1")).z, -1);
    assert_eq!(display(&parse("a=p,i=1,H=-1")).h_offset, -1);
    assert_eq!(display(&parse("a=p,i=1,V=-1")).v_offset, -1);
}

#[test]
fn delete_range_commands() {
    assert_eq!(
        delete("a=d,d=r,x=3,y=4"),
        (DeleteTarget::Range { first: 3, last: 4 }, false)
    );
    assert_eq!(
        delete("a=d,d=R,x=5,y=11"),
        (DeleteTarget::Range { first: 5, last: 11 }, true)
    );
    assert_eq!(
        delete("a=d,d=R,x=5,y=4"),
        (DeleteTarget::Range { first: 5, last: 4 }, true),
        "inverted ranges match nothing later"
    );
    assert_eq!(
        delete("a=d,d=R,x=5"),
        (DeleteTarget::Range { first: 5, last: 0 }, true)
    );
    assert_eq!(
        delete("a=d,d=R,y=5"),
        (DeleteTarget::Range { first: 0, last: 5 }, true)
    );
    assert_eq!(
        delete("a=d,d=r"),
        (DeleteTarget::Range { first: 0, last: 0 }, false)
    );
}

#[test]
fn every_delete_selector_parses() {
    use DeleteTarget as D;
    assert_eq!(delete("a=d"), (D::All, false), "d defaults to a");
    assert_eq!(delete("a=d,d=a"), (D::All, false));
    assert_eq!(delete("a=d,d=A"), (D::All, true));
    assert_eq!(
        delete("a=d,d=I,i=5,p=6"),
        (
            D::Id {
                image_id: 5,
                placement_id: 6
            },
            true
        )
    );
    assert_eq!(
        delete("a=d,d=n,I=7,p=2"),
        (
            D::Newest {
                image_number: 7,
                placement_id: 2
            },
            false
        )
    );
    assert_eq!(delete("a=d,d=c"), (D::AtCursor, false));
    assert_eq!(delete("a=d,d=C"), (D::AtCursor, true));
    assert_eq!(
        delete("a=d,d=F,i=1,I=2,r=3"),
        (
            D::Frames {
                image_id: 1,
                image_number: 2,
                frame: 3
            },
            true
        )
    );
    assert_eq!(
        delete("a=d,d=q,x=1,y=2,z=-3"),
        (D::AtCellZ { x: 1, y: 2, z: -3 }, false)
    );
    assert_eq!(delete("a=d,d=x,x=4"), (D::Column { x: 4 }, false));
    assert_eq!(delete("a=d,d=Y,y=9"), (D::Row { y: 9 }, true));
    assert_eq!(delete("a=d,d=z,z=-2"), (D::ZIndex { z: -2 }, false));
}

#[test]
fn a_delete_keeps_its_identifiers_for_the_exclusion_check() {
    let ids = parse("a=d,d=a,i=5,I=6,p=7").identifiers();
    assert_eq!(
        (ids.image_id, ids.image_number, ids.placement_id),
        (5, 6, 7)
    );
}

#[test]
fn format_values() {
    assert_eq!(
        transmission(&parse("a=t,f=42,i=31,s=1,v=1")).format,
        Format::Unknown
    );
    assert_eq!(
        transmission(&parse("a=t,f=42,i=31,s=1,v=1")).image_id,
        31,
        "the id survives for the reply"
    );
    assert_eq!(transmission(&parse("a=t,f=0")).format, Format::Rgba);
    for (text, want) in [
        ("f=24", Format::Rgb),
        ("f=32", Format::Rgba),
        ("f=100", Format::Png),
    ] {
        assert_eq!(transmission(&parse(text)).format, want, "{text}");
    }
}

#[test]
fn quiet_levels() {
    assert_eq!(parse("a=t,q=3,i=31,s=1,v=1").quiet, Quiet::Failures);
    assert_eq!(parse("a=t,q=2").quiet, Quiet::Failures);
    assert_eq!(parse("a=t,q=1").quiet, Quiet::Ok);
    assert_eq!(parse("a=t,q=0").quiet, Quiet::No);
    assert_eq!(parse("a=t").quiet, Quiet::No);
}

#[test]
fn flag_values_above_one_follow_kitty() {
    assert_eq!(
        display(&parse("a=p,i=31,C=2")).cursor_move,
        CursorMove::After
    );
    assert_eq!(
        display(&parse("a=p,i=31,C=1")).cursor_move,
        CursorMove::None
    );
    assert!(display(&parse("a=p,i=31,U=2")).virtual_placement);
    let frame = |text: &str| match parse(text).control {
        Control::Frame(f) => f,
        other => panic!("not a frame: {other:?}"),
    };
    assert_eq!(frame("a=f,i=31,X=2").composition, Composition::AlphaBlend);
    assert_eq!(frame("a=f,i=31,X=1").composition, Composition::Overwrite);
    let compose = |text: &str| match parse(text).control {
        Control::Compose(c) => c,
        other => panic!("not a compose: {other:?}"),
    };
    assert_eq!(compose("a=c,i=31,C=2").composition, Composition::Overwrite);
    assert_eq!(compose("a=c,i=31,C=0").composition, Composition::AlphaBlend);
    let control = |text: &str| match parse(text).control {
        Control::Animation(a) => a,
        other => panic!("not an animation control: {other:?}"),
    };
    assert_eq!(control("a=a,i=31,s=4").action, AnimationAction::Invalid);
    assert_eq!(control("a=a,i=31,s=3").action, AnimationAction::Run);
    assert_eq!(control("a=a,i=31,s=2").action, AnimationAction::RunWait);
    assert_eq!(control("a=a,i=31,s=1").action, AnimationAction::Stop);
}

#[test]
fn frame_background_is_rgba_from_the_most_significant_byte() {
    match parse("a=f,i=1,Y=4278190335").control {
        Control::Frame(f) => assert_eq!(f.background, [0xff, 0x00, 0x00, 0xff]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn unknown_flag_values_fail_to_parse_except_compression() {
    assert_eq!(fails("a=z,i=31"), ControlError::UnknownAction);
    assert_eq!(fails("a=d,d=w,i=31"), ControlError::UnknownDelete);
    assert_eq!(fails("a=t,t=q,i=31"), ControlError::UnknownMedium);
    assert_eq!(fails("a=300"), ControlError::UnknownAction);
    assert_eq!(fails("a=t,"), ControlError::Malformed);
    let t = transmission(&parse("a=t,o=q,i=31"));
    assert_eq!(
        t.compression,
        Compression::Unknown,
        "answered EINVAL with the id (the spec's rule)"
    );
    assert_eq!(
        transmission(&parse("a=t,o=z")).compression,
        Compression::Zlib
    );
    assert_eq!(transmission(&parse("a=t")).compression, Compression::None);
}

/// What every action reads, checked from both sides: a key listed for an action changes its
/// view, and a key not listed does not.
#[test]
fn key_table_matches_what_each_action_reads() {
    let actions = [
        ('q', Action::Query),
        ('t', Action::Transmit),
        ('T', Action::TransmitDisplay),
        ('p', Action::Display),
        ('f', Action::Frame),
        ('a', Action::Animation),
        ('c', Action::Compose),
    ];
    for (letter, action) in actions {
        let base = format!("{:?}", parse(&format!("a={letter}")));
        for def in KEYS {
            if def.key == b'a' || def.key == b'd' {
                continue;
            }
            let sample = match def.key {
                b't' => "f",
                b'o' => "z",
                _ => "1",
            };
            let with = format!(
                "{:?}",
                parse(&format!("a={letter},{}={sample}", def.key as char))
            );
            let reads = def.actions.contains(action);
            assert_eq!(
                with != base,
                reads,
                "key {} for {action:?}: table says {reads}",
                def.key as char
            );
        }
    }
}

#[test]
fn identifiers_come_from_every_action() {
    for control in [
        "a=t,i=1,I=2,p=3",
        "a=T,i=1,I=2,p=3",
        "a=q,i=1,I=2,p=3",
        "a=p,i=1,I=2,p=3",
        "a=f,i=1,I=2,p=3",
        "a=a,i=1,I=2,p=3",
        "a=c,i=1,I=2,p=3",
    ] {
        let ids = parse(control).identifiers();
        assert_eq!(
            (ids.image_id, ids.image_number, ids.placement_id),
            (1, 2, 3),
            "{control}"
        );
    }
}
