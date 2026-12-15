//! The only place reply bytes are formatted.

use std::fmt::{self, Write};

use super::base64;
use super::kitty_stubs::Osc5522Kind;
use super::reply::Reply;
use super::types::{
    ColourSlot, DecrqssReply, ReportColour, Scheme, SgrReport, SizeReply, TcapValue,
};

struct Out<'a>(&'a mut Vec<u8>);

impl fmt::Write for Out<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// Formats into a `Vec`, which cannot fail.
macro_rules! put {
    ($out:expr, $($arg:tt)*) => {{
        let _ = write!(Out(&mut *$out), $($arg)*);
    }};
}

fn hex_upper(bytes: &[u8], out: &mut Vec<u8>) {
    for b in bytes {
        put!(out, "{b:02X}");
    }
}

fn sgr_colour(out: &mut Vec<u8>, colour: ReportColour, base: u8, bright_base: u8, extended: u8) {
    match colour {
        ReportColour::Indexed(i) if i >= 16 => put!(out, ";{extended}:5:{i}"),
        ReportColour::Indexed(i) if i >= 8 => {
            put!(
                out,
                ";{}",
                u16::from(bright_base).saturating_add(u16::from(i.saturating_sub(8)))
            );
        }
        ReportColour::Indexed(i) => {
            put!(out, ";{}", u16::from(base).saturating_add(u16::from(i)));
        }
        ReportColour::Rgb(r, g, b) => put!(out, ";{extended}:2::{r}:{g}:{b}"),
    }
}

fn sgr(out: &mut Vec<u8>, s: &SgrReport) {
    out.push(b'0');
    let flags = [(s.bold, 1_u8), (s.faint, 2), (s.italic, 3)];
    for (on, code) in flags {
        if on {
            put!(out, ";{code}");
        }
    }
    match s.underline {
        0 => {}
        1 => out.extend_from_slice(b";4"),
        n => put!(out, ";4:{n}"),
    }
    let rest = [
        (s.overline, 53_u8),
        (s.blink, 5),
        (s.inverse, 7),
        (s.invisible, 8),
        (s.strike, 9),
    ];
    for (on, code) in rest {
        if on {
            put!(out, ";{code}");
        }
    }
    if let Some(c) = s.fg {
        sgr_colour(out, c, 30, 90, 38);
    }
    if let Some(c) = s.bg {
        sgr_colour(out, c, 40, 100, 48);
    }
}

/// Appends the wire form of `reply` to `out`. A reply with nothing to say (an empty answerback, a
/// Kitty response without id or number) appends nothing.
pub fn write_reply(reply: &Reply<'_>, out: &mut Vec<u8>) {
    match reply {
        Reply::Focus { gained } => {
            out.extend_from_slice(if *gained { b"\x1b[I" } else { b"\x1b[O" })
        }
        Reply::Clipboard5522(r) => {
            let (kind, status) = match r.kind {
                Osc5522Kind::WriteDone => ("write", "DONE"),
                Osc5522Kind::WriteStatus(s) => ("write", s.name()),
                Osc5522Kind::ReadEperm => ("read", "EPERM"),
            };
            put!(out, "\x1b]5522;type={kind}:status={status}");
            if r.loc_primary {
                out.extend_from_slice(b":loc=primary");
            }
            if let Some(id) = &r.id {
                put!(out, ":id={}", id.as_str());
            }
            out.extend_from_slice(r.terminator.bytes());
        }
        Reply::Da1(d) => {
            put!(out, "\x1b[?{}", d.level);
            for code in d.features() {
                put!(out, ";{code}");
            }
            out.push(b'c');
        }
        Reply::Da2 { firmware } => put!(out, "\x1b[>1;{firmware};0c"),
        Reply::Da3 { unit_id } => put!(out, "\x1bP!|{unit_id:08X}\x1b\\"),
        Reply::OperatingStatusOk => out.extend_from_slice(b"\x1b[0n"),
        Reply::CursorPosition { row, col } => put!(out, "\x1b[{row};{col}R"),
        Reply::CursorPositionDec { row, col } => put!(out, "\x1b[?{row};{col};1R"),
        Reply::ColourScheme(Scheme::Dark) => out.extend_from_slice(b"\x1b[?997;1n"),
        Reply::ColourScheme(Scheme::Light) => out.extend_from_slice(b"\x1b[?997;2n"),
        Reply::Visibility(true) => out.extend_from_slice(b"\x1b[?999;1n"),
        Reply::Visibility(false) => out.extend_from_slice(b"\x1b[?999;2n"),
        Reply::XtVersion(t) => put!(out, "\x1bP>|{}\x1b\\", t.as_str()),
        Reply::Decrpm {
            ansi,
            number,
            state,
        } => {
            let lead = if *ansi { "" } else { "?" };
            put!(out, "\x1b[{lead}{number};{}$y", state.code());
        }
        Reply::Decrqss(d) => match d {
            DecrqssReply::Invalid => out.extend_from_slice(b"\x1bP0$r\x1b\\"),
            DecrqssReply::Sgr(s) => {
                out.extend_from_slice(b"\x1bP1$r");
                sgr(out, s);
                out.extend_from_slice(b"m\x1b\\");
            }
            DecrqssReply::TopBottom { top, bottom } => put!(out, "\x1bP1$r{top};{bottom}r\x1b\\"),
            DecrqssReply::LeftRight { left, right } => put!(out, "\x1bP1$r{left};{right}s\x1b\\"),
            DecrqssReply::CursorStyle(n) => put!(out, "\x1bP1$r{n} q\x1b\\"),
        },
        Reply::TcapFound { name, value } => {
            out.extend_from_slice(b"\x1bP1+r");
            hex_upper(name.as_bytes(), out);
            if let TcapValue::Bytes(v) = value {
                out.push(b'=');
                hex_upper(v, out);
            }
            out.extend_from_slice(b"\x1b\\");
        }
        Reply::TcapMissing => out.extend_from_slice(b"\x1bP0+r\x1b\\"),
        Reply::Size(s) => match s {
            SizeReply::InBand {
                rows,
                cols,
                height_px,
                width_px,
            } => {
                put!(out, "\x1b[48;{rows};{cols};{height_px};{width_px}t");
            }
            SizeReply::TextPixels {
                height_px,
                width_px,
            } => put!(out, "\x1b[4;{height_px};{width_px}t"),
            SizeReply::CellPixels {
                height_px,
                width_px,
            } => put!(out, "\x1b[6;{height_px};{width_px}t"),
            SizeReply::TextChars { rows, cols } => put!(out, "\x1b[8;{rows};{cols}t"),
            SizeReply::ScreenChars { rows, cols } => put!(out, "\x1b[9;{rows};{cols}t"),
        },
        Reply::Colour {
            slot,
            rgb: (r, g, b),
            terminator,
        } => {
            match slot {
                ColourSlot::Palette(i) => put!(out, "\x1b]4;{i};"),
                ColourSlot::Foreground => out.extend_from_slice(b"\x1b]10;"),
                ColourSlot::Background => out.extend_from_slice(b"\x1b]11;"),
                ColourSlot::Cursor => out.extend_from_slice(b"\x1b]12;"),
            }
            put!(out, "rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}");
            out.extend_from_slice(terminator.bytes());
        }
        Reply::KittyKeyboardFlags(flags) => put!(out, "\x1b[?{flags}u"),
        Reply::Answerback(t) => out.extend_from_slice(t.as_str().as_bytes()),
        Reply::KittyGraphics(r) => {
            if r.id.is_none() && r.number.is_none() {
                return;
            }
            out.extend_from_slice(b"\x1b_G");
            let mut first = true;
            for (key, value) in [
                ('i', r.id),
                ('I', r.number),
                ('p', r.placement),
                ('r', r.frame),
            ] {
                if let Some(v) = value {
                    if !first {
                        out.push(b',');
                    }
                    first = false;
                    put!(out, "{key}={v}");
                }
            }
            put!(out, ";{}\x1b\\", r.message.text());
        }
        Reply::ClipboardContents {
            location,
            terminator,
            bytes,
        } => {
            out.extend_from_slice(b"\x1b]52;");
            out.push(location.letter());
            out.push(b';');
            base64::encode_into(bytes, out);
            out.extend_from_slice(terminator.bytes());
        }
    }
}

/// [`write_reply`] into a fresh `Vec`.
pub fn reply_bytes(reply: &Reply<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    write_reply(reply, &mut out);
    out
}
