//! The committed terminfo entry against the engine: every output capability decodes to a
//! supported action, and the registry's capability names exist in the entry.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod terminfo_support;

use terminfo_support::expand::{expand, Val};
use terminfo_support::{is_input, string_caps};
use tililix_engine::parser::{
    DecodeStats, Decoder, Event, Flow, Parser, SeqDef, SeqKind, Sink, StreamEvent, StreamKind,
    Support, ValidatedLimits, REGISTRY,
};

fn ints(v: &[i64]) -> Vec<Val> {
    v.iter().map(|n| Val::Int(*n)).collect()
}

#[test]
fn the_expander_handles_the_operators_the_entry_uses() {
    assert_eq!(
        expand(b"\x1b[%i%p1%d;%p2%dH", &ints(&[2, 3])).unwrap(),
        b"\x1b[3;4H"
    );
    assert_eq!(
        expand(b"\x1b[%?%p1%{8}%<%t3%p1%d%e9%p1%{8}%-%d%;m", &ints(&[3])).unwrap(),
        b"\x1b[33m"
    );
    assert_eq!(
        expand(b"\x1b[%?%p1%{8}%<%t3%p1%d%e9%p1%{8}%-%d%;m", &ints(&[12])).unwrap(),
        b"\x1b[94m"
    );
    assert_eq!(
        expand(b"%p1%c\x1b[%p2%{1}%-%db", &ints(&[b'x'.into(), 5])).unwrap(),
        b"x\x1b[4b"
    );
    assert_eq!(
        expand(b"\x1b[?5h$<100/>\x1b[?5l", &[]).unwrap(),
        b"\x1b[?5h\x1b[?5l"
    );
    assert_eq!(
        expand(b"%p1%{255}%*%{1000}%/%2.2X", &ints(&[1000])).unwrap(),
        b"FF"
    );
    assert_eq!(
        expand(b"%p1%{255}%*%{1000}%/%2.2X", &ints(&[0])).unwrap(),
        b"00"
    );
    assert_eq!(
        expand(
            b"\x1b]52;%p1%s;%p2%s\x07",
            &[Val::Str("c".into()), Val::Str("aGk=".into())]
        )
        .unwrap(),
        b"\x1b]52;c;aGk=\x07"
    );
    assert_eq!(expand(b"%?%p1%p3%|%t;7%;", &ints(&[0, 0, 0])).unwrap(), b"");
    assert_eq!(
        expand(b"%?%p1%p3%|%t;7%;", &ints(&[0, 0, 1])).unwrap(),
        b";7"
    );
    assert_eq!(expand(b"100%%", &[]).unwrap(), b"100%");
}

#[test]
fn the_entry_parses_and_classifies() {
    let caps = string_caps();
    assert!(caps.len() > 100);
    assert!(is_input("kcuu1") && is_input("PS") && !is_input("smcup"));
    assert_eq!(caps["smcup"], b"\x1b[?1049h");
    assert_eq!(
        caps.get("fsl").map(Vec::as_slice),
        Some(&b"\x07"[..]),
        "fsl=^G"
    );
}

/// Output capabilities that are not a single decodable sequence, each with its reason.
const EXEMPT_OUTPUT_CAPS: &[(&str, &str)] = &[
    ("acsc", "the line-drawing map, not a sequence"),
    (
        "tsl",
        "the opening half of a title (`\\E]2;`); checked as tsl + text + fsl below",
    ),
    ("fsl", "the closing half of a title (BEL); checked with tsl"),
    (
        "rs1",
        "begins with an empty OSC that is skipped by design; its closing `ESC c` is the RIS row",
    ),
    (
        "flash",
        "padding is stripped; the two halves are checked as ordinary sequences below",
    ),
];

/// The highest `%p<n>` parameter number a capability reads.
fn arity(raw: &[u8]) -> usize {
    raw.windows(3)
        .filter(|w| w[0] == b'%' && w[1] == b'p' && w[2].is_ascii_digit())
        .map(|w| usize::from(w[2] - b'0'))
        .max()
        .unwrap_or(0)
}

/// Parameter sets to expand `name` with: every branch of a conditional, the range edges otherwise.
fn samples(name: &str, raw: &[u8]) -> Vec<Vec<Val>> {
    if name == "Ms" {
        return [("c", "aGk="), ("c", "?"), ("p", ""), ("s", "aGk=")]
            .iter()
            .map(|(a, b)| vec![Val::Str((*a).into()), Val::Str((*b).into())])
            .collect();
    }
    if name == "Ss" {
        // DECSCUSR defines the styles 0 to 6; the capability is documented for exactly those.
        return (0..=6).map(|n| vec![Val::Int(n)]).collect();
    }
    if name == "rep" {
        // `p1` is the repeated character (printable: a NUL or an invalid byte is not a sequence
        // under test) and `p2 - 1` the count (never negative).
        return [b'a', b'~']
            .iter()
            .flat_map(|c| [1i64, 2, 100, 255].map(|n| vec![Val::Int(i64::from(*c)), Val::Int(n)]))
            .collect();
    }
    let n = arity(raw);
    let conditional = raw.windows(2).any(|w| w == b"%?");
    let ints = |v: Vec<i64>| -> Vec<Val> { v.into_iter().map(Val::Int).collect() };
    let mut out: Vec<Vec<Val>> = Vec::new();
    if n == 0 {
        out.push(Vec::new());
    } else if conditional {
        // Every 0/1 combination (512 for `sgr`).
        for bits in 0..(1u32 << n) {
            out.push(ints((0..n).map(|k| i64::from(bits >> k & 1)).collect()));
        }
        if matches!(name, "setaf" | "setab") {
            for v in [0, 7, 8, 15, 16, 255] {
                out.push(ints(vec![v]));
            }
        }
    } else if n <= 3 {
        let vals = [0i64, 1, 2, 7, 100, 255];
        let mut combos: Vec<Vec<i64>> = vec![Vec::new()];
        for _ in 0..n {
            combos = combos
                .into_iter()
                .flat_map(|c| {
                    vals.iter().map(move |v| {
                        let mut c = c.clone();
                        c.push(*v);
                        c
                    })
                })
                .collect();
        }
        out.extend(combos.into_iter().map(ints));
    } else {
        for base in [0i64, 1, 255] {
            out.push(ints(vec![base; n]));
        }
    }
    out
}

/// Where an event sits in the registry.
struct Key {
    kind: SeqKind,
    leader: Option<u8>,
    intermediates: Vec<u8>,
    value: u16,
}

fn row_of(key: &Key) -> Option<&'static SeqDef> {
    REGISTRY.iter().find(|r| {
        r.kind == key.kind
            && r.leader == key.leader
            && r.intermediates == key.intermediates.as_slice()
            && r.final_or_number == key.value
    })
}

/// Records each event's registry row and the first decode failure.
#[derive(Default)]
struct Rows {
    decoder: Decoder,
    rows: Vec<&'static SeqDef>,
    error: Option<String>,
}

fn key(kind: SeqKind, leader: Option<u8>, intermediates: &[u8], value: u16) -> Key {
    Key {
        kind,
        leader,
        intermediates: intermediates.to_vec(),
        value,
    }
}

impl Sink for Rows {
    fn event(&mut self, event: Event<'_>) -> Flow {
        let k = match &event {
            Event::Text(_) => None,
            Event::Control(b) => Some(key(SeqKind::C0, None, &[], u16::from(*b))),
            Event::Esc(e) => Some(key(
                SeqKind::Esc,
                None,
                e.intermediates,
                u16::from(e.final_byte),
            )),
            Event::Csi(c) => Some(key(
                SeqKind::Csi,
                c.leader.map(|l| l.byte()),
                c.intermediates,
                u16::from(c.final_byte),
            )),
            Event::Osc(o) => Some(key(SeqKind::Osc, None, &[], o.number)),
            Event::Dcs(d) => Some(key(
                SeqKind::Dcs,
                None,
                d.intermediates,
                u16::from(d.final_byte),
            )),
            // A stream's row is keyed by its kind, once, at `Begin`.
            Event::Stream(StreamEvent::Begin(kind)) => Some(match kind {
                StreamKind::Osc52 => key(SeqKind::Osc, None, &[], 52),
                StreamKind::Osc5522 => key(SeqKind::Osc, None, &[], 5522),
                StreamKind::Osc1337 => key(SeqKind::Osc, None, &[], 1337),
                StreamKind::ApcKitty => key(SeqKind::Apc, None, &[], u16::from(b'G')),
            }),
            Event::Stream(_) => None,
        };
        if let Some(k) = k {
            match row_of(&k) {
                Some(row) => self.rows.push(row),
                None => {
                    self.error
                        .get_or_insert_with(|| "an event with no registry row".to_owned());
                }
            }
        }
        if let Err(e) = self.decoder.decode_result(event) {
            self.error
                .get_or_insert_with(|| format!("decode failed: {e:?}"));
        }
        Flow::Continue
    }
}

/// The registry rows of every sequence in `bytes`, or why the expansion is not clean: a decode
/// failure, a decoder counter that moved, or a parser refusal.
fn decode_all(bytes: &[u8]) -> Result<Vec<&'static SeqDef>, String> {
    let mut parser = Parser::new();
    let mut rows = Rows::default();
    parser.feed(bytes, &ValidatedLimits::DEFAULT, &mut rows);
    if let Some(e) = rows.error {
        return Err(e);
    }
    if *rows.decoder.stats() != DecodeStats::default() {
        return Err(format!(
            "decoder counters moved: {:?}",
            rows.decoder.stats()
        ));
    }
    if parser.stats().chunk_invariant() != Default::default() {
        return Err(format!(
            "parser counters moved: {:?}",
            parser.stats().chunk_invariant()
        ));
    }
    Ok(rows.rows)
}

#[test]
fn every_output_capability_decodes_to_a_supported_action() {
    let caps = string_caps();
    let mut checked = 0;
    let mut covered = std::collections::BTreeSet::new();
    let mut failures: Vec<String> = Vec::new();
    for (name, raw) in &caps {
        if is_input(name) || EXEMPT_OUTPUT_CAPS.iter().any(|(n, _)| n == name) {
            continue;
        }
        for params in samples(name, raw) {
            let bytes = expand(raw, &params).unwrap_or_else(|e| panic!("{name}: {e}"));
            let rows = match decode_all(&bytes) {
                Ok(rows) if !rows.is_empty() => rows,
                Ok(_) => {
                    failures.push(format!("{name} {params:?} produced no sequence"));
                    continue;
                }
                Err(e) => {
                    failures.push(format!("{name} {params:?} -> {bytes:?}: {e}"));
                    continue;
                }
            };
            for row in rows {
                if row.support != Support::Supported {
                    failures.push(format!("{name}: {} is not supported", row.id));
                }
                if !row.caps.contains(&name.as_str()) {
                    failures.push(format!(
                        "{name}: row {} does not list the capability (lists {:?})",
                        row.id, row.caps
                    ));
                }
            }
            covered.insert(name.as_str());
            checked += 1;
        }
    }
    failures.sort();
    failures.dedup();
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(checked > 80, "only {checked} expansions");
    for name in [
        "smcup", "Sync", "Ss", "Se", "Ms", "Setulc", "Smulx", "XR", "RV", "BE", "BD", "fe", "fd",
        "E3", "rep", "setrgbf", "setrgbb",
    ] {
        assert!(covered.contains(name), "{name} was not checked");
    }
}

#[test]
fn title_and_flash_capabilities_decode() {
    let caps = string_caps();
    let mut title = expand(&caps["tsl"], &[]).unwrap();
    title.extend_from_slice(b"title");
    title.extend(expand(&caps["fsl"], &[]).unwrap());
    let rows = decode_all(&title).unwrap();
    assert_eq!(rows.len(), 1);
    // `fsl` is the BEL that ends the string: it is covered by the title being one decoded row.
    assert!(rows[0].caps.contains(&"tsl"), "{:?}", rows[0].caps);
    let rows = decode_all(&expand(&caps["flash"], &[]).unwrap()).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.caps.contains(&"flash")));
}

#[test]
fn every_registry_capability_exists_in_the_entry() {
    let caps = string_caps();
    for row in REGISTRY.iter() {
        for cap in row.caps {
            assert!(
                caps.contains_key(*cap),
                "row {} lists {cap}, which the entry does not define",
                row.id
            );
        }
    }
}

#[test]
fn no_output_capability_is_unaccounted_for() {
    let caps = string_caps();
    let listed: std::collections::BTreeSet<&str> = REGISTRY
        .iter()
        .flat_map(|r| r.caps.iter().copied())
        .collect();
    for name in caps.keys() {
        let known = is_input(name)
            || listed.contains(name.as_str())
            || EXEMPT_OUTPUT_CAPS.iter().any(|(n, _)| n == name);
        assert!(
            known,
            "capability {name} is new: list it in a registry row's caps or in EXEMPT_OUTPUT_CAPS with a reason"
        );
    }
}

#[test]
#[ignore = "needs tic and tput: cross-checks the expander against ncurses"]
fn the_expander_agrees_with_tput() {
    use std::process::Command;
    // A private compiled copy of the entry, in a fresh directory under the target dir.
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("terminfo-cross-check");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the terminfo directory");
    let tic = Command::new("tic")
        .args(["-x", "-o"])
        .arg(&dir)
        .arg(terminfo_support::ENTRY)
        .status()
        .expect("tic is installed");
    assert!(tic.success(), "tic rejected the entry");
    let caps = string_caps();
    let cases: &[(&str, &[i64])] = &[
        ("smcup", &[]),
        ("rmcup", &[]),
        ("cup", &[2, 3]),
        ("cup", &[0, 0]),
        ("setaf", &[1]),
        ("setaf", &[12]),
        ("setaf", &[200]),
        ("setab", &[9]),
        ("sgr", &[0, 1, 0, 0, 0, 1, 0, 0, 0]),
        ("sgr", &[0; 9]),
        ("csr", &[1, 24]),
        ("hpa", &[40]),
    ];
    for (name, params) in cases {
        let mut cmd = Command::new("tput");
        cmd.env("TERMINFO", &dir)
            .args(["-T", "xterm-tililix-256color", name]);
        cmd.args(params.iter().map(i64::to_string));
        let out = cmd.output().expect("tput is installed");
        assert!(
            out.status.success(),
            "tput {name} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mine = expand(
            &caps[*name],
            &params.iter().copied().map(Val::Int).collect::<Vec<_>>(),
        )
        .expect("expands");
        assert_eq!(mine, out.stdout, "{name} {params:?}");
    }
}
