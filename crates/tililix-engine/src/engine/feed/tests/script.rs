//! An applier that raises the suspending requests no stand-in can: BEL issues a file read, ENQ
//! marks the log, text and BEL are logged. Used by the suspension, loop and chain tests.

use crate::effects::{Answer, Effects, Reply, Request, RequestId};
use crate::engine::facade::Machine;
use crate::engine::feed::{Answered, Applier};
use crate::graphics::request::{test_lease, FileMedium, MediumRead};
use crate::graphics::response::{KittyMessage, KittyResponse};
use crate::parser::{Action, Flow};
use crate::sync::atomic::AtomicBool;
use crate::sync::Arc;

pub(super) fn read_file() -> Request {
    Request::ReadFile(MediumRead {
        medium: FileMedium::File,
        path: b"/tmp/x".to_vec().into_boxed_slice(),
        offset: 0,
        size: 0,
        max_bytes: 16,
        lease: test_lease(16),
        cancel: Arc::new(AtomicBool::new(false)),
    })
}

pub(super) fn response(message: KittyMessage) -> KittyResponse {
    KittyResponse::new(1, 0, 0, 0, message)
}

pub(super) fn encoded(message: KittyMessage) -> Vec<u8> {
    let mut out = Vec::new();
    response(message).encode(&mut out);
    out
}

#[derive(Default)]
pub(super) struct Scripted {
    /// Text and markers in apply order, so a split can be compared with the whole.
    pub(super) log: String,
    /// Further links to issue from `kitty_answer` before the command is over.
    pub(super) chain_left: u8,
    /// ENQ returns `Flow::Stop` without any request (a faulty applier).
    pub(super) stop_without_request: bool,
}

impl Applier for Scripted {
    fn apply(&mut self, m: &mut Machine, action: Action<'_>, fx: &mut Effects) -> Flow {
        match action {
            Action::Print(text) => self.log.push_str(text.as_str()),
            Action::Enquiry => {
                self.log.push_str("<ENQ>");
                m.reply(Reply::OperatingStatusOk);
                if self.stop_without_request {
                    return Flow::Stop;
                }
            }
            Action::Bell => {
                self.log.push_str("<BEL>");
                let request = read_file();
                let empty = request.kind().empty_answer();
                let Some(id) = m.table.issue(&request) else {
                    return Flow::Continue;
                };
                if m.queue.push_pending(id, empty).is_err() {
                    m.table.revoke(id);
                    return Flow::Continue;
                }
                fx.push_request(id, request);
                return Flow::Stop;
            }
            _ => {}
        }
        Flow::Continue
    }

    fn kitty_answer(
        &mut self,
        m: &mut Machine,
        _id: RequestId,
        _answer: Answer,
        fx: &mut Effects,
    ) -> Answered {
        if self.chain_left == 0 {
            return Answered::Done(Some(response(KittyMessage::Ok)));
        }
        self.chain_left -= 1;
        let request = read_file();
        match m.table.issue(&request) {
            Some(id) => {
                fx.push_request(id, request);
                Answered::Chained
            }
            None => Answered::Done(Some(response(KittyMessage::TooDeep))),
        }
    }

    fn kitty_cancelled(&mut self, _m: &mut Machine) -> Option<KittyResponse> {
        Some(response(KittyMessage::Cancelled))
    }
}
