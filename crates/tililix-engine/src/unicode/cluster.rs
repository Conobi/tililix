//! The streaming cluster scan: one implementation of "does this scalar join the cluster,
//! and how wide is it now", shared by the printer and by every text-level function.

use super::grapheme_break::{effect, entry, WidthEffect};
use super::props::{props, Props};

/// Highest Unicode scalar value; anything above is not a scalar and ends a cluster.
const MAX_SCALAR: u32 = 0x10_FFFF;

/// Storage's cluster caps, passed in so a scan stops where `Grid::extend_cell` would
/// refuse. Storage's values are 65 scalars (a base and 64 marks) and 260 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ClusterLimits {
    /// Most scalars in a cluster, the first included.
    pub max_scalars: usize,
    /// Most UTF-8 bytes in a cluster.
    pub max_bytes: usize,
}

impl ClusterLimits {
    /// No cap: for measuring a string that is already a stored cluster.
    pub const UNBOUNDED: ClusterLimits = ClusterLimits {
        max_scalars: usize::MAX,
        max_bytes: usize::MAX,
    };
}

/// UTF-8 length of a scalar value; a value that is not a scalar counts as four bytes.
const fn utf8_len(cp: u32) -> usize {
    if cp < 0x80 {
        1
    } else if cp < 0x800 {
        2
    } else if cp < 0x1_0000 {
        3
    } else {
        4
    }
}

/// What [`ClusterScan::push`] decided about the next scalar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScanStep {
    /// The scalar starts a new cluster. The scan is unchanged.
    Break,
    /// The scalar is not stored (a selector on a base without a variation sequence). The
    /// scan is unchanged.
    Ignore,
    /// The scalar joins the cluster; the scan advanced and the effect is what happened to
    /// the width.
    Join(WidthEffect),
    /// The scalar would pass a cap, so it is dropped. The scan is unchanged and later
    /// scalars are judged against the same cluster.
    Full,
}

/// The scan without its caps: what the hot loops of the text layer carry in registers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct ScanCore {
    prev: Props,
    /// Break-state number; 0 is the start of a cluster.
    state: u8,
    width: u8,
    scalars: usize,
    bytes: usize,
}

impl ScanCore {
    /// A cluster that so far holds `first`, whose properties the caller read.
    #[inline(always)]
    pub(super) fn start(first: u32, first_props: Props) -> ScanCore {
        ScanCore {
            prev: first_props,
            state: 0,
            width: if first <= 0xFF {
                1
            } else {
                first_props.cell_width()
            },
            scalars: 1,
            bytes: utf8_len(first),
        }
    }

    /// Cells the cluster takes now.
    #[inline(always)]
    pub(super) fn width(&self) -> u8 {
        self.width
    }

    /// Whether `cp` would still fit under both caps.
    #[inline(always)]
    pub(super) fn fits(&self, cp: u32, limits: ClusterLimits) -> bool {
        self.scalars.saturating_add(1) <= limits.max_scalars
            && self.bytes.saturating_add(utf8_len(cp)) <= limits.max_bytes
    }

    /// [`ClusterScan::push`] for a `cp` in `U+0100..=U+10FFFF` whose properties the caller
    /// already read.
    #[inline(always)]
    pub(super) fn push_with(&mut self, cp: u32, next: Props, limits: ClusterLimits) -> ScanStep {
        let entry = entry(self.state, self.prev.gb_bits(), next.gb_bits());
        if entry & 1 == 1 {
            return ScanStep::Break;
        }
        let step = effect(self.prev, cp, next);
        if step == WidthEffect::Ignore {
            return ScanStep::Ignore;
        }
        if !self.fits(cp, limits) {
            return ScanStep::Full;
        }
        self.state = entry >> 1;
        self.prev = next;
        self.scalars = self.scalars.saturating_add(1);
        self.bytes = self.bytes.saturating_add(utf8_len(cp));
        match step {
            WidthEffect::Wide => self.width = 2,
            WidthEffect::Narrow => self.width = 1,
            WidthEffect::Ignore | WidthEffect::NoChange => {}
        }
        ScanStep::Join(step)
    }

    /// [`ClusterScan::absorb`].
    pub(super) fn absorb(&mut self, cp: u32) {
        self.scalars = self.scalars.saturating_add(1);
        self.bytes = self.bytes.saturating_add(utf8_len(cp));
        if cp > MAX_SCALAR {
            return;
        }
        let next = props(cp);
        let entry = entry(self.state, self.prev.gb_bits(), next.gb_bits());
        if effect(self.prev, cp, next) != WidthEffect::Ignore {
            self.state = entry >> 1;
            self.prev = next;
        }
    }
}

/// Where a cluster stands while scalars are appended: the break state, the previous
/// scalar's properties, the width and the size against the caps. One scan per cluster.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ClusterScan {
    core: ScanCore,
    limits: ClusterLimits,
}

impl ClusterScan {
    /// A cluster that so far holds `first`; its width is the printer's for that scalar.
    pub fn start(first: u32, limits: ClusterLimits) -> ClusterScan {
        ClusterScan {
            core: ScanCore::start(first, props(first)),
            limits,
        }
    }

    /// Cells the cluster takes now.
    pub fn width(&self) -> u8 {
        self.core.width
    }

    /// Scalars counted against the cap, the first included.
    pub fn scalars(&self) -> usize {
        self.core.scalars
    }

    /// UTF-8 bytes counted against the cap.
    pub fn bytes(&self) -> usize {
        self.core.bytes
    }

    /// Offers the next scalar. A scalar up to U+00FF always breaks (the printer only
    /// joins `c > 255`), so does a value above U+10FFFF. `Break`, `Ignore` and `Full`
    /// leave the scan as it was.
    pub fn push(&mut self, cp: u32) -> ScanStep {
        if cp <= 0xFF || cp > MAX_SCALAR {
            return ScanStep::Break;
        }
        self.push_props(cp, props(cp))
    }

    /// [`ClusterScan::push`] for a `cp` in `U+0100..=U+10FFFF` whose properties (`props(cp)`) the
    /// caller already read, so the printer reads them once for the width, the break class and the scan.
    #[inline]
    pub fn push_props(&mut self, cp: u32, next: Props) -> ScanStep {
        if cp <= 0xFF || cp > MAX_SCALAR {
            return ScanStep::Break;
        }
        self.core.push_with(cp, next, self.limits)
    }

    /// Replays a scalar already stored in the cell (mode 2027 was off while its marks
    /// were attached): advances the previous scalar and the break state as `push` does on a
    /// join, without the Latin-1 gate, the result or the width; an ignored selector
    /// restores the state. The scalar is counted against the caps (saturating); it never
    /// reports `Full`. A value above U+10FFFF is only counted.
    pub fn absorb(&mut self, cp: u32) {
        self.core.absorb(cp);
    }
}

/// Whether a scalar above U+00FF with properties `next` starts a new cluster right after a cluster holding the
/// single scalar with properties `prev`: the start-state entry of the break table, exactly what a scan of one
/// scalar answers. The printer uses it when it has just stored `prev` alone in its cell.
#[inline]
#[must_use]
pub fn breaks_after_scalar(prev: Props, next: Props) -> bool {
    entry(0, prev.gb_bits(), next.gb_bits()) & 1 == 1
}

/// How much of a slice of scalars forms its first cluster.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ClusterWidth {
    /// Scalars consumed, ignored selectors included.
    pub len: usize,
    /// Cells the cluster takes.
    pub width: u8,
}

/// Ghostty's `graphemeWidth` for `u32` input, built on [`ClusterScan`] (so it keeps the
/// printer's Latin-1 gate and is unbounded). An empty slice is `{0, 0}`; a first value
/// above U+10FFFF is one cell wide and alone, and one later ends the cluster.
pub fn cluster_width(cps: &[u32]) -> ClusterWidth {
    let Some((&first, rest)) = cps.split_first() else {
        return ClusterWidth { len: 0, width: 0 };
    };
    if first > MAX_SCALAR {
        return ClusterWidth { len: 1, width: 1 };
    }
    let mut scan = ClusterScan::start(first, ClusterLimits::UNBOUNDED);
    let mut len = 1_usize;
    for &cp in rest {
        match scan.push(cp) {
            ScanStep::Break | ScanStep::Full => break,
            ScanStep::Ignore | ScanStep::Join(_) => len = len.saturating_add(1),
        }
    }
    ClusterWidth {
        len,
        width: scan.width(),
    }
}
