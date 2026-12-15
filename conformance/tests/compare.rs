//! The stream comparison: checkpoints, classification, truncation and the printed minimal case.

use std::time::Duration;

use tililix_conformance::compare::{compare, render_case, CompareOpts, Outcome};
use tililix_conformance::divergence::DivergenceFile;
use tililix_conformance::dump::StateDump;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::scanner::scan;
use tililix_conformance::subject::{Journal, Op, Subject, SubjectNew};
use tililix_conformance::types::{AnswerPolicy, Level, NormEvent, Size, SubjectConfig};

const SIZE: Size = Size::new(4, 12);

/// An oracle that silently drops every `X` it is fed: a stand-in defect for these tests.
struct DropX {
    inner: OracleSubject,
    journal: Journal,
}

impl DropX {
    fn new() -> Self {
        Self {
            inner: OracleSubject::new(SIZE, &SubjectConfig::default()),
            journal: Journal::recording(),
        }
    }
}

impl Subject for DropX {
    fn feed(&mut self, bytes: &[u8]) {
        self.journal.record(Op::Feed(bytes.to_vec()));
        let kept: Vec<u8> = bytes.iter().copied().filter(|&b| b != b'X').collect();
        self.inner.feed(&kept);
    }
    fn resize(&mut self, size: Size) -> Result<(), ()> {
        self.journal.record(Op::Resize(size));
        self.inner.resize(size)
    }
    fn answer_reads(&mut self, policy: AnswerPolicy) {
        self.journal.record(Op::Answer(policy.clone()));
        self.inner.answer_reads(policy);
    }
    fn replies(&mut self) -> Vec<Vec<u8>> {
        self.inner.replies()
    }
    fn events(&mut self) -> Vec<NormEvent> {
        self.inner.events()
    }
    fn size(&self) -> Size {
        self.inner.size()
    }
    fn read_state(&mut self, level: Level) -> StateDump {
        self.inner.read_state(level)
    }
    fn fresh(&self) -> Self {
        Self::new()
    }
    fn journal(&self) -> &Journal {
        &self.journal
    }
}

fn oracle() -> OracleSubject {
    OracleSubject::new(SIZE, &SubjectConfig::default())
}

fn opts() -> CompareOpts {
    CompareOpts {
        minimise_budget: Duration::from_secs(20),
        ..CompareOpts::default()
    }
}

#[test]
fn equal_streams_are_equal() {
    let mut div = DivergenceFile::default();
    let out = compare(
        &mut || (oracle(), oracle()),
        b"hello\x1b[1mworld\r\nline2",
        &mut div,
        &opts(),
    );
    assert!(matches!(out, Outcome::Equal { .. }), "{out:?}");
}

#[test]
fn unexplained_mismatch_prints_a_minimised_case() {
    let mut div = DivergenceFile::default();
    let input = b"abc\x1b[31mdef\r\nghiXjkl\x1b[0m\r\nmno";
    let out = compare(&mut || (oracle(), DropX::new()), input, &mut div, &opts());
    let Outcome::Unexplained(f) = out else {
        panic!("expected a mismatch")
    };
    assert_eq!(
        f.minimised, b"X",
        "the minimal stream is the single dropped byte"
    );
    assert!(!f.timed_out);
    let text = render_case("drop-x", SIZE, &f.minimised, "found by the comparison");
    assert!(
        text.contains("[[case]]") && text.contains("input = \"X\""),
        "{text}"
    );
    let table: toml::Table = toml::from_str(&text).expect("the printed case is valid TOML");
    assert_eq!(table["case"][0]["rows"].as_integer(), Some(4));
}

#[test]
fn non_utf8_minimal_cases_are_printed_as_hex() {
    let text = render_case("bin", SIZE, b"\xff\x1b", "n");
    assert!(text.contains("input_hex = \"ff1b\""), "{text}");
}

#[test]
fn an_explaining_entry_with_stop_truncates() {
    let entry = r#"
[[divergence]]
id = "x-is-dropped"
class = "intended"
trigger = { seq = "CSI Pn b" }
fields = ["cells", "cursor"]
after = "stop"
authority = "test"
decided = "2026-12-15"
"#;
    let mut div = DivergenceFile::parse(entry).unwrap();
    let out = compare(
        &mut || (oracle(), DropX::new()),
        b"aX\x1b[3b",
        &mut div,
        &opts(),
    );
    // The stream triggers the entry only once the REP arrived; the mismatch at "aX" comes first.
    assert!(matches!(out, Outcome::Unexplained(_)), "{out:?}");
    let out = compare(
        &mut || (oracle(), DropX::new()),
        b"a\x1b[3bX",
        &mut div,
        &opts(),
    );
    assert!(
        matches!(&out, Outcome::Truncated { id, .. } if id == "x-is-dropped"),
        "{out:?}"
    );
    assert!(div.stale().is_empty());
}

#[test]
fn oracle_is_chunk_invariant_at_ground_boundaries() {
    let streams: [&[u8]; 4] = [
        b"plain text\r\nsecond line that wraps around the narrow grid\r\n",
        "colour \x1b[1;38;2;9;8;7mbold\x1b[0m \u{4e00}\u{e9}\u{1f600} done\r\n".as_bytes(),
        b"\x1b]2;title\x07\x1b]8;;http://x.test\x1b\\link\x1b]8;;\x1b\\\x1b[?1049hALT\x1b[?1049l",
        b"\x1b[3;1H\x1b[2K\x1b[1Lins\x1b[M\x1b[2S\x1b[T\x1b[6n\x1b[?7$p",
    ];
    for stream in streams {
        let boundaries = scan(stream).ground;
        let mut whole = oracle();
        whole.feed(stream);
        let want = whole.dump(Level::L1);
        for &cut in &boundaries {
            let mut split = oracle();
            split.feed(&stream[..cut]);
            split.feed(&stream[cut..]);
            assert_eq!(
                split.dump(Level::L1),
                want,
                "stream {:?} cut at {cut}",
                String::from_utf8_lossy(stream)
            );
        }
    }
}

#[test]
fn a_comparison_over_zero_checkpoints_is_not_equal() {
    let opts = CompareOpts {
        max_checkpoints: 0,
        ..CompareOpts::default()
    };
    let mut div = DivergenceFile::default();
    let out = compare(
        &mut || {
            (
                OracleSubject::new(SIZE, &SubjectConfig::default()),
                DropX::new(),
            )
        },
        b"aXb",
        &mut div,
        &opts,
    );
    assert_eq!(out, Outcome::NoCheckpoints);
}
