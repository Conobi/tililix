//! `Plan` (what the first chunk declares) and `Staged` (its leased payload buffer).

use tililix_engine::graphics::budget::{
    ChargeKind, Charger, GraphicsPool, Lease, NoEvictor, PaneShare,
};
use tililix_engine::graphics::command::{Command, Payload, Quiet};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::response::{InvalWhat, KittyMessage};
use tililix_engine::graphics::rig::png::solid;
use tililix_engine::graphics::transfer::{png_header, reply_for, Fail, Plan, StageParams, Staged};
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::Arc;

fn plan(control: &str, mediums: FileMediums) -> Result<Plan, KittyMessage> {
    let command = Command::parse(control.as_bytes(), Payload::None).expect("parses");
    Plan::new(&command, &GraphicsLimits::default(), mediums)
}

fn inval(what: InvalWhat) -> KittyMessage {
    KittyMessage::Inval(what)
}

#[test]
fn the_plan_derives_sizes_and_caps_from_the_keys() {
    let raw = plan("a=t,f=32,s=2,v=2,i=1", FileMediums::Off).expect("plan");
    assert_eq!((raw.expected, raw.declared_cap, raw.data_cap), (16, 16, 16));
    assert_eq!(raw.over, inval(InvalWhat::InvalidData));
    let rgb = plan("a=t,f=24,s=3,v=2", FileMediums::Off).expect("plan");
    assert_eq!((rgb.expected, rgb.declared_cap), (18, 18));
    let z = plan("a=t,f=32,s=40,v=40,o=z", FileMediums::Off).expect("plan");
    assert_eq!((z.expected, z.declared_cap), (6_400, 6_400 + 400 + 4_096));
    let png = plan("a=t,f=100", FileMediums::Off).expect("plan");
    assert_eq!(
        (png.expected, png.declared_cap, png.over),
        (0, 50_331_648, KittyMessage::TooBig)
    );
    let png_z = plan("a=t,f=100,o=z", FileMediums::Off).expect("plan");
    assert_eq!(png_z.declared_cap, 50_331_648 + 50_331_648 / 16 + 4_096);
    let ignored =
        plan("a=t,f=100,s=99999,v=0", FileMediums::Off).expect("s and v are ignored for PNG");
    assert_eq!(ignored.expected, 0);
}

#[test]
fn the_plan_refuses_what_the_spec_refuses_before_any_byte_is_staged() {
    let off = FileMediums::Off;
    assert_eq!(
        plan("a=t,f=32,v=2", off).unwrap_err(),
        inval(InvalWhat::DimensionsRequired)
    );
    assert_eq!(
        plan("a=t,f=24,s=2", off).unwrap_err(),
        inval(InvalWhat::DimensionsRequired)
    );
    assert_eq!(
        plan("a=t,f=32,s=10001,v=1", off).unwrap_err(),
        inval(InvalWhat::DimensionsTooLarge)
    );
    assert_eq!(
        plan("a=t,f=32,s=9000,v=9000", off).unwrap_err(),
        inval(InvalWhat::DimensionsTooLarge)
    );
    assert_eq!(
        plan("a=t,f=8,s=1,v=1", off).unwrap_err(),
        inval(InvalWhat::UnsupportedFormat)
    );
    assert_eq!(
        plan("a=t,f=32,s=1,v=1,o=x", off).unwrap_err(),
        inval(InvalWhat::UnsupportedCompression)
    );
    assert_eq!(
        plan("a=t,f=32,s=1,v=1,i=1,I=2", off).unwrap_err(),
        inval(InvalWhat::IdAndNumber)
    );
    assert_eq!(
        plan("a=t,f=32,s=1,v=1,t=s", FileMediums::On).unwrap_err(),
        inval(InvalWhat::UnsupportedMedium)
    );
    assert_eq!(
        plan("a=t,f=32,s=1,v=1,t=f", off).unwrap_err(),
        inval(InvalWhat::UnsupportedMedium)
    );
    assert_eq!(
        plan("a=t,f=32,s=1,v=1,t=t", off).unwrap_err(),
        inval(InvalWhat::UnsupportedMedium)
    );
}

#[test]
fn a_file_medium_stages_only_the_path() {
    let file = plan("a=t,f=32,s=100,v=100,t=f,i=4", FileMediums::On).expect("plan");
    assert_eq!(file.declared_cap, 4_096, "the payload is a path");
    assert_eq!(file.over, inval(InvalWhat::PathTooLong));
    assert_eq!(
        file.expected, 40_000,
        "the file will be checked against this"
    );
    assert_eq!(file.data_cap, 40_000, "and may not be longer than this");
    let png = plan("a=t,f=100,t=t", FileMediums::On).expect("plan");
    assert_eq!((png.declared_cap, png.data_cap), (4_096, 50_331_648));
}

#[test]
fn query_and_frame_commands_get_plans_too_and_other_actions_do_not() {
    assert!(plan("a=q,f=32,s=1,v=1,i=1", FileMediums::Off).is_ok());
    assert!(plan("a=T,f=32,s=1,v=1,i=1,c=2", FileMediums::Off).is_ok());
    assert!(plan("a=f,f=32,s=1,v=1,i=1", FileMediums::Off).is_ok());
    assert!(plan("a=p,i=1", FileMediums::Off).is_err());
}

#[test]
fn png_header_reads_the_dimensions_and_nothing_else() {
    assert_eq!(png_header(&solid(7, 9, [0; 4])), Some((7, 9)));
    assert_eq!(png_header(&[]), None);
    assert_eq!(
        png_header(&solid(7, 9, [0; 4])[..32]),
        None,
        "33 bytes are needed"
    );
    assert_eq!(png_header(&solid(7, 9, [0; 4])[..33]), Some((7, 9)));
    let mut bad = solid(7, 9, [0; 4]);
    bad[1] = b'X';
    assert_eq!(png_header(&bad), None, "signature");
    let mut not_ihdr = solid(7, 9, [0; 4]);
    not_ihdr[12] = b'J';
    assert_eq!(png_header(&not_ihdr), None, "first chunk");
}

#[test]
fn replies_follow_the_quiet_rule_and_need_something_to_name() {
    use tililix_engine::graphics::command::Identifiers;
    let ids = Identifiers {
        image_id: 7,
        image_number: 0,
        placement_id: 0,
    };
    let none = Identifiers {
        image_id: 0,
        image_number: 0,
        placement_id: 0,
    };
    let err = inval(InvalWhat::InvalidData);
    assert!(reply_for(&ids, KittyMessage::Ok, Quiet::No).is_some());
    assert!(reply_for(&ids, KittyMessage::Ok, Quiet::Ok).is_none());
    assert!(reply_for(&ids, err, Quiet::Ok).is_some());
    assert!(reply_for(&ids, err, Quiet::Failures).is_none());
    assert!(
        reply_for(&none, err, Quiet::No).is_none(),
        "no id, no number, no reply"
    );
}

struct Env {
    pool: Arc<GraphicsPool>,
    pane: Arc<PaneShare>,
}

impl Env {
    fn new(limits: &GraphicsLimits) -> Env {
        Env {
            pool: GraphicsPool::new(limits.pool_bytes()),
            pane: PaneShare::new(limits),
        }
    }

    fn staged(&self) -> Staged {
        let mut none = NoEvictor;
        let lease: Lease =
            Charger::new(&self.pool, &self.pane, ScreenKey::Primary, &mut none, None)
                .charge(0, ChargeKind::Upload)
                .expect("an empty lease");
        Staged::new(lease)
    }

    fn feed(
        &self,
        staged: &mut Staged,
        bytes: &[u8],
        plan: &Plan,
        p: StageParams,
    ) -> Result<(), Fail> {
        let mut none = NoEvictor;
        let mut charger = Charger::new(&self.pool, &self.pane, ScreenKey::Primary, &mut none, None);
        staged.feed(bytes, plan, &mut charger, p)
    }
}

fn b64(bytes: &[u8]) -> Vec<u8> {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(A[(n >> 18) as usize & 63]);
        out.push(A[(n >> 12) as usize & 63]);
        out.push(if c.len() > 1 {
            A[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        out.push(if c.len() > 2 {
            A[n as usize & 63]
        } else {
            b'='
        });
    }
    out
}

fn limits_4k_step() -> GraphicsLimits {
    GraphicsLimits::default().with_loading_bytes(8_192)
}

fn params(limits: &GraphicsLimits) -> StageParams {
    StageParams {
        step: 65_536.min(limits.loading_bytes() / 2).max(1),
        loading_max: limits.loading_bytes(),
    }
}

#[test]
fn staging_charge_is_slice_independent() {
    let limits = limits_4k_step().with_pool_bytes(6_000);
    let p = params(&limits);
    assert_eq!(p.step, 4_096);
    let plan = plan("a=t,f=32,s=40,v=40,o=z", FileMediums::Off).expect("plan");
    let text = b64(&(0..5_000_u32).map(|i| (i * 7) as u8).collect::<Vec<u8>>());
    let slicings: [usize; 5] = [text.len(), 1, 7, 64, 1_000];
    let mut outcomes = Vec::new();
    for chunk in slicings {
        let env = Env::new(&limits);
        let mut staged = env.staged();
        let mut result = Ok(());
        for piece in text.chunks(chunk) {
            result = env.feed(&mut staged, piece, &plan, p);
            if result.is_err() {
                break;
            }
        }
        outcomes.push((result, staged.held()));
    }
    for outcome in &outcomes {
        assert_eq!(outcome, &(Err(Fail::NoSpace), 4_096), "{outcomes:?}");
    }
}

#[test]
fn staging_grows_in_steps_and_never_past_the_transfer_cap_by_rounding() {
    let limits = limits_4k_step()
        .with_loading_bytes(7_500)
        .with_in_flight_bytes(20_000);
    let p = StageParams {
        step: 4_096,
        loading_max: 7_500,
    };
    let plan = plan("a=t,f=32,s=40,v=40,o=z", FileMediums::Off).expect("plan");
    let env = Env::new(&limits);
    let mut staged = env.staged();
    let data = vec![3_u8; 7_000];
    let text = b64(&data);
    env.feed(&mut staged, &text[..100], &plan, p).expect("fits");
    assert_eq!(staged.held(), 4_096, "the first step");
    env.feed(&mut staged, &text[100..], &plan, p).expect("fits");
    assert_eq!(
        staged.held(),
        7_500,
        "the step is cut at the cap, not rounded past it"
    );
    assert!(
        staged.capacity() as u64 <= staged.held(),
        "real memory stays inside the charge"
    );
    assert_eq!(env.pool.used(), 7_500);
    staged.finish().expect("complete");
    let (bytes, lease) = staged.into_parts();
    assert_eq!(bytes, data);
    drop(lease);
    assert_eq!(env.pool.used(), 0);
}

#[test]
fn a_last_group_crossing_the_declared_size_never_grows_the_buffer() {
    let limits = GraphicsLimits::default();
    let p = params(&limits);
    let plan = plan("a=t,f=32,s=2,v=2", FileMediums::Off).expect("plan");
    let env = Env::new(&limits);

    // 16 declared bytes: 17 to 19 bytes cross it by 1 to 3 in the last group of four.
    for extra in 1..=3_usize {
        let text = b64(&vec![7; 16 + extra]);
        let (head, tail) = text.split_at(20); // 15 bytes, inside the cap
        let mut staged = env.staged();
        env.feed(&mut staged, head, &plan, p).expect("fits");
        let capacity = staged.capacity();
        assert_eq!(
            env.feed(&mut staged, tail, &plan, p),
            Err(Fail::Over),
            "{extra} bytes over"
        );
        assert_eq!(
            staged.capacity(),
            capacity,
            "{extra} bytes over: no regrowth"
        );

        let mut whole = env.staged();
        assert_eq!(
            env.feed(&mut whole, &text, &plan, p),
            Err(Fail::Over),
            "{extra} bytes over, in one piece"
        );
        assert!(whole.capacity() <= 16, "{extra} bytes over, in one piece");
    }

    let text = b64(&[7; 16]);
    let (head, tail) = text.split_at(20); // 15 bytes, inside the cap
    let mut exact = env.staged();
    env.feed(&mut exact, head, &plan, p).expect("fits");
    let capacity = exact.capacity();
    env.feed(&mut exact, tail, &plan, p).expect("fits");
    assert_eq!(
        exact.capacity(),
        capacity,
        "the exact size needs no regrowth"
    );
}

/// Feeds `text` in the slices `cuts` makes; the first error, or `Ok`. Panics when the buffer grows
/// after the first slice or ever holds more than the declared 16 bytes.
fn feed_cut(
    env: &Env,
    plan: &Plan,
    p: StageParams,
    text: &[u8],
    cuts: &[usize],
) -> Result<(), Fail> {
    let mut staged = env.staged();
    let mut at = 0;
    let mut reserved = None;
    for &end in cuts.iter().chain([&text.len()]) {
        let result = env.feed(&mut staged, &text[at..end], plan, p);
        let capacity = staged.capacity();
        assert!(
            capacity <= 16,
            "{cuts:?}: capacity {capacity} past the declared size"
        );
        if at < end {
            assert_eq!(
                *reserved.get_or_insert(capacity),
                capacity,
                "{cuts:?}: the buffer grew during the feed"
            );
        }
        result?;
        at = end;
    }
    Ok(())
}

#[test]
fn malformed_payloads_never_grow_the_buffer_whatever_the_slicing() {
    let limits = GraphicsLimits::default();
    let p = params(&limits);
    let plan = plan("a=t,f=32,s=2,v=2", FileMediums::Off).expect("plan");
    let env = Env::new(&limits);

    let payloads: [&[u8]; 8] = [
        b"AAAAAAAA====AAAA",
        b"AAAA====AAAAAAAAAAAAAAAA",
        b"AAAAAAAAAAA=AAAAAAAAAAAA",
        b"AAAAAAAAAAAAAAAA=AAAAAAA",
        b"AAAAAAAA!AAAAAAA",
        b"AAAAAAAAAAAAAAA!",
        b"AAAAAAAAAAAAAAAAAAAAAA==",
        b"AAAAAAAAAAAAAAAAAAAAAAA=",
    ];
    for text in payloads {
        let whole = feed_cut(&env, &plan, p, text, &[]);
        for cut in 0..=text.len() {
            assert_eq!(
                feed_cut(&env, &plan, p, text, &[cut]),
                whole,
                "{:?} cut at {cut}",
                String::from_utf8_lossy(text)
            );
        }
        for step in 1..=3 {
            let cuts: Vec<usize> = (step..text.len()).step_by(step).collect();
            assert_eq!(feed_cut(&env, &plan, p, text, &cuts), whole, "every {step}");
        }
    }
}

#[test]
fn staging_refuses_what_exceeds_the_declared_size_and_what_is_not_base64() {
    let limits = GraphicsLimits::default();
    let p = params(&limits);
    let plan = plan("a=t,f=32,s=2,v=2", FileMediums::Off).expect("plan");
    let env = Env::new(&limits);

    let mut exact = env.staged();
    env.feed(&mut exact, &b64(&[1; 16]), &plan, p)
        .expect("16 bytes with padding fit a 16-byte cap");
    exact.finish().expect("complete");
    let (bytes, _lease) = exact.into_parts();
    assert_eq!(
        bytes.capacity(),
        bytes.len(),
        "an exact raw image needs no reallocation to become a boxed slice"
    );

    let mut long = env.staged();
    assert_eq!(
        env.feed(&mut long, &b64(&[1; 17]), &plan, p),
        Err(Fail::Over),
        "the quick check lets 17 bytes by, the exact count of decoded bytes does not"
    );
    let mut quick = env.staged();
    assert_eq!(
        env.feed(&mut quick, &b64(&[1; 40]), &plan, p),
        Err(Fail::Over)
    );
    assert!(
        quick.held() <= p.step,
        "nothing is charged beyond the declared cap, rounding aside"
    );

    let mut huge = env.staged();
    assert_eq!(
        env.feed(&mut huge, &vec![b'A'; 1_000], &plan, p),
        Err(Fail::Over)
    );
    assert!(
        huge.held() <= p.step,
        "nothing was charged for bytes past the cap, rounding aside"
    );

    let mut bad = env.staged();
    assert_eq!(env.feed(&mut bad, b"AAA!AAAA", &plan, p), Err(Fail::Base64));
    let mut late = env.staged();
    assert_eq!(
        env.feed(&mut late, b"AA==AAAA", &plan, p),
        Err(Fail::Base64),
        "data after padding"
    );
    let mut lone = env.staged();
    env.feed(&mut lone, b"AAAAA", &plan, p).expect("a carry");
    assert!(lone.finish().is_err(), "one stray character is not a group");
}

#[test]
fn a_transfer_larger_than_the_transfer_cap_is_refused_for_what_it_needs() {
    let limits = limits_4k_step()
        .with_loading_bytes(2_048)
        .with_in_flight_bytes(20_000);
    let p = params(&limits);
    let plan = plan("a=t,f=32,s=40,v=40", FileMediums::Off).expect("plan");
    let env = Env::new(&limits);
    let mut staged = env.staged();
    assert_eq!(
        env.feed(&mut staged, &b64(&vec![0; 3_000]), &plan, p),
        Err(Fail::NoSpace)
    );
    drop(staged);
    assert_eq!(env.pool.used(), 0);
}

/// 16 MiB of raw RGBA (2048 x 2048), as base64.
fn big_payload() -> (Vec<u8>, Vec<u8>) {
    let data: Vec<u8> = (0..16 << 20_u32).map(|i| (i % 251) as u8).collect();
    let text = b64(&data);
    (data, text)
}

#[test]
fn staging_a_large_upload_reallocates_a_logarithmic_number_of_times() {
    let limits = GraphicsLimits::default();
    let p = params(&limits);
    let plan = plan("a=t,f=32,s=2048,v=2048", FileMediums::Off).expect("plan");
    let (data, text) = big_payload();
    let env = Env::new(&limits);
    let mut staged = env.staged();
    for slice in text.chunks(65_536) {
        env.feed(&mut staged, slice, &plan, p).expect("fits");
    }
    // One reallocation per 64 KiB step would be 256.
    let copies = staged.staging_copies();
    assert!(
        (1..=40).contains(&copies),
        "{copies} reallocations for 16 MiB"
    );
    assert!(staged.capacity() as u64 <= staged.held());
    staged.finish().expect("complete");
    assert_eq!(staged.into_parts().0, data);
}

#[test]
fn one_mebibyte_fed_a_byte_at_a_time_stages_the_same_bytes_with_few_copies() {
    let limits = GraphicsLimits::default();
    let p = params(&limits);
    let plan = plan("a=t,f=32,s=512,v=512", FileMediums::Off).expect("plan");
    let data: Vec<u8> = (0..1 << 20_u32).map(|i| (i % 253) as u8).collect();
    let text = b64(&data);
    let env = Env::new(&limits);
    let mut staged = env.staged();
    for byte in text.chunks(1) {
        env.feed(&mut staged, byte, &plan, p).expect("fits");
    }
    let copies = staged.staging_copies();
    assert!(
        (1..=16).contains(&copies),
        "{copies} reallocations for 1 MiB"
    );
    staged.finish().expect("complete");
    assert_eq!(staged.into_parts().0, data);
}
