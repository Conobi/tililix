//! Request ids and the rules on what may be outstanding.

use super::request::{Request, RequestId, RequestKind};

/// Unresolved clipboard reads allowed at once; the next read gets an already-empty slot.
pub const DEFAULT_MAX_READS: u8 = 8;

/// Suspending requests one Kitty command may chain on its single reply slot.
pub const SUSPEND_CHAIN_MAX: u8 = 3;

/// What [`RequestTable::take`] removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    /// The kind that was issued, to validate the answer against.
    pub kind: RequestKind,
    /// The id the reply queue's `Pending` slot was pushed with: the first request of the command.
    pub slot: RequestId,
    /// 1 to 3 for suspending requests, 0 for clipboard reads.
    pub link: u8,
}

/// Refusal counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TableStats {
    /// Requests issued.
    pub issued: u64,
    /// Reads refused for the cap.
    pub reads_refused: u64,
    /// Suspending requests refused while another was outstanding.
    pub suspend_refused: u64,
    /// Fourth links refused.
    pub chain_refused: u64,
}

struct Entry {
    id: RequestId,
    kind: RequestKind,
    slot: RequestId,
    link: u8,
}

#[derive(Clone, Copy)]
struct Chain {
    slot: RequestId,
    links: u8,
}

fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

/// Owns request ids (engine-issued, never reused, independent of any `Effects`) and the table of
/// unresolved requests: at most `max_reads` clipboard reads, one suspending request, and a chain
/// of at most three suspending requests per reply slot.
pub struct RequestTable {
    next: u64,
    max_reads: u8,
    entries: Vec<Entry>,
    /// Open between `take` of a suspending id and the next suspending `issue` or `settle`.
    chain: Option<Chain>,
    stats: TableStats,
}

impl RequestTable {
    /// An empty table; the first id is 1.
    pub fn new(max_reads: u8) -> RequestTable {
        RequestTable::starting_at(max_reads, 1)
    }

    pub(crate) fn starting_at(max_reads: u8, first_id: u64) -> RequestTable {
        RequestTable {
            next: first_id,
            max_reads,
            entries: Vec::new(),
            chain: None,
            stats: TableStats::default(),
        }
    }

    /// Issues an id for `r`. `None`: the read cap is reached, another suspending request is
    /// outstanding (and none is being chained), a fourth link was asked for, or ids ran out. The
    /// caller then pushes the `Pending` slot (first link and reads only) and, if that fails,
    /// calls [`revoke`](Self::revoke).
    pub fn issue(&mut self, r: &Request) -> Option<RequestId> {
        let kind = r.kind();
        let mut continues = None;
        let link = if kind.is_suspending() {
            if let Some(chain) = self.chain {
                if chain.links >= SUSPEND_CHAIN_MAX {
                    self.chain = None;
                    bump(&mut self.stats.chain_refused);
                    return None;
                }
                continues = Some(chain.slot);
                chain.links.saturating_add(1)
            } else if self.entries.iter().any(|e| e.kind.is_suspending()) {
                bump(&mut self.stats.suspend_refused);
                return None;
            } else {
                1
            }
        } else {
            let reads = self
                .entries
                .iter()
                .filter(|e| !e.kind.is_suspending())
                .count();
            if reads >= usize::from(self.max_reads) {
                bump(&mut self.stats.reads_refused);
                return None;
            }
            0
        };
        let id = RequestId(self.next);
        self.next = self.next.checked_add(1)?;
        if kind.is_suspending() {
            self.chain = None;
        }
        self.entries.push(Entry {
            id,
            kind,
            slot: continues.unwrap_or(id),
            link,
        });
        bump(&mut self.stats.issued);
        Some(id)
    }

    /// Removes `id` (answer or cancel). Taking a suspending id opens the chain window; call
    /// [`settle`](Self::settle) once the answer has been handled.
    pub fn take(&mut self, id: RequestId) -> Option<Taken> {
        let pos = self.entries.iter().position(|e| e.id == id)?;
        let e = self.entries.remove(pos);
        if e.kind.is_suspending() {
            self.chain = Some(Chain {
                slot: e.slot,
                links: e.link,
            });
        }
        Some(Taken {
            kind: e.kind,
            slot: e.slot,
            link: e.link,
        })
    }

    /// Un-issues `id` after its `Pending` slot could not be reserved; the id is burnt.
    pub fn revoke(&mut self, id: RequestId) -> bool {
        match self.entries.iter().position(|e| e.id == id) {
            Some(pos) => {
                self.entries.remove(pos);
                true
            }
            None => false,
        }
    }

    /// Closes the chain window: the answer just handled raised no further link.
    pub fn settle(&mut self) {
        self.chain = None;
    }

    /// Unresolved request ids in issue order.
    pub fn outstanding(&self) -> impl Iterator<Item = RequestId> + '_ {
        self.entries.iter().map(|e| e.id)
    }

    /// The outstanding suspending request, if any.
    pub fn suspended(&self) -> Option<RequestId> {
        self.entries
            .iter()
            .find(|e| e.kind.is_suspending())
            .map(|e| e.id)
    }

    /// The reply slot an outstanding id resolves.
    pub fn slot_of(&self, id: RequestId) -> Option<RequestId> {
        self.entries.iter().find(|e| e.id == id).map(|e| e.slot)
    }

    /// Counters.
    pub fn stats(&self) -> &TableStats {
        &self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{ClipboardLocation, Terminator};

    #[test]
    fn ids_run_out_instead_of_wrapping() {
        let mut t = RequestTable::starting_at(8, u64::MAX - 1);
        let read = Request::ClipboardRead {
            location: ClipboardLocation::Standard,
            terminator: Terminator::Bel,
        };
        assert_eq!(t.issue(&read), Some(RequestId(u64::MAX - 1)));
        assert_eq!(t.issue(&read), None);
        assert_eq!(t.issue(&read), None);
    }
}
