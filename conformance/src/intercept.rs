//! Answers DECRQCRA for subjects that ignore it, between two bytes of the stream.

use crate::scanner::{Kind, Scanner};
use crate::subject::Subject;

/// The rectangle as written in DECRQCRA: 1-based, 0 for an omitted parameter. Turning it into a
/// real rectangle (defaults, clamping, origin mode) is the source's business.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawRect {
    pub top: u16,
    pub left: u16,
    pub bottom: u16,
    pub right: u16,
}

/// Computes a rectangle checksum from the subject's own state (for the engine, its
/// `rect_checksum`); `flags` are the XTCHECKSUM bits in force.
pub trait ChecksumSource<S: Subject> {
    fn checksum(&mut self, subject: &mut S, rect: RawRect, flags: u8) -> u16;
}

/// A stream filter: forwards bytes to the subject, consumes checksum requests and replies to them.
///
/// Bytes of an unfinished sequence are held back until it completes (then forwarded unchanged,
/// or consumed when it is a checksum request), so the subject sees the original stream minus the
/// requests. A C0 control inside a consumed request is consumed with it.
pub struct Interceptor {
    scanner: Scanner,
    default_flags: u8,
    flags: u8,
    held: Vec<u8>,
    base: usize,
}

fn u16_of(v: u32) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
}

impl Interceptor {
    /// `default_flags` are the XTCHECKSUM bits at start and after RIS or DECSTR.
    pub fn new(default_flags: u8) -> Self {
        Self {
            scanner: Scanner::new(),
            default_flags,
            flags: default_flags,
            held: Vec::new(),
            base: 0,
        }
    }

    /// Feeds `bytes`; returns every reply in order: the subject's own and the checksum answers.
    pub fn process<S: Subject, C: ChecksumSource<S>>(
        &mut self,
        subject: &mut S,
        bytes: &[u8],
        src: &mut C,
    ) -> Vec<Vec<u8>> {
        let mut replies = Vec::new();
        for &b in bytes {
            self.held.push(b);
            let done = self.scanner.feed(b);
            match done {
                Some(seq) if seq.kind != Kind::C0 => {
                    let split = seq.start.saturating_sub(self.base).min(self.held.len());
                    let head: Vec<u8> = self.held.drain(..split).collect();
                    if !head.is_empty() {
                        subject.feed(&head);
                    }
                    let own = std::mem::take(&mut self.held);
                    self.base = self.scanner.pos();
                    if seq.is_decrqcra() {
                        replies.extend(subject.replies());
                        let rect = RawRect {
                            top: u16_of(seq.raw(2)),
                            left: u16_of(seq.raw(3)),
                            bottom: u16_of(seq.raw(4)),
                            right: u16_of(seq.raw(5)),
                        };
                        let sum = src.checksum(subject, rect, self.flags);
                        replies.push(format!("\x1bP{}!~{sum:04X}\x1b\\", seq.raw(0)).into_bytes());
                    } else if seq.is_xtchecksum() {
                        self.flags = u8::try_from(seq.raw(0))
                            .unwrap_or(self.default_flags)
                            .min(31);
                    } else {
                        if seq.is_ris() || seq.is_decstr() {
                            self.flags = self.default_flags;
                        }
                        subject.feed(&own);
                    }
                }
                _ if self.scanner.is_ground() => {
                    let all = std::mem::take(&mut self.held);
                    self.base = self.scanner.pos();
                    subject.feed(&all);
                }
                _ => {}
            }
        }
        replies.extend(subject.replies());
        replies
    }

    /// Forwards what is still held (an unfinished sequence at the end of the stream).
    pub fn finish<S: Subject>(&mut self, subject: &mut S) -> Vec<Vec<u8>> {
        let rest = std::mem::take(&mut self.held);
        if !rest.is_empty() {
            subject.feed(&rest);
        }
        subject.replies()
    }
}

/// A source for runs that never meet DECRQCRA (the oracle answers it itself): every sum is 0.
pub struct NoChecksum;

impl<S: Subject> ChecksumSource<S> for NoChecksum {
    fn checksum(&mut self, _: &mut S, _: RawRect, _: u8) -> u16 {
        0
    }
}
