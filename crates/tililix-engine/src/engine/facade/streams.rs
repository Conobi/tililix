//! Streams: the request sink over the engine's queue and table, and the host of an APC command over the
//! active screen.

use std::cell::RefCell;

use super::graphics::Graphics;
use super::port::TermPort;
use crate::effects::{Effects, Reply, ReplyQueue, Request, RequestTable};
use crate::engine::state::Term;
use crate::graphics::budget::Evictor;
use crate::graphics::request::{Issued, RequestSink};
use crate::graphics::response::KittyResponse;
use crate::graphics::store::{ScreenHost, StateEvictor};
use crate::graphics::streams::KittyStreams;
use crate::storage::{Region, Screen, ScreenKey, Tables};

/// [`RequestSink`] over the engine's own effects list, reply queue and request table.
///
/// The queue sits in a `RefCell` because the reply callback of the same APC event pushes to it too; the two
/// are never called at once.
pub(crate) struct QueueSink<'a> {
    pub(crate) effects: &'a mut Effects,
    pub(crate) queue: &'a RefCell<&'a mut ReplyQueue>,
    pub(crate) table: &'a mut RequestTable,
}

impl RequestSink for QueueSink<'_> {
    fn issue(&mut self, r: Request) -> Issued {
        let Some(id) = self.table.issue(&r) else {
            return Issued::Refused;
        };
        // A chained link resolves its first link's slot, which is already pending.
        if self.table.slot_of(id) == Some(id) {
            let empty = r.kind().empty_answer();
            if self.queue.borrow_mut().push_pending(id, empty).is_err() {
                self.table.revoke(id);
                return Issued::Refused;
            }
        }
        self.effects.push_request(id, r);
        Issued::Id(id)
    }
}

/// Queues a Kitty response behind the replies already there; a full queue counts the drop itself.
pub(crate) fn push_kitty(queue: &RefCell<&mut ReplyQueue>, response: KittyResponse) {
    let _ = queue
        .borrow_mut()
        .push_reply(Reply::KittyGraphics(response));
}

/// Runs `f` with the active screen's APC host: its state over a term-backed port, and the other screen's state
/// as the inactive evictor. `None` when graphics are off.
pub(crate) fn with_host<R>(
    graphics: &mut Graphics,
    term: &mut Term,
    screen: &mut Screen,
    inactive: &mut Screen,
    tables: &mut Tables,
    f: impl FnOnce(&mut ScreenHost<'_>, &mut KittyStreams) -> R,
) -> Option<R> {
    let Graphics {
        states,
        streams,
        mediums,
        cell_px,
        ..
    } = graphics;
    let key = screen.key();
    let [primary, alternate] = states;
    let (mine, theirs) = match key {
        ScreenKey::Primary => (primary, alternate),
        ScreenKey::Alternate => (alternate, primary),
    };
    let mine = mine.as_mut()?;
    let cell = *cell_px;
    let mut port = TermPort::over(term, screen, tables, cell);
    let region = Region::full(inactive.size());
    let mut other_port = TermPort::rows(inactive, cell, region);
    let mut evictor = theirs
        .as_mut()
        .map(|state| StateEvictor::new(state, &mut other_port));
    let evict: Option<&mut dyn Evictor> = evictor.as_mut().map(|e| e as &mut dyn Evictor);
    let mut host = mine.host(&mut port, evict, *mediums);
    Some(f(&mut host, streams))
}
