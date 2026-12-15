//! Every wire form, byte for byte, and the charset rule that keeps replies inert.

use std::num::NonZeroU32;

use proptest::prelude::*;
use tililix_engine::effects::{
    reply_bytes, ClipboardId, ClipboardLocation, ColourSlot, Da1, DecrqssReply, HostText,
    KittyMessage, KittyResponse, ModeState, Osc5522Kind, Osc5522Reply, Reply, ReportColour, Scheme,
    SgrReport, SizeReply, Status5522, TcapValue, Terminator,
};
use tililix_engine::graphics::response::NoEntWhat;

fn bytes(r: Reply<'_>) -> Vec<u8> {
    reply_bytes(&r)
}

#[test]
fn device_attribute_replies() {
    assert_eq!(bytes(Reply::Da1(Da1::new(62, &[22]))), b"\x1b[?62;22c");
    assert_eq!(
        bytes(Reply::Da1(Da1::new(62, &[52, 1, 6, 22]))),
        b"\x1b[?62;1;6;22;52c"
    );
    assert_eq!(bytes(Reply::Da1(Da1::new(62, &[]))), b"\x1b[?62c");
    assert_eq!(bytes(Reply::Da2 { firmware: 10 }), b"\x1b[>1;10;0c");
    assert_eq!(
        bytes(Reply::Da3 { unit_id: 0xAB }),
        b"\x1bP!|000000AB\x1b\\"
    );
}

#[test]
fn status_and_position_replies() {
    assert_eq!(bytes(Reply::OperatingStatusOk), b"\x1b[0n");
    assert_eq!(
        bytes(Reply::CursorPosition { row: 5, col: 10 }),
        b"\x1b[5;10R"
    );
    assert_eq!(
        bytes(Reply::CursorPositionDec { row: 5, col: 10 }),
        b"\x1b[?5;10;1R"
    );
    assert_eq!(bytes(Reply::ColourScheme(Scheme::Dark)), b"\x1b[?997;1n");
    assert_eq!(bytes(Reply::ColourScheme(Scheme::Light)), b"\x1b[?997;2n");
    assert_eq!(bytes(Reply::Visibility(true)), b"\x1b[?999;1n");
    assert_eq!(bytes(Reply::Visibility(false)), b"\x1b[?999;2n");
    assert_eq!(bytes(Reply::Focus { gained: true }), b"\x1b[I");
    assert_eq!(bytes(Reply::Focus { gained: false }), b"\x1b[O");
    assert_eq!(bytes(Reply::KittyKeyboardFlags(9)), b"\x1b[?9u");
}

#[test]
fn decrpm_replies() {
    let r = |ansi, number, state| {
        bytes(Reply::Decrpm {
            ansi,
            number,
            state,
        })
    };
    assert_eq!(r(false, 7, ModeState::Set), b"\x1b[?7;1$y");
    assert_eq!(r(true, 4, ModeState::Reset), b"\x1b[4;2$y");
    assert_eq!(r(false, 9999, ModeState::NotRecognised), b"\x1b[?9999;0$y");
    assert_eq!(r(true, 1, ModeState::PermReset), b"\x1b[1;4$y");
    assert_eq!(r(false, 117, ModeState::PermSet), b"\x1b[?117;3$y");
}

#[test]
fn host_text_replies() {
    let v = HostText::new("tililix 1.1").expect("valid");
    assert_eq!(bytes(Reply::XtVersion(&v)), b"\x1bP>|tililix 1.1\x1b\\");
    let a = HostText::new("hi").expect("valid");
    assert_eq!(bytes(Reply::Answerback(&a)), b"hi");
    let none = HostText::new_or_empty("").expect("empty");
    assert!(bytes(Reply::Answerback(&none)).is_empty());
}

#[test]
fn decrqss_replies() {
    let d = |r| bytes(Reply::Decrqss(r));
    assert_eq!(d(DecrqssReply::Invalid), b"\x1bP0$r\x1b\\");
    assert_eq!(
        d(DecrqssReply::Sgr(SgrReport::default())),
        b"\x1bP1$r0m\x1b\\"
    );
    let curly = SgrReport {
        bold: true,
        underline: 3,
        ..SgrReport::default()
    };
    assert_eq!(d(DecrqssReply::Sgr(curly)), b"\x1bP1$r0;1;4:3m\x1b\\");
    let single = SgrReport {
        underline: 1,
        ..SgrReport::default()
    };
    assert_eq!(d(DecrqssReply::Sgr(single)), b"\x1bP1$r0;4m\x1b\\");
    let full = SgrReport {
        bold: true,
        faint: true,
        italic: true,
        underline: 5,
        overline: true,
        blink: true,
        inverse: true,
        invisible: true,
        strike: true,
        fg: Some(ReportColour::Rgb(255, 255, 255)),
        bg: Some(ReportColour::Rgb(255, 255, 255)),
    };
    assert_eq!(
        d(DecrqssReply::Sgr(full)),
        b"\x1bP1$r0;1;2;3;4:5;53;5;7;8;9;38:2::255:255:255;48:2::255:255:255m\x1b\\"
    );
    let palette = SgrReport {
        fg: Some(ReportColour::Indexed(100)),
        bg: Some(ReportColour::Indexed(9)),
        ..SgrReport::default()
    };
    assert_eq!(
        d(DecrqssReply::Sgr(palette)),
        b"\x1bP1$r0;38:5:100;101m\x1b\\"
    );
    let low = SgrReport {
        fg: Some(ReportColour::Indexed(1)),
        bg: Some(ReportColour::Indexed(2)),
        ..SgrReport::default()
    };
    assert_eq!(d(DecrqssReply::Sgr(low)), b"\x1bP1$r0;31;42m\x1b\\");
    assert_eq!(
        d(DecrqssReply::TopBottom { top: 5, bottom: 20 }),
        b"\x1bP1$r5;20r\x1b\\"
    );
    assert_eq!(
        d(DecrqssReply::LeftRight { left: 3, right: 70 }),
        b"\x1bP1$r3;70s\x1b\\"
    );
    assert_eq!(d(DecrqssReply::CursorStyle(4)), b"\x1bP1$r4 q\x1b\\");
}

#[test]
fn xtgettcap_replies_hex_encode_name_and_value() {
    let co = TcapValue::Bytes(b"256".to_vec());
    assert_eq!(
        bytes(Reply::TcapFound {
            name: "Co",
            value: &co
        }),
        b"\x1bP1+r436F=323536\x1b\\"
    );
    assert_eq!(
        bytes(Reply::TcapFound {
            name: "am",
            value: &TcapValue::Flag
        }),
        b"\x1bP1+r616D\x1b\\"
    );
    assert_eq!(bytes(Reply::TcapMissing), b"\x1bP0+r\x1b\\");
}

#[test]
fn size_replies() {
    let s = |r| bytes(Reply::Size(r));
    assert_eq!(
        s(SizeReply::InBand {
            rows: 24,
            cols: 80,
            height_px: 432,
            width_px: 720
        }),
        b"\x1b[48;24;80;432;720t"
    );
    assert_eq!(
        s(SizeReply::TextPixels {
            height_px: 432,
            width_px: 720
        }),
        b"\x1b[4;432;720t"
    );
    assert_eq!(
        s(SizeReply::CellPixels {
            height_px: 18,
            width_px: 9
        }),
        b"\x1b[6;18;9t"
    );
    assert_eq!(
        s(SizeReply::TextChars { rows: 24, cols: 80 }),
        b"\x1b[8;24;80t"
    );
    assert_eq!(
        s(SizeReply::ScreenChars { rows: 24, cols: 80 }),
        b"\x1b[9;24;80t"
    );
}

#[test]
fn colour_replies_repeat_each_channel_and_end_like_the_query() {
    let c = |slot, rgb, terminator| {
        bytes(Reply::Colour {
            slot,
            rgb,
            terminator,
        })
    };
    assert_eq!(
        c(ColourSlot::Background, (0x2b, 0x30, 0x3b), Terminator::St),
        b"\x1b]11;rgb:2b2b/3030/3b3b\x1b\\"
    );
    assert_eq!(
        c(ColourSlot::Foreground, (0xc0, 0xc5, 0xce), Terminator::Bel),
        b"\x1b]10;rgb:c0c0/c5c5/cece\x07"
    );
    assert_eq!(
        c(ColourSlot::Cursor, (0xff, 0x88, 0), Terminator::Bel),
        b"\x1b]12;rgb:ffff/8888/0000\x07"
    );
    assert_eq!(
        c(ColourSlot::Palette(231), (255, 255, 255), Terminator::Bel),
        b"\x1b]4;231;rgb:ffff/ffff/ffff\x07"
    );
}

#[test]
fn clipboard_contents_are_base64_in_osc52() {
    let c = |location, terminator, data: &[u8]| {
        bytes(Reply::ClipboardContents {
            location,
            terminator,
            bytes: data,
        })
    };
    assert_eq!(
        c(ClipboardLocation::Standard, Terminator::Bel, b""),
        b"\x1b]52;c;\x07"
    );
    assert_eq!(
        c(ClipboardLocation::Standard, Terminator::Bel, b"f"),
        b"\x1b]52;c;Zg==\x07"
    );
    assert_eq!(
        c(ClipboardLocation::Primary, Terminator::St, b"fo"),
        b"\x1b]52;p;Zm8=\x1b\\"
    );
    assert_eq!(
        c(ClipboardLocation::Selection, Terminator::Bel, b"foo"),
        b"\x1b]52;s;Zm9v\x07"
    );
    assert_eq!(
        c(ClipboardLocation::Standard, Terminator::Bel, b"foobar"),
        b"\x1b]52;c;Zm9vYmFy\x07"
    );
    assert_eq!(
        c(
            ClipboardLocation::Standard,
            Terminator::Bel,
            &[0xfb, 0xff, 0xfe]
        ),
        b"\x1b]52;c;+//+\x07"
    );
}

#[test]
fn kitty_graphics_replies_need_an_id_or_a_number() {
    let nz = |n| NonZeroU32::new(n);
    let r = |id, number, placement, frame, message| {
        bytes(Reply::KittyGraphics(KittyResponse {
            id,
            number,
            placement,
            frame,
            message,
        }))
    };
    assert_eq!(
        r(nz(7), None, None, None, KittyMessage::Ok),
        b"\x1b_Gi=7;OK\x1b\\"
    );
    assert_eq!(
        r(
            nz(7),
            nz(3),
            nz(2),
            nz(5),
            KittyMessage::NoEnt(NoEntWhat::Image)
        ),
        b"\x1b_Gi=7,I=3,p=2,r=5;ENOENT: image not found\x1b\\"
    );
    assert_eq!(
        r(None, nz(3), None, None, KittyMessage::Ok),
        b"\x1b_GI=3;OK\x1b\\"
    );
    assert!(r(None, None, nz(1), nz(1), KittyMessage::Ok).is_empty());
}

#[test]
fn osc5522_replies() {
    let r = |kind, id: Option<&str>, loc_primary, terminator| {
        bytes(Reply::Clipboard5522(Osc5522Reply {
            kind,
            id: id.and_then(ClipboardId::new),
            loc_primary,
            terminator,
        }))
    };
    assert_eq!(
        r(Osc5522Kind::WriteDone, None, false, Terminator::St),
        b"\x1b]5522;type=write:status=DONE\x1b\\"
    );
    assert_eq!(
        r(
            Osc5522Kind::WriteStatus(Status5522::Einval),
            Some("a1"),
            true,
            Terminator::Bel
        ),
        b"\x1b]5522;type=write:status=EINVAL:loc=primary:id=a1\x07"
    );
    assert_eq!(
        r(Osc5522Kind::ReadEperm, None, false, Terminator::St),
        b"\x1b]5522;type=read:status=EPERM\x1b\\"
    );
}

/// Replies carry only ASCII, ESC and the terminator's BEL: nothing a request said can become a
/// control character, and a reply ended by `ST` holds no BEL.
fn is_inert(out: &[u8]) -> bool {
    out.iter()
        .all(|&b| b == 0x1b || b == 0x07 || (0x20..=0x7e).contains(&b))
}

proptest! {
    #[test]
    fn every_reply_is_inert(
        a in any::<u16>(), b in any::<u16>(), c in any::<u32>(), n in any::<u8>(),
        flag in any::<bool>(), body in proptest::collection::vec(any::<u8>(), 0..300),
    ) {
        let st = if flag { Terminator::St } else { Terminator::Bel };
        let text = HostText::new("x y~").expect("valid");
        let value = TcapValue::Bytes(body.clone());
        let replies = vec![
            Reply::Da1(Da1::new(a, &[n, n.wrapping_add(7)])), Reply::Da2 { firmware: a },
            Reply::Da3 { unit_id: c }, Reply::CursorPosition { row: a, col: b },
            Reply::CursorPositionDec { row: a, col: b }, Reply::KittyKeyboardFlags(n),
            Reply::Decrpm { ansi: flag, number: a, state: ModeState::PermSet },
            Reply::XtVersion(&text), Reply::Answerback(&text),
            Reply::TcapFound { name: "Co", value: &value },
            Reply::Size(SizeReply::InBand { rows: a, cols: b, height_px: u64::from(c), width_px: u64::MAX }),
            Reply::Colour { slot: ColourSlot::Palette(n), rgb: (n, n, n), terminator: st },
            Reply::Decrqss(DecrqssReply::Sgr(SgrReport {
                bold: flag, underline: n % 6, fg: Some(ReportColour::Indexed(n)),
                bg: Some(ReportColour::Rgb(n, n, n)), ..SgrReport::default()
            })),
            Reply::ClipboardContents { location: ClipboardLocation::Selection, terminator: st, bytes: &body },
        ];
        for r in replies {
            let out = reply_bytes(&r);
            prop_assert!(is_inert(&out), "{r:?} -> {out:?}");
        }
        let st_only = reply_bytes(&Reply::ClipboardContents {
            location: ClipboardLocation::Standard, terminator: Terminator::St, bytes: &body,
        });
        prop_assert!(!st_only.contains(&0x07));
    }
}

#[test]
fn a_decrqss_reply_has_no_free_text_field() {
    // The CVE-2008-2383 shape: a request carrying escapes. The typed reply cannot hold them, so
    // whatever the request said, the answer for an unknown kind is the fixed invalid form.
    assert_eq!(
        bytes(Reply::Decrqss(DecrqssReply::Invalid)),
        b"\x1bP0$r\x1b\\"
    );
}

#[test]
fn the_reply_writer_delegates_kitty_replies_to_the_typed_encoder() {
    for message in [
        KittyMessage::Ok,
        KittyMessage::NoEnt(NoEntWhat::Image),
        KittyMessage::Cancelled,
        KittyMessage::BadFile,
    ] {
        let response = KittyResponse::new(7, 3, 2, 5, message);
        let mut encoded = Vec::new();
        assert!(response.encode(&mut encoded));
        assert_eq!(bytes(Reply::KittyGraphics(response)), encoded);
    }
}
