//! Animation against a small model, refusal atomicity, and the edited image never being evicted.
mod anim_support;
mod store_support;

use anim_support::*;
use proptest::prelude::*;
use store_support::Env;
use tililix_engine::graphics::compose::blend_pixel;
use tililix_engine::graphics::placement::ImageId;

const W: u32 = 3;
const H: u32 = 2;
/// `limits().frames()`.
const CAP: usize = 4;
type Px = [u8; 4];
type Plane = [Px; 6];
const ROOT: Px = [1, 2, 3, 255];
const PALETTE: [Px; 4] = [
    [0, 0, 0, 0],
    [255, 0, 0, 255],
    [0, 0, 255, 128],
    [10, 200, 30, 64],
];

/// `limits()` with a work meter that never runs dry in 40 operations.
fn roomy() -> tililix_engine::graphics::limits::GraphicsLimits {
    limits().with_work_burst(1 << 20).with_work_cap(1 << 20)
}

#[derive(Clone, Debug)]
enum Op {
    Frame {
        r: u32,
        base: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        over: bool,
        z: i32,
        colour: usize,
    },
    Choose(u32),
    Control {
        s: Option<u8>,
        v: u32,
        r: u32,
        z: i32,
    },
    Compose {
        src: u32,
        dst: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        sx: u32,
        sy: u32,
        over: bool,
    },
    DeleteFrame(u32),
    Visible(bool),
    Tick(u64),
}

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0u32..5, 0u32..3, 0u32..4, 0u32..3, 1u32..4, 1u32..3, any::<bool>(), -1i32..4, 0usize..4)
            .prop_map(|(r, base, x, y, w, h, over, z, colour)| Op::Frame { r, base, x, y, w, h, over, z, colour }),
        1 => (0u32..5).prop_map(Op::Choose),
        2 => (proptest::option::of(1u8..4), 0u32..4, 0u32..5, -1i32..4)
            .prop_map(|(s, v, r, z)| Op::Control { s, v, r, z }),
        2 => (0u32..4, 0u32..4, 0u32..4, 0u32..3, 0u32..4, 0u32..3, 0u32..4, 0u32..3, any::<bool>())
            .prop_map(|(src, dst, x, y, w, h, sx, sy, over)| Op::Compose { src, dst, x, y, w, h, sx, sy, over }),
        1 => (0u32..6).prop_map(Op::DeleteFrame),
        1 => any::<bool>().prop_map(Op::Visible),
        3 => (0u64..70).prop_map(Op::Tick),
    ]
}

/// 1-based frame number `n` as an index, when it names one of `count` frames.
fn frame_index(n: u32, count: usize) -> Option<usize> {
    let n = n as usize;
    (1..=count).contains(&n).then(|| n - 1)
}

/// Draws a `size` block at `at` of `plane`, each source pixel from `src(i, j)`.
fn paint(
    plane: &mut Plane,
    at: (u32, u32),
    size: (u32, u32),
    over: bool,
    src: &dyn Fn(u32, u32) -> Px,
) {
    for j in 0..size.1 {
        for i in 0..size.0 {
            let k = ((at.1 + j) * W + at.0 + i) as usize;
            let s = src(i, j);
            plane[k] = if over { s } else { blend_pixel(plane[k], s) };
        }
    }
}

/// The specification, restated: frames and gaps, the shown index, and libghostty's clock.
struct Model {
    frames: Vec<Plane>,
    gaps: Vec<u32>,
    current: usize,
    /// The image has an animation record: some `a=f`, `a=c` or `a=a` has been accepted.
    has_anim: bool,
    /// 1 stopped, 2 loading, 3 running.
    state: u8,
    max_loops: u32,
    loops: u32,
    shown_at: Option<u64>,
    /// In the store's visible set: visible when last told, and animated at that time.
    in_set: bool,
    now: u64,
}

impl Model {
    fn new() -> Model {
        Model {
            frames: vec![[ROOT; 6]],
            gaps: vec![0],
            current: 0,
            has_anim: false,
            state: 1,
            max_loops: 0,
            loops: 0,
            shown_at: None,
            in_set: false,
            now: 0,
        }
    }

    fn total(&self) -> u64 {
        self.gaps.iter().map(|g| u64::from(*g)).sum()
    }

    /// One clock call at `now`: at most one frame change, the first call only anchors.
    fn step(&mut self, now: u64) {
        let spent = self.max_loops > 0 && self.loops >= self.max_loops;
        if self.state == 1 || self.frames.len() < 2 || self.total() == 0 || spent {
            return;
        }
        let at = match self.shown_at {
            Some(t) if t <= now => t,
            _ => {
                self.shown_at = Some(now);
                now
            }
        };
        if at + u64::from(self.gaps[self.current]) > now {
            return;
        }
        let next = match (self.current + 1..self.frames.len()).find(|&i| self.gaps[i] > 0) {
            Some(i) => i,
            None => {
                if self.state == 2 {
                    return;
                }
                self.loops += 1;
                if self.max_loops > 0 && self.loops >= self.max_loops {
                    return;
                }
                match (0..self.frames.len()).find(|&i| self.gaps[i] > 0) {
                    Some(i) => i,
                    None => return,
                }
            }
        };
        self.current = next;
        self.shown_at = Some(now);
    }

    /// An image entering view: the clock runs every millisecond since its anchor.
    fn catch_up(&mut self) {
        if self.state == 1 || self.frames.len() < 2 || self.total() == 0 {
            return;
        }
        match self.shown_at {
            None => self.shown_at = Some(self.now),
            Some(at) if at > self.now => self.shown_at = Some(self.now),
            Some(at) => {
                for t in at..=self.now {
                    self.step(t);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn frame(
        &mut self,
        r: u32,
        base: u32,
        at: (u32, u32),
        size: (u32, u32),
        over: bool,
        z: i32,
        colour: Px,
    ) {
        let count = self.frames.len();
        let edit = frame_index(r, count);
        if edit.is_none() && count >= CAP {
            return;
        }
        if at.0 + size.0 > W || at.1 + size.1 > H {
            return;
        }
        let from = match (edit, base) {
            (Some(i), _) => Some(i),
            (None, 0) => None,
            (None, b) => match frame_index(b, count) {
                Some(i) => Some(i),
                None => return,
            },
        };
        let mut plane = from.map_or([[0; 4]; 6], |i| self.frames[i]);
        paint(&mut plane, at, size, over, &|_, _| colour);
        self.has_anim = true;
        match edit {
            Some(i) => {
                self.frames[i] = plane;
                if z != 0 {
                    self.gaps[i] = z.max(0) as u32;
                }
                if i == self.current {
                    self.shown_at = None;
                }
            }
            None => {
                self.frames.push(plane);
                self.gaps.push(if z == 0 { 40 } else { z.max(0) as u32 });
            }
        }
    }

    fn choose(&mut self, c: u32) {
        self.has_anim = true; // any `a=a` creates the animation record
        if let Some(i) = frame_index(c, self.frames.len()) {
            if i != self.current {
                self.current = i;
                self.shown_at = None;
            }
        }
    }

    fn control(&mut self, s: Option<u8>, v: u32, r: u32, z: i32) {
        self.has_anim = true;
        if z != 0 {
            if let Some(i) = frame_index(r, self.frames.len()) {
                self.gaps[i] = z.max(0) as u32;
            }
        }
        if let Some(s) = s {
            if self.state == 1 && s != 1 {
                self.shown_at = None;
            }
            self.loops = 0;
            self.state = s;
        }
        if v != 0 {
            self.max_loops = v - 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compose(
        &mut self,
        src: u32,
        dst: u32,
        at: (u32, u32),
        size: (u32, u32),
        from: (u32, u32),
        over: bool,
    ) {
        let count = self.frames.len();
        let (Some(si), Some(di)) = (frame_index(src, count), frame_index(dst, count)) else {
            return;
        };
        let (w, h) = (
            if size.0 == 0 { W } else { size.0 },
            if size.1 == 0 { H } else { size.1 },
        );
        if at.0 + w > W || at.1 + h > H || from.0 + w > W || from.1 + h > H {
            return;
        }
        let apart = |a: u32, b: u32, n: u32| a + n <= b;
        let separate = apart(at.0, from.0, w)
            || apart(from.0, at.0, w)
            || apart(at.1, from.1, h)
            || apart(from.1, at.1, h);
        if si == di && !separate {
            return;
        }
        let source = self.frames[si];
        paint(&mut self.frames[di], at, (w, h), over, &|i, j| {
            source[((from.1 + j) * W + from.0 + i) as usize]
        });
        self.has_anim = true;
        if di == self.current {
            self.shown_at = None;
        }
    }

    fn delete(&mut self, r: u32) {
        let count = self.frames.len();
        if count < 2 {
            return;
        }
        let n = (r as usize).clamp(1, count) - 1;
        self.frames.remove(n);
        self.gaps.remove(n);
        if n < self.current {
            self.current -= 1;
        } else if n == self.current {
            self.current = self.current.min(self.frames.len() - 1);
            self.shown_at = None;
        }
    }

    fn visible(&mut self, v: bool) {
        let want = v && self.has_anim;
        if want && !self.in_set {
            self.catch_up();
        }
        self.in_set = want;
    }

    fn tick(&mut self, dt: u64) {
        self.now += dt;
        if self.in_set {
            let now = self.now;
            self.step(now);
        }
    }
}

/// Runs `op` on the engine and on the model.
fn apply(env: &mut Env, m: &mut Model, op: &Op) {
    match *op {
        Op::Frame {
            r,
            base,
            x,
            y,
            w,
            h,
            over,
            z,
            colour,
        } => {
            let mut keys = format!("x={x},y={y}");
            if r != 0 {
                keys += &format!(",r={r}");
            }
            if base != 0 {
                keys += &format!(",c={base}");
            }
            if over {
                keys += ",X=1";
            }
            if z != 0 {
                keys += &format!(",z={z}");
            }
            frame(env, 1, w, h, PALETTE[colour], &format!("{keys},q=2"));
            m.frame(r, base, (x, y), (w, h), over, z, PALETTE[colour]);
        }
        Op::Choose(c) => {
            env.apc(&format!("a=a,i=1,c={c},q=2"));
            m.choose(c);
        }
        Op::Control { s, v, r, z } => {
            let mut keys = String::from("a=a,i=1");
            if let Some(s) = s {
                keys += &format!(",s={s}");
            }
            if v != 0 {
                keys += &format!(",v={v}");
            }
            if r != 0 {
                keys += &format!(",r={r}");
            }
            if z != 0 {
                keys += &format!(",z={z}");
            }
            env.apc(&format!("{keys},q=2"));
            m.control(s, v, r, z);
        }
        Op::Compose {
            src,
            dst,
            x,
            y,
            w,
            h,
            sx,
            sy,
            over,
        } => {
            let mode = if over { ",C=1" } else { "" };
            env.apc(&format!(
                "a=c,i=1,r={src},c={dst},x={x},y={y},w={w},h={h},X={sx},Y={sy}{mode},q=2"
            ));
            m.compose(src, dst, (x, y), (w, h), (sx, sy), over);
        }
        Op::DeleteFrame(r) => {
            env.apc(&format!("a=d,d=f,i=1,r={r},q=2"));
            m.delete(r);
        }
        Op::Visible(v) => {
            let ids: Vec<ImageId> = if v {
                ImageId::new(1).into_iter().collect()
            } else {
                Vec::new()
            };
            env.state.note_visible(&ids, m.now);
            m.visible(v);
        }
        Op::Tick(dt) => {
            m.tick(dt);
            env.state.tick(m.now);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn animation_matches_the_model(ops in proptest::collection::vec(op(), 1..40)) {
        let mut env = Env::new(roomy());
        image(&mut env, 1, W, H, ROOT);
        place(&mut env, 1);
        let mut model = Model::new();
        for op in ops {
            apply(&mut env, &mut model, &op);
            env.check();
            let want: Vec<u8> = model.frames[model.current].iter().flatten().copied().collect();
            prop_assert_eq!(shown(&env, 1), want, "shown pixels after {:?}", op);
            let image = env.state.store().image(ImageId::new(1).unwrap()).unwrap();
            prop_assert_eq!(image.frame_count(), model.frames.len(), "frame count after {:?}", op);
            prop_assert_eq!(image.frame_gaps(), model.gaps.clone(), "gaps after {:?}", op);
        }
    }
}

const REFUSALS: [&str; 5] = ["ENOENT", "EINVAL", "ENOSPC", "EBUSY", "ENOMEM"];

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn edge() -> impl Strategy<Value = u32> {
    prop_oneof![
        0u32..4,
        Just(u32::MAX),
        Just(u32::MAX - 1),
        Just(1u32 << 31)
    ]
}

#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn gap() -> impl Strategy<Value = i32> {
    prop_oneof![-1i32..3, Just(i32::MIN), Just(i32::MAX)]
}

/// Commands on image 1 (16x16) with offsets, frame numbers and gaps at their extremes and
/// payloads up to 8x8 (256 bytes).
#[allow(clippy::disallowed_types)] // proptest's `prop_oneof!` expands to `std::sync::Arc`
fn hostile() -> impl Strategy<Value = String> {
    prop_oneof![
        (
            1u32..9,
            1u32..9,
            edge(),
            edge(),
            edge(),
            edge(),
            gap(),
            any::<bool>()
        )
            .prop_map(|(w, h, r, c, x, y, z, over)| {
                let mode = if over { ",X=1" } else { "" };
                format!(
                    "a=f,f=32,s={w},v={h},i=1,r={r},c={c},x={x},y={y},z={z}{mode};{}",
                    solid(w, h, [7, 8, 9, 100])
                )
            }),
        (
            edge(),
            edge(),
            edge(),
            edge(),
            edge(),
            edge(),
            edge(),
            edge(),
            any::<bool>()
        )
            .prop_map(|(r, c, x, y, w, h, sx, sy, over)| {
                let mode = if over { ",C=1" } else { "" };
                format!("a=c,i=1,r={r},c={c},x={x},y={y},w={w},h={h},X={sx},Y={sy}{mode}")
            }),
        (edge(), edge(), edge(), gap(), 0u8..5)
            .prop_map(|(c, v, r, z, s)| format!("a=a,i=1,s={s},c={c},v={v},r={r},z={z}")),
        edge().prop_map(|r| format!("a=d,d=f,i=1,r={r}")),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn a_refused_command_changes_nothing(cmds in proptest::collection::vec(hostile(), 1..30)) {
        // One 16x16 image (1 KiB) alone on a 3.5 KiB screen budget: a staging area is 1 KiB
        // whatever the payload (half the loading cap), so one frame fits (2 KiB held, 3 KiB
        // while staging) and the next copy does not (4 KiB), while the staging itself always
        // finds room. So every refusal here is a refusal of a check or of a store-side charge,
        // never the loader evicting the only image, and the whole state must be as it was.
        let mut env = Env::new(limits().with_screen_bytes(3_584));
        image(&mut env, 1, 16, 16, [1, 2, 3, 255]);
        for cmd in cmds {
            let before = state_hash(&env, 1);
            env.apc(&cmd);
            if REFUSALS.iter().any(|code| env.last.contains(code)) {
                prop_assert_eq!(before, state_hash(&env, 1), "{} -> {}", cmd, env.last);
            }
            env.check();
        }
    }

    #[test]
    fn eviction_never_takes_the_image_being_edited(
        ops in proptest::collection::vec((0u8..3, 1u32..=4, 1u32..=3, 1u32..=3), 1..40)
    ) {
        // Four 16x16 images fill the 4 KiB screen budget; frames and composes of random images
        // evict the others. The edited image survives every operation that cannot have been
        // refused at staging: only a frame upload, whose staging charge has no pin, may
        // answer ENOENT for an image that existed.
        let mut env = Env::new(limits());
        for (kind, id, a, b) in ops {
            let existed = env.state.store().image(ImageId::new(id).unwrap()).is_some();
            let mut excused = false;
            match kind {
                0 => image(&mut env, id, 16, 16, [1, 2, 3, 255]),
                1 => excused = frame(&mut env, id, 8, 8, [9, 9, 9, 255], &format!("r={a},q=0")).contains("ENOENT"),
                _ => {
                    env.apc(&format!("a=c,i={id},r={a},c={b},x=0,y=0,w=8,h=8,X=8,Y=8,q=0"));
                }
            }
            env.check();
            if kind != 0 && existed && !excused {
                prop_assert!(
                    env.state.store().image(ImageId::new(id).unwrap()).is_some(),
                    "image {} was evicted by its own edit ({})", id, env.last
                );
            }
        }
    }
}

#[test]
fn a_frame_whose_staging_finds_no_room_is_refused_and_keeps_its_image() {
    // Two frames fit beside the image; the staging of a third needs room only the image's own
    // pixels could give, and the image is not evicted for it.
    let mut env = Env::new(limits().with_screen_bytes(3_584));
    image(&mut env, 1, 16, 16, [1, 2, 3, 255]);
    for r in ["4294967295", "4294967295"] {
        env.apc(&format!(
            "a=f,f=32,s=1,v=1,i=1,r={r},c=0,x=0,y=0,z=0;BwgJZA=="
        ));
        assert!(env.last.contains("OK"), "{}", env.last);
    }
    let before = state_hash(&env, 1);
    env.apc("a=f,f=32,s=1,v=1,i=1,r=0,c=0,x=0,y=0,z=0;BwgJZA==");
    assert!(env.last.contains("ENOSPC"), "{}", env.last);
    assert_eq!(before, state_hash(&env, 1));
    assert!(env.state.store().image(ImageId::new(1).unwrap()).is_some());
}
