//! The Kitty placement list as both sides report it, reduced to what a program can observe:
//! kind, layer, depth, where it sits, how big it is and which part of the image it shows.
//! Generation numbers, charged bytes and pixel contents are outside it: they are the subjects'
//! own bookkeeping.

use std::sync::Arc;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, HostConfig, HostInfo};
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::display::geometry::Layer;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::PlacementSlot;
use tililix_engine::graphics::resolve::Kind;
use tililix_engine::graphics::store::GraphicsConfig;
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::readers::frame::{Frame, ViewRequest};
use tililix_engine::storage::Size as EngineSize;
use tililix_vt::kitty_list::{PlacementKind, PlacementLayer};
use tililix_vt::snapshot::Snapshot;
use tililix_vt::{enable_kitty_graphics, Terminal};

/// The cell size both sides use, in pixels (width, height).
pub const CELL: (u32, u32) = (10, 20);

/// Most placements a dump holds: a stream can place without bound, the list must not.
pub const MAX_PLACEMENTS: usize = 1024;

/// One placement, in the order both sides draw it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlacementDump {
    pub image: u32,
    /// 0 when the program gave none.
    pub placement: u32,
    pub kind: &'static str,
    pub layer: &'static str,
    pub z: i32,
    pub col: i32,
    pub row: i32,
    pub grid_cols: u32,
    pub grid_rows: u32,
    pub pixel_w: u32,
    pub pixel_h: u32,
    pub source: [u32; 4],
    pub cell_offset: [u32; 2],
}

/// One image a placement shows: its id, size and a hash of its RGBA pixels.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ImageDump {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: u64,
}

/// FNV-1a over `bytes`: the same on every run, which a hasher keyed per process is not.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The placements of one subject, at most [`MAX_PLACEMENTS`], and the images they show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphicsDump {
    pub placements: Vec<PlacementDump>,
    /// Sorted by id.
    pub images: Vec<ImageDump>,
}

impl GraphicsDump {
    /// A dump that keeps only the first [`MAX_PLACEMENTS`] entries.
    pub fn bounded(mut placements: Vec<PlacementDump>) -> GraphicsDump {
        placements.truncate(MAX_PLACEMENTS);
        GraphicsDump {
            placements,
            images: Vec::new(),
        }
    }

    /// The same dump listing `images`, sorted.
    pub fn with_images(mut self, mut images: Vec<ImageDump>) -> GraphicsDump {
        images.sort();
        self.images = images;
        self
    }

    /// The (layer, depth, image) of each placement, in draw order.
    pub fn order(&self) -> Vec<(&'static str, i32, u32)> {
        self.placements
            .iter()
            .map(|p| (p.layer, p.z, p.image))
            .collect()
    }

    /// The placements with each run of equal (layer, z, image) in a fixed order: both sides draw such a run in
    /// their own order, and which comes first is not observable.
    pub fn canonical(&self) -> Vec<PlacementDump> {
        let key = |p: &PlacementDump| (p.layer, p.z, p.image);
        let mut out = self.placements.clone();
        let mut start = 0;
        while start < out.len() {
            let run = out[start..]
                .iter()
                .take_while(|p| key(p) == key(&out[start]))
                .count();
            out[start..start + run].sort();
            start += run;
        }
        out
    }

    /// The first difference with `other`, as text; `None` when equal. Placements that tie on layer, depth and
    /// image compare as a set; the order of the runs themselves is compared as it is.
    pub fn first_difference(&self, other: &GraphicsDump) -> Option<String> {
        if self.placements.len() != other.placements.len() {
            return Some(format!(
                "placement count: oracle {} engine {}",
                self.placements.len(),
                other.placements.len()
            ));
        }
        let key = |p: &PlacementDump| (p.layer, p.z, p.image);
        if let Some(i) = (0..self.placements.len())
            .find(|&i| key(&self.placements[i]) != key(&other.placements[i]))
        {
            return Some(format!(
                "draw order {i}: oracle {:?} engine {:?}",
                key(&self.placements[i]),
                key(&other.placements[i])
            ));
        }
        let placement = self
            .canonical()
            .iter()
            .zip(other.canonical().iter())
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(i, (a, b))| format!("placement {i}: oracle {a:?} engine {b:?}"));
        placement.or_else(|| {
            (self.images != other.images)
                .then(|| format!("images: oracle {:?} engine {:?}", self.images, other.images))
        })
    }
}

/// libghostty-vt with Kitty graphics, fed raw bytes.
pub struct OracleGraphics {
    term: Terminal,
    render: tililix_vt::snapshot::RenderHandle,
    snap: Snapshot,
}

impl OracleGraphics {
    /// A `rows` x `cols` terminal with Kitty graphics and the shared cell size.
    pub fn new(rows: u16, cols: u16) -> OracleGraphics {
        let mut term = Terminal::new(usize::from(rows), usize::from(cols), 100).expect("terminal");
        enable_kitty_graphics(&mut term, 1 << 24).expect("kitty graphics");
        term.set_cell_size(CELL.0, CELL.1);
        let render = term.render_handle();
        OracleGraphics {
            term,
            render,
            snap: Snapshot::new(),
        }
    }

    /// Feeds raw bytes.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.term.feed(bytes);
    }

    /// The placements in draw order.
    pub fn dump(&mut self) -> GraphicsDump {
        let mut guard = self.render.lock();
        self.term.begin_snapshot(&mut guard, &mut self.snap);
        guard.finish_snapshot(&mut self.snap);
        oracle_dump(self.snap.kitty())
    }
}

/// The placements and images of a libghostty-vt snapshot, in draw order.
pub fn oracle_dump(kitty: &tililix_vt::snapshot::KittyFrame) -> GraphicsDump {
    let entries = &kitty.entries;
    let order = tililix_vt::kitty_list::draw_order(entries);
    GraphicsDump::bounded(
        order
            .into_iter()
            .filter_map(|i| entries.get(i))
            .map(|e| PlacementDump {
                image: e.image_id,
                placement: e.placement_id,
                kind: match e.kind {
                    PlacementKind::Virtual => "virtual",
                    PlacementKind::Relative => "relative",
                    PlacementKind::Fixed => "fixed",
                },
                layer: match e.layer {
                    PlacementLayer::BelowBackground => "below-background",
                    PlacementLayer::BelowText => "below-text",
                    PlacementLayer::AboveText => "above-text",
                },
                z: e.z,
                col: e.viewport_col,
                row: e.viewport_row,
                grid_cols: e.grid_cols,
                grid_rows: e.grid_rows,
                pixel_w: e.pixel_width,
                pixel_h: e.pixel_height,
                source: [e.source_x, e.source_y, e.source_width, e.source_height],
                cell_offset: [e.cell_offset_x, e.cell_offset_y],
            })
            .collect(),
    )
    .with_images(
        kitty
            .images
            .values()
            .map(|i| ImageDump {
                id: i.id,
                width: i.width,
                height: i.height,
                pixels: fnv(&i.rgba),
            })
            .collect(),
    )
}

/// The engine with Kitty graphics on, read through a frame capture.
pub struct EngineGraphics {
    engine: Engine,
    frame: Frame,
    fx: Effects,
    rows: u16,
}

impl EngineGraphics {
    /// A `rows` x `cols` engine with graphics on and the shared cell size.
    pub fn new(rows: u16, cols: u16) -> EngineGraphics {
        let limits = GraphicsLimits::default();
        let mut cfg = HostConfig::product(EngineSize { rows, cols });
        cfg.graphics = Some(
            GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
                .expect("default limits"),
        );
        cfg.live.cell_px = CELL;
        EngineGraphics {
            engine: Engine::new(HostInfo::new(cfg).expect("host"), ValidatedLimits::DEFAULT),
            frame: Frame::new(),
            fx: Effects::new(DrainBudget::DEFAULT),
            rows,
        }
    }

    /// Feeds raw bytes; nothing the cases send suspends.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while !rest.is_empty() {
            let fed = self.engine.feed(rest, &mut self.fx);
            rest = &rest[fed.consumed..];
            if let Some(id) = fed.suspended {
                self.engine.cancel(id, &mut self.fx);
            } else if fed.consumed == 0 {
                break;
            }
            self.fx.drain().for_each(drop);
        }
    }

    /// The placements in draw order.
    pub fn dump(&mut self) -> GraphicsDump {
        engine_dump(&mut self.engine, &mut self.frame, self.rows)
    }
}

/// The placements and images the engine's frame capture lists, in draw order.
pub fn engine_dump(engine: &mut Engine, frame: &mut Frame, rows: u16) -> GraphicsDump {
    frame
        .begin(engine.frame_inputs(0), ViewRequest::follow(rows))
        .expect("capture")
        .complete();
    let kitty: &Arc<_> = frame.kitty();
    GraphicsDump::bounded(
        kitty
            .placements
            .iter()
            .map(|p| PlacementDump {
                image: p.key.image.get(),
                placement: match p.key.slot {
                    PlacementSlot::External(n) => n,
                    PlacementSlot::Internal(_) => 0,
                },
                kind: match p.kind {
                    Kind::Virtual => "virtual",
                    Kind::Relative => "relative",
                    Kind::Fixed => "fixed",
                },
                layer: match p.layer {
                    Layer::BelowBackground => "below-background",
                    Layer::BelowText => "below-text",
                    Layer::AboveText => "above-text",
                },
                z: p.z,
                col: p.view_col,
                row: p.view_row,
                grid_cols: p.cols,
                grid_rows: p.rows,
                pixel_w: p.dest_w,
                pixel_h: p.dest_h,
                source: [p.source.x, p.source.y, p.source.w, p.source.h],
                cell_offset: [p.offset_x, p.offset_y],
            })
            .collect(),
    )
    .with_images(
        kitty
            .images
            .iter()
            .map(|i| ImageDump {
                id: i.id.get(),
                width: i.width,
                height: i.height,
                pixels: fnv(&i.rgba.bytes),
            })
            .collect(),
    )
}
