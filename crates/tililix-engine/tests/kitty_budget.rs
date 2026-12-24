//! The memory model: leases that travel with their bytes, one pool, one pane share.
#![cfg(not(shuttle))]

use proptest::prelude::*;
use tililix_engine::graphics::budget::{
    ChargeKind, Charger, Evictor, GraphicsPool, Lease, NoEvictor, PaneShare, PixelBuf, Refused,
    Underpaid, WorkMeter,
};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::{thread, Arc};

struct Rig {
    pool: Arc<GraphicsPool>,
    pane: Arc<PaneShare>,
}

fn rig(limits: &GraphicsLimits) -> Rig {
    Rig {
        pool: GraphicsPool::new(limits.pool_bytes()),
        pane: PaneShare::new(limits),
    }
}

/// An evictor over leases: evicting drops the oldest one.
#[derive(Default)]
struct Store {
    leases: Vec<Lease>,
}

impl Evictor for Store {
    fn evictable_bytes(&self) -> u64 {
        self.leases.iter().map(Lease::bytes).sum()
    }

    fn evict_one(&mut self) -> Option<u64> {
        if self.leases.is_empty() {
            None
        } else {
            Some(self.leases.remove(0).bytes())
        }
    }
}

fn charge<'a>(
    rig: &'a Rig,
    slot: ScreenKey,
    active: &'a mut dyn Evictor,
    inactive: Option<&'a mut dyn Evictor>,
    n: u64,
    kind: ChargeKind,
) -> Result<Lease, Refused> {
    Charger::new(&rig.pool, &rig.pane, slot, active, inactive).charge(n, kind)
}

fn plain(rig: &Rig, slot: ScreenKey, n: u64, kind: ChargeKind) -> Result<Lease, Refused> {
    charge(rig, slot, &mut NoEvictor, None, n, kind)
}

#[test]
fn a_lease_travels_with_its_bytes_and_dropping_it_anywhere_frees_them() {
    let rig = rig(&GraphicsLimits::tiny());
    let lease = plain(&rig, ScreenKey::Primary, 1_000, ChargeKind::Pixels).expect("fits");
    assert_eq!(rig.pool.used(), 1_000);
    assert_eq!(rig.pane.screen_used(ScreenKey::Primary), 1_000);
    assert_eq!(rig.pane.screen_used(ScreenKey::Alternate), 0);
    assert_eq!(rig.pane.in_flight(), 0);
    thread::spawn(move || drop(lease)).join().expect("worker");
    assert_eq!(rig.pool.used(), 0);
    assert_eq!(rig.pane.screen_used(ScreenKey::Primary), 0);
    assert_eq!(rig.pool.accounting_errors(), 0);
}

#[test]
fn in_flight_kinds_count_against_the_pane_until_settled() {
    let rig = rig(&GraphicsLimits::tiny());
    for kind in [
        ChargeKind::Upload,
        ChargeKind::DecodeInput,
        ChargeKind::FileRead,
    ] {
        let lease = plain(&rig, ScreenKey::Primary, 500, kind).expect("fits");
        assert!(lease.is_in_flight(), "{kind:?}");
        assert_eq!(rig.pane.in_flight(), 500, "{kind:?}");
        drop(lease);
        assert_eq!(rig.pane.in_flight(), 0, "{kind:?}");
    }
    for kind in [
        ChargeKind::Pixels,
        ChargeKind::Placement,
        ChargeKind::DecodeOutput,
        ChargeKind::FrameCopy,
    ] {
        let lease = plain(&rig, ScreenKey::Primary, 500, kind).expect("fits");
        assert!(!lease.is_in_flight(), "{kind:?}");
        assert_eq!(rig.pane.in_flight(), 0, "{kind:?}");
    }
    let mut upload = plain(&rig, ScreenKey::Primary, 700, ChargeKind::Upload).expect("fits");
    assert_eq!(rig.pane.in_flight(), 700);
    upload.settle();
    assert_eq!(rig.pane.in_flight(), 0);
    assert_eq!(
        rig.pane.screen_used(ScreenKey::Primary),
        700,
        "settling keeps the screen charge"
    );
    drop(upload);
    assert_eq!(rig.pane.screen_used(ScreenKey::Primary), 0);
    assert_eq!(rig.pool.accounting_errors(), 0);
}

#[test]
fn shrinking_a_lease_gives_back_the_difference() {
    let rig = rig(&GraphicsLimits::tiny());
    let mut lease = plain(&rig, ScreenKey::Primary, 1_000, ChargeKind::Upload).expect("fits");
    lease.shrink_to(400);
    assert_eq!(
        (lease.bytes(), rig.pool.used(), rig.pane.in_flight()),
        (400, 400, 400)
    );
    lease.shrink_to(900);
    assert_eq!(lease.bytes(), 400, "shrinking never grows");
    drop(lease);
    assert_eq!(rig.pool.used(), 0);
    assert_eq!(rig.pool.accounting_errors(), 0);
}

#[test]
fn splitting_a_lease_moves_bytes_without_changing_the_totals() {
    let rig = rig(&GraphicsLimits::tiny());
    let mut lease = plain(&rig, ScreenKey::Alternate, 1_000, ChargeKind::Upload).expect("fits");
    let part = lease.split_off(300);
    assert_eq!((lease.bytes(), part.bytes()), (700, 300));
    assert_eq!(rig.pool.used(), 1_000);
    assert_eq!(rig.pane.screen_used(ScreenKey::Alternate), 1_000);
    assert_eq!(rig.pane.in_flight(), 1_000);
    let all = lease.split_off(10_000);
    assert_eq!(
        (lease.bytes(), all.bytes()),
        (0, 700),
        "a split is clamped to what the lease holds"
    );
    drop(part);
    assert_eq!(rig.pool.used(), 700);
    drop(all);
    drop(lease);
    assert_eq!(rig.pool.used(), 0);
    assert_eq!(rig.pool.accounting_errors(), 0);
}

#[test]
fn a_pixel_buffer_must_be_paid_for() {
    let rig = rig(&GraphicsLimits::tiny());
    let lease = plain(&rig, ScreenKey::Primary, 256, ChargeKind::Pixels).expect("fits");
    let short = PixelBuf::new(vec![0; 300].into_boxed_slice(), lease);
    assert_eq!(short.err(), Some(Underpaid));
    assert_eq!(rig.pool.used(), 0, "the refused buffer released its lease");
    let lease = plain(&rig, ScreenKey::Primary, 300, ChargeKind::Pixels).expect("fits");
    let buf = PixelBuf::new(vec![0; 300].into_boxed_slice(), lease).expect("paid");
    assert_eq!((buf.bytes.len(), buf.lease_bytes()), (300, 300));
    assert_eq!(rig.pool.used(), 300);
    drop(buf);
    assert_eq!(rig.pool.used(), 0);
}

#[test]
fn the_pool_returns_to_zero_after_every_drop() {
    let rig = rig(&GraphicsLimits::tiny());
    let mut held = Vec::new();
    for (i, kind) in [
        ChargeKind::Pixels,
        ChargeKind::Placement,
        ChargeKind::Upload,
        ChargeKind::DecodeInput,
        ChargeKind::DecodeOutput,
        ChargeKind::FileRead,
        ChargeKind::FrameCopy,
    ]
    .into_iter()
    .enumerate()
    {
        let slot = if i % 2 == 0 {
            ScreenKey::Primary
        } else {
            ScreenKey::Alternate
        };
        held.push(plain(&rig, slot, 256 + i as u64, kind).expect("fits"));
    }
    assert!(rig.pool.used() > 0);
    held.reverse();
    drop(held);
    assert_eq!(rig.pool.used(), 0);
    assert_eq!(rig.pane.in_flight(), 0);
    assert_eq!(rig.pane.screen_used(ScreenKey::Primary), 0);
    assert_eq!(rig.pane.screen_used(ScreenKey::Alternate), 0);
    assert_eq!(rig.pool.accounting_errors(), 0);
}

#[test]
fn generations_are_strictly_increasing_and_never_zero() {
    let pool = GraphicsPool::new(1_000);
    let mut last = 0;
    for _ in 0..1_000 {
        let next = pool.next_generation();
        assert!(next > last);
        last = next;
    }
    assert_ne!(GraphicsPool::new(1).next_generation(), 0);
}

fn store_of(rig: &Rig, slot: ScreenKey, sizes: &[u64]) -> Store {
    let mut store = Store::default();
    for size in sizes {
        store
            .leases
            .push(plain(rig, slot, *size, ChargeKind::Pixels).expect("fits"));
    }
    store
}

#[test]
fn a_charge_evicts_its_own_images_oldest_first_until_it_fits() {
    let rig = rig(&GraphicsLimits::tiny());
    let mut store = store_of(&rig, ScreenKey::Primary, &[1_000, 1_001, 1_002, 1_003]);
    let mut charger = Charger::new(&rig.pool, &rig.pane, ScreenKey::Primary, &mut store, None);
    let lease = charger
        .charge(2_048, ChargeKind::Pixels)
        .expect("fits after eviction");
    assert_eq!(charger.evictions(), 2);
    let sizes: Vec<u64> = store.leases.iter().map(Lease::bytes).collect();
    assert_eq!(sizes, [1_002, 1_003], "the two oldest went");
    assert_eq!(
        rig.pane.screen_used(ScreenKey::Primary),
        1_002 + 1_003 + 2_048
    );
    drop(lease);
    assert_eq!(rig.pool.refusals(), 0);
}

#[test]
fn a_full_cache_accepts_an_upload_that_fits_after_eviction() {
    let rig = rig(&GraphicsLimits::tiny());
    let mut store = store_of(&rig, ScreenKey::Primary, &[1_000, 1_000, 1_000, 1_000]);
    assert_eq!(rig.pane.screen_used(ScreenKey::Primary), 4_000);
    let mut charger = Charger::new(&rig.pool, &rig.pane, ScreenKey::Primary, &mut store, None);
    let upload = charger
        .charge(2_048, ChargeKind::Upload)
        .expect("evicts, then fits");
    assert!(upload.is_in_flight());
    assert_eq!(rig.pool.accounting_errors(), 0);
}

#[test]
fn the_inactive_screen_is_evicted_first() {
    let limits = GraphicsLimits::tiny();
    let rig = Rig {
        pool: GraphicsPool::new(5_000),
        pane: PaneShare::new(&limits),
    };
    let mut inactive = store_of(&rig, ScreenKey::Primary, &[3_000]);
    let mut active = store_of(&rig, ScreenKey::Alternate, &[1_500]);
    let mut charger = Charger::new(
        &rig.pool,
        &rig.pane,
        ScreenKey::Alternate,
        &mut active,
        Some(&mut inactive),
    );
    let lease = charger
        .charge(1_000, ChargeKind::Pixels)
        .expect("fits once the primary goes");
    assert_eq!(charger.evictions(), 1);
    assert!(inactive.leases.is_empty(), "the inactive screen paid first");
    assert_eq!(active.leases.len(), 1, "the active screen kept its image");
    drop(lease);
}

#[test]
fn a_charge_larger_than_any_budget_is_refused_without_evicting() {
    let limits = GraphicsLimits::tiny();
    let rig = rig(&limits);
    let mut store = store_of(&rig, ScreenKey::Primary, &[1_000]);
    let before = rig.pool.refusals();
    for (n, kind) in [
        (limits.screen_bytes() + 1, ChargeKind::Pixels),
        (limits.pool_bytes() + 1, ChargeKind::Pixels),
        (limits.loading_bytes() + 1, ChargeKind::Upload),
        (limits.in_flight_bytes() + 1, ChargeKind::FileRead),
    ] {
        let mut charger = Charger::new(&rig.pool, &rig.pane, ScreenKey::Primary, &mut store, None);
        assert_eq!(
            charger.charge(n, kind).err(),
            Some(Refused::TooBig),
            "{n} {kind:?}"
        );
        assert_eq!(charger.evictions(), 0);
    }
    assert_eq!(store.leases.len(), 1);
    assert_eq!(rig.pool.refusals(), before + 4);
}

#[test]
fn a_decode_output_may_exceed_the_in_flight_cap() {
    let limits = GraphicsLimits::tiny().with_screen_bytes(12_000);
    let rig = rig(&limits);
    let lease = plain(
        &rig,
        ScreenKey::Primary,
        limits.in_flight_bytes() + 1,
        ChargeKind::DecodeOutput,
    );
    assert!(
        lease.is_ok(),
        "the output of a 64 Mpx PNG is larger than the in-flight cap"
    );
}

#[test]
fn other_panes_are_never_touched_and_the_charge_gets_enospc() {
    let limits = GraphicsLimits::tiny();
    let pool = GraphicsPool::new(5_000);
    let mine = Rig {
        pool: Arc::clone(&pool),
        pane: PaneShare::new(&limits),
    };
    let theirs = Rig {
        pool: Arc::clone(&pool),
        pane: PaneShare::new(&limits),
    };
    let mut their_store = store_of(&theirs, ScreenKey::Primary, &[4_000]);
    let mut my_store = store_of(&mine, ScreenKey::Primary, &[400]);
    let mut charger = Charger::new(
        &mine.pool,
        &mine.pane,
        ScreenKey::Primary,
        &mut my_store,
        None,
    );
    assert_eq!(
        charger.charge(1_500, ChargeKind::Pixels).err(),
        Some(Refused::Full)
    );
    assert_eq!(
        charger.evictions(),
        0,
        "its own image could not cover the missing bytes"
    );
    assert_eq!(my_store.leases.len(), 1);
    assert_eq!(
        their_store.leases.len(),
        1,
        "the other pane's image is untouched"
    );
    assert_eq!(pool.used(), 4_400);
    assert_eq!(pool.refusals(), 1);
    drop(their_store.leases.remove(0));
}

#[test]
fn the_in_flight_cap_refuses_without_evicting() {
    let limits = GraphicsLimits::tiny()
        .with_screen_bytes(16_384)
        .with_pool_bytes(32_768)
        .with_in_flight_bytes(8_192);
    let rig = rig(&limits);
    let mut store = store_of(&rig, ScreenKey::Primary, &[1_000]);
    let mut uploads = Vec::new();
    for _ in 0..4 {
        uploads.push(
            plain(&rig, ScreenKey::Alternate, 2_048, ChargeKind::Upload).expect("under the cap"),
        );
    }
    assert_eq!(rig.pane.in_flight(), 8_192);
    let mut charger = Charger::new(&rig.pool, &rig.pane, ScreenKey::Primary, &mut store, None);
    assert_eq!(
        charger.charge(2_048, ChargeKind::Upload).err(),
        Some(Refused::Full)
    );
    assert_eq!(
        charger.evictions(),
        0,
        "evicting images cannot lower the in-flight total"
    );
    assert_eq!(store.leases.len(), 1);
}

#[test]
fn a_growing_upload_is_capped_per_transfer_on_its_total() {
    let rig = rig(&GraphicsLimits::tiny());
    let mut none = NoEvictor;
    let mut charger = Charger::new(&rig.pool, &rig.pane, ScreenKey::Primary, &mut none, None);
    let mut lease = charger
        .charge(1_000, ChargeKind::Upload)
        .expect("first chunk");
    charger.grow(&mut lease, 1_000).expect("second chunk");
    assert_eq!(lease.bytes(), 2_000);
    assert_eq!(
        charger.grow(&mut lease, 100).err(),
        Some(Refused::TooBig),
        "2,100 > 2,048"
    );
    assert_eq!(lease.bytes(), 2_000, "a refused growth changes nothing");
    assert_eq!(rig.pool.used(), 2_000);
    lease.shrink_to(1_500);
    charger
        .grow(&mut lease, 500)
        .expect("room again after a shrink");
}

#[test]
fn a_lease_from_another_pane_cannot_be_grown_here() {
    let one = rig(&GraphicsLimits::tiny());
    let two = rig(&GraphicsLimits::tiny());
    let mut lease = plain(&one, ScreenKey::Primary, 100, ChargeKind::Pixels).expect("fits");
    let mut none = NoEvictor;
    let mut charger = Charger::new(&two.pool, &two.pane, ScreenKey::Primary, &mut none, None);
    assert_eq!(charger.grow(&mut lease, 100).err(), Some(Refused::TooBig));
    assert_eq!((one.pool.used(), two.pool.used()), (100, 0));
}

#[test]
fn lowering_a_screen_limit_refuses_new_charges() {
    let rig = rig(&GraphicsLimits::tiny());
    let held = plain(&rig, ScreenKey::Primary, 2_000, ChargeKind::Pixels).expect("fits");
    rig.pane.set_screen_limit(ScreenKey::Primary, 1_000);
    assert_eq!(rig.pane.screen_limit(ScreenKey::Primary), 1_000);
    assert_eq!(
        plain(&rig, ScreenKey::Primary, 100, ChargeKind::Pixels).err(),
        Some(Refused::Full)
    );
    rig.pane.set_screen_limit(ScreenKey::Primary, 0);
    assert_eq!(
        plain(&rig, ScreenKey::Primary, 1, ChargeKind::Pixels).err(),
        Some(Refused::TooBig)
    );
    drop(held);
}

#[derive(Debug, Clone)]
enum Op {
    Charge { slot: bool, kind: usize, n: u64 },
    DropOldest,
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint list bans.
#[allow(clippy::disallowed_types)]
fn ops() -> impl Strategy<Value = Vec<Op>> {
    proptest::collection::vec(
        prop_oneof![
            (any::<bool>(), 0_usize..7, 0_u64..3_000).prop_map(|(slot, kind, n)| Op::Charge {
                slot,
                kind,
                n
            }),
            Just(Op::DropOldest),
        ],
        0..80,
    )
}

proptest! {
    #[test]
    fn random_charges_and_drops_keep_every_counter_within_its_limit(ops in ops()) {
        const KINDS: [ChargeKind; 7] = [
            ChargeKind::Pixels,
            ChargeKind::Placement,
            ChargeKind::Upload,
            ChargeKind::DecodeInput,
            ChargeKind::DecodeOutput,
            ChargeKind::FileRead,
            ChargeKind::FrameCopy,
        ];
        let limits = GraphicsLimits::tiny();
        let rig = rig(&limits);
        let mut live: Vec<Lease> = Vec::new();
        for op in ops {
            match op {
                Op::Charge { slot, kind, n } => {
                    let slot = if slot { ScreenKey::Alternate } else { ScreenKey::Primary };
                    if let Ok(lease) = plain(&rig, slot, n, KINDS[kind]) {
                        live.push(lease);
                    }
                }
                Op::DropOldest => {
                    if !live.is_empty() {
                        live.remove(0);
                    }
                }
            }
            let total: u64 = live.iter().map(Lease::bytes).sum();
            let in_flight: u64 = live.iter().filter(|l| l.is_in_flight()).map(Lease::bytes).sum();
            prop_assert_eq!(rig.pool.used(), total);
            prop_assert_eq!(rig.pane.in_flight(), in_flight);
            prop_assert!(rig.pool.used() <= limits.pool_bytes());
            prop_assert!(rig.pane.in_flight() <= limits.in_flight_bytes());
            for slot in [ScreenKey::Primary, ScreenKey::Alternate] {
                let held: u64 = live.iter().filter(|l| l.screen() == slot).map(Lease::bytes).sum();
                prop_assert_eq!(rig.pane.screen_used(slot), held);
                prop_assert!(rig.pane.screen_used(slot) <= limits.screen_bytes());
            }
            prop_assert_eq!(rig.pool.accounting_errors(), 0);
        }
        drop(live);
        prop_assert_eq!(rig.pool.used(), 0);
    }
}

#[test]
fn the_meter_starts_at_the_burst_and_spends_only_what_it_has() {
    let mut meter = WorkMeter::new(&GraphicsLimits::tiny());
    assert_eq!(meter.credit(), 1_000);
    assert!(meter.spend(400));
    assert_eq!(meter.credit(), 600);
    assert!(!meter.spend(601), "a refused spend pays nothing");
    assert_eq!(meter.credit(), 600);
    assert!(meter.spend(600));
    assert!(!meter.spend(1));
    assert!(meter.spend(0));
}

#[test]
fn credit_is_earned_per_apc_byte_up_to_the_cap() {
    let mut meter = WorkMeter::new(&GraphicsLimits::tiny());
    meter.on_apc_bytes(100);
    assert_eq!(meter.credit(), 1_400, "4 units per byte");
    meter.on_apc_bytes(1_000_000);
    assert_eq!(meter.credit(), 4_000, "capped");
    meter.on_apc_bytes(u64::MAX);
    assert_eq!(
        meter.credit(),
        4_000,
        "a huge slice saturates instead of wrapping"
    );
}

#[test]
fn removals_draw_the_credit_down_to_zero_and_the_debt_is_forgiven() {
    let mut meter = WorkMeter::new(&GraphicsLimits::tiny());
    meter.spend_unrefusable(300);
    assert_eq!(meter.credit(), 700);
    meter.spend_unrefusable(10_000);
    assert_eq!(meter.credit(), 0);
    assert!(!meter.spend(1));
    meter.on_apc_bytes(1);
    assert!(meter.spend(4), "the debt did not carry over");
}

proptest! {
    /// The credit depends only on the total of APC bytes, never on how they were sliced.
    #[test]
    fn work_credit_is_slice_independent(slices in proptest::collection::vec(0_u64..100_000, 0..20), cut in 0_usize..20) {
        let limits = GraphicsLimits::tiny();
        let mut whole = WorkMeter::new(&limits);
        whole.on_apc_bytes(slices.iter().sum());
        let mut parts = WorkMeter::new(&limits);
        for slice in &slices {
            parts.on_apc_bytes(*slice);
        }
        let mut split = WorkMeter::new(&limits);
        let cut = cut.min(slices.len());
        split.on_apc_bytes(slices[..cut].iter().sum());
        split.on_apc_bytes(slices[cut..].iter().sum());
        prop_assert_eq!(whole.credit(), parts.credit());
        prop_assert_eq!(whole.credit(), split.credit());
    }
}

#[test]
fn the_default_meter_matches_the_documented_numbers() {
    let mut meter = WorkMeter::new(&GraphicsLimits::default());
    assert_eq!(meter.credit(), 4_000_000);
    meter.on_apc_bytes(65_536);
    assert_eq!(
        meter.credit(),
        10_291_456,
        "a 64 KiB read earns about 6.3 M units"
    );
    meter.on_apc_bytes(1_000_000);
    assert_eq!(meter.credit(), 16_000_000);
}

#[test]
fn twenty_panes_cannot_exceed_the_pool() {
    let limits = GraphicsLimits::tiny();
    let pool = GraphicsPool::new(16_384);
    let mut workers = Vec::new();
    for _ in 0..20 {
        let pool = Arc::clone(&pool);
        let pane = PaneShare::new(&limits);
        workers.push(thread::spawn(move || {
            let mut granted = 0_u32;
            for _ in 0..300 {
                if let Ok(lease) =
                    Charger::new(&pool, &pane, ScreenKey::Primary, &mut NoEvictor, None)
                        .charge(3_000, ChargeKind::Pixels)
                {
                    assert!(pool.used() <= pool.limit(), "the pool went over its limit");
                    granted += 1;
                    drop(lease);
                }
            }
            granted
        }));
    }
    let granted: u32 = workers.into_iter().map(|w| w.join().expect("worker")).sum();
    assert!(granted > 0, "at least some charges fit");
    assert_eq!(pool.used(), 0);
    assert_eq!(pool.accounting_errors(), 0);
}

#[test]
fn pool_never_exceeds_limit_two_threads() {
    let limits = GraphicsLimits::tiny();
    let pool = GraphicsPool::new(6_000);
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let pool = Arc::clone(&pool);
            let pane = PaneShare::new(&limits);
            thread::spawn(move || {
                for _ in 0..2_000 {
                    if let Ok(lease) =
                        Charger::new(&pool, &pane, ScreenKey::Primary, &mut NoEvictor, None)
                            .charge(4_000, ChargeKind::Pixels)
                    {
                        assert!(pool.used() <= 6_000);
                        drop(lease);
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("worker");
    }
    assert_eq!(pool.used(), 0);
}

#[test]
fn generations_are_unique_across_threads() {
    let pool = GraphicsPool::new(1);
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let pool = Arc::clone(&pool);
            thread::spawn(move || {
                (0..1_000)
                    .map(|_| pool.next_generation())
                    .collect::<Vec<u64>>()
            })
        })
        .collect();
    let mut all: Vec<u64> = workers
        .into_iter()
        .flat_map(|w| w.join().expect("worker"))
        .collect();
    let total = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), total);
}

#[test]
fn a_charge_the_pane_cannot_free_enough_for_evicts_nothing() {
    let limits = GraphicsLimits::tiny();
    let pool = GraphicsPool::new(5_000);
    let mine = Rig {
        pool: Arc::clone(&pool),
        pane: PaneShare::new(&limits),
    };
    let theirs = Rig {
        pool: Arc::clone(&pool),
        pane: PaneShare::new(&limits),
    };
    let mut their_store = store_of(&theirs, ScreenKey::Primary, &[4_000]);
    let mut my_store = store_of(&mine, ScreenKey::Primary, &[400]);
    let mut charger = Charger::new(
        &mine.pool,
        &mine.pane,
        ScreenKey::Primary,
        &mut my_store,
        None,
    );
    assert_eq!(
        charger.charge(1_500, ChargeKind::Pixels).err(),
        Some(Refused::Full)
    );
    assert_eq!(
        charger.evictions(),
        0,
        "evicting 400 bytes cannot free the 900 missing"
    );
    assert_eq!(
        my_store.leases.len(),
        1,
        "the image was not dropped for nothing"
    );
    assert_eq!(pool.refusals(), 1);
    drop(their_store.leases.remove(0));
}

#[test]
fn a_lease_from_another_pane_is_an_accounting_error_not_a_refusal() {
    let one = rig(&GraphicsLimits::tiny());
    let two = rig(&GraphicsLimits::tiny());
    let mut lease = plain(&one, ScreenKey::Primary, 100, ChargeKind::Pixels).expect("fits");
    let mut none = NoEvictor;
    let mut charger = Charger::new(&two.pool, &two.pane, ScreenKey::Primary, &mut none, None);
    assert_eq!(charger.grow(&mut lease, 100).err(), Some(Refused::TooBig));
    assert_eq!(two.pool.refusals(), 0);
    assert_eq!(two.pool.accounting_errors(), 1);
}

#[test]
fn the_frame_work_pool_is_paid_with_the_main_meter_or_not_at_all() {
    let limits = GraphicsLimits::tiny(); // main burst 1,000; frame burst 1,000, cap 4,000, 4 a byte
    let mut meter = WorkMeter::new(&limits);
    assert!(
        !meter.spend_frame(10, 1_001),
        "short frame credit pays nothing"
    );
    assert!(
        !meter.spend_frame(1_001, 10),
        "short main credit pays nothing"
    );
    assert_eq!((meter.credit(), meter.frame_credit()), (1_000, 1_000));
    assert!(meter.spend_frame(400, 600));
    assert_eq!((meter.credit(), meter.frame_credit()), (600, 400));
    meter.earn_frame(1_000_000);
    assert_eq!(
        meter.frame_credit(),
        4_000,
        "earned credit stops at the cap"
    );
}
