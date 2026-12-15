//! The row grammar. Every row is one parenthesised group:
//!
//! ```text
//! ( KEY, MIN..=MAX, "ID", SPEC, SUPPORT, [CAPS], SAMPLE, "DOC", EXPECT, |c| BODY )
//! ```
//!
//! `KEY` depends on the section: `(0x07)` for C0; `([b'('], b'B')` for ESC; `(none, [], b'A')` or
//! `(b'?', [b'$'], b'p')` (leader, intermediates, final) for CSI; `(52, stream(Osc52))` for OSC;
//! `([b'$'], b'q', small(DcsDecrqss))` for DCS; `(b'G', stream(ApcKitty))` for APC. `MIN..=MAX` is the
//! parameter count the body accepts; `BODY` runs only for a `Supported` row whose count fits.

/// The private-marker byte of a CSI key, `None` when the row has none.
macro_rules! lead_opt {
    (none) => {
        None
    };
    ($b:literal) => {
        Some($b)
    };
}

/// The private-marker byte of a CSI key as a match pattern, 0 for none.
macro_rules! lead_pat {
    (none) => {
        0
    };
    ($b:literal) => {
        $b
    };
}

/// Intermediates as a `&'static [u8]`.
macro_rules! inter_slice {
    ([]) => {
        &[]
    };
    ([$($b:literal),+]) => {
        &[$($b),+]
    };
}

/// Intermediates as the `(first, second)` pattern `pair` produces.
macro_rules! inter_pair {
    ([]) => {
        (0, 0)
    };
    ([$a:literal]) => {
        ($a, 0)
    };
    ([$a:literal, $b:literal]) => {
        ($a, $b)
    };
}

/// Intermediates as a slice pattern, for the `const fn` string kinds.
macro_rules! inter_pat {
    ([]) => {
        []
    };
    ([$a:literal]) => {
        [$a]
    };
    ([$a:literal, $b:literal]) => {
        [$a, $b]
    };
}

/// A string row's framing as the `Handling` the parser's framer uses.
macro_rules! handling {
    (small($kind:ident)) => {
        Handling::Small(StrKind::$kind)
    };
    (stream($kind:ident)) => {
        Handling::Stream(StrKind::$kind)
    };
    (skip) => {
        Handling::Skip
    };
}

/// One `SeqDef` from the parts a section macro extracted from the key.
macro_rules! seqdef {
    (
        $kind:ident, $lead:expr, $inter:expr, $fin:expr, $handling:expr,
        (
            $min:literal ..= $max:literal, $id:literal, $spec:expr, $support:expr,
            [$($cap:literal),*], $sample:expr, $doc:literal, $expect:expr,
            |$c:ident| $body:expr
        )
    ) => {
        SeqDef {
            id: $id,
            kind: SeqKind::$kind,
            leader: $lead,
            intermediates: $inter,
            final_or_number: $fin,
            arity: ($min, $max),
            spec: $spec,
            support: $support,
            caps: &[$($cap),*],
            doc: $doc,
            sample: $sample,
            expect: $expect,
            handling: $handling,
        }
    };
}

/// The decode arm of a row: binds the event, applies support and arity, runs the body.
macro_rules! arm {
    (
        $subject:expr, $count:expr,
        (
            $key:tt, $min:literal ..= $max:literal, $id:literal, $spec:expr, $support:expr,
            [$($cap:literal),*], $sample:expr, $doc:literal, $expect:expr,
            |$c:ident| $body:expr
        )
    ) => {{
        let $c = $subject;
        run($support, ($min, $max), $count, || $body)
    }};
}

macro_rules! def_c0 {
    ((($b:literal), $($rest:tt)*)) => {
        seqdef!(C0, None, &[], $b as u16, None, ($($rest)*))
    };
}
macro_rules! pat_c0 {
    ((($b:literal), $($rest:tt)*)) => {
        $b
    };
}

macro_rules! def_esc {
    ((($i:tt, $f:literal), $($rest:tt)*)) => {
        seqdef!(Esc, None, inter_slice!($i), $f as u16, None, ($($rest)*))
    };
}
macro_rules! pat_esc {
    ((($i:tt, $f:literal), $($rest:tt)*)) => {
        (inter_pair!($i), $f)
    };
}

macro_rules! def_csi {
    ((($l:tt, $i:tt, $f:literal), $($rest:tt)*)) => {
        seqdef!(Csi, lead_opt!($l), inter_slice!($i), $f as u16, None, ($($rest)*))
    };
}
macro_rules! pat_csi {
    ((($l:tt, $i:tt, $f:literal), $($rest:tt)*)) => {
        (lead_pat!($l), inter_pair!($i), $f)
    };
}

macro_rules! def_osc {
    ((($n:literal, $($h:tt)*), $($rest:tt)*)) => {
        seqdef!(Osc, None, &[], $n as u16, Some(handling!($($h)*)), ($($rest)*))
    };
}
macro_rules! pat_osc {
    ((($n:literal, $($h:tt)*), $($rest:tt)*)) => {
        $n
    };
}
macro_rules! handling_osc {
    ((($n:literal, $($h:tt)*), $($rest:tt)*)) => {
        handling!($($h)*)
    };
}

macro_rules! def_dcs {
    ((($i:tt, $f:literal, $($h:tt)*), $($rest:tt)*)) => {
        seqdef!(Dcs, None, inter_slice!($i), $f as u16, Some(handling!($($h)*)), ($($rest)*))
    };
}
macro_rules! pat_dcs {
    ((($i:tt, $f:literal, $($h:tt)*), $($rest:tt)*)) => {
        (inter_pair!($i), $f)
    };
}
macro_rules! pat_dcs_slice {
    ((($i:tt, $f:literal, $($h:tt)*), $($rest:tt)*)) => {
        (inter_pat!($i), $f)
    };
}
macro_rules! handling_dcs {
    ((($i:tt, $f:literal, $($h:tt)*), $($rest:tt)*)) => {
        handling!($($h)*)
    };
}

macro_rules! def_apc {
    ((($b:literal, $($h:tt)*), $($rest:tt)*)) => {
        seqdef!(Apc, None, &[], $b as u16, Some(handling!($($h)*)), ($($rest)*))
    };
}
macro_rules! pat_apc {
    ((($b:literal, $($h:tt)*), $($rest:tt)*)) => {
        $b
    };
}
macro_rules! handling_apc {
    ((($b:literal, $($h:tt)*), $($rest:tt)*)) => {
        handling!($($h)*)
    };
}

/// Expands every section into `REGISTRY`, the `decode_*` functions and the string-kind `const fn`s.
macro_rules! registry {
    (
        c0 { $($c0:tt),* $(,)? }
        esc { $($esc:tt),* $(,)? }
        csi { $($csi:tt),* $(,)? }
        osc { $($osc:tt),* $(,)? }
        dcs { $($dcs:tt),* $(,)? }
        apc { $($apc:tt),* $(,)? }
    ) => {
        /// Every sequence the decoder knows, in source order.
        pub const REGISTRY: &[SeqDef] = &[
            $(def_c0!($c0),)*
            $(def_esc!($esc),)*
            $(def_csi!($csi),)*
            $(def_osc!($osc),)*
            $(def_dcs!($dcs),)*
            $(def_apc!($apc),)*
        ];

        /// Decodes a C0 control byte.
        pub(crate) fn decode_c0(byte: u8) -> Decoded<'static> {
            match byte {
                $(pat_c0!($c0) => arm!(byte, 0, $c0),)*
                _ => Err(Skip::Unknown),
            }
        }

        /// Decodes an escape sequence.
        pub(crate) fn decode_esc(esc: &Esc<'_>) -> Decoded<'static> {
            match (pair(esc.intermediates), esc.final_byte) {
                $(pat_esc!($esc) => arm!(esc, 0, $esc),)*
                _ => Err(Skip::Unknown),
            }
        }

        /// Decodes a control sequence.
        pub(crate) fn decode_csi<'a>(csi: &Csi<'a>) -> Decoded<'a> {
            let leader = match csi.leader {
                Some(leader) => leader.byte(),
                None => 0,
            };
            match (leader, pair(csi.intermediates), csi.final_byte) {
                $(pat_csi!($csi) => arm!(csi, csi.params.len(), $csi),)*
                _ => Err(Skip::Unknown),
            }
        }

        /// Decodes a small OSC string.
        pub(crate) fn decode_osc<'a>(osc: &Osc<'a>) -> Decoded<'a> {
            match osc.number {
                $(pat_osc!($osc) => arm!(osc, 0, $osc),)*
                _ => Err(Skip::Unknown),
            }
        }

        /// Decodes a small DCS string.
        pub(crate) fn decode_dcs<'a>(dcs: &Dcs<'a>) -> Decoded<'a> {
            match (pair(dcs.intermediates), dcs.final_byte) {
                $(pat_dcs!($dcs) => arm!(dcs, dcs.params.len(), $dcs),)*
                _ => Err(Skip::Unknown),
            }
        }

        /// How the framer treats `ESC ] number ;`: buffered, streamed or skipped.
        pub const fn osc_handling(number: u16) -> Handling {
            match number {
                $(pat_osc!($osc) => handling_osc!($osc),)*
                _ => Handling::Skip,
            }
        }

        /// How the framer treats a DCS once its header is complete.
        pub const fn dcs_handling(intermediates: &[u8], final_byte: u8) -> Handling {
            match (intermediates, final_byte) {
                $(pat_dcs_slice!($dcs) => handling_dcs!($dcs),)*
                _ => Handling::Skip,
            }
        }

        /// How the framer treats an APC from its first payload byte.
        pub const fn apc_handling(first: u8) -> Handling {
            match first {
                $(pat_apc!($apc) => handling_apc!($apc),)*
                _ => Handling::Skip,
            }
        }
    };
}
