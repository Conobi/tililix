//! The abstraction both the oracle and the engine implement, and the journal that lets L2 probes
//! run on a replayed disposable instance.

use crate::dump::StateDump;
use crate::types::{normalise_events, AnswerPolicy, Level, NormEvent, Size, SubjectConfig};

/// One thing a subject was told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Feed(Vec<u8>),
    Resize(Size),
    Answer(AnswerPolicy),
}

/// Everything fed to a subject since it was built, capped so a runaway stream fails loudly.
#[derive(Clone, Debug)]
pub struct Journal {
    ops: Vec<Op>,
    bytes: usize,
    cap: Option<usize>,
}

impl Journal {
    /// Default cap: 256 MiB of fed bytes.
    pub const DEFAULT_CAP: usize = 256 * 1024 * 1024;

    /// A journal with the default cap.
    pub fn recording() -> Self {
        Self::with_cap(Self::DEFAULT_CAP)
    }

    /// A journal that panics once more than `cap` bytes were fed.
    pub fn with_cap(cap: usize) -> Self {
        Self {
            ops: Vec::new(),
            bytes: 0,
            cap: Some(cap),
        }
    }

    /// A journal that records nothing (esctest runs: no L2 dump is ever taken there).
    pub fn off() -> Self {
        Self {
            ops: Vec::new(),
            bytes: 0,
            cap: None,
        }
    }

    /// Whether `record` keeps anything.
    pub fn is_recording(&self) -> bool {
        self.cap.is_some()
    }

    /// Appends `op`; consecutive feeds are merged.
    ///
    /// # Panics
    ///
    /// When the fed bytes exceed the cap.
    pub fn record(&mut self, op: Op) {
        let Some(cap) = self.cap else { return };
        if let Op::Feed(new) = &op {
            self.bytes += new.len();
            assert!(self.bytes <= cap, "journal over its {cap}-byte cap");
            if let Some(Op::Feed(last)) = self.ops.last_mut() {
                last.extend_from_slice(new);
                return;
            }
        }
        self.ops.push(op);
    }

    /// The recorded operations.
    pub fn ops(&self) -> &[Op] {
        &self.ops
    }

    /// Bytes fed so far.
    pub fn fed_bytes(&self) -> usize {
        self.bytes
    }

    /// Tells `subject` everything in order, then discards the replies and effects that produced.
    pub fn replay<S: Subject>(&self, subject: &mut S) {
        for op in &self.ops {
            match op {
                Op::Feed(bytes) => subject.feed(bytes),
                Op::Resize(size) => {
                    let _ = subject.resize(*size);
                }
                Op::Answer(policy) => subject.answer_reads(policy.clone()),
            }
        }
        let _ = subject.replies();
        let _ = subject.events();
    }
}

/// A terminal under comparison.
pub trait Subject {
    /// Feeds PTY bytes.
    fn feed(&mut self, bytes: &[u8]);
    /// Resizes the grid; `Err` leaves it unchanged.
    fn resize(&mut self, size: Size) -> Result<(), ()>;
    /// Sets how clipboard reads are answered from now on.
    fn answer_reads(&mut self, policy: AnswerPolicy);
    /// Reply byte strings produced since the last call, boundaries kept.
    fn replies(&mut self) -> Vec<Vec<u8>>;
    /// Host-visible effects since the last call, in arrival order (not yet normalised).
    fn events(&mut self) -> Vec<NormEvent>;
    /// The current grid size.
    fn size(&self) -> Size;
    /// The size a program asked the host for (`CSI 8 t`) since the last call, if the subject reports
    /// one. Only a pty-driven run acts on it; the stream comparisons never do.
    fn take_resize_request(&mut self) -> Option<Size> {
        None
    }
    /// L0 and L1 state; the replies, events and probes are filled by [`Subject::dump`].
    fn read_state(&mut self, level: Level) -> StateDump;
    /// A new instance with the same configuration and mutation, the initial size and nothing fed.
    fn fresh(&self) -> Self
    where
        Self: Sized;
    /// Everything this subject was told.
    fn journal(&self) -> &Journal;
    /// The full dump: state, probes at L2, then the replies and normalised events since the last dump.
    fn dump(&mut self, level: Level) -> StateDump
    where
        Self: Sized,
    {
        default_dump(self, level)
    }
}

/// A subject that can be built from a size and the shared configuration.
pub trait SubjectNew: Subject + Sized {
    fn new(size: Size, cfg: &SubjectConfig) -> Self;
}

/// The provided [`Subject::dump`]; wrappers call it to reuse the composition.
///
/// # Panics
///
/// At L2, when the subject's journal is off.
pub fn default_dump<S: Subject>(subject: &mut S, level: Level) -> StateDump {
    let mut dump = subject.read_state(level);
    if level == Level::L2 {
        assert!(
            subject.journal().is_recording(),
            "an L2 dump needs a recording journal"
        );
        let mut probe = subject.fresh();
        subject.journal().replay(&mut probe);
        dump.probes = Some(crate::probe::run(&mut probe));
    }
    dump.replies = subject.replies();
    dump.events = normalise_events(subject.events());
    dump
}
