//! The engine's animation frames, compose and clock against libghostty-vt: the same APC strings
//! go to both and every frame's pixels and every tick's answer must be equal. Offsets stay
//! inside the image (the engine refuses what libghostty clips, divergence D2), and no frame
//! before the shown one is deleted (divergence D5).

use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::ImageId;
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::response::KittyResponse;
use tililix_engine::graphics::rig::fakes::{b64, FakeRequests};
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::graphics::store::{GraphicsConfig, GraphicsState};
use tililix_engine::graphics::streams::{ApcCx, KittyStreams};
use tililix_engine::parser::{StreamEvent, StreamKind, Terminator};
use tililix_engine::storage::ScreenKey;
use tililix_vt::snapshot::{RenderHandle, Snapshot};
use tililix_vt::{enable_kitty_graphics, Terminal};

/// Fails with the command that provides the Ghostty source instead of skipping.
fn require_ghostty() {
    let build = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../crates/tililix-vt/ghostty/build.zig");
    assert!(
        build.exists(),
        "the Ghostty source is missing; run: git -c protocol.file.allow=always submodule update --init crates/tililix-vt/ghostty (from the repository root)"
    );
}

/// libghostty-vt with Kitty graphics, fed whole APC strings.
struct Oracle {
    term: Terminal,
    render: RenderHandle,
    snap: Snapshot,
}

impl Oracle {
    fn new() -> Oracle {
        let mut term = Terminal::new(24, 80, 100).expect("terminal");
        enable_kitty_graphics(&mut term, 1 << 20).expect("kitty graphics");
        term.set_cell_size(10, 20);
        let render = term.render_handle();
        Oracle {
            term,
            render,
            snap: Snapshot::new(),
        }
    }

    fn feed(&mut self, apc: &str) {
        self.term.feed(format!("\x1b_G{apc}\x1b\\").as_bytes());
    }

    /// Pixels of image 1 as the renderer would see them.
    fn pixels(&mut self) -> Vec<u8> {
        let mut guard = self.render.lock();
        self.term.begin_snapshot(&mut guard, &mut self.snap);
        guard.finish_snapshot(&mut self.snap);
        self.snap.kitty().images[&1].rgba.to_vec()
    }

    fn tick(&mut self, now: u64) -> (bool, Option<u64>) {
        let t = self.term.kitty_animation_tick(now);
        (t.advanced, t.next_ms)
    }
}

/// The engine's graphics state on a fake screen, fed the same strings.
struct Engine {
    _cfg: GraphicsConfig,
    state: GraphicsState,
    scr: FakeScreen,
    streams: KittyStreams,
    requests: FakeRequests,
}

impl Engine {
    fn new() -> Engine {
        let limits = GraphicsLimits::default();
        let cfg = GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
            .expect("valid limits");
        Engine {
            state: GraphicsState::new(&cfg, ScreenKey::Primary),
            streams: KittyStreams::new(&cfg.limits),
            scr: FakeScreen::new(24, 80, (10, 20)),
            requests: FakeRequests::default(),
            _cfg: cfg,
        }
    }

    fn feed(&mut self, apc: &str) {
        let mut host = self.state.host(&mut self.scr, None, FileMediums::Off);
        let mut sink = |_: KittyResponse| {};
        let mut cx = ApcCx {
            host: &mut host,
            requests: &mut self.requests,
            reply: &mut sink,
        };
        self.streams
            .apc_event(StreamEvent::Begin(StreamKind::ApcKitty), &mut cx);
        self.streams
            .apc_event(StreamEvent::Data(apc.as_bytes()), &mut cx);
        self.streams
            .apc_event(StreamEvent::End(Terminator::St), &mut cx);
    }

    fn pixels(&self) -> Vec<u8> {
        let id = ImageId::new(1).expect("id");
        self.state
            .store()
            .image(id)
            .expect("image")
            .data()
            .rgba
            .bytes
            .to_vec()
    }

    /// Image 1 is the only visible image (when placed), as `resolve` would report it.
    fn tick(&mut self, now: u64) -> (bool, Option<u64>) {
        self.state
            .note_visible(&[ImageId::new(1).expect("id")], now);
        let t = self.state.tick(now);
        (t.advanced, t.next_ms)
    }
}

/// Base64 of a solid `w` x `h` RGBA payload.
fn px(w: u32, h: u32, rgba: [u8; 4]) -> String {
    String::from_utf8(b64(&rgba.repeat((w * h) as usize))).expect("ascii")
}

struct Case {
    name: &'static str,
    cmds: Vec<String>,
    /// Frames the image has at the end.
    frames: u32,
}

fn corpus() -> Vec<Case> {
    vec![
        Case {
            name: "translucent blends over a copied base and over a transparent frame",
            cmds: vec![
                format!(
                    "a=T,f=32,s=3,v=1,i=1,c=3,r=1,q=2;{}",
                    px(3, 1, [200, 0, 0, 255])
                ),
                // Frame 2: a copy of frame 1 with a translucent blue pixel blended at x=1.
                format!(
                    "a=f,f=32,s=1,v=1,i=1,c=1,x=1,q=2;{}",
                    px(1, 1, [0, 0, 255, 128])
                ),
                // Frame 3: translucent green on a transparent background.
                format!("a=f,f=32,s=3,v=1,i=1,q=2;{}", px(3, 1, [0, 255, 0, 100])),
                // Blend frame 3 over frame 1, then pixel 1 of frame 2 onto pixel 2 of frame 3.
                "a=c,i=1,r=3,c=1,q=2".to_string(),
                "a=c,i=1,r=2,c=3,x=2,y=0,w=1,h=1,X=1,Y=0,q=2".to_string(),
            ],
            frames: 3,
        },
        Case {
            name: "blending over a translucent base",
            cmds: vec![
                format!(
                    "a=T,f=32,s=3,v=1,i=1,c=3,r=1,q=2;{}",
                    px(3, 1, [100, 50, 25, 100])
                ),
                format!(
                    "a=f,f=32,s=3,v=1,i=1,c=1,q=2;{}",
                    px(3, 1, [200, 100, 50, 128])
                ),
                format!(
                    "a=f,f=32,s=1,v=1,i=1,c=1,x=2,q=2;{}",
                    px(1, 1, [0, 255, 0, 100])
                ),
            ],
            frames: 3,
        },
        Case {
            name: "overwrite compose of a sub-rectangle",
            cmds: vec![
                format!(
                    "a=T,f=32,s=4,v=1,i=1,c=4,r=1,q=2;{}",
                    px(4, 1, [10, 20, 30, 255])
                ),
                format!(
                    "a=f,f=32,s=4,v=1,i=1,X=1,q=2;{}",
                    px(4, 1, [200, 100, 50, 128])
                ),
                "a=c,i=1,r=2,c=1,x=0,y=0,w=2,h=1,X=2,Y=0,C=1,q=2".to_string(),
            ],
            frames: 2,
        },
        Case {
            name: "background colour under an offset payload",
            cmds: vec![
                format!(
                    "a=T,f=32,s=3,v=1,i=1,c=3,r=1,q=2;{}",
                    px(3, 1, [1, 2, 3, 255])
                ),
                // Y is the background, 0xFF0000FF: opaque red.
                format!(
                    "a=f,f=32,s=1,v=1,i=1,x=1,Y=4278190335,q=2;{}",
                    px(1, 1, [0, 0, 255, 128])
                ),
            ],
            frames: 2,
        },
        Case {
            name: "edits of the shown frame and of a hidden frame, gap included",
            cmds: vec![
                format!(
                    "a=T,f=32,s=2,v=1,i=1,c=2,r=1,q=2;{}",
                    px(2, 1, [10, 10, 10, 255])
                ),
                format!(
                    "a=f,f=32,s=2,v=1,i=1,X=1,q=2;{}",
                    px(2, 1, [20, 20, 20, 255])
                ),
                format!(
                    "a=f,f=32,s=1,v=1,i=1,r=1,x=1,X=1,q=2;{}",
                    px(1, 1, [30, 30, 30, 255])
                ),
                format!(
                    "a=f,f=32,s=1,v=1,i=1,r=2,x=0,q=2;{}",
                    px(1, 1, [255, 0, 0, 100])
                ),
                format!(
                    "a=f,f=32,s=1,v=1,i=1,r=2,x=1,X=1,z=70,q=2;{}",
                    px(1, 1, [5, 5, 5, 255])
                ),
            ],
            frames: 2,
        },
        Case {
            name: "same-frame compose of apart rectangles",
            cmds: vec![
                format!(
                    "a=T,f=32,s=4,v=1,i=1,c=4,r=1,q=2;{}",
                    px(4, 1, [9, 9, 9, 255])
                ),
                format!(
                    "a=f,f=32,s=2,v=1,i=1,r=1,x=0,X=1,q=2;{}",
                    px(2, 1, [70, 80, 90, 200])
                ),
                "a=c,i=1,r=1,c=1,x=2,y=0,w=2,h=1,X=0,Y=0,C=1,q=2".to_string(),
            ],
            frames: 1,
        },
        Case {
            name: "delete a frame after the shown one",
            cmds: vec![
                format!(
                    "a=T,f=32,s=1,v=1,i=1,c=1,r=1,q=2;{}",
                    px(1, 1, [1, 1, 1, 255])
                ),
                format!("a=f,f=32,s=1,v=1,i=1,X=1,q=2;{}", px(1, 1, [2, 2, 2, 255])),
                format!("a=f,f=32,s=1,v=1,i=1,X=1,q=2;{}", px(1, 1, [3, 3, 3, 255])),
                "a=d,d=f,i=1,r=2,q=2".to_string(),
            ],
            frames: 2,
        },
    ]
}

#[test]
fn frames_and_composes_match_libghostty() {
    require_ghostty();
    for case in corpus() {
        let (mut oracle, mut engine) = (Oracle::new(), Engine::new());
        for cmd in &case.cmds {
            oracle.feed(cmd);
            engine.feed(cmd);
        }
        for n in 1..=case.frames {
            let select = format!("a=a,i=1,c={n},q=2");
            oracle.feed(&select);
            engine.feed(&select);
            assert_eq!(oracle.pixels(), engine.pixels(), "{}: frame {n}", case.name);
        }
    }
}

enum Step {
    Send(String),
    Tick(u64),
}

struct Run {
    name: &'static str,
    steps: Vec<Step>,
}

fn runs() -> Vec<Run> {
    use Step::{Send, Tick};
    let root = || Send("a=T,f=32,s=1,v=1,i=1,c=1,r=1,q=2;/wAA/w==".to_string());
    let unplaced = || Send("a=t,f=32,s=1,v=1,i=1,q=2;/wAA/w==".to_string());
    let blue = || Send("a=f,f=32,s=1,v=1,i=1,z=40,q=2;AAD//w==".to_string());
    let green = || Send("a=f,f=32,s=1,v=1,i=1,z=25,q=2;AP8A/w==".to_string());
    let send = |s: &str| Send(s.to_string());
    vec![
        Run {
            name: "running and looping",
            steps: vec![
                root(),
                blue(),
                send("a=a,i=1,r=1,z=30,q=2"),
                send("a=a,i=1,s=3,q=2"),
                Tick(1000),
                Tick(1010),
                Tick(1030),
                Tick(1070),
                Tick(1100),
                Tick(1140),
                Tick(1170),
                Tick(1210),
            ],
        },
        Run {
            name: "a gap edited while running",
            steps: vec![
                root(),
                blue(),
                send("a=a,i=1,r=1,z=30,q=2"),
                send("a=a,i=1,s=3,q=2"),
                send("a=a,i=1,r=2,z=70,q=2"),
                Tick(1000),
                Tick(1030),
                Tick(1100),
                Tick(1130),
                Tick(1200),
            ],
        },
        Run {
            name: "run once",
            steps: vec![
                root(),
                blue(),
                send("a=a,i=1,r=1,z=30,q=2"),
                send("a=a,i=1,s=3,v=2,q=2"),
                Tick(1000),
                Tick(1030),
                Tick(1070),
                Tick(9999),
            ],
        },
        Run {
            name: "loading parks until a frame arrives",
            steps: vec![
                root(),
                blue(),
                send("a=a,i=1,r=1,z=30,q=2"),
                send("a=a,i=1,s=2,q=2"),
                Tick(1000),
                Tick(1030),
                Tick(1070),
                green(),
                Tick(1100),
                Tick(1125),
            ],
        },
        Run {
            name: "never started",
            steps: vec![
                root(),
                blue(),
                send("a=a,i=1,r=1,z=30,q=2"),
                Tick(0),
                Tick(1000),
                Tick(5000),
            ],
        },
        Run {
            name: "unplaced",
            steps: vec![
                unplaced(),
                blue(),
                send("a=a,i=1,r=1,z=30,q=2"),
                send("a=a,i=1,s=3,q=2"),
                Tick(0),
                Tick(1000),
                Tick(5000),
            ],
        },
    ]
}

#[test]
fn ticks_match_libghostty() {
    require_ghostty();
    for run in runs() {
        let (mut oracle, mut engine) = (Oracle::new(), Engine::new());
        for (i, step) in run.steps.iter().enumerate() {
            match step {
                Step::Send(cmd) => {
                    oracle.feed(cmd);
                    engine.feed(cmd);
                }
                Step::Tick(now) => {
                    let (want, got) = (oracle.tick(*now), engine.tick(*now));
                    assert_eq!(
                        want, got,
                        "{}: step {i}, tick({now}) (advanced, next_ms)",
                        run.name
                    );
                    if want.0 {
                        assert_eq!(
                            oracle.pixels(),
                            engine.pixels(),
                            "{}: step {i}, pixels after tick({now})",
                            run.name
                        );
                    }
                }
            }
        }
    }
}
