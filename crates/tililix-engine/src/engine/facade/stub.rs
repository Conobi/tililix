//! The stand-in for the behaviour layer's `apply`: just enough to exercise the wiring and the
//! differentials. The behaviour layer replaces this file; nothing outside `facade` names `Stub`.

use std::borrow::Cow;

use super::Machine;
use crate::clipboard::{ClipboardCx, QueueHost};
use crate::effects::{Answer, Da1, Effects, Notification, Reply, RequestId};
use crate::engine::feed::{Answered, Applier};
use crate::engine::modes::{apply_op, decrqm, FollowUp, ModeHost};
use crate::engine::state::Term;
use crate::graphics::response::KittyResponse;
use crate::parser::{Action, Da, Flow, Query, ResetKind, StreamEvent, StreamKind};

/// The stand-in applier: stateless.
pub(crate) struct Stub;

/// Forwards the synchronized-output change to the effect list's one coalesced bit.
struct SyncHost<'a>(&'a mut Effects);

impl ModeHost for SyncHost<'_> {
    fn follow_up(&mut self, _term: &mut Term, up: FollowUp) {
        if matches!(up, FollowUp::SyncChanged(_)) {
            self.0.mark_sync_changed();
        }
    }
}

/// Routes a stream event: OSC 52, 1337 and 5522 to the clipboard machines over the engine's own
/// queue and table; Kitty graphics are off, so the payload is skipped at `Begin`.
fn stream(m: &mut Machine, event: StreamEvent<'_>, fx: &mut Effects) -> Flow {
    if matches!(event, StreamEvent::Begin(StreamKind::ApcKitty)) {
        return Flow::AbortStream;
    }
    let mut host = QueueHost {
        effects: fx,
        queue: &mut m.queue,
        table: &mut m.table,
    };
    let mut cx = ClipboardCx {
        policy: &m.policy,
        host: &mut host,
    };
    m.clipboard.event(event, &mut cx)
}

impl Applier for Stub {
    #[inline]
    fn apply(&mut self, m: &mut Machine, action: Action<'_>, fx: &mut Effects) -> Flow {
        match action {
            Action::Mode(op) => apply_op(&mut m.term, op, &mut SyncHost(fx)),
            Action::Query(Query::Mode { ansi, number }) => {
                let state = decrqm(&m.term, ansi, number);
                m.reply(Reply::Decrpm {
                    ansi,
                    number,
                    state,
                });
            }
            Action::Query(Query::DeviceAttributes(Da::Primary)) => {
                m.reply(Reply::Da1(Da1::new(62, &[22])));
            }
            Action::Bell => fx.ring_bell(),
            Action::Title(title) => {
                // RIS decides whether to tell the host from `term.title`, so the state is kept too.
                m.term.title.clear();
                m.term.title.push_str(title);
                fx.set_title(title.to_owned());
            }
            Action::Pwd(pwd) => fx.set_pwd(pwd.to_vec()),
            Action::Progress(state) => fx.set_progress(state),
            Action::Notify(n) => {
                let owned = Notification {
                    title: Cow::Owned(n.title.into_owned()),
                    body: Cow::Owned(n.body.into_owned()),
                };
                let _ = fx.push_notification(owned);
            }
            Action::Reset(ResetKind::Full) => m.ris(self, fx),
            Action::Stream(event) => return stream(m, event, fx),
            _ => {}
        }
        Flow::Continue
    }

    fn kitty_answer(
        &mut self,
        _m: &mut Machine,
        _id: RequestId,
        _answer: Answer,
        _fx: &mut Effects,
    ) -> Answered {
        // No graphics until the behaviour layer lands: no file or decode request is ever issued.
        Answered::Done(None)
    }

    fn kitty_cancelled(&mut self, _m: &mut Machine) -> Option<KittyResponse> {
        None
    }
}
