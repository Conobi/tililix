//! The loader: chunked transfers, the one pending request, implicit ids, aging and the work
//! meter. Everything a transmission needs from the store goes through [`TransmitStore`].

mod answer;
mod flow;
mod plan;
mod staged;

use crate::effects::RequestId;
use crate::graphics::budget::{
    ChargeKind, Charger, Evictor, GraphicsPool, Lease, PaneShare, PixelBuf, Refused, WorkMeter,
};
use crate::graphics::command::{Command, Control, ControlKeys, Identifiers, Payload, Quiet};
use crate::graphics::limits::GraphicsLimits;
use crate::graphics::request::FileMediums;
use crate::graphics::response::{InvalWhat, KittyMessage, KittyResponse, NoSpaceWhat};
use crate::storage::ScreenKey;
use crate::sync::atomic::AtomicBool;
use crate::sync::Arc;

pub use plan::{png_header, reply_for, Plan, Purpose, PATH_MAX};
pub use staged::{Fail, StageParams, Staged};

use flow::{Await, Ctx};

/// Bytes of input after which an unfinished chunked transfer is dropped at the next APC `Begin`.
pub const LOAD_STALE_BYTES: u64 = 4 * 1024 * 1024;
/// Free-id probes one command may make.
pub const ID_PROBES: u32 = 1_024;
/// First implicit image id; the cursor wraps back here, never to 0 or to the ids programs pick.
pub const AUTO_ID_FIRST: u32 = 2_147_483_647;
/// Raw RGB widened under the lock only up to this many pixels.
pub const INLINE_WIDEN_PIXELS: u64 = 4_000_000;

/// A finished transmission handed to the store.
#[derive(Debug)]
pub struct Transmitted {
    /// `image_id` is the id to store under (assigned if the program gave none); `image_number`
    /// and `placement_id` are the program's.
    pub ids: Identifiers,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA8 pixels and the lease that pays for them.
    pub pixels: PixelBuf,
    /// What the pixels are for.
    pub purpose: Purpose,
    /// The command's `q=`.
    pub quiet: Quiet,
    /// The program asked for a transient image (`transient` key of the transmission); the store decides what it means.
    pub transient: bool,
}

/// What the loader needs from the image store. The store is also the active screen's evictor:
/// a pane evicts only its own images.
pub trait TransmitStore: Evictor {
    /// Whether an image with this id exists.
    fn id_in_use(&self, id: u32) -> bool;

    /// Stores (or, for `Purpose::Frame`, applies) a finished transmission and answers for it.
    /// `meter` is the loader's work meter, for the store's own bounded work.
    fn store(&mut self, t: Transmitted, meter: &mut WorkMeter) -> KittyMessage;

    /// Keeps the image an `a=f` edits (by id, else by number) out of the evictions of its own
    /// staging charge until [`TransmitStore::unpin`]: room is refused (`ENOSPC`), never made by
    /// removing the image the frame belongs to. Default: nothing is pinned.
    fn pin(&mut self, _image_id: u32, _image_number: u32) {}

    /// Ends [`TransmitStore::pin`].
    fn unpin(&mut self) {}

    /// The image and frame number the last `a=f` produced, once; `None` for anything else.
    fn take_frame_reply(&mut self) -> Option<crate::graphics::animation::FrameReply> {
        None
    }
}

/// What a loader call borrows from the screen it runs on.
pub struct LoadCx<'a> {
    /// The process-wide pool.
    pub pool: &'a Arc<GraphicsPool>,
    /// This pane's share.
    pub pane: &'a Arc<PaneShare>,
    /// The active screen.
    pub screen: ScreenKey,
    /// The active screen's store.
    pub store: &'a mut dyn TransmitStore,
    /// The other screen's evictor, when it holds images.
    pub inactive: Option<&'a mut dyn Evictor>,
    /// The file-medium switch.
    pub mediums: FileMediums,
}

impl LoadCx<'_> {
    /// A charger over this context: inactive images go first, then the active store's.
    pub fn charger(&mut self) -> Charger<'_> {
        let inactive = self.inactive.as_deref_mut().map(|e| e as &mut dyn Evictor);
        Charger::new(
            self.pool,
            self.pane,
            self.screen,
            &mut *self.store,
            inactive,
        )
    }
}

/// Counters of loader events, for tests and the host's debug dump.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KittyStats {
    /// Commands refused with an error reply.
    pub refusals: u64,
    /// Streams skipped without a reply (graphics off, unparsable control).
    pub streams_skipped: u64,
    /// Transfers aborted because a charge was refused.
    pub budget_aborts: u64,
    /// Images evicted by the loader's own charges.
    pub evictions: u64,
    /// Answers that failed validation.
    pub bad_answers: u64,
    /// Replies not sent because of `q=` or because there was nothing to name.
    pub replies_suppressed: u64,
    /// Loading transfers dropped by aging.
    pub stale_loads: u64,
    /// APC `Begin`s that arrived while a string was open (a parser bug if ever nonzero).
    pub begin_resets: u64,
    /// Bytes copied under the terminal lock by the loader (inline widening); never a payload move.
    pub bytes_copied_under_lock: u64,
}

pub(crate) fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

/// One chunk being staged: the plan, the buffer and what to do at `End`.
#[derive(Debug)]
pub struct Stage {
    plan: Plan,
    staged: Staged,
    more: bool,
    quiet: Quiet,
}

impl Stage {
    /// The first chunk's declaration.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The `q=` in force for this chunk.
    pub fn quiet(&self) -> Quiet {
        self.quiet
    }
}

/// What `start` decided about a command whose control section is complete.
#[derive(Debug)]
pub enum Start {
    /// Stage the payload; call `end_chunk` at `End`.
    Stage(Box<Stage>),
    /// Drain the payload; send this reply at `End` (an invalid first chunk is never staged).
    Reject(Option<KittyResponse>),
    /// Not a transmission: ignore any payload and run the command at `End`.
    Other(Command),
    /// Unparsable control section: drain, no reply.
    Skip,
}

#[derive(Debug)]
struct Loading {
    plan: Plan,
    staged: Staged,
    quiet: Quiet,
    touched: u64,
}

#[derive(Debug)]
struct Pending {
    id: RequestId,
    cancel: Arc<AtomicBool>,
    ctx: Ctx,
    wait: Await,
}

/// Everything about loading that lives in a screen's graphics state: the loading transfer, the
/// one pending request, the implicit-id cursor, aging and the work meter.
#[derive(Debug)]
pub struct Transfers {
    limits: GraphicsLimits,
    params: StageParams,
    meter: WorkMeter,
    loading: Option<Loading>,
    pending: Option<Pending>,
    next_auto: u32,
    input_seen: u64,
    inline_widen: u64,
    stats: KittyStats,
}

impl Transfers {
    /// An idle loader with a full burst of work credit.
    pub fn new(limits: &GraphicsLimits) -> Transfers {
        let step = 65_536_u64.min(limits.loading_bytes() / 2).max(1);
        Transfers {
            limits: limits.clone(),
            params: StageParams {
                step,
                loading_max: limits.loading_bytes(),
            },
            meter: WorkMeter::new(limits),
            loading: None,
            pending: None,
            next_auto: AUTO_ID_FIRST,
            input_seen: 0,
            inline_widen: INLINE_WIDEN_PIXELS,
            stats: KittyStats::default(),
        }
    }

    /// Counters since creation.
    pub fn stats(&self) -> &KittyStats {
        &self.stats
    }

    /// Mutable counters, for the stream machine that shares them.
    pub(crate) fn stats_mut(&mut self) -> &mut KittyStats {
        &mut self.stats
    }

    /// Work credit left.
    pub fn credit(&self) -> u64 {
        self.meter.credit()
    }

    /// The work meter, for the store's placement and delete costs.
    pub fn meter_mut(&mut self) -> &mut WorkMeter {
        &mut self.meter
    }

    /// Whether an unfinished chunked transfer is held.
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// The outstanding suspending request, if any.
    pub fn pending(&self) -> Option<RequestId> {
        self.pending.as_ref().map(|p| p.id)
    }

    /// Bytes of input counted for aging a loading transfer.
    pub fn input_seen(&self) -> u64 {
        self.input_seen
    }

    /// Counts `n` bytes of APC input fed straight to the loader: earns work credit and ages a
    /// loading transfer. A facade that counts its whole feed uses [`Transfers::earn`] instead.
    pub fn on_apc_bytes(&mut self, n: u64) {
        self.earn(n);
        self.note_input(n);
    }

    /// Earns work credit for `n` APC bytes, once, as they are consumed.
    pub fn earn(&mut self, n: u64) {
        self.meter.on_apc_bytes(n);
    }

    /// Ages a loading transfer by `n` bytes of input, whatever they are.
    pub fn note_input(&mut self, n: u64) {
        self.input_seen = self.input_seen.saturating_add(n);
    }

    /// Takes back `n` bytes counted by [`Transfers::note_input`] that a suspended feed did not consume.
    pub fn forget_input(&mut self, n: u64) {
        self.input_seen = self.input_seen.saturating_sub(n);
    }

    /// At the `Begin` of an APC: drops a loading transfer older than [`LOAD_STALE_BYTES`] of input.
    pub fn begin_apc(&mut self) {
        let stale = self
            .loading
            .as_ref()
            .is_some_and(|l| self.input_seen.saturating_sub(l.touched) > LOAD_STALE_BYTES);
        if stale {
            self.loading = None;
            bump(&mut self.stats.stale_loads);
        }
    }

    /// Drops an unfinished chunked transfer and releases its charge.
    pub fn abort_load(&mut self) {
        self.loading = None;
    }

    /// Cancels the pending request and drops the loading transfer (reset, RIS, resize).
    pub fn reset(&mut self) -> Option<Option<KittyResponse>> {
        self.abort_load();
        self.cancel_pending()
    }

    /// Lowers the inline widening threshold, so tests reach the worker path with a few pixels.
    #[doc(hidden)]
    pub fn set_inline_widen_pixels(&mut self, pixels: u64) {
        self.inline_widen = pixels;
    }

    /// Moves the implicit-id cursor, so tests reach the wrap.
    #[doc(hidden)]
    pub fn set_next_auto(&mut self, id: u32) {
        self.next_auto = id;
    }

    /// Builds a reply under the quiet rule, counting the ones nobody sees.
    pub(crate) fn reply(
        &mut self,
        ids: &Identifiers,
        message: KittyMessage,
        quiet: Quiet,
    ) -> Option<KittyResponse> {
        self.reply_frame(ids, 0, message, quiet)
    }

    /// `reply` naming a frame (`r=`); 0 omits it.
    pub(crate) fn reply_frame(
        &mut self,
        ids: &Identifiers,
        frame: u32,
        message: KittyMessage,
        quiet: Quiet,
    ) -> Option<KittyResponse> {
        let reply = plan::reply_for_frame(ids, frame, message, quiet);
        if reply.is_none() {
            bump(&mut self.stats.replies_suppressed);
        }
        if !message.is_ok() {
            bump(&mut self.stats.refusals);
        }
        reply
    }

    /// A reply under the quiet rule for a command the machine could not hand to `start`.
    pub fn reply_to(
        &mut self,
        ids: &Identifiers,
        message: KittyMessage,
        quiet: Quiet,
    ) -> Option<KittyResponse> {
        self.reply(ids, message, quiet)
    }

    /// A new lease, counting what its evictions freed.
    pub(crate) fn charge(
        &mut self,
        cx: &mut LoadCx<'_>,
        bytes: u64,
        kind: ChargeKind,
    ) -> Result<Lease, Refused> {
        let mut charger = cx.charger();
        let result = charger.charge(bytes, kind);
        self.stats.evictions = self.stats.evictions.saturating_add(charger.evictions());
        result
    }

    /// Adds `extra` bytes to `lease`, counting what its evictions freed.
    pub(crate) fn grow(
        &mut self,
        cx: &mut LoadCx<'_>,
        lease: &mut Lease,
        extra: u64,
    ) -> Result<(), Refused> {
        let mut charger = cx.charger();
        let result = charger.grow(lease, extra);
        self.stats.evictions = self.stats.evictions.saturating_add(charger.evictions());
        result
    }

    /// Reads a command's control section and decides what to do with its payload.
    ///
    /// A transmission while a transfer is loading continues it (keys other than `m` and `q` are
    /// ignored); any other action drops the loading transfer first. An invalid first chunk is
    /// answered at `End` without ever being staged.
    pub fn start(&mut self, control: &[u8], cx: &mut LoadCx<'_>) -> Start {
        let Ok(keys) = ControlKeys::parse(control) else {
            self.abort_load();
            bump(&mut self.stats.streams_skipped);
            return Start::Skip;
        };
        let transmission = match keys.get(b'a') {
            None => true,
            Some(a) => matches!(u8::try_from(a), Ok(b't' | b'T' | b'f')),
        };
        if transmission {
            if let Some(loading) = self.loading.take() {
                let more = keys.get(b'm') == Some(1);
                let quiet = match keys.get(b'q') {
                    None => loading.quiet,
                    Some(0) => Quiet::No,
                    Some(1) => Quiet::Ok,
                    Some(_) => Quiet::Failures,
                };
                return Start::Stage(Box::new(Stage {
                    plan: loading.plan,
                    staged: loading.staged,
                    more,
                    quiet,
                }));
            }
        } else {
            self.abort_load();
        }
        let Ok(command) = Command::from_keys(&keys, Payload::None) else {
            bump(&mut self.stats.streams_skipped);
            return Start::Skip;
        };
        if !matches!(
            command.control,
            Control::Query(_)
                | Control::Transmit(_)
                | Control::TransmitDisplay { .. }
                | Control::Frame(_)
        ) {
            return Start::Other(command);
        }
        let (ids, quiet) = (command.identifiers(), command.quiet);
        match Plan::new(&command, &self.limits, cx.mediums) {
            Err(message) => Start::Reject(self.reply(&ids, message, quiet)),
            Ok(plan) => match self.charge(cx, 0, ChargeKind::Upload) {
                Ok(lease) => Start::Stage(Box::new(Stage {
                    more: plan.t.more_chunks,
                    plan,
                    staged: Staged::new(lease),
                    quiet,
                })),
                Err(_) => {
                    bump(&mut self.stats.budget_aborts);
                    let no_space = KittyMessage::NoSpace(NoSpaceWhat::Memory);
                    Start::Reject(self.reply(&ids, no_space, quiet))
                }
            },
        }
    }

    /// Stages one slice of payload (any size, any position in the base64 stream).
    pub fn stage_data(
        &mut self,
        stage: &mut Stage,
        bytes: &[u8],
        cx: &mut LoadCx<'_>,
    ) -> Result<(), Fail> {
        let frame = matches!(stage.plan.purpose, Purpose::Frame(_));
        if frame {
            cx.store
                .pin(stage.plan.ids.image_id, stage.plan.ids.image_number);
        }
        let mut charger = cx.charger();
        let result = stage
            .staged
            .feed(bytes, &stage.plan, &mut charger, self.params);
        self.stats.evictions = self.stats.evictions.saturating_add(charger.evictions());
        if frame {
            cx.store.unpin();
        }
        result
    }

    /// The reply for a refused slice; drops the loading transfer (it now has a hole).
    pub fn refuse(&mut self, stage: &Stage, fail: Fail) -> Option<KittyResponse> {
        let message = match fail {
            Fail::NoSpace => {
                bump(&mut self.stats.budget_aborts);
                KittyMessage::NoSpace(NoSpaceWhat::Memory)
            }
            Fail::Over => stage.plan.over,
            Fail::Base64 => KittyMessage::Inval(InvalWhat::InvalidData),
        };
        self.loading = None;
        self.reply(&stage.plan.ids, message, stage.quiet)
    }

    /// Ends a chunk: keeps the transfer for later when `m=1`, otherwise completes it.
    pub fn end_chunk(
        &mut self,
        stage: Stage,
        cx: &mut LoadCx<'_>,
        requests: &mut dyn crate::graphics::request::RequestSink,
    ) -> crate::graphics::request::Step {
        use crate::graphics::request::Step;
        let Stage {
            plan,
            mut staged,
            more,
            quiet,
        } = stage;
        if more {
            self.loading = Some(Loading {
                plan,
                staged,
                quiet,
                touched: self.input_seen,
            });
            return Step::More;
        }
        if staged.finish().is_err() {
            let invalid = KittyMessage::Inval(InvalWhat::InvalidData);
            return Step::Resolved(self.reply(&plan.ids, invalid, quiet));
        }
        self.complete(plan, staged, quiet, cx, requests)
    }
}
