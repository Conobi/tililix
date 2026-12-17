//! Which registry rows a stream exercises, read with the harness's own scanner.

use std::collections::BTreeSet;

use tililix_engine::parser::{SeqDef, SeqKind, Support, REGISTRY};

use crate::scanner::{scan, Kind, Seq};

/// The ids of every `Supported` row.
pub fn supported_ids() -> Vec<&'static str> {
    REGISTRY
        .iter()
        .filter(|d| d.support == Support::Supported)
        .map(|d| d.id)
        .collect()
}

fn lead_number(payload: &[u8]) -> Option<u16> {
    let digits: Vec<u8> = payload
        .iter()
        .copied()
        .take_while(u8::is_ascii_digit)
        .collect();
    std::str::from_utf8(&digits).ok()?.parse().ok()
}

/// The DCS header's intermediates and final: after the parameters, up to the final byte.
fn dcs_key(payload: &[u8]) -> (Vec<u8>, u8) {
    let rest: Vec<u8> = payload
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_digit() || *b == b';' || *b == b':')
        .collect();
    let mut inter = Vec::new();
    for b in rest {
        if (0x20..=0x2f).contains(&b) {
            inter.push(b);
        } else {
            return (inter, b);
        }
    }
    (inter, 0)
}

fn row_matches(def: &SeqDef, s: &Seq) -> bool {
    match (def.kind, s.kind) {
        (SeqKind::C0, Kind::C0) => u16::from(s.final_byte) == def.final_or_number,
        (SeqKind::Esc, Kind::Esc) => {
            def.intermediates == s.inter.as_slice()
                && u16::from(s.final_byte) == def.final_or_number
        }
        (SeqKind::Csi, Kind::Csi) => {
            def.leader.unwrap_or(0) == s.intro
                && def.intermediates == s.inter.as_slice()
                && u16::from(s.final_byte) == def.final_or_number
        }
        (SeqKind::Osc, Kind::Osc) => lead_number(&s.payload) == Some(def.final_or_number),
        (SeqKind::Dcs, Kind::Dcs) => {
            let (inter, fin) = dcs_key(&s.payload);
            def.intermediates == inter.as_slice() && u16::from(fin) == def.final_or_number
        }
        (SeqKind::Apc, Kind::Apc) => {
            s.payload.first().map(|b| u16::from(*b)) == Some(def.final_or_number)
        }
        _ => false,
    }
}

/// Ids of the registry rows the sequences in `bytes` hit.
pub fn rows_of(bytes: &[u8]) -> BTreeSet<&'static str> {
    let seqs = scan(bytes).seqs;
    REGISTRY
        .iter()
        .filter(|d| seqs.iter().any(|s| row_matches(d, s)))
        .map(|d| d.id)
        .collect()
}

/// The `Supported` rows no stream of `cases` exercises and no `covers` tag names.
pub fn uncovered(cases: &[(Vec<u8>, Vec<String>)]) -> Vec<&'static str> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut tagged: BTreeSet<&str> = BTreeSet::new();
    for (bytes, covers) in cases {
        seen.extend(rows_of(bytes));
        tagged.extend(covers.iter().map(String::as_str));
    }
    supported_ids()
        .into_iter()
        .filter(|id| !seen.contains(id) && !tagged.contains(id))
        .collect()
}
