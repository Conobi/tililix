//! The ordered reply queue: bounded, sticky-dropping, with placeholders that hold later replies
//! behind a read the user has not answered yet.

use std::collections::VecDeque;

use super::account::{account, drain_reset};
use super::reply::Reply;
use super::request::{EmptyAnswer, RequestId, Resolution, READ_MAX_BYTES};
use super::writer::write_reply;

/// Cap on queued reply bytes, slot overhead included (clipboard bodies are exempt).
pub const REPLY_QUEUE_CAP: usize = 262_144;

/// Bytes charged per slot on top of its payload.
pub const SLOT_OVERHEAD: usize = 32;

/// The reply or placeholder did not fit, or the queue is dropping. Nothing was queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dropped;

/// Counters the host may log as deltas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplyStats {
    /// Replies refused for the cap or the dropping state.
    pub replies_dropped: u64,
    /// `Pending` slots refused (no request may be issued).
    pub pendings_refused: u64,
    /// Clipboard bodies replaced by the empty answer (over the limit or the unflushed total).
    pub bodies_refused: u64,
    /// `push_reply` calls given a clipboard body.
    pub bodies_rejected: u64,
    /// Resolutions of the wrong kind for their slot.
    pub resolution_mismatches: u64,
    /// Resolutions larger than their reservation, replaced by no bytes.
    pub oversized_resolutions: u64,
    /// `consume` calls larger than the readable prefix.
    pub over_consumed: u64,
}

enum State {
    /// Resolved, charged to the cap.
    Bytes(Vec<u8>),
    /// Resolved clipboard answer, exempt from the cap; `raw` counts against the unflushed total.
    Body { bytes: Vec<u8>, raw: usize },
    /// Waiting for the host; `reserved` bytes are charged.
    Pending {
        id: RequestId,
        empty: EmptyAnswer,
        reserved: usize,
    },
}

struct Slot {
    state: State,
    /// Bytes of the resolved payload the host already took.
    head: usize,
}

/// The slot's own empty answer, charged as its bytes.
fn own_empty(empty: EmptyAnswer) -> (State, usize, usize) {
    let bytes = empty.bytes();
    let len = bytes.len();
    (State::Bytes(bytes), len, 0)
}

fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

/// Ordered slots of resolved bytes and placeholders; the host writes [`readable`](Self::readable)
/// to the pty and calls [`consume`](Self::consume), and never drops.
pub struct ReplyQueue {
    slots: VecDeque<Slot>,
    cap: usize,
    bytes: usize,
    body_bytes: usize,
    dropping: bool,
    stats: ReplyStats,
}

impl ReplyQueue {
    /// An empty queue holding at most `cap` accounted bytes.
    pub fn new(cap: usize) -> ReplyQueue {
        ReplyQueue {
            slots: VecDeque::new(),
            cap,
            bytes: 0,
            body_bytes: 0,
            dropping: false,
            stats: ReplyStats::default(),
        }
    }

    fn admit(&mut self, cost: usize) -> Result<(), Dropped> {
        let a = account(self.bytes, self.cap, cost, self.dropping);
        self.bytes = a.bytes;
        self.dropping = a.dropping;
        if a.accepted {
            Ok(())
        } else {
            Err(Dropped)
        }
    }

    fn push_bytes(&mut self, buf: Vec<u8>) -> Result<(), Dropped> {
        let cost = buf.len().saturating_add(SLOT_OVERHEAD);
        if let Err(dropped) = self.admit(cost) {
            bump(&mut self.stats.replies_dropped);
            return Err(dropped);
        }
        self.slots.push_back(Slot {
            state: State::Bytes(buf),
            head: 0,
        });
        Ok(())
    }

    /// Queues a typed reply; typed values only, never bytes. A reply with no bytes takes no slot.
    /// `Reply::ClipboardContents` is refused: bodies enter through [`resolve`](Self::resolve).
    pub fn push_reply(&mut self, reply: Reply<'_>) -> Result<(), Dropped> {
        if matches!(reply, Reply::ClipboardContents { .. }) {
            bump(&mut self.stats.bodies_rejected);
            return Err(Dropped);
        }
        let mut buf = Vec::new();
        write_reply(&reply, &mut buf);
        if buf.is_empty() {
            return Ok(());
        }
        self.push_bytes(buf)
    }

    /// Reserves `empty`'s bytes and the overhead for the answer to request `id`. `Err` means no
    /// request may be issued.
    pub fn push_pending(&mut self, id: RequestId, empty: EmptyAnswer) -> Result<(), Dropped> {
        let reserved = empty.reserved_len();
        if let Err(dropped) = self.admit(reserved.saturating_add(SLOT_OVERHEAD)) {
            bump(&mut self.stats.pendings_refused);
            return Err(dropped);
        }
        self.slots.push_back(Slot {
            state: State::Pending {
                id,
                empty,
                reserved,
            },
            head: 0,
        });
        Ok(())
    }

    /// A slot that is already resolved with `empty` (the ninth read, or a denied one), in its
    /// place in the order.
    pub fn push_resolved_empty(&mut self, empty: EmptyAnswer) -> Result<(), Dropped> {
        let buf = empty.bytes();
        if buf.is_empty() {
            return Ok(());
        }
        self.push_bytes(buf)
    }

    /// Resolves the pending slot of `id`; `false` when there is none. Never fails for a pending id,
    /// whatever the queue holds: the reservation always covers the result, and a body is exempt.
    pub fn resolve(&mut self, id: RequestId, body: Resolution) -> bool {
        let found = self
            .slots
            .iter()
            .enumerate()
            .find_map(|(i, s)| match &s.state {
                State::Pending {
                    id: p,
                    empty,
                    reserved,
                } if *p == id => Some((i, *empty, *reserved)),
                _ => None,
            });
        let Some((index, empty, reserved)) = found else {
            return false;
        };
        let (state, accounted, raw) = self.resolved_state(empty, reserved, body);
        self.bytes = self
            .bytes
            .saturating_sub(reserved)
            .saturating_add(accounted);
        self.body_bytes = self.body_bytes.saturating_add(raw);
        if let Some(slot) = self.slots.get_mut(index) {
            slot.state = state;
        }
        self.compact_front();
        true
    }

    /// The state a pending slot takes, the bytes it now charges and the body bytes it holds.
    fn resolved_state(
        &mut self,
        empty: EmptyAnswer,
        reserved: usize,
        body: Resolution,
    ) -> (State, usize, usize) {
        match (empty, body) {
            (
                EmptyAnswer::ClipboardRead {
                    location,
                    terminator,
                },
                Resolution::Clipboard(Some(c)),
            ) => {
                let raw = c.len();
                if raw > READ_MAX_BYTES || self.body_bytes.saturating_add(raw) > READ_MAX_BYTES {
                    bump(&mut self.stats.bodies_refused);
                    return own_empty(empty);
                }
                let mut out = Vec::new();
                write_reply(
                    &Reply::ClipboardContents {
                        location,
                        terminator,
                        bytes: c.as_bytes(),
                    },
                    &mut out,
                );
                (State::Body { bytes: out, raw }, 0, raw)
            }
            (
                EmptyAnswer::ClipboardRead { .. },
                Resolution::Clipboard(None) | Resolution::Empty,
            ) => own_empty(empty),
            (EmptyAnswer::ClipboardRead { .. }, Resolution::Kitty(_)) => {
                bump(&mut self.stats.resolution_mismatches);
                own_empty(empty)
            }
            (EmptyAnswer::KittyPending, Resolution::Kitty(response)) => {
                let mut out = Vec::new();
                if let Some(r) = response {
                    write_reply(&Reply::KittyGraphics(r), &mut out);
                }
                if out.len() > reserved {
                    bump(&mut self.stats.oversized_resolutions);
                    out.clear();
                }
                let len = out.len();
                (State::Bytes(out), len, 0)
            }
            (EmptyAnswer::KittyPending, Resolution::Empty) => (State::Bytes(Vec::new()), 0, 0),
            (EmptyAnswer::KittyPending, Resolution::Clipboard(_)) => {
                bump(&mut self.stats.resolution_mismatches);
                (State::Bytes(Vec::new()), 0, 0)
            }
        }
    }

    fn pop_front(&mut self) {
        if let Some(slot) = self.slots.pop_front() {
            self.bytes = self.bytes.saturating_sub(SLOT_OVERHEAD);
            if let State::Body { raw, .. } = slot.state {
                self.body_bytes = self.body_bytes.saturating_sub(raw);
            }
        }
    }

    /// Drops fully consumed (or empty) resolved slots at the front, then lets the dropping state end.
    fn compact_front(&mut self) {
        loop {
            let done = match self.slots.front() {
                Some(Slot {
                    state: State::Bytes(b),
                    head,
                }) => *head >= b.len(),
                Some(Slot {
                    state: State::Body { bytes, .. },
                    head,
                }) => *head >= bytes.len(),
                _ => false,
            };
            if !done {
                break;
            }
            self.pop_front();
        }
        self.dropping = drain_reset(self.bytes, self.slots.len(), self.dropping);
    }

    /// The resolved prefix as slices to write to the pty, stopping at the first pending slot.
    pub fn readable(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.slots
            .iter()
            .map_while(|s| match &s.state {
                State::Bytes(b) | State::Body { bytes: b, .. } => b.get(s.head..),
                State::Pending { .. } => None,
            })
            .filter(|s| !s.is_empty())
    }

    /// The host took `n` bytes of the readable prefix; the dropping state ends once the queue is empty.
    pub fn consume(&mut self, n: usize) {
        let mut left = n;
        while left > 0 {
            let Some(slot) = self.slots.front_mut() else {
                break;
            };
            let (len, is_body) = match &slot.state {
                State::Bytes(b) => (b.len(), false),
                State::Body { bytes, .. } => (bytes.len(), true),
                State::Pending { .. } => break,
            };
            let take = len.saturating_sub(slot.head).min(left);
            slot.head = slot.head.saturating_add(take);
            left = left.saturating_sub(take);
            if !is_body {
                self.bytes = self.bytes.saturating_sub(take);
            }
            if slot.head < len {
                break;
            }
            self.pop_front();
        }
        if left > 0 {
            bump(&mut self.stats.over_consumed);
        }
        self.compact_front();
    }

    /// Whether replies are being dropped until the queue has fully drained.
    pub fn is_dropping(&self) -> bool {
        self.dropping
    }

    /// Bytes charged to the cap (payloads, reservations and slot overhead).
    pub fn queued_bytes(&self) -> usize {
        self.bytes
    }

    /// Raw clipboard bytes held in unflushed bodies.
    pub fn body_bytes(&self) -> usize {
        self.body_bytes
    }

    /// Slots, resolved or pending.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether no slot is queued.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Counters.
    pub fn stats(&self) -> &ReplyStats {
        &self.stats
    }
}
