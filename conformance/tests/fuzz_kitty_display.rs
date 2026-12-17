//! Fuzz target for the Kitty display path: random placements, cursor moves, region scrolls,
//! whole-screen scrolls, line renumbering, erase display and resolves, against a screen with
//! scroll margins. After every step the store's invariants hold, a relative placement has its
//! parent, and the pool's books balance; every resolve stays within the draw cap, in draw
//! order, without a dropped anchor, and a second resolve with nothing changed is a no-op.

use std::collections::BTreeMap;

use bolero::TypeGenerator;
use tililix_engine::graphics::budget::{GraphicsPool, WorkMeter};
use tililix_engine::graphics::display::rig::MarginScreen;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::Anchored;
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::resolve::{
    Kind, KittyFrame, NotReady, ViewLocator, MAX_DRAWN_PLACEMENTS,
};
use tililix_engine::graphics::response::KittyResponse;
use tililix_engine::graphics::rig::fakes::{b64, FakeRequests};
use tililix_engine::graphics::scanner::PlaceholderCell;
use tililix_engine::graphics::store::port::{Anchor, AnchorState, ScreenPort};
use tililix_engine::graphics::store::{GraphicsConfig, GraphicsState};
use tililix_engine::graphics::streams::{ApcCx, KittyStreams};
use tililix_engine::parser::{StreamEvent, StreamKind, Terminator};
use tililix_engine::storage::{Color, Region, ScreenKey};
use tililix_engine::sync::Arc;

const ROWS: u16 = 24;
const COLS: u16 = 80;
const CELL: (u32, u32) = (10, 20);

/// One step of a fuzz run; every field is reduced into a small range when it is used, so
/// commands collide on purpose.
#[derive(Clone, Copy, Debug, TypeGenerator)]
enum Op {
    Transmit {
        id: u8,
        w: u8,
        h: u8,
    },
    Place {
        id: u8,
        p: u8,
        keys: u16,
        a: u8,
        b: u8,
        row: u8,
        col: u8,
    },
    Delete {
        kind: u8,
        a: u8,
        b: u8,
    },
    SetRegion {
        top: u8,
        bottom: u8,
        left: u8,
        right: u8,
    },
    ScrollRegion {
        delta: i8,
    },
    ScrollAll {
        delta: i8,
    },
    Renumber {
        by: u8,
    },
    EraseDisplay,
    Placeholders {
        row: u8,
        len: u8,
        image: u8,
        place: u8,
    },
    Resolve {
        rows: u8,
        cols: u8,
        cw: u8,
        ch: u8,
    },
}

/// A `ViewLocator` over the margin screen: rows are line differences, columns are `Pos::off`.
struct View<'a> {
    scr: &'a mut MarginScreen,
    rows: u16,
    cols: u16,
    cell: (u32, u32),
    cells: &'a BTreeMap<u16, Vec<PlaceholderCell>>,
    bump: u64,
}

impl ViewLocator for View<'_> {
    fn rows(&self) -> u16 {
        self.rows
    }
    fn cols(&self) -> u16 {
        self.cols
    }
    fn cell_px(&self) -> (u32, u32) {
        self.cell
    }
    fn epoch(&mut self) -> u64 {
        self.scr
            .pos_of_cell(0, 0)
            .line
            .get()
            .wrapping_add(self.bump)
    }
    fn locate(&mut self, a: Anchor) -> Option<(i32, u16)> {
        match self.scr.anchor_pos(a) {
            AnchorState::At(p) | AnchorState::Clamped(p) => {
                let first = self.scr.pos_of_cell(0, 0).line.get();
                let row = i64::try_from(p.line.get()).ok()? - i64::try_from(first).ok()?;
                Some((i32::try_from(row).ok()?, u16::try_from(p.off).ok()?))
            }
            AnchorState::Dropped(_) => None,
        }
    }
    fn placeholders(&self, row: u16, out: &mut Vec<PlaceholderCell>) {
        if let Some(cells) = self.cells.get(&row) {
            out.extend_from_slice(cells);
        }
    }
}

/// One APC `G` fed as the parser delivers it: `Begin`, one `Data`, `End`.
fn feed(
    state: &mut GraphicsState,
    scr: &mut MarginScreen,
    streams: &mut KittyStreams,
    requests: &mut FakeRequests,
    bytes: &[u8],
) {
    let mut host = state.host(scr, None, FileMediums::Off);
    let mut sink = |_: KittyResponse| {};
    let mut cx = ApcCx {
        host: &mut host,
        requests,
        reply: &mut sink,
    };
    streams.apc_event(StreamEvent::Begin(StreamKind::ApcKitty), &mut cx);
    streams.apc_event(StreamEvent::Data(bytes), &mut cx);
    streams.apc_event(StreamEvent::End(Terminator::St), &mut cx);
}

/// `a=p` with the keys the bits of `keys` switch on; `a` and `b` give them their values.
fn place_command(id: u8, p: u8, keys: u16, a: u8, b: u8) -> String {
    let on = |bit: u16| keys & (1 << bit) != 0;
    let mut s = format!("a=p,i={},p={},q=2", 1 + id % 6, 1 + p % 4);
    let mut push = |bit: u16, text: String| {
        if on(bit) {
            s.push(',');
            s.push_str(&text);
        }
    };
    push(0, format!("c={}", 1 + a % 12));
    push(1, format!("r={}", 1 + b % 8));
    push(2, format!("X={}", a % 30));
    push(3, format!("Y={}", b % 30));
    push(4, format!("x={}", a % 20));
    push(5, format!("y={}", b % 20));
    push(6, format!("w={}", 1 + a % 20));
    push(7, format!("h={}", 1 + b % 20));
    push(8, format!("z={}", i32::from(a % 5) - 2));
    push(9, "C=1".to_string());
    push(10, "U=1".to_string());
    push(11, format!("P={},Q={}", 1 + a % 6, 1 + b % 4));
    push(12, format!("H={}", i32::from(a % 9) - 4));
    push(13, format!("V={}", i32::from(b % 9) - 4));
    push(14, "c=4294967295,r=4294967295".to_string());
    push(
        15,
        format!(
            "z={}",
            if a.is_multiple_of(2) {
                i32::MIN
            } else {
                i32::MAX
            }
        ),
    );
    s
}

/// A delete command; the selector comes from `kind`.
fn delete_command(kind: u8, a: u8, b: u8) -> String {
    let (i, p) = (1 + a % 6, 1 + b % 4);
    match kind % 8 {
        0 => format!("a=d,d=i,i={i},p={p}"),
        1 => format!("a=d,d=I,i={i}"),
        2 => format!(
            "a=d,d=p,x={},y={}",
            1 + u32::from(a) % 80,
            1 + u32::from(b) % 24
        ),
        3 => format!("a=d,d=z,z={}", i32::from(a % 5) - 2),
        4 => "a=d,d=c".to_string(),
        5 => "a=d,d=a".to_string(),
        6 => "a=d,d=A".to_string(),
        _ => format!(
            "a=d,d=q,x={},y={}",
            1 + u32::from(a) % 80,
            1 + u32::from(b) % 24
        ),
    }
}

/// The checks every step must keep true.
fn check_store(state: &GraphicsState, pool: &GraphicsPool) {
    let store = state.store();
    store.check_invariants().expect("store invariants");
    assert_eq!(pool.accounting_errors(), 0);
    for key in store.placement_keys() {
        let p = store.placement(key).expect("listed key");
        if let Anchored::Relative { parent, .. } = p.anchored {
            assert!(
                store.placement(parent).is_some(),
                "a child outlived its parent"
            );
        }
    }
}

/// The checks every resolved list must satisfy.
fn check_list(state: &GraphicsState, scr: &MarginScreen, out: &KittyFrame) {
    assert!(out.placements.len() <= MAX_DRAWN_PLACEMENTS);
    for pair in out.placements.windows(2) {
        assert!(
            (pair[0].layer, pair[0].z) <= (pair[1].layer, pair[1].z),
            "draw order"
        );
    }
    let store = state.store();
    for e in &out.placements {
        assert!(
            store.image(e.key.image).is_some(),
            "a listed image is stored"
        );
        if e.kind == Kind::Virtual {
            continue;
        }
        let p = store
            .placement(e.key)
            .expect("a listed placement is stored");
        match p.anchored {
            Anchored::Fixed { anchor } => {
                assert!(scr.row_col(anchor).is_some(), "a dropped anchor is listed");
            }
            Anchored::Relative { parent, .. } => {
                assert!(
                    store.placement(parent).is_some(),
                    "a listed child lost its parent"
                );
            }
            Anchored::Virtual => {}
        }
    }
}

#[test]
fn random_display_steps_keep_the_store_consistent_and_every_list_bounded() {
    bolero::check!().with_type::<Vec<Op>>().for_each(|ops| {
        let limits = GraphicsLimits::default()
            .with_images(6)
            .with_placements(12)
            .with_pool_bytes(64 * 1024)
            .with_screen_bytes(64 * 1024)
            .with_in_flight_bytes(16 * 1024)
            .with_loading_bytes(8 * 1024)
            .validated()
            .expect("valid limits");
        let pool = GraphicsPool::new(limits.pool_bytes());
        let cfg = GraphicsConfig::try_new(pool.clone(), limits).expect("valid limits");
        let mut state = GraphicsState::new(&cfg, ScreenKey::Primary);
        let mut scr = MarginScreen::new(ROWS, COLS, CELL);
        let mut streams = KittyStreams::new(&cfg.limits);
        let mut requests = FakeRequests::default();
        let mut meter = WorkMeter::new(&cfg.limits);
        let mut cells: BTreeMap<u16, Vec<PlaceholderCell>> = BTreeMap::new();
        let mut bump = 0_u64;
        let mut out = Arc::new(KittyFrame::empty(ScreenKey::Primary));
        for op in ops.iter().take(64) {
            match *op {
                Op::Transmit { id, w, h } => {
                    let (w, h) = (1 + u32::from(w % 24), 1 + u32::from(h % 24));
                    let payload =
                        String::from_utf8(b64(&vec![9_u8; (w * h * 4) as usize])).expect("ascii");
                    let cmd = format!("a=t,f=32,s={w},v={h},i={},q=2;{payload}", 1 + id % 6);
                    feed(
                        &mut state,
                        &mut scr,
                        &mut streams,
                        &mut requests,
                        cmd.as_bytes(),
                    );
                }
                Op::Place {
                    id,
                    p,
                    keys,
                    a,
                    b,
                    row,
                    col,
                } => {
                    scr.set_cursor(u16::from(row) % ROWS, u16::from(col) % COLS);
                    let cmd = place_command(id, p, keys, a, b);
                    feed(
                        &mut state,
                        &mut scr,
                        &mut streams,
                        &mut requests,
                        cmd.as_bytes(),
                    );
                    let (r, c) = scr.cursor();
                    assert!(r < ROWS && c < COLS, "the cursor left the screen");
                }
                Op::Delete { kind, a, b } => {
                    let cmd = delete_command(kind, a, b);
                    feed(
                        &mut state,
                        &mut scr,
                        &mut streams,
                        &mut requests,
                        cmd.as_bytes(),
                    );
                }
                Op::SetRegion {
                    top,
                    bottom,
                    left,
                    right,
                } => {
                    let t = u16::from(top) % ROWS;
                    let l = u16::from(left) % COLS;
                    scr.set_region(Region {
                        top: t,
                        bottom: t + u16::from(bottom) % (ROWS - t),
                        left: l,
                        right: l + u16::from(right) % (COLS - l),
                    });
                }
                Op::ScrollRegion { delta } => {
                    let (region, delta) = (scr.region(), i32::from(delta));
                    let before = state.store().placement_count();
                    let plan = state.before_region_scroll(&mut scr, region, delta, &mut meter);
                    assert!(
                        plan.visited() as usize <= before,
                        "visited more than stored"
                    );
                    if region == Region::full(scr.size()) {
                        scr.scroll_all(delta);
                    } else {
                        scr.scroll_region(delta);
                    }
                    state.after_region_scroll(&mut scr, plan);
                }
                Op::ScrollAll { delta } => scr.scroll_all(i32::from(delta)),
                Op::Renumber { by } => scr.renumber(i64::from(by)),
                Op::EraseDisplay => state.erase_display(&mut scr),
                Op::Placeholders {
                    row,
                    len,
                    image,
                    place,
                } => {
                    let under = if place % 4 == 0 {
                        Color::Default
                    } else {
                        Color::Rgb(0, 0, place % 4)
                    };
                    let line = (0..u16::from(len) % COLS)
                        .map(|c| {
                            PlaceholderCell::new(c, Color::Rgb(0, 0, 1 + image % 6), under, "")
                        })
                        .collect();
                    cells.insert(u16::from(row) % ROWS, line);
                    bump += 1;
                }
                Op::Resolve { rows, cols, cw, ch } => {
                    let (rows, cols) = (u16::from(rows % 40), u16::from(cols % 100));
                    let cell = (u32::from(cw % 24), u32::from(ch % 40));
                    let mut view = View {
                        scr: &mut scr,
                        rows,
                        cols,
                        cell,
                        cells: &cells,
                        bump,
                    };
                    match state.resolve(&mut view, &mut out) {
                        Err(NotReady) => assert!(rows == 0 || cols == 0),
                        Ok(_) => {
                            assert!(rows != 0 && cols != 0);
                            let (generation, list) = (out.generation, out.placements.clone());
                            assert_eq!(state.resolve(&mut view, &mut out), Ok(false));
                            assert_eq!((out.generation, &out.placements), (generation, &list));
                            check_list(&state, view.scr, &out);
                        }
                    }
                }
            }
            check_store(&state, &pool);
        }
        feed(
            &mut state,
            &mut scr,
            &mut streams,
            &mut requests,
            b"a=d,d=A",
        );
        state.erase_display(&mut scr);
        check_store(&state, &pool);
        // The frame shares the pixels with the renderer: its images keep their pool bytes.
        drop((state, streams, out));
        assert_eq!(pool.used(), 0);
    });
}
