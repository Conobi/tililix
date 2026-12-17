//! Animation of Kitty images: the frame list, the clock and the counters. `Animation` is a
//! pure state machine; the store glue lives in the sibling modules.

use std::collections::BTreeSet;

use crate::graphics::budget::{ChargeKind, Charger, GraphicsPool, NoEvictor, PaneShare, PixelBuf};
use crate::graphics::kernels::pixel_charge;
use crate::graphics::limits::GraphicsLimits;
use crate::graphics::placement::ImageId;
use crate::storage::ScreenKey;
use crate::sync::Arc;

pub(crate) mod control;
pub(crate) mod frames;
pub(crate) mod tick;

pub use tick::TickOutcome;

/// Gap of a frame created without `z`, in ms.
pub const DEFAULT_GAP_MS: u32 = 40;

/// What the clock does with the frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    /// Shows the current frame forever.
    Stopped,
    /// Runs to the last frame and waits for more frames instead of wrapping.
    Loading,
    /// Runs and wraps.
    Running,
}

/// One frame: a full RGBA buffer and how long it shows.
#[derive(Debug)]
pub struct Frame {
    /// Pixels; shared with `Image.data` while this frame is shown.
    pub buf: Arc<PixelBuf>,
    /// Milliseconds; 0 is gapless (never shown by the clock).
    pub gap_ms: u32,
}

/// What one clock step did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// The shown frame changed.
    pub moved: bool,
    /// Absolute time of the next change, if the clock is running.
    pub next_at: Option<u64>,
}

impl Step {
    const IDLE: Step = Step {
        moved: false,
        next_at: None,
    };
}

/// The frames of one image and the clock that walks them. Frame 1 is `frames[0]`.
#[derive(Debug)]
pub struct Animation {
    pub(crate) frames: Vec<Frame>,
    current: usize,
    state: PlayState,
    max_loops: u32,
    current_loop: u32,
    shown_at: Option<u64>,
    total_ms: u64,
    displayable: BTreeSet<usize>,
}

impl Animation {
    /// An animation of one frame, the image's own pixels, stopped. The root frame is gapless
    /// (gap 0, skipped by the clock) until `a=a,r=1,z=N` gives it one, as in libghostty.
    pub fn new(root: Arc<PixelBuf>) -> Animation {
        let mut a = Animation {
            frames: vec![Frame {
                buf: root,
                gap_ms: 0,
            }],
            current: 0,
            state: PlayState::Stopped,
            max_loops: 0,
            current_loop: 0,
            shown_at: None,
            total_ms: 0,
            displayable: BTreeSet::new(),
        };
        a.reindex();
        a
    }

    /// Number of frames, the root included.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether there is no frame (never true for a stored animation).
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Index of the shown frame (0 is frame 1).
    pub fn current(&self) -> usize {
        self.current
    }

    /// Play state.
    pub fn state(&self) -> PlayState {
        self.state
    }

    /// A play command: leaving the stopped state restarts the gap timer, and every command
    /// resets the loop counter (as libghostty's `controlAnimation` does).
    pub fn set_state(&mut self, s: PlayState) {
        if self.state == PlayState::Stopped && s != PlayState::Stopped {
            self.shown_at = None;
        }
        self.current_loop = 0;
        self.state = s;
    }

    /// Loops to play after the first pass; 0 loops forever.
    pub fn set_max_loops(&mut self, n: u32) {
        self.max_loops = n;
    }

    /// Restarts the display timer of the shown frame.
    pub fn restart(&mut self) {
        self.shown_at = None;
    }

    /// Shows frame `i` (clamped to the last one) and restarts its timer.
    pub fn set_current(&mut self, i: usize) {
        self.current = i.min(self.frames.len().saturating_sub(1));
        self.shown_at = None;
    }

    /// Rebuilds the derived sums after any change of gaps or frame count.
    pub fn reindex(&mut self) {
        self.total_ms = self.frames.iter().map(|f| u64::from(f.gap_ms)).sum();
        self.displayable = self
            .frames
            .iter()
            .enumerate()
            .filter(|(_, f)| f.gap_ms > 0)
            .map(|(i, _)| i)
            .collect();
    }

    /// Sum of all gaps, ms.
    pub fn total_ms(&self) -> u64 {
        self.total_ms
    }

    /// Sets the gap of frame `i` from a wire `z`: positive is ms, negative is gapless.
    pub fn set_gap(&mut self, i: usize, z: i32) {
        self.set_gap_ms(i, u32::try_from(z).unwrap_or(0));
    }

    /// Sets the gap of frame `i` in ms, adjusting the derived sums in O(log frames).
    pub fn set_gap_ms(&mut self, i: usize, ms: u32) {
        let Some(f) = self.frames.get_mut(i) else {
            return;
        };
        let old = std::mem::replace(&mut f.gap_ms, ms);
        self.total_ms = self
            .total_ms
            .saturating_sub(u64::from(old))
            .saturating_add(u64::from(ms));
        if ms == 0 {
            self.displayable.remove(&i);
        } else {
            self.displayable.insert(i);
        }
    }

    /// Appends a frame, adjusting the derived sums in O(log frames); returns its index.
    pub fn push(&mut self, frame: Frame) -> usize {
        let i = self.frames.len();
        self.frames.push(frame);
        let ms = self.frames.get(i).map_or(0, |f| f.gap_ms);
        if ms > 0 {
            self.displayable.insert(i);
        }
        self.total_ms = self.total_ms.saturating_add(u64::from(ms));
        i
    }

    /// The shown index drops by one because a frame before it was removed.
    pub fn shift_current_down(&mut self) {
        self.current = self.current.saturating_sub(1);
    }

    /// Whether the clock may stop on frame `i`.
    pub fn is_displayable(&self, i: usize) -> bool {
        self.displayable.contains(&i)
    }

    fn gap(&self, i: usize) -> u64 {
        self.frames.get(i).map_or(0, |f| u64::from(f.gap_ms))
    }

    /// Moves to the next displayable frame, stamping `t` as its start. `None` when the clock
    /// parks (loading at the end, loop budget spent, nothing displayable).
    fn move_on(&mut self, t: u64) -> Option<bool> {
        let next = match self
            .displayable
            .range(self.current.saturating_add(1)..)
            .next()
        {
            Some(&i) => i,
            None => {
                if self.state == PlayState::Loading {
                    return None;
                }
                self.current_loop = self.current_loop.saturating_add(1);
                if self.max_loops > 0 && self.current_loop >= self.max_loops {
                    return None;
                }
                *self.displayable.iter().next()?
            }
        };
        let moved = next != self.current;
        self.current = next;
        self.shown_at = Some(t);
        Some(moved)
    }

    /// One clock step at `now` (ms). At most one frame change; the first call only anchors.
    pub fn step(&mut self, now: u64) -> Step {
        let spent = self.max_loops > 0 && self.current_loop >= self.max_loops;
        if self.state == PlayState::Stopped || self.frames.len() < 2 || self.total_ms == 0 || spent
        {
            return Step::IDLE;
        }
        let at = match self.shown_at {
            Some(t) if t <= now => t,
            _ => {
                self.shown_at = Some(now);
                now
            }
        };
        let due = at.saturating_add(self.gap(self.current));
        if due > now {
            return Step {
                moved: false,
                next_at: Some(due),
            };
        }
        match self.move_on(now) {
            None => Step::IDLE,
            Some(moved) => Step {
                moved,
                next_at: Some(now.saturating_add(self.gap(self.current))),
            },
        }
    }

    /// Brings the clock to `now` as if it had run every millisecond since it was anchored,
    /// in O(frames): whole laps are skipped by arithmetic (a finite loop budget keeps its
    /// last lap for the stepwise walk). True when the shown frame changed.
    pub fn catch_up(&mut self, now: u64) -> bool {
        if self.state == PlayState::Stopped || self.frames.len() < 2 || self.total_ms == 0 {
            return false;
        }
        let Some(mut at) = self.shown_at else {
            self.shown_at = Some(now);
            return false;
        };
        if at > now {
            self.shown_at = Some(now);
            return false;
        }
        let before = self.current;
        let first = self.displayable.iter().next().copied();
        let mut guard = self.frames.len().saturating_mul(2).saturating_add(4);
        while guard > 0 {
            guard = guard.saturating_sub(1);
            if self.max_loops > 0 && self.current_loop >= self.max_loops {
                break;
            }
            if Some(self.current) == first && self.state == PlayState::Running {
                let laps = now
                    .saturating_sub(at)
                    .checked_div(self.total_ms)
                    .unwrap_or(0);
                let spare = if self.max_loops > 0 {
                    u64::from(
                        self.max_loops
                            .saturating_sub(self.current_loop)
                            .saturating_sub(1),
                    )
                } else {
                    u64::MAX
                };
                let skip = laps.min(spare);
                if skip > 0 {
                    at = at.saturating_add(skip.saturating_mul(self.total_ms));
                    self.current_loop = self
                        .current_loop
                        .saturating_add(u32::try_from(skip).unwrap_or(u32::MAX));
                    self.shown_at = Some(at);
                }
            }
            let due = at.saturating_add(self.gap(self.current));
            if due > now {
                break;
            }
            match self.move_on(due) {
                Some(_) => at = due,
                None => break,
            }
        }
        self.current != before
    }

    /// An animation of one-pixel frames with these gaps, stopped and anchored nowhere.
    #[doc(hidden)]
    #[allow(clippy::expect_used)] // test fixture, never fed by program input
    pub fn for_tests(gaps: &[u32]) -> Animation {
        let limits = GraphicsLimits::tiny();
        let pool = GraphicsPool::new(1 << 24);
        let pane = PaneShare::new(&limits);
        let mut frames = Vec::new();
        for &gap_ms in gaps {
            let mut none = NoEvictor;
            let mut charger = Charger::new(&pool, &pane, ScreenKey::Primary, &mut none, None);
            let lease = charger
                .charge(pixel_charge(1, 1), ChargeKind::Pixels)
                .expect("the test pool holds a pixel");
            let pixels = PixelBuf::new(vec![0_u8; 4].into_boxed_slice(), lease).expect("paid");
            frames.push(Frame {
                buf: Arc::new(pixels),
                gap_ms,
            });
        }
        let mut a = Animation {
            frames,
            current: 0,
            state: PlayState::Stopped,
            max_loops: 0,
            current_loop: 0,
            shown_at: None,
            total_ms: 0,
            displayable: BTreeSet::new(),
        };
        a.reindex();
        a
    }
}

/// Counters for tests and gates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnimStats {
    /// Copy-on-write copies made.
    pub frame_copies: u64,
    /// Bytes those copies held.
    pub frame_copy_bytes: u64,
    /// Payloads adopted as frames without a copy.
    pub frame_moves: u64,
    /// Clock steps taken by `tick`.
    pub tick_steps: u64,
    /// Catch-ups after an image became visible.
    pub catch_ups: u64,
    /// Images left for a later call because a call's catch-up budget was spent.
    pub catch_ups_deferred: u64,
}

/// What the store keeps next to its images for animation.
#[derive(Debug, Default)]
pub struct AnimIndex {
    pub(crate) visible: BTreeSet<ImageId>,
    pub(crate) stats: AnimStats,
    pub(crate) frame_reply: Option<FrameReply>,
}

/// The frame number an `a=f` reply carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameReply {
    /// Image the frame belongs to.
    pub image: ImageId,
    /// 1-based frame number.
    pub frame: u32,
}
