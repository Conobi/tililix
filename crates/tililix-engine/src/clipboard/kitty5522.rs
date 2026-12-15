//! OSC 5522 (`5522;metadata;payload`): a write transaction over several strings. The parser's
//! `Data` starts after `5522;`, so the machine sees `metadata;payload`.

use super::decode::{feed_capped, B64Sink, Fed};
use super::host::ClipboardHost;
use super::id::ClipboardId;
use super::limits::{
    ALIASES_MAX, ALIAS_PAYLOAD_MAX, METADATA_MAX, MIMES_MAX, MIME_MAX, WRITE_MAX_BYTES,
};
use super::location::ClipboardLocation;
use super::meta::{parse, IdField, MimeField, Op};
use super::policy::ClipboardPolicy;
use super::reply::{Osc5522Kind, Osc5522Reply, Status5522};
use super::streams::ClipboardCx;
use super::write::{is_text_mime, ClipboardWrite};
use crate::effects::Reply;
use crate::graphics::base64::B64Stream;
use crate::parser::{Flow, Terminator};

/// Most data regions one transaction may open (a MIME left and returned to opens another).
const REGIONS_MAX: usize = 1_024;

/// One MIME's bytes: a range of the spool.
struct Region {
    mime: String,
    start: usize,
    end: usize,
}

/// The MIME whose base64 stream is open.
struct Cur {
    mime: String,
    stream: B64Stream,
}

/// The open write transaction. Every MIME's decoded bytes sit in one spool, capped at
/// `WRITE_MAX_BYTES` for the whole transaction.
struct Tx {
    id: Option<ClipboardId>,
    loc_primary: bool,
    spool: Vec<u8>,
    regions: Vec<Region>,
    cur: Option<Cur>,
    /// `(target, new name)` pairs in arrival order.
    aliases: Vec<(String, String)>,
}

impl Tx {
    fn new(id: Option<ClipboardId>, loc_primary: bool) -> Tx {
        Tx {
            id,
            loc_primary,
            spool: Vec::new(),
            regions: Vec::new(),
            cur: None,
            aliases: Vec::new(),
        }
    }

    /// Distinct MIME names so far, `mime` counted.
    fn distinct_with(&self, mime: &str) -> usize {
        let mut names: Vec<&str> = self.regions.iter().map(|r| r.mime.as_str()).collect();
        names.push(mime);
        names.sort_unstable();
        names.dedup();
        names.len()
    }
}

/// `true` when closing `stream` now needs no more input and emits nothing.
fn closes_cleanly(stream: &B64Stream) -> bool {
    let mut scratch = Vec::new();
    stream.clone().finish(&mut scratch).is_ok() && scratch.is_empty()
}

/// The `wdata` packet in flight: it decodes straight into the spool.
struct DataLane {
    mime: String,
    stream: B64Stream,
    /// Spool length when the packet began: a cut packet truncates to it.
    rollback: usize,
    /// The MIME differs from the open region's: a new region starts at `rollback`.
    new_region: bool,
    last: u8,
    failed: Option<Status5522>,
}

impl DataLane {
    /// Decodes one slice into `spool`; a failure is remembered, the spool is taken back to
    /// the packet's start and the rest of the packet is ignored.
    fn feed(&mut self, spool: &mut Vec<u8>, bytes: &[u8]) {
        if self.failed.is_some() {
            return;
        }
        if let Some(&byte) = bytes.last() {
            self.last = byte;
        }
        let status = match feed_capped(&mut self.stream, bytes, spool, WRITE_MAX_BYTES) {
            Fed::Ok => return,
            Fed::Invalid => Status5522::Einval,
            Fed::TooBig => Status5522::Efbig,
        };
        spool.truncate(self.rollback);
        spool.shrink_to_fit();
        self.failed = Some(status);
    }
}

/// The `walias` packet in flight: a base64 list of names for one MIME.
struct AliasLane {
    target: String,
    sink: B64Sink,
    failed: Option<Status5522>,
}

impl AliasLane {
    fn feed(&mut self, bytes: &[u8]) {
        if self.failed.is_some() {
            return;
        }
        self.failed = match self.sink.feed(bytes) {
            Fed::Ok => None,
            Fed::Invalid => Some(Status5522::Einval),
            Fed::TooBig => Some(Status5522::Efbig),
        };
    }
}

/// What a packet with no payload lane does at its end.
enum Act {
    /// Answer with a status; `drop_tx` also drops the open transaction.
    Say {
        kind: Osc5522Kind,
        id: Option<ClipboardId>,
        loc_primary: bool,
        drop_tx: bool,
    },
    /// `type=write`: open a transaction, replacing any open one.
    Start {
        id: Option<ClipboardId>,
        loc_primary: bool,
    },
    /// `type=wdata` with no MIME: apply the transaction.
    Commit,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    /// Collecting metadata up to the first `;`.
    Meta(Vec<u8>),
    /// Metadata read; the payload is consumed and ignored.
    Act(Act),
    /// A `wdata` payload is decoding into the spool.
    Data(DataLane),
    /// A `walias` payload is decoding.
    Alias(AliasLane),
}

/// The OSC 5522 consumer: at most one string open at a time and at most one transaction.
///
/// Replies need the request's terminator, which only `End` carries, so a packet that is
/// answered keeps consuming its payload and replies at `End`; only a packet with no reply at
/// all is skipped with `Flow::AbortStream`.
#[derive(Default)]
pub(crate) struct Kitty5522 {
    tx: Option<Tx>,
    phase: Phase,
}

impl Kitty5522 {
    /// A string begins: start collecting metadata.
    pub(crate) fn begin(&mut self) {
        self.cancel();
        self.phase = Phase::Meta(Vec::new());
    }

    /// The open string is cut or skipped: forget it and take back what it decoded; the
    /// transaction stays.
    pub(crate) fn cancel(&mut self) {
        if let Phase::Data(lane) = std::mem::take(&mut self.phase) {
            if let Some(tx) = self.tx.as_mut() {
                tx.spool.truncate(lane.rollback);
            }
        }
    }

    /// RIS: forget the string and the transaction.
    pub(crate) fn reset(&mut self) {
        self.cancel();
        self.tx = None;
    }

    /// A transaction is open.
    pub(crate) fn has_transaction(&self) -> bool {
        self.tx.is_some()
    }

    /// Bytes the open transaction holds (the spool's capacity, not its length).
    pub(crate) fn held_bytes(&self) -> usize {
        self.tx.as_ref().map_or(0, |tx| tx.spool.capacity())
    }

    /// One slice of the string. `AbortStream` for a packet with no reply to give.
    pub(crate) fn data(&mut self, bytes: &[u8], policy: &ClipboardPolicy) -> Flow {
        let Phase::Meta(buf) = &mut self.phase else {
            return self.payload(bytes);
        };
        let split = bytes.iter().position(|&b| b == b';');
        let head = match split {
            Some(i) => bytes.get(..i).unwrap_or_default(),
            None => bytes,
        };
        if buf.len().saturating_add(head.len()) > METADATA_MAX {
            return Flow::AbortStream;
        }
        buf.extend_from_slice(head);
        let Some(i) = split else {
            return Flow::Continue;
        };
        let raw = std::mem::take(buf);
        let rest = bytes.get(i.saturating_add(1)..).unwrap_or_default();
        match self.open(&raw, policy) {
            Some(phase) => {
                self.phase = phase;
                self.payload(rest)
            }
            None => Flow::AbortStream,
        }
    }

    /// The string ended with a real terminator: answer or apply the packet.
    pub(crate) fn end(&mut self, terminator: Terminator, cx: &mut ClipboardCx<'_>) {
        let phase = std::mem::take(&mut self.phase);
        self.finish(phase, terminator, cx);
    }

    fn finish(&mut self, phase: Phase, terminator: Terminator, cx: &mut ClipboardCx<'_>) {
        match phase {
            Phase::Idle => {}
            Phase::Meta(raw) => {
                if let Some(opened) = self.open(&raw, cx.policy) {
                    self.finish(opened, terminator, cx);
                }
            }
            Phase::Data(lane) => self.finish_data(lane, terminator, cx),
            Phase::Alias(lane) => self.finish_alias(lane, terminator, cx),
            Phase::Act(Act::Say {
                kind,
                id,
                loc_primary,
                drop_tx,
            }) => {
                if drop_tx {
                    self.tx = None;
                }
                say(cx.host, kind, id, loc_primary, terminator);
            }
            Phase::Act(Act::Start { id, loc_primary }) => {
                self.tx = Some(Tx::new(id, loc_primary));
            }
            Phase::Act(Act::Commit) => self.commit(terminator, cx),
        }
    }

    fn payload(&mut self, bytes: &[u8]) -> Flow {
        match (&mut self.phase, self.tx.as_mut()) {
            (Phase::Data(lane), Some(tx)) => lane.feed(&mut tx.spool, bytes),
            (Phase::Alias(lane), Some(_)) => lane.feed(bytes),
            _ => {}
        }
        Flow::Continue
    }

    /// Reads one packet's metadata: the phase that consumes its payload, or `None` for a
    /// packet to drop without a reply.
    fn open(&self, raw: &[u8], policy: &ClipboardPolicy) -> Option<Phase> {
        let meta = parse(raw)?;
        let loc = meta.loc_primary;
        let id = match meta.id {
            // Kitty has no error status for a read: a rejected read request is ignored.
            IdField::Refused if meta.op == Op::Read => return None,
            IdField::Refused => {
                let kind = Osc5522Kind::WriteStatus(Status5522::Einval);
                return Some(act_say(kind, None, false, true));
            }
            IdField::Absent => None,
            IdField::Valid(id) => Some(id),
        };
        match meta.op {
            Op::Read => Some(act_say(Osc5522Kind::ReadEperm, id, loc, false)),
            Op::Write if !policy.write => {
                let kind = Osc5522Kind::WriteStatus(Status5522::Eperm);
                Some(act_say(kind, id, loc, true))
            }
            Op::Write => Some(Phase::Act(Act::Start {
                id,
                loc_primary: loc,
            })),
            Op::WData | Op::WAlias => {
                let tx = self.tx.as_ref()?;
                match (meta.op, meta.mime) {
                    (_, MimeField::Invalid) => tx_say(tx, Status5522::Einval),
                    (_, MimeField::TooLong) => tx_say(tx, Status5522::Efbig),
                    (Op::WData, MimeField::Absent) => Some(Phase::Act(Act::Commit)),
                    (Op::WData, MimeField::Value(mime)) => self.open_data(mime),
                    (_, MimeField::Absent) => tx_say(tx, Status5522::Einval),
                    (_, MimeField::Value(mime)) => self.open_alias(mime),
                }
            }
        }
    }

    /// A `wdata` packet naming a MIME: continue its stream or start a new region.
    fn open_data(&self, mime: String) -> Option<Phase> {
        let tx = self.tx.as_ref()?;
        let same = tx.cur.as_ref().filter(|cur| cur.mime == mime);
        let (stream, new_region) = match same {
            Some(cur) => (cur.stream.clone(), false),
            None => (B64Stream::new(), true),
        };
        Some(Phase::Data(DataLane {
            mime,
            stream,
            rollback: tx.spool.len(),
            new_region,
            last: 0,
            failed: None,
        }))
    }

    fn open_alias(&self, target: String) -> Option<Phase> {
        Some(Phase::Alias(AliasLane {
            target,
            sink: B64Sink::new(ALIAS_PAYLOAD_MAX),
            failed: None,
        }))
    }

    /// A data packet ended: check it, then close or extend its region.
    fn finish_data(&mut self, lane: DataLane, terminator: Terminator, cx: &mut ClipboardCx<'_>) {
        let Some(tx) = self.tx.as_mut() else {
            return;
        };
        let failure = lane.failed.or_else(|| {
            let open_tail =
                lane.new_region && tx.cur.as_ref().is_some_and(|c| !closes_cleanly(&c.stream));
            let too_many = lane.new_region
                && (tx.distinct_with(&lane.mime) > MIMES_MAX || tx.regions.len() >= REGIONS_MAX);
            match (open_tail, too_many) {
                (true, _) => Some(Status5522::Einval),
                (_, true) => Some(Status5522::Efbig),
                _ => None,
            }
        });
        if let Some(status) = failure {
            let (id, loc) = (tx.id.clone(), tx.loc_primary);
            self.tx = None;
            say(
                cx.host,
                Osc5522Kind::WriteStatus(status),
                id,
                loc,
                terminator,
            );
            return;
        }
        let end = tx.spool.len();
        if lane.new_region {
            tx.regions.push(Region {
                mime: lane.mime.clone(),
                start: lane.rollback,
                end,
            });
        } else if let Some(region) = tx.regions.last_mut() {
            region.end = end;
        }
        // A packet that ends in `=` finished its stream: the next one is encoded on its own.
        let stream = if lane.last == b'=' {
            B64Stream::new()
        } else {
            lane.stream
        };
        tx.cur = Some(Cur {
            mime: lane.mime,
            stream,
        });
    }

    /// An alias packet ended: add its names, or fail the transaction.
    fn finish_alias(&mut self, lane: AliasLane, terminator: Terminator, cx: &mut ClipboardCx<'_>) {
        let Some(tx) = self.tx.as_mut() else {
            return;
        };
        let AliasLane {
            target,
            sink,
            failed,
        } = lane;
        let outcome = match failed {
            Some(status) => Err(status),
            None => parse_aliases(sink, &target, tx.aliases.len()),
        };
        match outcome {
            Ok(added) => tx.aliases.extend(added),
            Err(status) => {
                let (id, loc) = (tx.id.clone(), tx.loc_primary);
                self.tx = None;
                say(
                    cx.host,
                    Osc5522Kind::WriteStatus(status),
                    id,
                    loc,
                    terminator,
                );
            }
        }
    }

    /// Applies the transaction: re-checks the policy, then writes and says DONE.
    fn commit(&mut self, terminator: Terminator, cx: &mut ClipboardCx<'_>) {
        let Some(tx) = self.tx.take() else {
            return;
        };
        let result = if cx.policy.write {
            resolve_commit(&tx)
        } else {
            Err(Status5522::Eperm)
        };
        let kind = match result {
            Ok(text) => {
                let location = if tx.loc_primary {
                    ClipboardLocation::Primary
                } else {
                    ClipboardLocation::Standard
                };
                cx.host.write(ClipboardWrite { location, text });
                Osc5522Kind::WriteDone
            }
            Err(status) => Osc5522Kind::WriteStatus(status),
        };
        say(cx.host, kind, tx.id, tx.loc_primary, terminator);
    }
}

fn act_say(kind: Osc5522Kind, id: Option<ClipboardId>, loc_primary: bool, drop_tx: bool) -> Phase {
    Phase::Act(Act::Say {
        kind,
        id,
        loc_primary,
        drop_tx,
    })
}

/// A failure of the open transaction: its id and location, and it is dropped.
fn tx_say(tx: &Tx, status: Status5522) -> Option<Phase> {
    Some(act_say(
        Osc5522Kind::WriteStatus(status),
        tx.id.clone(),
        tx.loc_primary,
        true,
    ))
}

fn say(
    host: &mut dyn ClipboardHost,
    kind: Osc5522Kind,
    id: Option<ClipboardId>,
    loc_primary: bool,
    terminator: Terminator,
) {
    host.reply(Reply::Clipboard5522(Osc5522Reply {
        kind,
        id,
        loc_primary,
        terminator,
    }));
}

/// The names of one alias packet, split on ASCII whitespace; at most 64 aliases per transaction.
fn parse_aliases(
    sink: B64Sink,
    target: &str,
    already: usize,
) -> Result<Vec<(String, String)>, Status5522> {
    let raw = sink.finish().ok_or(Status5522::Einval)?;
    let text = String::from_utf8(raw).map_err(|_| Status5522::Einval)?;
    let mut added = Vec::new();
    for name in text.split_ascii_whitespace() {
        if name.len() > MIME_MAX || already.saturating_add(added.len()) >= ALIASES_MAX {
            return Err(Status5522::Efbig);
        }
        added.push((target.to_owned(), name.to_owned()));
    }
    Ok(added)
}

/// The text a commit writes: `None` clears (no MIME at all). The winner is the first text
/// MIME in arrival order after the aliases are applied; it must be UTF-8.
fn resolve_commit(tx: &Tx) -> Result<Option<String>, Status5522> {
    if tx
        .cur
        .as_ref()
        .is_some_and(|cur| !closes_cleanly(&cur.stream))
    {
        return Err(Status5522::Einval);
    }
    if tx.regions.is_empty() {
        return Ok(None);
    }
    let names = resolved_names(tx);
    let (_, range) = names
        .iter()
        .find(|(name, _)| is_text_mime(name.as_bytes()))
        .ok_or(Status5522::Einval)?;
    let bytes = tx.spool.get(range.0..range.1).ok_or(Status5522::Einval)?;
    let text = std::str::from_utf8(bytes).map_err(|_| Status5522::Einval)?;
    Ok(Some(text.to_owned()))
}

/// MIME name to spool range, in arrival order: a later region with a known name replaces the
/// earlier one in place, then each alias, in order, names the bytes of its target if the
/// target exists by then.
fn resolved_names(tx: &Tx) -> Vec<(String, (usize, usize))> {
    let mut names: Vec<(String, (usize, usize))> = Vec::new();
    for region in &tx.regions {
        upsert(&mut names, &region.mime, (region.start, region.end));
    }
    for (target, alias) in &tx.aliases {
        let range = names
            .iter()
            .find(|(name, _)| name == target)
            .map(|(_, r)| *r);
        if let Some(range) = range {
            upsert(&mut names, alias, range);
        }
    }
    names
}

fn upsert(names: &mut Vec<(String, (usize, usize))>, name: &str, range: (usize, usize)) {
    match names.iter_mut().find(|(known, _)| known == name) {
        Some(slot) => slot.1 = range,
        None => names.push((name.to_owned(), range)),
    }
}
