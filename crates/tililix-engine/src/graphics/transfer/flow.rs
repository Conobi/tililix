//! Completion of a transfer: ids, then the path its format takes (inline, or a suspending
//! request), then delivery to the store. Every function returns a [`Step`].

use super::{bump, png_header, LoadCx, Plan, Purpose, Staged, Transfers, Transmitted};
use crate::effects::Request;
use crate::graphics::budget::{cost, ChargeKind, Lease, PixelBuf};
use crate::graphics::command::{Compression, Format, Identifiers, Medium, Quiet};
use crate::graphics::decode::{pixel_count, DecodeJob, DecodeKind};
use crate::graphics::kernels::pixel_charge;
use crate::graphics::request::{FileMedium, Issued, MediumRead, RequestSink, Step};
use crate::graphics::response::{InvalWhat, KittyMessage, NoSpaceWhat};
use crate::sync::atomic::AtomicBool;
use crate::sync::Arc;

/// Everything a pending command needs to finish, copied into the pending slot.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ctx {
    pub plan: Plan,
    pub quiet: Quiet,
    /// The id the image is stored under.
    pub store_id: u32,
    /// The ids the reply names (the program's, plus the assigned id when it gave a number).
    pub reply: Identifiers,
    /// Bytes came from a file medium: every size mismatch is `EBADF`.
    pub file: bool,
    /// The frame an `a=f` edits (`r=`), 0 for anything else; replies name it.
    pub frame: u32,
}

impl Ctx {
    /// The message for a size mismatch: uniform `EBADF` for files.
    pub(super) fn size_error(&self, message: KittyMessage) -> KittyMessage {
        if self.file {
            KittyMessage::BadFile
        } else {
            message
        }
    }
}

/// Which step follows an inflate.
#[derive(Clone, Copy, Debug)]
pub(super) enum Next {
    /// Raw pixels of the declared size.
    Raw,
    /// A PNG file to decode.
    Png,
}

/// What the pending request is waiting for, with what its answer is checked against.
#[derive(Clone, Copy, Debug)]
pub(super) enum Await {
    File {
        max_bytes: u64,
    },
    Inflate {
        limit: u64,
        next: Next,
    },
    Png {
        width: u32,
        height: u32,
        issued: u64,
    },
    Widen {
        width: u32,
        height: u32,
        issued: u64,
    },
}

/// 3-byte RGB to RGBA into a fresh buffer (the inline path, bounded by the inline threshold).
fn widen_rgb_copy(src: &[u8], total: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(total).ok()?;
    for px in src.chunks_exact(3) {
        out.extend_from_slice(px);
        out.push(255);
    }
    (out.len() == total).then_some(out)
}

impl Transfers {
    /// Replies `message` for `ctx` and ends the command.
    pub(super) fn say(&mut self, ctx: &Ctx, message: KittyMessage) -> Step {
        Step::Resolved(self.reply_frame(&ctx.reply, ctx.frame, message, ctx.quiet))
    }

    fn no_space(&mut self, ctx: &Ctx) -> Step {
        bump(&mut self.stats.budget_aborts);
        self.say(ctx, KittyMessage::NoSpace(NoSpaceWhat::Memory))
    }

    /// The next implicit id: probes forward past ids in use, metered, wrapping to the range start.
    fn assign_id(&mut self, cx: &LoadCx<'_>) -> Result<u32, KittyMessage> {
        for _ in 0..super::ID_PROBES {
            if !self.meter.spend(cost::NODE) {
                return Err(KittyMessage::Busy);
            }
            let candidate = self.next_auto;
            self.next_auto = candidate.checked_add(1).unwrap_or(super::AUTO_ID_FIRST);
            if !cx.store.id_in_use(candidate) {
                return Ok(candidate);
            }
        }
        Err(KittyMessage::NoSpace(NoSpaceWhat::ImageIds))
    }

    /// Runs a finished transfer: ids, then the path its medium and format take.
    pub(super) fn complete(
        &mut self,
        plan: Plan,
        staged: Staged,
        quiet: Quiet,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let (bytes, lease) = staged.into_parts();
        let mut ctx = Ctx {
            plan,
            quiet,
            store_id: plan.ids.image_id,
            reply: plan.ids,
            file: plan.t.medium != crate::graphics::command::Medium::Direct,
            frame: match plan.purpose {
                Purpose::Frame(load) => load.edit_frame,
                _ => 0,
            },
        };
        let stores = matches!(plan.purpose, Purpose::Image | Purpose::ImageAndDisplay(_));
        if stores && plan.ids.image_id == 0 {
            match self.assign_id(cx) {
                Ok(id) => {
                    ctx.store_id = id;
                    if plan.ids.image_number != 0 {
                        ctx.reply.image_id = id;
                    }
                }
                Err(message) => return self.say(&ctx, message),
            }
        }
        if ctx.file {
            self.start_file(ctx, bytes, lease, cx, requests)
        } else {
            self.dispatch(ctx, bytes, lease, cx, requests)
        }
    }

    /// Routes complete payload bytes by format and compression.
    pub(super) fn dispatch(
        &mut self,
        ctx: Ctx,
        bytes: Vec<u8>,
        lease: Lease,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let t = ctx.plan.t;
        let zlib = t.compression == Compression::Zlib;
        match (t.format, zlib) {
            (Format::Rgb | Format::Rgba, false) => self.raw(ctx, bytes, lease, cx, requests),
            (Format::Rgb | Format::Rgba, true) => {
                let limit = ctx.plan.expected;
                self.issue_inflate(ctx, bytes, lease, limit, Next::Raw, cx, requests)
            }
            (Format::Png, false) => self.png(ctx, bytes, lease, cx, requests),
            (Format::Png, true) => {
                let limit = self.limits.png_bytes();
                self.issue_inflate(ctx, bytes, lease, limit, Next::Png, cx, requests)
            }
            _ => self.say(&ctx, KittyMessage::Inval(InvalWhat::UnsupportedFormat)),
        }
    }

    /// Raw pixels of the declared size: RGBA moves, RGB widens.
    pub(super) fn raw(
        &mut self,
        ctx: Ctx,
        bytes: Vec<u8>,
        lease: Lease,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let len = bytes.len() as u64;
        if len != ctx.plan.expected {
            let message = if len < ctx.plan.expected {
                InvalWhat::ImageIncomplete
            } else {
                InvalWhat::InvalidData
            };
            return self.say(&ctx, ctx.size_error(KittyMessage::Inval(message)));
        }
        if ctx.plan.t.format == Format::Rgba {
            return self.finish_rgba(&ctx, bytes, lease, cx);
        }
        let pixels = u64::from(ctx.plan.t.width).saturating_mul(u64::from(ctx.plan.t.height));
        if pixels <= self.inline_widen {
            self.widen_inline(ctx, bytes, lease, pixels, cx)
        } else {
            self.issue_widen(ctx, bytes, lease, cx, requests)
        }
    }

    /// Raw RGBA: the staged buffer becomes the image; its charge is trimmed to the image's.
    pub(super) fn finish_rgba(
        &mut self,
        ctx: &Ctx,
        bytes: Vec<u8>,
        mut lease: Lease,
        cx: &mut LoadCx<'_>,
    ) -> Step {
        let (width, height) = (ctx.plan.t.width, ctx.plan.t.height);
        let target = pixel_charge(width, height);
        lease.shrink_to(target);
        let held = lease.bytes();
        if held < target
            && self
                .grow(cx, &mut lease, target.saturating_sub(held))
                .is_err()
        {
            return self.no_space(ctx);
        }
        lease.settle();
        match PixelBuf::new(bytes.into_boxed_slice(), lease) {
            Ok(pixels) => self.deliver(ctx, width, height, pixels, cx),
            Err(_) => self.say(ctx, KittyMessage::Inval(InvalWhat::InvalidData)),
        }
    }

    /// Raw RGB up to the inline threshold: widened here, metered, the input freed at once.
    fn widen_inline(
        &mut self,
        ctx: Ctx,
        bytes: Vec<u8>,
        lease: Lease,
        pixels: u64,
        cx: &mut LoadCx<'_>,
    ) -> Step {
        if !self.meter.spend(pixels.saturating_mul(cost::WIDEN_PIXEL)) {
            return self.say(&ctx, KittyMessage::Busy);
        }
        let (width, height) = (ctx.plan.t.width, ctx.plan.t.height);
        let total = pixels.saturating_mul(4);
        let Ok(out_lease) = self.charge(cx, pixel_charge(width, height), ChargeKind::Pixels) else {
            return self.no_space(&ctx);
        };
        let Some(out) = usize::try_from(total)
            .ok()
            .and_then(|total| widen_rgb_copy(&bytes, total))
        else {
            return self.say(&ctx, KittyMessage::Inval(InvalWhat::InvalidData));
        };
        self.stats.bytes_copied_under_lock =
            self.stats.bytes_copied_under_lock.saturating_add(total);
        drop(bytes);
        drop(lease);
        match PixelBuf::new(out.into_boxed_slice(), out_lease) {
            Ok(pixels) => self.deliver(&ctx, width, height, pixels, cx),
            Err(_) => self.say(&ctx, KittyMessage::Inval(InvalWhat::InvalidData)),
        }
    }

    /// Hands finished pixels to the store (or drops them for a query) and replies.
    pub(super) fn deliver(
        &mut self,
        ctx: &Ctx,
        width: u32,
        height: u32,
        pixels: PixelBuf,
        cx: &mut LoadCx<'_>,
    ) -> Step {
        if ctx.plan.purpose == Purpose::Query {
            drop(pixels);
            return self.say(ctx, KittyMessage::Ok);
        }
        let message = cx.store.store(
            Transmitted {
                ids: Identifiers {
                    image_id: ctx.store_id,
                    image_number: ctx.plan.ids.image_number,
                    placement_id: ctx.plan.ids.placement_id,
                },
                width,
                height,
                pixels,
                purpose: ctx.plan.purpose,
                quiet: ctx.quiet,
                transient: ctx.plan.t.transient,
            },
            &mut self.meter,
        );
        if matches!(ctx.plan.purpose, Purpose::Frame(_)) {
            // The store knows which image and frame number the load ended up on.
            let (image_id, frame) = match cx.store.take_frame_reply() {
                Some(r) => (r.image.get(), r.frame),
                None => (ctx.reply.image_id, ctx.frame),
            };
            let reply = Identifiers {
                image_id,
                image_number: ctx.reply.image_number,
                placement_id: ctx.reply.placement_id,
            };
            return Step::Resolved(self.reply_frame(&reply, frame, message, ctx.quiet));
        }
        self.say(ctx, message)
    }
}

impl Transfers {
    /// Raises a suspending request and parks the command until its answer. A refusal drops the
    /// request (its leases are released by the drop) and answers `ENOMEM`.
    fn issue(
        &mut self,
        ctx: Ctx,
        request: Request,
        cancel: Arc<AtomicBool>,
        wait: Await,
        requests: &mut dyn RequestSink,
    ) -> Step {
        match requests.issue(request) {
            Issued::Id(id) => {
                self.pending = Some(super::Pending {
                    id,
                    cancel,
                    ctx,
                    wait,
                });
                Step::Suspended(id)
            }
            Issued::Refused => self.say(&ctx, KittyMessage::NoMem),
        }
    }

    /// Charges a worker's output (evicting the pane's own images if needed) and raises the job.
    #[allow(clippy::too_many_arguments)]
    fn issue_job(
        &mut self,
        ctx: Ctx,
        kind: DecodeKind,
        bytes: Vec<u8>,
        lease: Lease,
        output: u64,
        wait: Await,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let Ok(output_lease) = self.charge(cx, output, ChargeKind::DecodeOutput) else {
            return self.no_space(&ctx);
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let job = DecodeJob {
            kind,
            input: bytes,
            input_lease: lease,
            output_lease,
            cancel: Arc::clone(&cancel),
        };
        self.issue(ctx, Request::Decode(job), cancel, wait, requests)
    }

    /// A file medium: the staged bytes are the path; the read buffer is charged before the request.
    pub(super) fn start_file(
        &mut self,
        ctx: Ctx,
        path: Vec<u8>,
        lease: Lease,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        // The path is at most 4 KiB: its staging charge ends here, the read is charged next.
        drop(lease);
        if path.is_empty() || path.contains(&0) {
            return self.say(&ctx, KittyMessage::Inval(InvalWhat::InvalidData));
        }
        let Ok(max_bytes) = u32::try_from(ctx.plan.data_cap) else {
            return self.no_space(&ctx);
        };
        let Ok(lease) = self.charge(cx, u64::from(max_bytes), ChargeKind::FileRead) else {
            return self.no_space(&ctx);
        };
        let t = ctx.plan.t;
        let cancel = Arc::new(AtomicBool::new(false));
        let read = MediumRead {
            medium: if t.medium == Medium::TempFile {
                FileMedium::TempFile
            } else {
                FileMedium::File
            },
            path: path.into_boxed_slice(),
            offset: t.offset,
            size: t.size,
            max_bytes,
            lease,
            cancel: Arc::clone(&cancel),
        };
        let wait = Await::File {
            max_bytes: u64::from(max_bytes),
        };
        self.issue(ctx, Request::ReadFile(read), cancel, wait, requests)
    }

    /// `o=z`: inflate on a worker, to at most `limit` bytes, then continue with `next`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn issue_inflate(
        &mut self,
        ctx: Ctx,
        bytes: Vec<u8>,
        lease: Lease,
        limit: u64,
        next: Next,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let wait = Await::Inflate { limit, next };
        self.issue_job(
            ctx,
            DecodeKind::Zlib { limit },
            bytes,
            lease,
            limit,
            wait,
            cx,
            requests,
        )
    }

    /// A PNG file: the header gives the size, the output is charged, a worker decodes.
    pub(super) fn png(
        &mut self,
        ctx: Ctx,
        bytes: Vec<u8>,
        lease: Lease,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let Some((width, height)) = png_header(&bytes) else {
            return self.say(&ctx, KittyMessage::Inval(InvalWhat::InvalidData));
        };
        let (side, area) = (self.limits.image_side(), self.limits.image_pixels());
        if width > side
            || height > side
            || u64::from(width).saturating_mul(u64::from(height)) > area
            || pixel_count(width, height).is_none()
        {
            return self.say(&ctx, KittyMessage::Inval(InvalWhat::DimensionsTooLarge));
        }
        let issued = pixel_charge(width, height);
        let wait = Await::Png {
            width,
            height,
            issued,
        };
        self.issue_job(
            ctx,
            DecodeKind::Png,
            bytes,
            lease,
            issued,
            wait,
            cx,
            requests,
        )
    }

    /// Raw RGB over the inline threshold: a worker widens it into a buffer charged now.
    pub(super) fn issue_widen(
        &mut self,
        ctx: Ctx,
        bytes: Vec<u8>,
        lease: Lease,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn RequestSink,
    ) -> Step {
        let (width, height) = (ctx.plan.t.width, ctx.plan.t.height);
        let issued = pixel_charge(width, height);
        let wait = Await::Widen {
            width,
            height,
            issued,
        };
        let kind = DecodeKind::WidenRgb { width, height };
        self.issue_job(ctx, kind, bytes, lease, issued, wait, cx, requests)
    }
}
