//! The graphics owner: both screens' Kitty states, the APC machine, the work meter, and the bridge from the
//! printer's [`GraphicsHook`] to the store's region, erase and release calls.

use super::port::TermPort;
use crate::engine::scroll::{DisplayErase, GraphicsHook, RegionScroll, ScrollCause};
use crate::graphics::animation::tick::TickOutcome;
use crate::graphics::budget::WorkMeter;
use crate::graphics::display::region::ScrollPlan;
use crate::graphics::request::FileMediums;
use crate::graphics::store::port::AnchorEvent;
use crate::graphics::store::{GraphicsConfig, GraphicsState};
use crate::graphics::streams::KittyStreams;
use crate::storage::{Region, Screen, ScreenKey, ScreenSet, ScrollReport};

/// Index of a screen's state in [`Graphics::states`].
pub(crate) const fn slot(key: ScreenKey) -> usize {
    match key {
        ScreenKey::Primary => 0,
        ScreenKey::Alternate => 1,
    }
}

/// The other screen.
#[allow(dead_code)] // read by tests and the harness rig only
pub(crate) const fn other(key: ScreenKey) -> ScreenKey {
    match key {
        ScreenKey::Primary => ScreenKey::Alternate,
        ScreenKey::Alternate => ScreenKey::Primary,
    }
}

/// Owns everything Kitty graphics needs and implements the printer's seam over it. With graphics off
/// (`states` are `None`) every hook does nothing.
pub(crate) struct Graphics {
    /// One state per screen (`slot`), `None` when graphics are off.
    pub(crate) states: [Option<GraphicsState>; 2],
    pub(crate) streams: KittyStreams,
    /// Scroll-work credit, earned by the bytes of each feed call.
    pub(crate) meter: WorkMeter,
    plan: Option<ScrollPlan>,
    pub(crate) cell_px: (u32, u32),
    pub(crate) mediums: FileMediums,
    pub(crate) config: Option<GraphicsConfig>,
    /// Cursor-only port calls seen on term-less ports; a test pins it at 0.
    pub(crate) unreachable: u32,
    /// Fixed placements the last region scroll looked at.
    pub(crate) last_visited: u32,
}

impl Graphics {
    /// Whether no scroll plan is held between the two halves of a region scroll.
    #[cfg(test)]
    pub(crate) fn plan_is_none(&self) -> bool {
        self.plan.is_none()
    }

    /// Graphics off: no state, hooks do nothing and a `G` stream is skipped.
    pub(crate) fn off() -> Graphics {
        let limits = crate::graphics::limits::GraphicsLimits::default();
        Graphics {
            states: [None, None],
            streams: KittyStreams::new(&limits),
            meter: WorkMeter::new(&limits),
            plan: None,
            cell_px: (0, 0),
            mediums: FileMediums::Off,
            config: None,
            unreachable: 0,
            last_visited: 0,
        }
    }

    /// Graphics on for the pane `config` describes.
    pub(crate) fn new(config: GraphicsConfig, mediums: FileMediums) -> Graphics {
        Graphics {
            states: [
                Some(GraphicsState::new(&config, ScreenKey::Primary)),
                Some(GraphicsState::new(&config, ScreenKey::Alternate)),
            ],
            streams: KittyStreams::new(&config.limits),
            meter: WorkMeter::new(&config.limits),
            plan: None,
            cell_px: (0, 0),
            mediums,
            config: Some(config),
            unreachable: 0,
            last_visited: 0,
        }
    }

    /// Whether Kitty graphics are on.
    pub(crate) fn is_on(&self) -> bool {
        self.config.is_some()
    }

    /// Starts a feed of `n` bytes: they earn the scroll-work meter and age loading transfers. The
    /// loader's own credit is earned by the APC bytes it consumes, not here.
    pub(crate) fn on_feed_bytes(&mut self, n: u64) {
        if self.config.is_none() {
            return;
        }
        self.meter.on_apc_bytes(n);
        for state in self.states.iter_mut().flatten() {
            state.note_input(n);
        }
    }

    /// A feed stopped with `n` bytes unconsumed (a suspending request): they will be fed again.
    pub(crate) fn on_feed_unconsumed(&mut self, n: u64) {
        for state in self.states.iter_mut().flatten() {
            state.forget_input(n);
        }
    }

    /// The animation tick of `key`'s state; a no-op outcome while graphics are off.
    pub(crate) fn tick(&mut self, key: ScreenKey, now_ms: u64) -> TickOutcome {
        match self.states.get_mut(slot(key)).and_then(Option::as_mut) {
            Some(state) => state.tick(now_ms),
            None => TickOutcome {
                advanced: false,
                next_ms: None,
                generation: 0,
            },
        }
    }

    /// Hands `key`'s anchor events to that screen's own store; what it does not own stays in `events`.
    pub(crate) fn route_anchor_events(
        &mut self,
        key: ScreenKey,
        events: &mut Vec<AnchorEvent>,
        screen: &mut Screen,
    ) {
        let Some(state) = self.states.get_mut(slot(key)).and_then(Option::as_mut) else {
            return;
        };
        let region = Region::full(screen.size());
        let mut port = TermPort::rows(screen, self.cell_px, region);
        state.on_anchor_events(events, &mut port);
        self.unreachable = self.unreachable.saturating_add(port.unreachable);
    }

    /// Drops every unfinished chunked transfer (a foreground change).
    pub(crate) fn abort_loads(&mut self) {
        self.streams.reset();
        for state in self.states.iter_mut().flatten() {
            state.abort_load();
        }
    }

    /// Sets each screen's byte limit; 0 clears and disables.
    pub(crate) fn set_limit(&mut self, bytes: u64, screens: &mut ScreenSet) {
        for key in [ScreenKey::Primary, ScreenKey::Alternate] {
            let Some(state) = self.states.get_mut(slot(key)).and_then(Option::as_mut) else {
                continue;
            };
            let screen = screens.get_mut(key);
            let region = Region::full(screen.size());
            let mut port = TermPort::rows(screen, self.cell_px, region);
            state.set_limit(bytes, &mut port);
        }
    }

    /// RIS: every image and placement goes, loads are aborted (pending requests were cancelled first).
    pub(crate) fn reset(&mut self, screens: &mut ScreenSet) {
        self.streams.reset();
        self.plan = None;
        for key in [ScreenKey::Primary, ScreenKey::Alternate] {
            let Some(state) = self.states.get_mut(slot(key)).and_then(Option::as_mut) else {
                continue;
            };
            let screen = screens.get_mut(key);
            let region = Region::full(screen.size());
            let mut port = TermPort::rows(screen, self.cell_px, region);
            let _ = state.reset(&mut port);
        }
    }
}

impl GraphicsHook for Graphics {
    fn before_region_scroll(&mut self, screen: &mut Screen, scroll: &RegionScroll) {
        // libghostty adjusts images for IND, RI, SU and SD only.
        if matches!(
            scroll.cause,
            ScrollCause::InsertLines | ScrollCause::DeleteLines
        ) {
            return;
        }
        let Some(state) = self
            .states
            .get_mut(slot(screen.key()))
            .and_then(Option::as_mut)
        else {
            return;
        };
        let mut port = TermPort::rows(screen, self.cell_px, scroll.region);
        let plan = state.before_region_scroll(
            &mut port,
            scroll.region,
            i32::from(scroll.delta),
            &mut self.meter,
        );
        self.unreachable = self.unreachable.saturating_add(port.unreachable);
        self.last_visited = plan.visited();
        self.plan = Some(plan);
    }

    fn after_region_scroll(&mut self, screen: &mut Screen, report: &ScrollReport) {
        let Some(plan) = self.plan.take() else {
            return;
        };
        let Some(state) = self
            .states
            .get_mut(slot(screen.key()))
            .and_then(Option::as_mut)
        else {
            return;
        };
        let mut port = TermPort::rows(screen, self.cell_px, report.region);
        state.after_region_scroll(&mut port, plan);
        self.unreachable = self.unreachable.saturating_add(port.unreachable);
    }

    fn display_erased(&mut self, screen: &mut Screen, _erase: DisplayErase) {
        let Some(state) = self
            .states
            .get_mut(slot(screen.key()))
            .and_then(Option::as_mut)
        else {
            return;
        };
        let region = Region::full(screen.size());
        let mut port = TermPort::rows(screen, self.cell_px, region);
        state.erase_display(&mut port);
        self.unreachable = self.unreachable.saturating_add(port.unreachable);
    }

    fn screen_left(&mut self, key: ScreenKey) {
        if let Some(state) = self.states.get_mut(slot(key)).and_then(Option::as_mut) {
            state.abort_load();
        }
    }

    fn alternate_released(&mut self, screen: &mut Screen) {
        let Some(state) = self
            .states
            .get_mut(slot(ScreenKey::Alternate))
            .and_then(Option::as_mut)
        else {
            return;
        };
        let region = Region::full(screen.size());
        let mut port = TermPort::rows(screen, self.cell_px, region);
        let cancelled = state.release_all(&mut port);
        // A pending request is cancelled by the feed loop's stop before any switch can reach here.
        debug_assert!(cancelled.is_none());
        self.unreachable = self.unreachable.saturating_add(port.unreachable);
    }

    fn graphics(&mut self) -> Option<&mut Graphics> {
        Some(self)
    }
}
