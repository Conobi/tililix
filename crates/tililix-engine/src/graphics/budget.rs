//! One memory model for every Kitty graphics byte.
//!
//! A [`Lease`] is a charge on the process [`GraphicsPool`], on a pane's [`PaneShare`] and on one
//! screen. It travels with the bytes it pays for, so dropping it anywhere (storage, the
//! renderer's `Arc`, a decode worker) gives them back. [`Charger`] is the only way to obtain
//! one: a charge that does not fit evicts the pane's own images first and is refused only when
//! it could not fit an empty budget. A pane never evicts another pane's images.

pub use crate::graphics::kernels::Counter;
use crate::graphics::kernels::{charge_step, release_step};
use crate::graphics::limits::GraphicsLimits;
use crate::storage::ScreenKey;
use crate::sync::atomic::{AtomicU64, Ordering};
use crate::sync::Arc;

/// An atomic counter whose updates are the pure kernel steps, retried until they stick.
#[derive(Debug)]
struct AtomicCounter {
    used: AtomicU64,
}

impl AtomicCounter {
    fn new() -> AtomicCounter {
        AtomicCounter {
            used: AtomicU64::new(0),
        }
    }

    fn get(&self) -> u64 {
        self.used.load(Ordering::Acquire)
    }

    /// Charges `n` if it fits `limit`; never exceeds it, whatever the interleaving.
    fn charge(&self, limit: u64, n: u64) -> bool {
        let mut seen = self.used.load(Ordering::Relaxed);
        loop {
            let Some(next) = charge_step(seen, limit, n) else {
                return false;
            };
            match self
                .used
                .compare_exchange(seen, next, Ordering::AcqRel, Ordering::Relaxed)
            {
                Ok(_) => return true,
                Err(now) => seen = now,
            }
        }
    }

    /// Releases `n`, clamping at 0; false when `n` exceeded what was charged.
    fn release(&self, n: u64) -> bool {
        let mut seen = self.used.load(Ordering::Relaxed);
        loop {
            let (next, exact) = release_step(seen, n);
            match self
                .used
                .compare_exchange(seen, next, Ordering::AcqRel, Ordering::Relaxed)
            {
                Ok(_) => return exact,
                Err(now) => seen = now,
            }
        }
    }
}

/// The process-wide byte pool, shared by every pane and screen.
#[derive(Debug)]
pub struct GraphicsPool {
    used: AtomicCounter,
    limit: u64,
    generation: AtomicU64,
    accounting_errors: AtomicU64,
    refusals: AtomicU64,
}

impl GraphicsPool {
    /// A pool of `limit` bytes.
    pub fn new(limit: u64) -> Arc<GraphicsPool> {
        Arc::new(GraphicsPool {
            used: AtomicCounter::new(),
            limit,
            generation: AtomicU64::new(0),
            accounting_errors: AtomicU64::new(0),
            refusals: AtomicU64::new(0),
        })
    }

    /// The pool size.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Bytes charged by every live lease of every pane.
    pub fn used(&self) -> u64 {
        self.used.get()
    }

    /// Releases of more than was charged: a tripwire the host logs and tests assert is 0.
    pub fn accounting_errors(&self) -> u64 {
        self.accounting_errors.load(Ordering::Relaxed)
    }

    /// Charges refused (`ENOSPC`) since the pool was created; the host logs a line per refusal.
    pub fn refusals(&self) -> u64 {
        self.refusals.load(Ordering::Relaxed)
    }

    /// A process-wide generation: strictly increasing, never 0, never reused.
    pub fn next_generation(&self) -> u64 {
        self.generation
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1)
    }

    fn note_error(&self) {
        self.accounting_errors.fetch_add(1, Ordering::Relaxed);
    }

    fn note_refusal(&self) {
        self.refusals.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct ScreenCounters {
    used: AtomicCounter,
    limit: AtomicU64,
}

impl ScreenCounters {
    fn new(limit: u64) -> ScreenCounters {
        ScreenCounters {
            used: AtomicCounter::new(),
            limit: AtomicU64::new(limit),
        }
    }
}

/// The shared counters of one pane: both screens and the in-flight uploads across them, so
/// a per-pane cap holds across the alternate screen.
#[derive(Debug)]
pub struct PaneShare {
    in_flight: AtomicCounter,
    primary: ScreenCounters,
    alternate: ScreenCounters,
    in_flight_limit: u64,
    transfer_limit: u64,
}

impl PaneShare {
    /// A share with the screen, in-flight and per-transfer limits of `limits`.
    pub fn new(limits: &GraphicsLimits) -> Arc<PaneShare> {
        Arc::new(PaneShare {
            in_flight: AtomicCounter::new(),
            primary: ScreenCounters::new(limits.screen_bytes()),
            alternate: ScreenCounters::new(limits.screen_bytes()),
            in_flight_limit: limits.in_flight_bytes(),
            transfer_limit: limits.loading_bytes(),
        })
    }

    fn screen(&self, slot: ScreenKey) -> &ScreenCounters {
        match slot {
            ScreenKey::Primary => &self.primary,
            ScreenKey::Alternate => &self.alternate,
        }
    }

    /// Bytes of unfinished transfers of this pane, both screens together.
    pub fn in_flight(&self) -> u64 {
        self.in_flight.get()
    }

    /// Bytes charged to one screen.
    pub fn screen_used(&self, slot: ScreenKey) -> u64 {
        self.screen(slot).used.get()
    }

    /// The current limit of one screen.
    pub fn screen_limit(&self, slot: ScreenKey) -> u64 {
        self.screen(slot).limit.load(Ordering::Relaxed)
    }

    /// Changes a screen's limit. Lowering it below the current use refuses new charges until
    /// the store evicts; 0 refuses everything.
    pub fn set_screen_limit(&self, slot: ScreenKey, bytes: u64) {
        self.screen(slot).limit.store(bytes, Ordering::Relaxed);
    }
}

/// What a charge pays for. It decides which caps apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeKind {
    /// Pixels of an image or of an animation frame.
    Pixels,
    /// A placement (the fixed per-object charge).
    Placement,
    /// Staging and loading bytes of one transfer: in flight, capped per transfer.
    Upload,
    /// The input of a decode job: in flight.
    DecodeInput,
    /// The output reserved for a decode: not in flight (a 64 Mpx PNG reserves more than the
    /// in-flight cap).
    DecodeOutput,
    /// A file read's buffer: in flight.
    FileRead,
    /// A whole new frame copied before an edit.
    FrameCopy,
}

impl ChargeKind {
    /// Whether the charge is a whole transfer's bytes, which one transfer may not hold above its cap
    /// whichever medium they came by.
    const fn is_transfer(self) -> bool {
        matches!(
            self,
            ChargeKind::Upload | ChargeKind::DecodeInput | ChargeKind::FileRead
        )
    }

    const fn is_in_flight(self) -> bool {
        matches!(
            self,
            ChargeKind::Upload | ChargeKind::DecodeInput | ChargeKind::FileRead
        )
    }
}

/// Why a charge was refused. Both reply `ENOSPC` to the program, silently otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refused {
    /// It cannot fit even an empty budget; nothing was evicted.
    TooBig,
    /// It does not fit now and nothing more of this pane can be evicted.
    Full,
}

/// Why one attempt to add bytes to a lease failed.
enum Short {
    InFlight,
    Screen,
    Pool,
}

/// RAII charge on the pool, the pane and one screen. Travels with the bytes it pays for:
/// dropping it, wherever that happens, gives them back.
#[derive(Debug)]
pub struct Lease {
    pool: Arc<GraphicsPool>,
    pane: Arc<PaneShare>,
    screen: ScreenKey,
    kind: ChargeKind,
    bytes: u64,
    in_flight: bool,
}

impl Lease {
    fn empty(
        pool: &Arc<GraphicsPool>,
        pane: &Arc<PaneShare>,
        screen: ScreenKey,
        kind: ChargeKind,
    ) -> Lease {
        Lease {
            pool: Arc::clone(pool),
            pane: Arc::clone(pane),
            screen,
            kind,
            bytes: 0,
            in_flight: kind.is_in_flight(),
        }
    }

    /// Bytes this lease holds.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// What the lease pays for.
    pub fn kind(&self) -> ChargeKind {
        self.kind
    }

    /// The screen it is charged to.
    pub fn screen(&self) -> ScreenKey {
        self.screen
    }

    /// Whether it still counts against the pane's in-flight cap.
    pub fn is_in_flight(&self) -> bool {
        self.in_flight
    }

    /// Gives back everything above `bytes` (the exact decoded length of a payload charged by
    /// its upper bound). Never grows a lease.
    pub fn shrink_to(&mut self, bytes: u64) {
        let keep = bytes.min(self.bytes);
        let freed = self.bytes.saturating_sub(keep);
        self.give_back(freed);
        self.bytes = keep;
    }

    /// Moves up to `n` bytes into a new lease of the same kind; the totals do not change.
    pub fn split_off(&mut self, n: u64) -> Lease {
        let part = n.min(self.bytes);
        self.bytes = self.bytes.saturating_sub(part);
        Lease {
            pool: Arc::clone(&self.pool),
            pane: Arc::clone(&self.pane),
            screen: self.screen,
            kind: self.kind,
            bytes: part,
            in_flight: self.in_flight,
        }
    }

    /// Ends the in-flight status: the transfer became a stored image. The screen and pool
    /// charges stay.
    pub fn settle(&mut self) {
        if self.in_flight {
            if !self.pane.in_flight.release(self.bytes) {
                self.pool.note_error();
            }
            self.in_flight = false;
        }
    }

    fn try_add(&mut self, extra: u64) -> Result<(), Short> {
        let screen = self.pane.screen(self.screen);
        if self.in_flight && !self.pane.in_flight.charge(self.pane.in_flight_limit, extra) {
            return Err(Short::InFlight);
        }
        if !screen
            .used
            .charge(screen.limit.load(Ordering::Relaxed), extra)
        {
            self.undo_in_flight(extra);
            return Err(Short::Screen);
        }
        if !self.pool.used.charge(self.pool.limit, extra) {
            screen.used.release(extra);
            self.undo_in_flight(extra);
            return Err(Short::Pool);
        }
        self.bytes = self.bytes.saturating_add(extra);
        Ok(())
    }

    fn undo_in_flight(&self, n: u64) {
        if self.in_flight {
            self.pane.in_flight.release(n);
        }
    }

    fn give_back(&self, n: u64) {
        if n == 0 {
            return;
        }
        if !self.pool.used.release(n) {
            self.pool.note_error();
        }
        if !self.pane.screen(self.screen).used.release(n) {
            self.pool.note_error();
        }
        if self.in_flight && !self.pane.in_flight.release(n) {
            self.pool.note_error();
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.give_back(self.bytes);
    }
}

/// A pixel buffer and the lease that pays for it; dropping the buffer, in the renderer or
/// anywhere, releases the bytes.
#[derive(Debug)]
pub struct PixelBuf {
    /// The pixels, RGBA8.
    pub bytes: Box<[u8]>,
    _lease: Lease,
}

/// A buffer larger than the lease that was meant to pay for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Underpaid;

impl PixelBuf {
    /// Pairs `bytes` with `lease`; refuses (and releases the lease) when the lease holds fewer
    /// bytes than the buffer's length.
    pub fn new(bytes: Box<[u8]>, lease: Lease) -> Result<PixelBuf, Underpaid> {
        if (bytes.len() as u64) > lease.bytes {
            return Err(Underpaid);
        }
        Ok(PixelBuf {
            bytes,
            _lease: lease,
        })
    }

    /// Bytes the lease holds (at least the buffer's length).
    pub fn lease_bytes(&self) -> u64 {
        self._lease.bytes
    }
}

/// Frees one image of the pane when a charge needs room, returning the bytes it accounted.
/// The store plan implements this over a graphics state and its anchor sink; the order in
/// which images go (unplaced before placed) is its rule.
pub trait Evictor {
    /// Evicts one image, or `None` when nothing evictable is left. The bytes are freed when the
    /// image's last `Arc` drops, which may be later (the renderer may still hold the buffer).
    fn evict_one(&mut self) -> Option<u64>;

    /// Bytes `evict_one` could still free, summed over every evictable image. The charger
    /// evicts only when this can cover what a charge is missing.
    fn evictable_bytes(&self) -> u64;
}

/// An evictor with nothing to evict.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoEvictor;

impl Evictor for NoEvictor {
    fn evict_one(&mut self) -> Option<u64> {
        None
    }

    fn evictable_bytes(&self) -> u64 {
        0
    }
}

/// The only way to obtain a [`Lease`]. A charge that does not fit evicts, in this order, the
/// inactive screen's images and then the active screen's, until it fits or nothing is left.
pub struct Charger<'a> {
    pool: &'a Arc<GraphicsPool>,
    pane: &'a Arc<PaneShare>,
    screen: ScreenKey,
    active: &'a mut dyn Evictor,
    inactive: Option<&'a mut dyn Evictor>,
    evictions: u64,
}

impl<'a> Charger<'a> {
    /// A charger for one pane's `screen`. `inactive` is the other screen's evictor, if it
    /// holds anything.
    pub fn new(
        pool: &'a Arc<GraphicsPool>,
        pane: &'a Arc<PaneShare>,
        screen: ScreenKey,
        active: &'a mut dyn Evictor,
        inactive: Option<&'a mut dyn Evictor>,
    ) -> Charger<'a> {
        Charger {
            pool,
            pane,
            screen,
            active,
            inactive,
            evictions: 0,
        }
    }

    /// Images evicted by this charger so far.
    pub fn evictions(&self) -> u64 {
        self.evictions
    }

    /// A new lease of `n` bytes of `kind`, evicting as needed.
    pub fn charge(&mut self, n: u64, kind: ChargeKind) -> Result<Lease, Refused> {
        let mut lease = Lease::empty(self.pool, self.pane, self.screen, kind);
        self.grow(&mut lease, n)?;
        Ok(lease)
    }

    /// Adds `extra` bytes to `lease` (a growing staging area), evicting as needed. On a
    /// refusal the lease keeps what it had. The lease must come from this charger's pane and
    /// screen.
    pub fn grow(&mut self, lease: &mut Lease, extra: u64) -> Result<(), Refused> {
        let same = Arc::ptr_eq(&lease.pool, self.pool)
            && Arc::ptr_eq(&lease.pane, self.pane)
            && lease.screen == self.screen;
        if !same {
            // A lease of another pane or screen is a caller bug, not a budget refusal.
            self.pool.note_error();
            return Err(Refused::TooBig);
        }
        let total = lease.bytes.saturating_add(extra);
        if self.too_big(total, lease) {
            self.pool.note_refusal();
            return Err(Refused::TooBig);
        }
        loop {
            match lease.try_add(extra) {
                Ok(()) => return Ok(()),
                Err(Short::InFlight) => {
                    self.pool.note_refusal();
                    return Err(Refused::Full);
                }
                Err(short @ (Short::Screen | Short::Pool)) => {
                    if self.evictable_for(&short) < self.deficit(&short, extra) || !self.evict_one()
                    {
                        self.pool.note_refusal();
                        return Err(Refused::Full);
                    }
                }
            }
        }
    }

    /// Bytes the charge is missing under the budget that refused it.
    fn deficit(&self, short: &Short, extra: u64) -> u64 {
        let free = match short {
            Short::Pool => self.pool.limit.saturating_sub(self.pool.used.get()),
            _ => {
                let screen = self.pane.screen(self.screen);
                screen
                    .limit
                    .load(Ordering::Relaxed)
                    .saturating_sub(screen.used.get())
            }
        };
        extra.saturating_sub(free)
    }

    /// Bytes this pane's evictors can free for the budget that refused the charge: a screen
    /// limit only counts the active screen, the pool counts both.
    fn evictable_for(&self, short: &Short) -> u64 {
        let active = self.active.evictable_bytes();
        match short {
            Short::Pool => active.saturating_add(
                self.inactive
                    .as_deref()
                    .map_or(0, |other| other.evictable_bytes()),
            ),
            _ => active,
        }
    }

    fn too_big(&self, total: u64, lease: &Lease) -> bool {
        total > self.pool.limit
            || total > self.pane.screen_limit(self.screen)
            || (lease.in_flight && total > self.pane.in_flight_limit)
            || (lease.kind.is_transfer() && total > self.pane.transfer_limit)
    }

    fn evict_one(&mut self) -> bool {
        if let Some(other) = self.inactive.as_deref_mut() {
            if other.evict_one().is_some() {
                self.evictions = self.evictions.saturating_add(1);
                return true;
            }
        }
        if self.active.evict_one().is_some() {
            self.evictions = self.evictions.saturating_add(1);
            return true;
        }
        false
    }
}

/// Unit costs of inline work, from the spec's table; the loader plan calibrates them once
/// from measured instruction counts.
pub mod cost {
    /// Alpha-blending one pixel (about 118 instructions; the speed gate holds it to 25 per unit).
    pub const BLEND_PIXEL: u64 = 5;
    /// Copying one pixel (4 bytes).
    pub const COPY_PIXEL: u64 = 1;
    /// Widening one pixel to RGBA.
    pub const WIDEN_PIXEL: u64 = 1;
    /// One anchor, placement, probe or subtree node.
    pub const NODE: u64 = 64;
    /// One `index()` of the cursor rule.
    pub const INDEX_STEP: u64 = 64;
}

/// A deterministic token bucket paying for inline graphics work. Its credit is a pure
/// function of the APC bytes consumed so far, so results never depend on how the host split
/// the PTY bytes into `feed` calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkMeter {
    credit: u64,
    cap: u64,
    per_byte: u64,
    frame_credit: u64,
    frame_cap: u64,
    frame_per_byte: u64,
}

impl WorkMeter {
    /// A meter holding the burst credit of `limits`.
    pub fn new(limits: &GraphicsLimits) -> WorkMeter {
        WorkMeter {
            credit: limits.work_burst(),
            cap: limits.work_cap(),
            per_byte: limits.work_per_byte(),
            frame_credit: limits.frame_work_burst(),
            frame_cap: limits.frame_work_cap(),
            frame_per_byte: limits.frame_work_per_byte(),
        }
    }

    /// Credit available now.
    pub const fn credit(&self) -> u64 {
        self.credit
    }

    /// Earns credit for `n` APC bytes (called per `Data` slice; the sum is slice-independent).
    pub fn on_apc_bytes(&mut self, n: u64) {
        self.credit = self
            .credit
            .saturating_add(n.saturating_mul(self.per_byte))
            .min(self.cap);
        self.earn_frame(n);
    }

    /// Earns frame-work credit for `n` bytes the program sent or a file medium read.
    pub fn earn_frame(&mut self, n: u64) {
        self.frame_credit = self
            .frame_credit
            .saturating_add(n.saturating_mul(self.frame_per_byte))
            .min(self.frame_cap);
    }

    /// Frame-work credit available now.
    pub const fn frame_credit(&self) -> u64 {
        self.frame_credit
    }

    /// Pays `units` of the main credit and `frame_units` of the frame-work pool together; false
    /// (and nothing is paid) when either is short.
    pub fn spend_frame(&mut self, units: u64, frame_units: u64) -> bool {
        match (
            self.credit.checked_sub(units),
            self.frame_credit.checked_sub(frame_units),
        ) {
            (Some(rest), Some(frame_rest)) => {
                self.credit = rest;
                self.frame_credit = frame_rest;
                true
            }
            _ => false,
        }
    }

    /// Pays `units`; false (and nothing is paid) when the credit is short.
    pub fn spend(&mut self, units: u64) -> bool {
        match self.credit.checked_sub(units) {
            Some(rest) => {
                self.credit = rest;
                true
            }
            None => false,
        }
    }

    /// Pays `units` for work that must not be refused (removals), drawing the credit down to 0;
    /// the debt is forgiven.
    pub fn spend_unrefusable(&mut self, units: u64) {
        self.credit = self.credit.saturating_sub(units);
    }
}

impl Lease {
    /// Whether this lease was charged on `pool` and `pane`. The loader checks the lease of an
    /// answer against the budget it issued the job from.
    pub fn belongs_to(&self, pool: &Arc<GraphicsPool>, pane: &Arc<PaneShare>) -> bool {
        Arc::ptr_eq(&self.pool, pool) && Arc::ptr_eq(&self.pane, pane)
    }
}

impl PixelBuf {
    /// Whether the buffer's lease was charged on `pool` and `pane`.
    pub fn belongs_to(&self, pool: &Arc<GraphicsPool>, pane: &Arc<PaneShare>) -> bool {
        self._lease.belongs_to(pool, pane)
    }

    /// What the buffer's lease pays for.
    pub fn lease_kind(&self) -> ChargeKind {
        self._lease.kind()
    }

    /// The screen the buffer's lease is charged to.
    pub fn lease_screen(&self) -> ScreenKey {
        self._lease.screen()
    }
}
