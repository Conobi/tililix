//! Today's Cairo renderer as a scene runner: `TerminalRenderer::render` on an offscreen
//! ARGB32 surface, bundled fonts on `font_common`'s private font map (96 dpi at scale 1).
//! Deleted with the Cairo renderer.

// Each including test crate uses a subset of the items.
#![allow(dead_code)]

use pango::prelude::FontExt;
use tililix_core::CursorStyle;
use tililix_gtk::renderer::{RenderParams, TerminalRenderer, DEFAULT_SELECTION_COLOR};
use tililix_render::types::FrameStats;
use tililix_vt::snapshot::Snapshot;

use crate::font_common;
use crate::scene_common::{SceneRenderer, SCENE_FONT};

/// (warm-up, measured) frames per scene: a Cairo frame of a full screen costs tens of ms of
/// CPU, so the shared default would take the eight scenes close to the 2-minute cap.
const CAIRO_FRAME_BUDGET: (usize, usize) = (10, 40);

/// One pane's renderer and the surface it draws into, sized to its grid.
struct CairoPane {
    renderer: TerminalRenderer,
    surface: cairo::ImageSurface,
    size: (f64, f64),
}

/// Cairo scene runner. A frame is a fresh `cairo::Context` (GTK hands one per draw) plus
/// `render`; it returns no counters. Owner thread only (Pango and Cairo objects are `!Send`).
pub struct CairoRunner {
    pango: pango::Context,
    panes: Vec<CairoPane>,
}

impl CairoRunner {
    /// Points fontconfig at the bundled fonts before any Pango call and panics unless the
    /// scene family resolves to a bundled face, so a fallback font is never measured.
    pub fn new() -> Self {
        font_common::init();
        let pango = font_common::context(1.0);
        let mut desc = pango::FontDescription::new();
        desc.set_family(SCENE_FONT.0);
        let font = pango.load_font(&desc).expect("the scene font loads");
        let family = font.describe().family();
        assert_eq!(
            family.as_deref(),
            Some(SCENE_FONT.0),
            "the scene font resolved to another family: fonts.conf not found?"
        );
        Self {
            pango,
            panes: Vec::new(),
        }
    }

    /// True when `pane`'s surface holds any non-transparent pixel.
    pub fn has_ink(&mut self, pane: usize) -> bool {
        let surface = &mut self.panes[pane].surface;
        surface.flush();
        let data = surface
            .data()
            .expect("no context holds the surface between frames");
        // ARGB32 is a native-endian u32 per pixel with alpha in the top byte.
        let (pixels, _) = data.as_chunks::<4>();
        pixels.iter().any(|px| u32::from_ne_bytes(*px) >> 24 != 0)
    }
}

impl SceneRenderer for CairoRunner {
    fn name(&self) -> &str {
        "cairo"
    }

    fn frame_budget(&self) -> (usize, usize) {
        CAIRO_FRAME_BUDGET
    }

    fn begin_scene(&mut self, panes: usize, rows: u16, cols: u16) {
        let pango = &self.pango;
        let fresh: Vec<CairoPane> = (0..panes)
            .map(|_| {
                let renderer = TerminalRenderer::new(pango, SCENE_FONT.0, SCENE_FONT.1);
                let width = (f64::from(cols) * renderer.cell_width()).ceil();
                let height = (f64::from(rows) * renderer.cell_height()).ceil();
                let surface =
                    cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                        .expect("scene surface");
                CairoPane {
                    renderer,
                    surface,
                    size: (width, height),
                }
            })
            .collect();
        self.panes = fresh;
    }

    fn frame(&mut self, pane: usize, snap: &Snapshot) -> Option<FrameStats> {
        let p = &mut self.panes[pane];
        let cursor = snap.cursor();
        let params = RenderParams {
            cursor_row: cursor.map_or(0, |c| c.row),
            cursor_col: cursor.map_or(0, |c| c.col),
            cursor_visible: cursor.is_some_and(|c| c.visible),
            cursor_style: CursorStyle::Block,
            width: p.size.0,
            height: p.size.1,
            selection_color: DEFAULT_SELECTION_COLOR,
            hovered_url: None,
            viewport_top: snap.viewport().offset,
            text_transparency: 0.0,
            text_desaturation: 0.0,
        };
        let cr = cairo::Context::new(&p.surface).expect("cairo context");
        p.renderer.render(&cr, &self.pango, snap, &params);
        None
    }
}
