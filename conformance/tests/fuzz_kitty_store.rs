//! Fuzz target for the Kitty image store: random placement, delete, transmission, scroll and
//! limit commands against a pane that shares a small pool. After every step the store's
//! invariants hold and the pool's books balance; after the last the pool is back at zero.

use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::response::KittyResponse;
use tililix_engine::graphics::rig::fakes::FakeRequests;
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::graphics::store::{GraphicsConfig, GraphicsState};
use tililix_engine::graphics::streams::{ApcCx, KittyStreams};
use tililix_engine::parser::{StreamEvent, StreamKind, Terminator};
use tililix_engine::storage::ScreenKey;

/// One APC `G` fed as the parser delivers it: `Begin`, one `Data`, `End`.
fn feed(
    state: &mut GraphicsState,
    scr: &mut FakeScreen,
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

/// The command a fuzz step stands for: small id spaces, so commands collide on purpose.
fn command(kind: u8, a: u8, b: u8, c: u8) -> String {
    let (i, p, q) = (1 + a % 6, 1 + b % 4, 1 + c % 4);
    let parent = 1 + (a ^ b) % 6;
    match kind % 14 {
        0 => format!("a=t,f=32,s=1,v=1,i={i},q=2;AAAAAA=="),
        1 => format!("a=T,f=32,s=1,v=1,i={i},p={p},q=2;AAAAAA=="),
        2 => format!("a=p,i={i},p={p}"),
        3 => format!("a=p,i={i},p={p},P={parent},Q={q}"),
        4 => format!("a=p,i={i},p={p},U=1"),
        5 => format!("a=p,i={i}"),
        6 => format!("a=d,d=i,i={i},p={p}"),
        7 => format!("a=d,d=I,i={i}"),
        8 => format!(
            "a=d,d=p,x={},y={}",
            1 + u32::from(a) % 90,
            1 + u32::from(b) % 30
        ),
        9 => format!(
            "a=d,d={},x={}",
            ["x", "X", "y", "Y"][usize::from(c % 4)],
            1 + a % 90
        ),
        10 => format!(
            "a=d,d={},z={}",
            ["z", "Z"][usize::from(c % 2)],
            i32::from(a % 3) - 1
        ),
        11 => format!(
            "a=d,d={},x={},y={}",
            ["r", "R"][usize::from(c % 2)],
            a % 8,
            b % 8
        ),
        12 => "a=d,d=a".to_string(),
        _ => "a=d,d=A".to_string(),
    }
}

#[test]
fn random_commands_keep_the_store_consistent_and_the_pool_balanced() {
    bolero::check!()
        .with_type::<(bool, Vec<(u8, u8, u8, u8, u8)>)>()
        .for_each(|(history, steps)| {
            let limits = GraphicsLimits::default()
                .with_images(4)
                .with_placements(6)
                .with_pool_bytes(8 * 1024)
                .with_screen_bytes(8 * 1024)
                .with_in_flight_bytes(4 * 1024)
                .with_loading_bytes(2 * 1024)
                .validated()
                .expect("valid limits");
            let pool = GraphicsPool::new(limits.pool_bytes());
            let cfg = GraphicsConfig::try_new(pool.clone(), limits).expect("valid limits");
            let mut state = GraphicsState::new(&cfg, ScreenKey::Primary);
            let mut scr = FakeScreen::new(24, 80, (10, 20));
            if !*history {
                scr = scr.without_history();
            }
            let mut streams = KittyStreams::new(&cfg.limits);
            let mut requests = FakeRequests::default();
            for &(kind, a, b, c, row) in steps.iter().take(64) {
                match kind % 16 {
                    14 => {
                        scr.scroll_up(u64::from(a % 5));
                        let mut events = scr.take_events();
                        state.on_anchor_events(&mut events, &mut scr);
                    }
                    15 => state.set_limit(u64::from(a % 32 + 1) * 256, &mut scr),
                    _ => {
                        scr.set_cursor(u16::from(row % 24), u16::from(c % 80));
                        feed(
                            &mut state,
                            &mut scr,
                            &mut streams,
                            &mut requests,
                            command(kind, a, b, c).as_bytes(),
                        );
                    }
                }
                state.store().check_invariants().expect("store invariants");
                assert_eq!(pool.accounting_errors(), 0);
            }
            drop((state, streams));
            assert_eq!(pool.used(), 0);
        });
}
