//! Answers to the requests the loader raised, validated, and cancel.
//!
//! An answer is never trusted: the variant, the sizes and the lease it brings back must be the
//! ones the engine issued, whatever the host (or a fuzzer) says.

use super::flow::{Await, Ctx, Next};
use super::{bump, LoadCx, Pending, Transfers};
use crate::effects::RequestId;
use crate::graphics::budget::{ChargeKind, Lease};
use crate::graphics::decode::{DecodeAnswer, DecodeError};
use crate::graphics::request::{FileAnswer, RequestSink, Step};
use crate::graphics::response::{InvalWhat, KittyMessage, KittyResponse};
use crate::sync::atomic::Ordering;

impl Transfers {
    /// The pending slot, if `id` is the request it waits for.
    fn take_pending(&mut self, id: RequestId) -> Option<Pending> {
        match &self.pending {
            Some(p) if p.id == id => self.pending.take(),
            _ => None,
        }
    }

    /// An answer that failed validation: counted, nothing stored, `message` replied.
    fn bad_answer(&mut self, ctx: &Ctx, message: KittyMessage) -> Step {
        bump(&mut self.stats.bad_answers);
        self.say(ctx, message)
    }

    /// Whether `lease` is the lease the engine issued: this pane's, this screen's, this kind,
    /// this many bytes.
    fn is_issued(lease: &Lease, kind: ChargeKind, bytes: u64, cx: &LoadCx<'_>) -> bool {
        lease.belongs_to(cx.pool, cx.pane)
            && lease.screen() == cx.screen
            && lease.kind() == kind
            && lease.bytes() == bytes
    }

    /// The host's answer to a file read. A bad answer of any kind is the uniform `EBADF`.
    ///
    /// Raw formats must have exactly the declared length; compressed ones continue with an
    /// inflate, PNG with a decode: the same slot stays pending (at most three links).
    pub fn finish_file(
        &mut self,
        id: RequestId,
        answer: FileAnswer,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let Some(Pending { ctx, wait, .. }) = self.take_pending(id) else {
            return Step::Resolved(None);
        };
        let Await::File { max_bytes } = wait else {
            return self.bad_answer(&ctx, KittyMessage::BadFile);
        };
        match answer {
            FileAnswer::Failed => self.say(&ctx, KittyMessage::BadFile),
            FileAnswer::Bytes { buf, lease } => {
                let genuine = Self::is_issued(&lease, ChargeKind::FileRead, max_bytes, cx)
                    && buf.len() as u64 <= max_bytes;
                if !genuine {
                    return self.bad_answer(&ctx, KittyMessage::BadFile);
                }
                // What the file really held earns frame-work credit, as wire bytes do.
                self.meter.earn_frame(buf.len() as u64);
                self.dispatch(ctx, buf, lease, cx, requests)
            }
        }
    }

    /// The worker's answer to a decode job.
    pub fn finish_decode(
        &mut self,
        id: RequestId,
        answer: DecodeAnswer,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let Some(Pending { ctx, wait, .. }) = self.take_pending(id) else {
            return Step::Resolved(None);
        };
        let invalid = KittyMessage::Inval(InvalWhat::InvalidData);
        match (wait, answer) {
            (Await::Inflate { limit, next }, DecodeAnswer::Bytes { buf, lease }) => {
                let genuine = Self::is_issued(&lease, ChargeKind::DecodeOutput, limit, cx)
                    && buf.len() as u64 <= limit;
                if genuine {
                    self.after_inflate(ctx, next, buf, lease, cx, requests)
                } else {
                    self.bad_answer(&ctx, invalid)
                }
            }
            (
                Await::Png {
                    width,
                    height,
                    issued,
                }
                | Await::Widen {
                    width,
                    height,
                    issued,
                },
                DecodeAnswer::Pixels {
                    width: w,
                    height: h,
                    buf,
                },
            ) => {
                let expected = u64::from(width)
                    .saturating_mul(u64::from(height))
                    .saturating_mul(4);
                let genuine = (w, h) == (width, height)
                    && buf.bytes.len() as u64 == expected
                    && expected <= issued
                    && buf.lease_bytes() == issued
                    && buf.belongs_to(cx.pool, cx.pane)
                    && buf.lease_screen() == cx.screen
                    && buf.lease_kind() == ChargeKind::DecodeOutput;
                if genuine {
                    self.deliver(&ctx, w, h, buf, cx)
                } else {
                    self.bad_answer(&ctx, invalid)
                }
            }
            (_, DecodeAnswer::Failed(DecodeError::Cancelled)) => self.bad_answer(&ctx, invalid),
            (_, DecodeAnswer::Failed(error)) => {
                let what = if error == DecodeError::Inflate {
                    InvalWhat::Decompression
                } else {
                    InvalWhat::InvalidData
                };
                self.say(&ctx, KittyMessage::Inval(what))
            }
            _ => self.bad_answer(&ctx, invalid),
        }
    }

    /// Inflated bytes (already trimmed by the worker): trim the charge to the real length, then continue.
    fn after_inflate(
        &mut self,
        ctx: Ctx,
        next: Next,
        bytes: Vec<u8>,
        mut lease: Lease,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        lease.shrink_to(bytes.len() as u64);
        match next {
            Next::Raw => self.raw(ctx, bytes, lease, cx, requests),
            Next::Png => self.png(ctx, bytes, lease, cx, requests),
        }
    }

    /// Cancels the outstanding request: sets its cancel flag, drops the loading transfer and
    /// returns the reply for its slot (`ECANCELED`, nothing when quiet). `None` means nothing was
    /// pending. No lease is released here: the leases travel with the job and are released when
    /// the worker drops it.
    pub fn cancel_pending(&mut self) -> Option<Option<KittyResponse>> {
        let pending = self.pending.take()?;
        pending.cancel.store(true, Ordering::Release);
        self.loading = None;
        Some(self.reply(
            &pending.ctx.reply,
            KittyMessage::Cancelled,
            pending.ctx.quiet,
        ))
    }
}
