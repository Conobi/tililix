//! The registry rows: the single `registry!` invocation (grammar in `macros.rs`).
//!
//! Sections in order: C0, ESC, CSI, OSC, DCS, APC. `expect` is what `sample` must decode to. The rows
//! whose body calls a function of `decode::xtwinops`, `decode::dcs` or `osc` reach decoders that later
//! plans fill in; for those rows `expect` is the contract the decoder must meet.

use std::borrow::Cow;

use super::Spec::{Dec, Ecma48, Ext, Kitty, Xterm};
use super::Support::{ParsedIgnored, Supported, Unsupported};
use super::{pair, run, Decoded, SeqDef, SeqKind, Skip};
use crate::parser::action::{
    Action, CharsetOp, ColourOp, CursorOp, CursorStyleOp, Da, DecrqssKind, Dsr, DynSlot,
    DynamicItems, EditOp, EraseOp, FlagSet, KittyKeyboardOp, Link, MarginOp, ModeOp, ModeVerb,
    PaletteItems, PaletteResetItems, PromptKind, PromptMark, ProtectionOp, Query, ResetKind,
    ScrollOp, SgrParams, SizeQuery, TabMove, TabStopOp, TcapNames,
};
use crate::parser::decode::{count, csi, dcs, modes, param, sgr, xtwinops};
use crate::parser::event::{Csi, Dcs, Esc, Osc, SepSet, StreamEvent, StreamKind, Terminator};
use crate::parser::kinds::{Handling, StrKind};
use crate::parser::osc;
use crate::parser::protocol::{
    CharsetId, CursorShape, EraseDisplay, EraseLine, GSlot, Notification, StatusDisplay,
};

registry! {
    c0 {
        (
            (0x00), 0..=0, "NUL", Ecma48, ParsedIgnored("no effect on a terminal screen"), [], b"\x00",
            "Ignored, as xterm and Windows Terminal do.", None, |_c| Err(Skip::Ignored)
        ),
        (
            (0x01), 0..=0, "SOH", Ecma48, ParsedIgnored("no effect on a terminal screen"), [], b"\x01",
            "Ignored, as Windows Terminal does.", None, |_c| Err(Skip::Ignored)
        ),
        (
            (0x02), 0..=0, "STX", Ecma48, ParsedIgnored("no effect on a terminal screen"), [], b"\x02",
            "Ignored, as Windows Terminal does.", None, |_c| Err(Skip::Ignored)
        ),
        (
            (0x05), 0..=0, "ENQ", Ecma48, Supported, [], b"\x05",
            "Answerback request.", Some(Action::Enquiry), |_c| Ok(Action::Enquiry)
        ),
        (
            (0x07), 0..=0, "BEL", Ecma48, Supported, ["bel", "fsl"], b"\x07",
            "Bell.", Some(Action::Bell), |_c| Ok(Action::Bell)
        ),
        (
            (0x08), 0..=0, "BS", Ecma48, Supported, ["cub1"], b"\x08",
            "Backspace.", Some(Action::Backspace), |_c| Ok(Action::Backspace)
        ),
        (
            (0x09), 0..=0, "HT", Ecma48, Supported, ["ht"], b"\x09",
            "Horizontal tab: one tab stop forward.", Some(Action::Tab(TabMove::Forward(1))), |_c| Ok(Action::Tab(TabMove::Forward(1)))
        ),
        (
            (0x0A), 0..=0, "LF", Ecma48, Supported, ["cud1", "ind"], b"\x0a",
            "Line feed (also a carriage return in LNM).", Some(Action::LineFeed), |_c| Ok(Action::LineFeed)
        ),
        (
            (0x0B), 0..=0, "VT", Ecma48, Supported, [], b"\x0b",
            "Vertical tab, a line feed.", Some(Action::LineFeed), |_c| Ok(Action::LineFeed)
        ),
        (
            (0x0C), 0..=0, "FF", Ecma48, Supported, [], b"\x0c",
            "Form feed, a line feed.", Some(Action::LineFeed), |_c| Ok(Action::LineFeed)
        ),
        (
            (0x0D), 0..=0, "CR", Ecma48, Supported, ["cr"], b"\x0d",
            "Carriage return.", Some(Action::CarriageReturn), |_c| Ok(Action::CarriageReturn)
        ),
        (
            (0x0E), 0..=0, "SO", Ecma48, Supported, [], b"\x0e",
            "Shift out: lock G1 into GL.", Some(Action::ShiftOut), |_c| Ok(Action::ShiftOut)
        ),
        (
            (0x0F), 0..=0, "SI", Ecma48, Supported, [], b"\x0f",
            "Shift in: lock G0 into GL.", Some(Action::ShiftIn), |_c| Ok(Action::ShiftIn)
        ),
    }
    esc {
        (
            ([], b'7'), 0..=0, "DECSC", Dec, Supported, ["sc"], b"\x1b7",
            "Save cursor.", Some(Action::SaveCursor),
            |_e| Ok(Action::SaveCursor)
        ),
        (
            ([], b'8'), 0..=0, "DECRC", Dec, Supported, ["rc"], b"\x1b8",
            "Restore cursor.", Some(Action::RestoreCursor),
            |_e| Ok(Action::RestoreCursor)
        ),
        (
            ([b'#'], b'8'), 0..=0, "DECALN", Dec, Supported, [], b"\x1b#8",
            "Screen alignment pattern.", Some(Action::ScreenAlignment),
            |_e| Ok(Action::ScreenAlignment)
        ),
        (
            ([], b'6'), 0..=0, "DECBI", Dec, Supported, [], b"\x1b6",
            "Back index.", Some(Action::Cursor(CursorOp::BackIndex)),
            |_e| Ok(Action::Cursor(CursorOp::BackIndex))
        ),
        (
            ([], b'9'), 0..=0, "DECFI", Dec, Supported, [], b"\x1b9",
            "Forward index.", Some(Action::Cursor(CursorOp::ForwardIndex)),
            |_e| Ok(Action::Cursor(CursorOp::ForwardIndex))
        ),
        (
            ([], b'D'), 0..=0, "IND", Ecma48, Supported, [], b"\x1bD",
            "Index.", Some(Action::Cursor(CursorOp::Index)),
            |_e| Ok(Action::Cursor(CursorOp::Index))
        ),
        (
            ([], b'E'), 0..=0, "NEL", Ecma48, Supported, [], b"\x1bE",
            "Next line.", Some(Action::Cursor(CursorOp::NextLineEsc)),
            |_e| Ok(Action::Cursor(CursorOp::NextLineEsc))
        ),
        (
            ([], b'H'), 0..=0, "HTS", Ecma48, Supported, ["hts"], b"\x1bH",
            "Set a tab stop here.", Some(Action::TabStop(TabStopOp::SetHere)),
            |_e| Ok(Action::TabStop(TabStopOp::SetHere))
        ),
        (
            ([], b'M'), 0..=0, "RI", Ecma48, Supported, ["ri"], b"\x1bM",
            "Reverse index.", Some(Action::Cursor(CursorOp::ReverseIndex)),
            |_e| Ok(Action::Cursor(CursorOp::ReverseIndex))
        ),
        (
            ([], b'N'), 0..=0, "SS2", Ecma48, Supported, [], b"\x1bN",
            "Single shift 2.", Some(Action::Charset(CharsetOp::Single(GSlot::G2))),
            |_e| Ok(Action::Charset(CharsetOp::Single(GSlot::G2)))
        ),
        (
            ([], b'O'), 0..=0, "SS3", Ecma48, Supported, [], b"\x1bO",
            "Single shift 3.", Some(Action::Charset(CharsetOp::Single(GSlot::G3))),
            |_e| Ok(Action::Charset(CharsetOp::Single(GSlot::G3)))
        ),
        (
            ([], b'V'), 0..=0, "SPA", Ecma48, Supported, [], b"\x1bV",
            "Start of protected area.", Some(Action::Protection(ProtectionOp::IsoOn)),
            |_e| Ok(Action::Protection(ProtectionOp::IsoOn))
        ),
        (
            ([], b'W'), 0..=0, "EPA", Ecma48, Supported, [], b"\x1bW",
            "End of protected area.", Some(Action::Protection(ProtectionOp::IsoOff)),
            |_e| Ok(Action::Protection(ProtectionOp::IsoOff))
        ),
        (
            ([], b'Z'), 0..=0, "DECID", Dec, Supported, [], b"\x1bZ",
            "Identify terminal: the primary attributes.", Some(Action::Query(Query::DeviceAttributes(Da::Primary))),
            |_e| Ok(Action::Query(Query::DeviceAttributes(Da::Primary)))
        ),
        (
            ([], b'c'), 0..=0, "RIS", Ecma48, Supported, ["rs1"], b"\x1bc",
            "Full reset.", Some(Action::Reset(ResetKind::Full)),
            |_e| Ok(Action::Reset(ResetKind::Full))
        ),
        (
            ([], b'n'), 0..=0, "LS2", Ecma48, Supported, [], b"\x1bn",
            "Lock G2 into GL.", Some(Action::Charset(CharsetOp::Lock { gl: true, slot: GSlot::G2 })),
            |_e| Ok(Action::Charset(CharsetOp::Lock { gl: true, slot: GSlot::G2 }))
        ),
        (
            ([], b'o'), 0..=0, "LS3", Ecma48, Supported, [], b"\x1bo",
            "Lock G3 into GL.", Some(Action::Charset(CharsetOp::Lock { gl: true, slot: GSlot::G3 })),
            |_e| Ok(Action::Charset(CharsetOp::Lock { gl: true, slot: GSlot::G3 }))
        ),
        (
            ([], b'~'), 0..=0, "LS1R", Ecma48, Supported, [], b"\x1b~",
            "Lock G1 into GR.", Some(Action::Charset(CharsetOp::Lock { gl: false, slot: GSlot::G1 })),
            |_e| Ok(Action::Charset(CharsetOp::Lock { gl: false, slot: GSlot::G1 }))
        ),
        (
            ([], b'}'), 0..=0, "LS2R", Ecma48, Supported, [], b"\x1b}",
            "Lock G2 into GR.", Some(Action::Charset(CharsetOp::Lock { gl: false, slot: GSlot::G2 })),
            |_e| Ok(Action::Charset(CharsetOp::Lock { gl: false, slot: GSlot::G2 }))
        ),
        (
            ([], b'|'), 0..=0, "LS3R", Ecma48, Supported, [], b"\x1b|",
            "Lock G3 into GR.", Some(Action::Charset(CharsetOp::Lock { gl: false, slot: GSlot::G3 })),
            |_e| Ok(Action::Charset(CharsetOp::Lock { gl: false, slot: GSlot::G3 }))
        ),
        (
            ([], b'='), 0..=0, "DECKPAM", Dec, Supported, ["smkx"], b"\x1b=",
            "Application keypad.", Some(Action::Keypad { application: true }),
            |_e| Ok(Action::Keypad { application: true })
        ),
        (
            ([], b'>'), 0..=0, "DECKPNM", Dec, Supported, ["rmkx"], b"\x1b>",
            "Numeric keypad.", Some(Action::Keypad { application: false }),
            |_e| Ok(Action::Keypad { application: false })
        ),
        (
            ([], b'\\'), 0..=0, "ST", Ecma48, ParsedIgnored("a string terminator with no string open"), [], b"\x1b\\",
            "String terminator outside a string.", None,
            |_e| Err(Skip::Ignored)
        ),
        (
            ([b'('], b'B'), 0..=0, "SCS-G0-ASCII", Ecma48, Supported, ["rmacs", "sgr0", "sgr"], b"\x1b(B",
            "Designate US ASCII to G0.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G0, set: CharsetId::Ascii })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G0, set: CharsetId::Ascii }))
        ),
        (
            ([b'('], b'A'), 0..=0, "SCS-G0-BRITISH", Ecma48, Supported, [], b"\x1b(A",
            "Designate the British set to G0.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G0, set: CharsetId::British })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G0, set: CharsetId::British }))
        ),
        (
            ([b'('], b'0'), 0..=0, "SCS-G0-DECSPECIAL", Ecma48, Supported, ["smacs", "sgr"], b"\x1b(0",
            "Designate DEC special graphics to G0.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G0, set: CharsetId::DecSpecial })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G0, set: CharsetId::DecSpecial }))
        ),
        (
            ([b')'], b'B'), 0..=0, "SCS-G1-ASCII", Ecma48, Supported, [], b"\x1b)B",
            "Designate US ASCII to G1.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G1, set: CharsetId::Ascii })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G1, set: CharsetId::Ascii }))
        ),
        (
            ([b')'], b'A'), 0..=0, "SCS-G1-BRITISH", Ecma48, Supported, [], b"\x1b)A",
            "Designate the British set to G1.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G1, set: CharsetId::British })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G1, set: CharsetId::British }))
        ),
        (
            ([b')'], b'0'), 0..=0, "SCS-G1-DECSPECIAL", Ecma48, Supported, [], b"\x1b)0",
            "Designate DEC special graphics to G1.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G1, set: CharsetId::DecSpecial })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G1, set: CharsetId::DecSpecial }))
        ),
        (
            ([b'*'], b'B'), 0..=0, "SCS-G2-ASCII", Ecma48, Supported, [], b"\x1b*B",
            "Designate US ASCII to G2.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G2, set: CharsetId::Ascii })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G2, set: CharsetId::Ascii }))
        ),
        (
            ([b'*'], b'A'), 0..=0, "SCS-G2-BRITISH", Ecma48, Supported, [], b"\x1b*A",
            "Designate the British set to G2.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G2, set: CharsetId::British })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G2, set: CharsetId::British }))
        ),
        (
            ([b'*'], b'0'), 0..=0, "SCS-G2-DECSPECIAL", Ecma48, Supported, [], b"\x1b*0",
            "Designate DEC special graphics to G2.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G2, set: CharsetId::DecSpecial })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G2, set: CharsetId::DecSpecial }))
        ),
        (
            ([b'+'], b'B'), 0..=0, "SCS-G3-ASCII", Ecma48, Supported, [], b"\x1b+B",
            "Designate US ASCII to G3.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G3, set: CharsetId::Ascii })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G3, set: CharsetId::Ascii }))
        ),
        (
            ([b'+'], b'A'), 0..=0, "SCS-G3-BRITISH", Ecma48, Supported, [], b"\x1b+A",
            "Designate the British set to G3.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G3, set: CharsetId::British })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G3, set: CharsetId::British }))
        ),
        (
            ([b'+'], b'0'), 0..=0, "SCS-G3-DECSPECIAL", Ecma48, Supported, [], b"\x1b+0",
            "Designate DEC special graphics to G3.", Some(Action::Charset(CharsetOp::Designate { slot: GSlot::G3, set: CharsetId::DecSpecial })),
            |_e| Ok(Action::Charset(CharsetOp::Designate { slot: GSlot::G3, set: CharsetId::DecSpecial }))
        ),
    }
    csi {
        (
            (none, [], b'A'), 0..=1, "CUU", Ecma48, Supported, ["cuu", "cuu1"], b"\x1b[3A",
            "Cursor up.", Some(Action::Cursor(CursorOp::Up(3))),
            |c| Ok(Action::Cursor(CursorOp::Up(count(c.params, 0))))
        ),
        (
            (none, [], b'B'), 0..=1, "CUD", Ecma48, Supported, ["cud"], b"\x1b[3B",
            "Cursor down.", Some(Action::Cursor(CursorOp::Down(3))),
            |c| Ok(Action::Cursor(CursorOp::Down(count(c.params, 0))))
        ),
        (
            (none, [], b'C'), 0..=1, "CUF", Ecma48, Supported, ["cuf", "cuf1"], b"\x1b[3C",
            "Cursor forward.", Some(Action::Cursor(CursorOp::Forward(3))),
            |c| Ok(Action::Cursor(CursorOp::Forward(count(c.params, 0))))
        ),
        (
            (none, [], b'D'), 0..=1, "CUB", Ecma48, Supported, ["cub"], b"\x1b[3D",
            "Cursor back.", Some(Action::Cursor(CursorOp::Back(3))),
            |c| Ok(Action::Cursor(CursorOp::Back(count(c.params, 0))))
        ),
        (
            (none, [], b'E'), 0..=1, "CNL", Ecma48, Supported, [], b"\x1b[3E",
            "Cursor next line.", Some(Action::Cursor(CursorOp::NextLine(3))),
            |c| Ok(Action::Cursor(CursorOp::NextLine(count(c.params, 0))))
        ),
        (
            (none, [], b'F'), 0..=1, "CPL", Ecma48, Supported, [], b"\x1b[3F",
            "Cursor previous line.", Some(Action::Cursor(CursorOp::PrevLine(3))),
            |c| Ok(Action::Cursor(CursorOp::PrevLine(count(c.params, 0))))
        ),
        (
            (none, [], b'G'), 0..=1, "CHA", Ecma48, Supported, ["hpa"], b"\x1b[3G",
            "Cursor to column.", Some(Action::Cursor(CursorOp::Column(3))),
            |c| Ok(Action::Cursor(CursorOp::Column(count(c.params, 0))))
        ),
        (
            (none, [], b'`'), 0..=1, "HPA", Ecma48, Supported, [], b"\x1b[3`",
            "Cursor to column, as CHA.", Some(Action::Cursor(CursorOp::Column(3))),
            |c| Ok(Action::Cursor(CursorOp::Column(count(c.params, 0))))
        ),
        (
            (none, [], b'a'), 0..=1, "HPR", Ecma48, Supported, [], b"\x1b[3a",
            "Columns to the right.", Some(Action::Cursor(CursorOp::ColumnRel(3))),
            |c| Ok(Action::Cursor(CursorOp::ColumnRel(count(c.params, 0))))
        ),
        (
            (none, [], b'd'), 0..=1, "VPA", Ecma48, Supported, ["vpa"], b"\x1b[3d",
            "Cursor to row.", Some(Action::Cursor(CursorOp::Row(3))),
            |c| Ok(Action::Cursor(CursorOp::Row(count(c.params, 0))))
        ),
        (
            (none, [], b'e'), 0..=1, "VPR", Ecma48, Supported, [], b"\x1b[3e",
            "Rows down.", Some(Action::Cursor(CursorOp::RowRel(3))),
            |c| Ok(Action::Cursor(CursorOp::RowRel(count(c.params, 0))))
        ),
        (
            (none, [], b'j'), 0..=1, "HPB", Ecma48, Supported, [], b"\x1b[3j",
            "Columns back, as CUB.", Some(Action::Cursor(CursorOp::Back(3))),
            |c| Ok(Action::Cursor(CursorOp::Back(count(c.params, 0))))
        ),
        (
            (none, [], b'k'), 0..=1, "VPB", Ecma48, Supported, [], b"\x1b[3k",
            "Rows up, as CUU.", Some(Action::Cursor(CursorOp::Up(3))),
            |c| Ok(Action::Cursor(CursorOp::Up(count(c.params, 0))))
        ),
        (
            (none, [], b'I'), 0..=1, "CHT", Ecma48, Supported, [], b"\x1b[3I",
            "Tab stops forward.", Some(Action::Tab(TabMove::Forward(3))),
            |c| Ok(Action::Tab(TabMove::Forward(count(c.params, 0))))
        ),
        (
            (none, [], b'Z'), 0..=1, "CBT", Ecma48, Supported, ["cbt"], b"\x1b[3Z",
            "Tab stops back.", Some(Action::Tab(TabMove::Back(3))),
            |c| Ok(Action::Tab(TabMove::Back(count(c.params, 0))))
        ),
        (
            (none, [], b'H'), 0..=2, "CUP", Ecma48, Supported, ["cup", "home", "clear"], b"\x1b[5;7H",
            "Cursor position, 1-based; a missing or zero value is 1.", Some(Action::Cursor(CursorOp::Position { row: 5, col: 7 })),
            |c| Ok(Action::Cursor(CursorOp::Position { row: count(c.params, 0), col: count(c.params, 1) }))
        ),
        (
            (none, [], b'f'), 0..=2, "HVP", Ecma48, Supported, [], b"\x1b[5;7f",
            "Cursor position, as CUP.", Some(Action::Cursor(CursorOp::Position { row: 5, col: 7 })),
            |c| Ok(Action::Cursor(CursorOp::Position { row: count(c.params, 0), col: count(c.params, 1) }))
        ),
        (
            (none, [], b'g'), 0..=1, "TBC", Ecma48, Supported, ["tbc"], b"\x1b[3g",
            "Clear tab stops: 0 here, 3 all.", Some(Action::TabStop(TabStopOp::ClearAll)),
            |c| csi::tab_clear(c)
        ),
        (
            (none, [], b'W'), 0..=1, "CTC", Ecma48, Supported, [], b"\x1b[5W",
            "Tab control: 0 set, 2 clear here, 5 clear all.", Some(Action::TabStop(TabStopOp::ClearAll)),
            |c| csi::tab_control(c)
        ),
        (
            (b'?', [], b'W'), 1..=1, "DECST8C", Dec, Supported, [], b"\x1b[?5W",
            "Reset tab stops to every eight columns.", Some(Action::TabStop(TabStopOp::ResetDefault)),
            |c| csi::tab_reset(c)
        ),
        (
            (none, [], b'@'), 0..=1, "ICH", Ecma48, Supported, ["ich", "ich1"], b"\x1b[3@",
            "Insert blank characters.", Some(Action::Edit(EditOp::InsertChars(3))),
            |c| Ok(Action::Edit(EditOp::InsertChars(count(c.params, 0))))
        ),
        (
            (none, [], b'P'), 0..=1, "DCH", Ecma48, Supported, ["dch", "dch1"], b"\x1b[3P",
            "Delete characters.", Some(Action::Edit(EditOp::DeleteChars(3))),
            |c| Ok(Action::Edit(EditOp::DeleteChars(count(c.params, 0))))
        ),
        (
            (none, [], b'L'), 0..=1, "IL", Ecma48, Supported, ["il", "il1"], b"\x1b[3L",
            "Insert lines.", Some(Action::Edit(EditOp::InsertLines(3))),
            |c| Ok(Action::Edit(EditOp::InsertLines(count(c.params, 0))))
        ),
        (
            (none, [], b'M'), 0..=1, "DL", Ecma48, Supported, ["dl", "dl1"], b"\x1b[3M",
            "Delete lines.", Some(Action::Edit(EditOp::DeleteLines(3))),
            |c| Ok(Action::Edit(EditOp::DeleteLines(count(c.params, 0))))
        ),
        (
            (none, [], b'b'), 0..=1, "REP", Ecma48, Supported, ["rep"], b"\x1b[3b",
            "Repeat the previous graphic character.", Some(Action::Edit(EditOp::Repeat(3))),
            |c| Ok(Action::Edit(EditOp::Repeat(count(c.params, 0))))
        ),
        (
            (none, [], b'X'), 0..=1, "ECH", Ecma48, Supported, ["ech"], b"\x1b[3X",
            "Erase characters.", Some(Action::Erase(EraseOp::Chars(3))),
            |c| Ok(Action::Erase(EraseOp::Chars(count(c.params, 0))))
        ),
        (
            (none, [], b'S'), 0..=1, "SU", Ecma48, Supported, ["indn"], b"\x1b[3S",
            "Scroll up.", Some(Action::Scroll(ScrollOp::Up(3))),
            |c| Ok(Action::Scroll(ScrollOp::Up(count(c.params, 0))))
        ),
        (
            (none, [], b'T'), 0..=1, "SD", Ecma48, Supported, ["rin"], b"\x1b[3T",
            "Scroll down.", Some(Action::Scroll(ScrollOp::Down(3))),
            |c| Ok(Action::Scroll(ScrollOp::Down(count(c.params, 0))))
        ),
        (
            (none, [b'\''], b'}'), 0..=1, "DECIC", Dec, Supported, [], b"\x1b[3'}",
            "Insert columns.", Some(Action::Edit(EditOp::InsertColumns(3))),
            |c| Ok(Action::Edit(EditOp::InsertColumns(count(c.params, 0))))
        ),
        (
            (none, [b'\''], b'~'), 0..=1, "DECDC", Dec, Supported, [], b"\x1b[3'~",
            "Delete columns.", Some(Action::Edit(EditOp::DeleteColumns(3))),
            |c| Ok(Action::Edit(EditOp::DeleteColumns(count(c.params, 0))))
        ),
        (
            (none, [], b'J'), 0..=1, "ED", Ecma48, Supported, ["ed", "E3", "clear"], b"\x1b[2J",
            "Erase in display: 0 below, 1 above, 2 all, 3 scrollback, 22 scroll then clear.", Some(Action::Erase(EraseOp::Display { mode: EraseDisplay::All, selective: false })),
            |c| csi::erase_display(c, false)
        ),
        (
            (b'?', [], b'J'), 0..=1, "DECSED", Dec, Supported, [], b"\x1b[?2J",
            "Selective erase in display.", Some(Action::Erase(EraseOp::Display { mode: EraseDisplay::All, selective: true })),
            |c| csi::erase_display(c, true)
        ),
        (
            (none, [], b'K'), 0..=1, "EL", Ecma48, Supported, ["el", "el1"], b"\x1b[1K",
            "Erase in line: 0 right, 1 left, 2 all.", Some(Action::Erase(EraseOp::Line { mode: EraseLine::Left, selective: false })),
            |c| csi::erase_line(c, false)
        ),
        (
            (b'?', [], b'K'), 0..=1, "DECSEL", Dec, Supported, [], b"\x1b[?1K",
            "Selective erase in line.", Some(Action::Erase(EraseOp::Line { mode: EraseLine::Left, selective: true })),
            |c| csi::erase_line(c, true)
        ),
        (
            (none, [], b'r'), 0..=2, "DECSTBM", Dec, Supported, ["csr"], b"\x1b[2;20r",
            "Top and bottom margins; a missing or zero edge is the default.", Some(Action::Margins(MarginOp::TopBottom { top: Some(2), bottom: Some(20) })),
            |c| csi::top_bottom(c)
        ),
        (
            (none, [], b's'), 0..=2, "DECSLRM", Dec, Supported, ["Clmg", "Cmg"], b"\x1b[s",
            "Bare: save cursor or left/right margins by mode 69; with parameters: left/right margins.", Some(Action::Margins(MarginOp::LeftRightOrSaveCursor)),
            |c| csi::left_right(c)
        ),
        (
            (none, [], b'u'), 0..=32, "SCORC", Dec, Supported, [], b"\x1b[u",
            "Restore cursor (ANSI.SYS form).", Some(Action::RestoreCursor),
            |_c| Ok(Action::RestoreCursor)
        ),
        (
            (none, [b'!'], b'p'), 0..=0, "DECSTR", Dec, Supported, [], b"\x1b[!p",
            "Soft terminal reset.", Some(Action::Reset(ResetKind::Soft)),
            |_c| Ok(Action::Reset(ResetKind::Soft))
        ),
        (
            (none, [b' '], b'q'), 0..=1, "DECSCUSR", Dec, Supported, ["Ss", "Se"], b"\x1b[5 q",
            "Cursor style: 0 default, 1 to 6 blinking and steady block, underline, bar.", Some(Action::CursorStyle(CursorStyleOp::Set { shape: CursorShape::Bar, blink: true })),
            |c| csi::cursor_style(c)
        ),
        (
            (none, [b'"'], b'q'), 0..=1, "DECSCA", Dec, Supported, [], b"\x1b[1\"q",
            "Character protection: 1 on, 0 and 2 off.", Some(Action::Protection(ProtectionOp::DecOn)),
            |c| csi::protection(c)
        ),
        (
            (none, [b'$'], b'}'), 1..=1, "DECSASD", Dec, Supported, [], b"\x1b[1$}",
            "Select the active status display.", Some(Action::StatusDisplay(StatusDisplay::StatusLine)),
            |c| csi::status_display(c)
        ),
        (
            (b'>', [], b's'), 0..=1, "XTSHIFTESCAPE", Xterm, Supported, [], b"\x1b[>1s",
            "Let the application capture shifted mouse buttons.", Some(Action::MouseShiftCapture(true)),
            |c| csi::mouse_shift(c)
        ),
        (
            (b'>', [], b'm'), 0..=2, "XTMODKEYS", Xterm, Supported, [], b"\x1b[>4;2m",
            "modifyOtherKeys: 4;2 numeric, 4 none, 0 to 2 reset.", Some(Action::ModifyOtherKeys(Some(2))),
            |c| csi::modify_other_keys(c)
        ),
        (
            (b'>', [], b'n'), 0..=32, "XTMODKEYS-RESET", Xterm, Supported, [], b"\x1b[>n",
            "Reset modifyOtherKeys to its default.", Some(Action::ModifyOtherKeys(None)),
            |_c| Ok(Action::ModifyOtherKeys(None))
        ),
        (
            (b'?', [], b'u'), 0..=32, "KITTYKB-QUERY", Kitty, Supported, [], b"\x1b[?u",
            "Kitty keyboard: query the flags.", Some(Action::KittyKeyboard(KittyKeyboardOp::Query)),
            |_c| Ok(Action::KittyKeyboard(KittyKeyboardOp::Query))
        ),
        (
            (b'>', [], b'u'), 0..=32, "KITTYKB-PUSH", Kitty, Supported, [], b"\x1b[>5u",
            "Kitty keyboard: push flags.", Some(Action::KittyKeyboard(KittyKeyboardOp::Push(5))),
            |c| csi::kitty_push(c)
        ),
        (
            (b'<', [], b'u'), 0..=32, "KITTYKB-POP", Kitty, Supported, [], b"\x1b[<2u",
            "Kitty keyboard: pop entries.", Some(Action::KittyKeyboard(KittyKeyboardOp::Pop(2))),
            |c| csi::kitty_pop(c)
        ),
        (
            (b'=', [], b'u'), 0..=32, "KITTYKB-SET", Kitty, Supported, [], b"\x1b[=5;2u",
            "Kitty keyboard: set flags (1 replace, 2 or, 3 and not).", Some(Action::KittyKeyboard(KittyKeyboardOp::Set { flags: 5, how: FlagSet::Or })),
            |c| csi::kitty_set(c)
        ),
        (
            (none, [], b'c'), 0..=32, "DA1", Dec, Supported, ["u9"], b"\x1b[c",
            "Primary device attributes.", Some(Action::Query(Query::DeviceAttributes(Da::Primary))),
            |_c| Ok(Action::Query(Query::DeviceAttributes(Da::Primary)))
        ),
        (
            (b'>', [], b'c'), 0..=32, "DA2", Dec, Supported, ["RV"], b"\x1b[>c",
            "Secondary device attributes.", Some(Action::Query(Query::DeviceAttributes(Da::Secondary))),
            |_c| Ok(Action::Query(Query::DeviceAttributes(Da::Secondary)))
        ),
        (
            (b'=', [], b'c'), 0..=32, "DA3", Dec, Supported, [], b"\x1b[=c",
            "Tertiary device attributes.", Some(Action::Query(Query::DeviceAttributes(Da::Tertiary))),
            |_c| Ok(Action::Query(Query::DeviceAttributes(Da::Tertiary)))
        ),
        (
            (none, [], b'n'), 1..=1, "DSR", Ecma48, Supported, ["u7"], b"\x1b[6n",
            "Device status report: 5 operating status, 6 cursor position.", Some(Action::Query(Query::DeviceStatus(Dsr::CursorPosition))),
            |c| csi::device_status(c, false)
        ),
        (
            (b'?', [], b'n'), 1..=1, "DECDSR", Dec, Supported, [], b"\x1b[?996n",
            "DEC status report: 6 extended cursor position, 996 colour scheme, 998 visibility.", Some(Action::Query(Query::DeviceStatus(Dsr::ColourScheme))),
            |c| csi::device_status(c, true)
        ),
        (
            (none, [b'$'], b'p'), 1..=1, "DECRQM-ANSI", Dec, Supported, [], b"\x1b[4$p",
            "Request an ANSI mode state.", Some(Action::Query(Query::Mode { ansi: true, number: 4 })),
            |c| Ok(Action::Query(Query::Mode { ansi: true, number: param(c.params, 0) }))
        ),
        (
            (b'?', [b'$'], b'p'), 1..=1, "DECRQM", Dec, Supported, [], b"\x1b[?2026$p",
            "Request a DEC private mode state.", Some(Action::Query(Query::Mode { ansi: false, number: 2026 })),
            |c| Ok(Action::Query(Query::Mode { ansi: false, number: param(c.params, 0) }))
        ),
        (
            (b'>', [], b'q'), 0..=32, "XTVERSION", Xterm, Supported, ["XR"], b"\x1b[>0q",
            "Terminal name and version.", Some(Action::Query(Query::XtVersion)),
            |_c| Ok(Action::Query(Query::XtVersion))
        ),
        (
            (none, [b'*'], b'y'), 0..=6, "DECRQCRA", Dec, ParsedIgnored("no checksum reply exists in the engine"), [], b"\x1b[1;1;1;1;2;2*y",
            "Rectangular checksum request: parsed, never answered.", None,
            |_c| Err(Skip::Ignored)
        ),
        (
            (none, [b'#'], b'y'), 0..=1, "XTCHECKSUM", Xterm, ParsedIgnored("no checksum reply exists in the engine"), [], b"\x1b[1#y",
            "Checksum variant selection: parsed, ignored.", None,
            |_c| Err(Skip::Ignored)
        ),
        (
            (none, [], b'h'), 0..=32, "SM", Ecma48, Supported, ["smir"], b"\x1b[4h",
            "Set ANSI modes.", Some(Action::Mode(ModeOp { op: ModeVerb::Set, ansi: true, modes: &[4] })),
            |c| modes::mode_list(c, ModeVerb::Set, true)
        ),
        (
            (none, [], b'l'), 0..=32, "RM", Ecma48, Supported, ["rmir"], b"\x1b[4l",
            "Reset ANSI modes.", Some(Action::Mode(ModeOp { op: ModeVerb::Reset, ansi: true, modes: &[4] })),
            |c| modes::mode_list(c, ModeVerb::Reset, true)
        ),
        (
            (b'?', [], b'h'), 0..=32, "DECSET", Dec, Supported, ["smcup", "cnorm", "cvvis", "smam", "smkx", "fe", "BE", "Sync", "XM", "Enmg", "flash"], b"\x1b[?1049;2026h",
            "Set DEC private modes, in order.", Some(Action::Mode(ModeOp { op: ModeVerb::Set, ansi: false, modes: &[1049, 2026] })),
            |c| modes::mode_list(c, ModeVerb::Set, false)
        ),
        (
            (b'?', [], b'l'), 0..=32, "DECRST", Dec, Supported, ["rmcup", "civis", "cnorm", "rmam", "rmkx", "fd", "BD", "Sync", "XM", "Dsmg", "flash"], b"\x1b[?1049l",
            "Reset DEC private modes, in order.", Some(Action::Mode(ModeOp { op: ModeVerb::Reset, ansi: false, modes: &[1049] })),
            |c| modes::mode_list(c, ModeVerb::Reset, false)
        ),
        (
            (b'?', [], b's'), 0..=32, "XTSAVE", Xterm, Supported, [], b"\x1b[?1049s",
            "Save DEC private modes.", Some(Action::Mode(ModeOp { op: ModeVerb::Save, ansi: false, modes: &[1049] })),
            |c| modes::mode_list(c, ModeVerb::Save, false)
        ),
        (
            (b'?', [], b'r'), 0..=32, "XTRESTORE", Xterm, Supported, [], b"\x1b[?1049r",
            "Restore DEC private modes.", Some(Action::Mode(ModeOp { op: ModeVerb::Restore, ansi: false, modes: &[1049] })),
            |c| modes::mode_list(c, ModeVerb::Restore, false)
        ),
        (
            (none, [], b'm'), 0..=32, "SGR", Ecma48, Supported, ["Smulx", "Setulc", "blink", "bold", "dim", "invis", "op", "rev", "ritm", "rmso", "rmul", "rmxx", "setab", "setaf", "setrgbb", "setrgbf", "sgr", "sgr0", "sitm", "smso", "smul", "smxx"], b"\x1b[1;31m",
            "Select graphic rendition: the parameter list, iterated by the pen.", Some(Action::Sgr(SgrParams::new(&[1, 31], SepSet(0)))),
            |c| sgr::decode_sgr(c)
        ),
        (
            (none, [], b't'), 1..=32, "XTWINOPS", Xterm, Supported, [], b"\x1b[18t",
            "Window operations by first parameter: 8 resize, 14/16/18/19 size reports, 22/23 title stack, 21 ignored.", Some(Action::Query(Query::Size(SizeQuery::TextChars))),
            |c| xtwinops::decode_xtwinops(c)
        ),
    }
    osc {
        (
            (0, small(OscTitle)), 0..=0, "OSC0", Xterm, Supported, [], b"\x1b]0;t\x07",
            "Set the title (and the icon name).", Some(Action::Title("t")),
            |o| osc::title(o)
        ),
        (
            (1, small(OscTitle)), 0..=0, "OSC1", Xterm, ParsedIgnored("the icon name is not shown"), [], b"\x1b]1;t\x07",
            "Set the icon name.", None,
            |_o| Err(Skip::Ignored)
        ),
        (
            (2, small(OscTitle)), 0..=0, "OSC2", Xterm, Supported, ["tsl", "dsl"], b"\x1b]2;t\x07",
            "Set the title.", Some(Action::Title("t")),
            |o| osc::title(o)
        ),
        (
            (4, small(OscPalette)), 0..=0, "OSC4", Xterm, Supported, ["initc"], b"\x1b]4;1;rgb:ff/00/00\x07",
            "Set or query palette entries.", Some(Action::Colour(ColourOp::Palette(PaletteItems::new(b"1;rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::palette(o)
        ),
        (
            (5, small(OscPalette)), 0..=0, "OSC5", Xterm, ParsedIgnored("special colours are not applied"), [], b"\x1b]5;0;rgb:ff/00/00\x07",
            "Set or query special colours.", None,
            |_o| Err(Skip::Ignored)
        ),
        (
            (7, small(OscPwd)), 0..=0, "OSC7", Ext("shell integration"), Supported, [], b"\x1b]7;file:///tmp\x07",
            "Report the working directory (raw, untrusted).", Some(Action::Pwd(b"file:///tmp")),
            |o| osc::pwd(o)
        ),
        (
            (8, small(OscHyperlink)), 0..=0, "OSC8", Ext("hyperlinks"), Supported, [], b"\x1b]8;;https://a.test\x07",
            "Start or end a hyperlink.", Some(Action::Hyperlink(Some(Link { id: None, uri: "https://a.test" }))),
            |o| osc::hyperlink(o)
        ),
        (
            (9, small(OscNotify)), 0..=0, "OSC9", Ext("ConEmu"), Supported, [], b"\x1b]9;hello\x07",
            "Notification, progress (9;4), working directory (9;9) and the ConEmu forms.", Some(Action::Notify(Notification { title: Cow::Borrowed(""), body: Cow::Borrowed("hello") })),
            |o| osc::conemu(o)
        ),
        (
            (10, small(OscDynamicColour)), 0..=0, "OSC10", Xterm, Supported, [], b"\x1b]10;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (foreground), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::Foreground, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (11, small(OscDynamicColour)), 0..=0, "OSC11", Xterm, Supported, [], b"\x1b]11;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (background), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::Background, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (12, small(OscDynamicColour)), 0..=0, "OSC12", Xterm, Supported, [], b"\x1b]12;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (cursor), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::Cursor, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (13, small(OscDynamicColour)), 0..=0, "OSC13", Xterm, Supported, [], b"\x1b]13;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (pointerforeground), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::PointerForeground, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (14, small(OscDynamicColour)), 0..=0, "OSC14", Xterm, Supported, [], b"\x1b]14;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (pointerbackground), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::PointerBackground, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (15, small(OscDynamicColour)), 0..=0, "OSC15", Xterm, Supported, [], b"\x1b]15;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (tekforeground), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::TekForeground, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (16, small(OscDynamicColour)), 0..=0, "OSC16", Xterm, Supported, [], b"\x1b]16;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (tekbackground), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::TekBackground, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (17, small(OscDynamicColour)), 0..=0, "OSC17", Xterm, Supported, [], b"\x1b]17;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (highlightbackground), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::HighlightBackground, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (18, small(OscDynamicColour)), 0..=0, "OSC18", Xterm, Supported, [], b"\x1b]18;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (tekcursor), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::TekCursor, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (19, small(OscDynamicColour)), 0..=0, "OSC19", Xterm, Supported, [], b"\x1b]19;rgb:ff/00/00\x07",
            "Set or query a dynamic colour (highlightforeground), consecutive slots follow.", Some(Action::Colour(ColourOp::Dynamic(DynamicItems::new(DynSlot::HighlightForeground, b"rgb:ff/00/00", Terminator::Bel)))),
            |o| osc::dynamic(o)
        ),
        (
            (21, skip), 0..=0, "OSC21", Kitty, Unsupported, [], b"\x1b]21;a=b\x07",
            "Kitty colour protocol: skipped.", None,
            |_o| Err(Skip::Unsupported)
        ),
        (
            (22, skip), 0..=0, "OSC22", Xterm, Unsupported, [], b"\x1b]22;text\x07",
            "Mouse pointer shape: skipped.", None,
            |_o| Err(Skip::Unsupported)
        ),
        (
            (52, stream(Osc52)), 0..=0, "OSC52", Xterm, Supported, ["Ms"], b"\x1b]52;c;AAAA\x07",
            "Clipboard write and read, streamed.", Some(Action::Stream(StreamEvent::Begin(StreamKind::Osc52))),
            |_o| Err(Skip::Unknown)
        ),
        (
            (66, skip), 0..=0, "OSC66", Kitty, Unsupported, [], b"\x1b]66;s=2;x\x07",
            "Kitty text sizing: skipped.", None,
            |_o| Err(Skip::Unsupported)
        ),
        (
            (72, skip), 0..=0, "OSC72", Kitty, Unsupported, [], b"\x1b]72;x\x07",
            "Kitty drag and drop: skipped.", None,
            |_o| Err(Skip::Unsupported)
        ),
        (
            (99, skip), 0..=0, "OSC99", Kitty, Unsupported, [], b"\x1b]99;i=1;x\x07",
            "Kitty notifications: skipped.", None,
            |_o| Err(Skip::Unsupported)
        ),
        (
            (104, small(OscPalette)), 0..=0, "OSC104", Xterm, Supported, ["oc"], b"\x1b]104;1\x07",
            "Reset palette entries; none given resets all.", Some(Action::Colour(ColourOp::PaletteReset(PaletteResetItems::new(b"1")))),
            |o| osc::palette_reset(o)
        ),
        (
            (105, small(OscPalette)), 0..=0, "OSC105", Xterm, ParsedIgnored("special colours are not applied"), [], b"\x1b]105;0\x07",
            "Reset special colours.", None,
            |_o| Err(Skip::Ignored)
        ),
        (
            (110, small(OscDynamicColour)), 0..=0, "OSC110", Xterm, Supported, [], b"\x1b]110\x07",
            "Reset a dynamic colour (foreground).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::Foreground))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (111, small(OscDynamicColour)), 0..=0, "OSC111", Xterm, Supported, [], b"\x1b]111\x07",
            "Reset a dynamic colour (background).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::Background))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (112, small(OscDynamicColour)), 0..=0, "OSC112", Xterm, Supported, [], b"\x1b]112\x07",
            "Reset a dynamic colour (cursor).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::Cursor))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (113, small(OscDynamicColour)), 0..=0, "OSC113", Xterm, Supported, [], b"\x1b]113\x07",
            "Reset a dynamic colour (pointerforeground).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::PointerForeground))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (114, small(OscDynamicColour)), 0..=0, "OSC114", Xterm, Supported, [], b"\x1b]114\x07",
            "Reset a dynamic colour (pointerbackground).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::PointerBackground))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (115, small(OscDynamicColour)), 0..=0, "OSC115", Xterm, Supported, [], b"\x1b]115\x07",
            "Reset a dynamic colour (tekforeground).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::TekForeground))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (116, small(OscDynamicColour)), 0..=0, "OSC116", Xterm, Supported, [], b"\x1b]116\x07",
            "Reset a dynamic colour (tekbackground).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::TekBackground))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (117, small(OscDynamicColour)), 0..=0, "OSC117", Xterm, Supported, [], b"\x1b]117\x07",
            "Reset a dynamic colour (highlightbackground).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::HighlightBackground))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (118, small(OscDynamicColour)), 0..=0, "OSC118", Xterm, Supported, [], b"\x1b]118\x07",
            "Reset a dynamic colour (tekcursor).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::TekCursor))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (119, small(OscDynamicColour)), 0..=0, "OSC119", Xterm, Supported, [], b"\x1b]119\x07",
            "Reset a dynamic colour (highlightforeground).", Some(Action::Colour(ColourOp::DynamicReset(DynSlot::HighlightForeground))),
            |o| osc::dynamic_reset(o)
        ),
        (
            (133, small(OscPrompt)), 0..=0, "OSC133", Ext("semantic prompts"), Supported, [], b"\x1b]133;A\x07",
            "Semantic prompt marks.", Some(Action::Prompt(PromptMark { kind: PromptKind::PromptStart, prompt_line: None, redraw: None, exit_code: None, aid: None, continuation: false })),
            |o| osc::prompt(o)
        ),
        (
            (777, small(OscNotify)), 0..=0, "OSC777", Ext("rxvt"), Supported, [], b"\x1b]777;notify;Title;Body\x07",
            "Notification (urxvt and VTE form).", Some(Action::Notify(Notification { title: Cow::Borrowed("Title"), body: Cow::Borrowed("Body") })),
            |o| osc::rxvt_notify(o)
        ),
        (
            (1337, stream(Osc1337)), 0..=0, "OSC1337", Ext("iTerm2"), Supported, [], b"\x1b]1337;Copy=:AAAA\x07",
            "iTerm2 clipboard copy, streamed; other keys ignored by the consumer.", Some(Action::Stream(StreamEvent::Begin(StreamKind::Osc1337))),
            |_o| Err(Skip::Unknown)
        ),
        (
            (3008, skip), 0..=0, "OSC3008", Ext("context signalling"), Unsupported, [], b"\x1b]3008;x\x07",
            "Hierarchical context signalling: skipped.", None,
            |_o| Err(Skip::Unsupported)
        ),
        (
            (5522, stream(Osc5522)), 0..=0, "OSC5522", Kitty, Supported, [], b"\x1b]5522;type=read\x07",
            "Kitty clipboard protocol, streamed.", Some(Action::Stream(StreamEvent::Begin(StreamKind::Osc5522))),
            |_o| Err(Skip::Unknown)
        ),
        (
            (7501, skip), 0..=0, "OSC7501", Ext("kitty shell integration"), Unsupported, [], b"\x1b]7501;x\x07",
            "Skipped.", None,
            |_o| Err(Skip::Unsupported)
        ),
    }
    dcs {
        (
            ([b'$'], b'q', small(DcsDecrqss)), 0..=32, "DECRQSS", Dec, Supported, [], b"\x1bP$qm\x1b\\",
            "Request status string: m, r, s or a space and q.", Some(Action::Query(Query::Decrqss(DecrqssKind::Sgr))),
            |d| dcs::decode_decrqss(d)
        ),
        (
            ([b'+'], b'q', small(DcsXtgettcap)), 0..=32, "XTGETTCAP", Xterm, Supported, [], b"\x1bP+q544e\x1b\\",
            "Request terminfo capabilities by hex-encoded name.", Some(Action::Query(Query::XtGetTcap(TcapNames::new(b"544e")))),
            |d| dcs::decode_xtgettcap(d)
        ),
        (
            ([], b'p', skip), 0..=32, "DECREGIS", Dec, Unsupported, [], b"\x1bPp\x1b\\",
            "ReGIS graphics and tmux control mode (DCS 1000 p): skipped.", None,
            |_d| Err(Skip::Unsupported)
        ),
        (
            ([], b'q', skip), 0..=32, "SIXEL", Dec, Unsupported, [], b"\x1bPq\x1b\\",
            "Sixel graphics: skipped.", None,
            |_d| Err(Skip::Unsupported)
        ),
        (
            ([], b'|', skip), 0..=32, "DECUDK", Dec, Unsupported, [], b"\x1bP|\x1b\\",
            "User-defined keys: skipped.", None,
            |_d| Err(Skip::Unsupported)
        ),
    }
    apc {
        (
            (b'G', stream(ApcKitty)), 0..=0, "APC-G", Kitty, Supported, [], b"\x1b_Ga=q\x1b\\",
            "Kitty graphics command, streamed.",
            Some(Action::Stream(StreamEvent::Begin(StreamKind::ApcKitty))),
            |_a| Err(Skip::Unknown)
        ),
    }
}
