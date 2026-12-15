//! The journal replays exactly what a subject was told, and refuses to grow without bound.

use tililix_conformance::dump::StateDump;
use tililix_conformance::subject::{Journal, Op, Subject};
use tililix_conformance::types::{AnswerPolicy, Level, NormEvent, Size};

/// A subject that only records what it is told.
struct Recorder {
    log: Vec<String>,
    journal: Journal,
    size: Size,
}

impl Recorder {
    fn new() -> Self {
        Self {
            log: Vec::new(),
            journal: Journal::recording(),
            size: Size::new(2, 3),
        }
    }
}

impl Subject for Recorder {
    fn feed(&mut self, bytes: &[u8]) {
        self.journal.record(Op::Feed(bytes.to_vec()));
        self.log
            .push(format!("feed {}", String::from_utf8_lossy(bytes)));
    }
    fn resize(&mut self, size: Size) -> Result<(), ()> {
        self.journal.record(Op::Resize(size));
        self.size = size;
        self.log.push(format!("resize {}x{}", size.rows, size.cols));
        Ok(())
    }
    fn answer_reads(&mut self, policy: AnswerPolicy) {
        self.journal.record(Op::Answer(policy.clone()));
        self.log.push(format!("answer {policy:?}"));
    }
    fn replies(&mut self) -> Vec<Vec<u8>> {
        Vec::new()
    }
    fn events(&mut self) -> Vec<NormEvent> {
        Vec::new()
    }
    fn size(&self) -> Size {
        self.size
    }
    fn read_state(&mut self, _level: Level) -> StateDump {
        StateDump::default()
    }
    fn fresh(&self) -> Self {
        Self::new()
    }
    fn journal(&self) -> &Journal {
        &self.journal
    }
}

#[test]
fn replay_repeats_feeds_resizes_and_policies_in_order() {
    let mut a = Recorder::new();
    a.feed(b"x");
    a.answer_reads(AnswerPolicy::CancelAll);
    a.resize(Size::new(5, 6)).unwrap();
    a.feed(b"y");
    let mut b = a.fresh();
    a.journal().replay(&mut b);
    assert_eq!(a.log, b.log);
}

#[test]
fn consecutive_feeds_are_merged_in_the_journal() {
    let mut j = Journal::recording();
    j.record(Op::Feed(b"ab".to_vec()));
    j.record(Op::Feed(b"cd".to_vec()));
    assert_eq!(j.ops().len(), 1);
    assert_eq!(j.fed_bytes(), 4);
}

#[test]
#[should_panic(expected = "journal over its 8-byte cap")]
fn a_journal_over_its_cap_panics_instead_of_losing_history() {
    let mut j = Journal::with_cap(8);
    j.record(Op::Feed(vec![0; 9]));
}

#[test]
fn an_off_journal_records_nothing_and_says_so() {
    let mut j = Journal::off();
    j.record(Op::Feed(b"x".to_vec()));
    assert!(!j.is_recording());
    assert!(j.ops().is_empty());
}
