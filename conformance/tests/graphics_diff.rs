//! The Kitty placement list of the engine against libghostty-vt: the same commands go to both and
//! the draw lists must agree, or a case names the reviewed difference.

use tililix_conformance::dump_graphics::{
    EngineGraphics, GraphicsDump, OracleGraphics, PlacementDump, MAX_PLACEMENTS,
};

const ROWS: u16 = 10;
const COLS: u16 = 30;

/// An APC with a 1x1 RGB pixel payload (`AAAA` is 3 zero bytes).
fn px(control: &str) -> Vec<u8> {
    format!("\x1b_G{control},f=24,s=1,v=1,q=2;AAAA\x1b\\").into_bytes()
}

fn cmd(control: &str) -> Vec<u8> {
    format!("\x1b_G{control},q=2\x1b\\").into_bytes()
}

fn both(stream: &[u8]) -> (GraphicsDump, GraphicsDump) {
    let mut o = OracleGraphics::new(ROWS, COLS);
    let mut e = EngineGraphics::new(ROWS, COLS);
    o.feed(stream);
    e.feed(stream);
    (o.dump(), e.dump())
}

// One `push` per case keeps each case's name beside its stream.
#[allow(clippy::vec_init_then_push)]
fn cases() -> Vec<(&'static str, Vec<u8>)> {
    let mut v: Vec<(&'static str, Vec<u8>)> = Vec::new();
    v.push(("one-image-at-the-cursor", px("a=T,i=7")));
    v.push((
        "placement-after-text",
        [b"ab\r\ncd".to_vec(), px("a=T,i=1")].concat(),
    ));
    v.push(("sized-in-cells", px("a=T,i=2,c=4,r=3")));
    v.push(("cursor-stays-with-c1", px("a=T,i=3,C=1")));
    v.push(("source-rectangle", px("a=T,i=4,x=0,y=0,w=1,h=1")));
    v.push(("pixel-offsets-in-the-cell", px("a=T,i=5,X=3,Y=4")));
    v.push(("negative-z-under-the-text", px("a=T,i=6,z=-1")));
    v.push(("below-the-backgrounds", px("a=T,i=7,z=-1073741825")));
    v.push((
        "two-placements-of-one-image",
        [px("a=t,i=8"), cmd("a=p,i=8,p=1"), cmd("a=p,i=8,p=2,z=3")].concat(),
    ));
    v.push(("transmit-only-places-nothing", px("a=t,i=9")));
    v.push(("delete-all", [px("a=T,i=10"), cmd("a=d,d=a")].concat()));
    v.push((
        "delete-by-id",
        [px("a=T,i=11"), px("a=T,i=12"), cmd("a=d,d=i,i=11")].concat(),
    ));
    v.push((
        "delete-at-the-cursor",
        [px("a=T,i=13,C=1"), cmd("a=d,d=c")].concat(),
    ));
    v.push((
        "scrolls-with-the-text",
        [px("a=T,i=14"), b"\n\n\n".to_vec()].concat(),
    ));
    v.push((
        "scrolls-out-of-view",
        [px("a=T,i=15,c=2,r=2"), "\n".repeat(30).into_bytes()].concat(),
    ));
    v.push((
        "alternate-screen-hides-them",
        [px("a=T,i=16"), b"\x1b[?1049h".to_vec()].concat(),
    ));
    v.push((
        "alternate-screen-own-placement",
        [
            b"\x1b[?1049h".to_vec(),
            px("a=T,i=17"),
            b"\x1b[?1049l".to_vec(),
        ]
        .concat(),
    ));
    v.push((
        "relative-placement",
        [
            px("a=T,i=18,p=1,C=1"),
            px("a=T,i=19,C=1"),
            cmd("a=p,i=19,p=2,P=18,Q=1,H=2,V=1"),
        ]
        .concat(),
    ));
    v.push((
        "clear-screen-removes-them",
        [px("a=T,i=20"), b"\x1b[2J".to_vec()].concat(),
    ));
    v.push((
        "erase-lines-removes-them",
        [px("a=T,i=21,C=1"), b"\x1b[1;1H\x1b[M".to_vec()].concat(),
    ));
    v.push(("wider-than-the-grid", px("a=T,i=22,c=60")));
    v.push((
        "replace-an-image-id",
        [px("a=T,i=23,C=1"), px("a=T,i=23,C=1,z=2")].concat(),
    ));
    v
}

/// Cases whose lists differ on purpose or until decided: the name, the first difference on both
/// sides, and who decides. A case that starts to agree fails the test, so none goes stale.
const KNOWN: [(&str, &str, &str); 1] = [
    (
        "erase-lines-removes-them",
        "placement count: oracle 1 engine 0",
        "the engine drops a placement whose anchor line was deleted (DL), libghostty keeps it: intended, decided by the Kitty store owner",
    ),
];

#[test]
fn kitty_cases_equal_or_explained() {
    let mut bad = Vec::new();
    for (name, stream) in cases() {
        let (oracle, engine) = both(&stream);
        let diff = oracle.first_difference(&engine);
        let known = KNOWN.iter().find(|(n, _, _)| *n == name);
        match (diff, known) {
            (None, None) => {}
            (Some(why), None) => bad.push(format!("{name}: {why}")),
            (None, Some((_, _, reason))) => {
                bad.push(format!("{name}: now equal, remove its entry ({reason})"))
            }
            (Some(why), Some((_, prefix, _))) => {
                if !why.starts_with(prefix) {
                    bad.push(format!("{name}: differs differently: {why}"));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} unexplained:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn engine_dump_of_one_image_matches_the_oracle_dump() {
    let (oracle, engine) = both(&px("a=T,i=7"));
    assert_eq!(oracle.placements.len(), 1, "{oracle:?}");
    assert_eq!(oracle, engine);
}

#[test]
fn a_graphics_dump_is_bounded() {
    let many: Vec<PlacementDump> = (0..5000)
        .map(|i| PlacementDump {
            image: i + 1,
            placement: 0,
            kind: "fixed",
            layer: "above-text",
            z: 0,
            col: 0,
            row: 0,
            grid_cols: 1,
            grid_rows: 1,
            pixel_w: 1,
            pixel_h: 1,
            source: [0; 4],
            cell_offset: [0; 2],
        })
        .collect();
    assert_eq!(GraphicsDump::bounded(many).placements.len(), MAX_PLACEMENTS);
}

#[test]
fn the_engine_dump_of_a_flood_is_bounded() {
    let mut e = EngineGraphics::new(ROWS, COLS);
    let mut stream = Vec::new();
    for i in 1..=3000u32 {
        stream.extend(px(&format!("a=T,i={i},C=1")));
    }
    e.feed(&stream);
    assert!(e.dump().placements.len() <= MAX_PLACEMENTS);
}

#[test]
fn a_dump_difference_names_the_first_placement_that_differs() {
    let (oracle, mut engine) = both(&px("a=T,i=7"));
    engine.placements[0].col = 9;
    let why = oracle.first_difference(&engine).expect("differs");
    assert!(why.starts_with("placement 0:"), "{why}");
}

fn placement(image: u32, placement: u32, kind: &'static str) -> PlacementDump {
    PlacementDump {
        image,
        placement,
        kind,
        layer: "above-text",
        z: 0,
        col: 0,
        row: 0,
        grid_cols: 1,
        grid_rows: 1,
        pixel_w: 10,
        pixel_h: 20,
        source: [0, 0, 1, 1],
        cell_offset: [0, 0],
    }
}

#[test]
fn placements_tying_on_layer_depth_and_image_compare_as_a_set() {
    let a = GraphicsDump::bounded(vec![
        placement(19, 0, "fixed"),
        placement(19, 2, "relative"),
    ]);
    let b = GraphicsDump::bounded(vec![
        placement(19, 2, "relative"),
        placement(19, 0, "fixed"),
    ]);
    assert_eq!(a.first_difference(&b), None);
    let c = GraphicsDump::bounded(vec![placement(19, 2, "fixed"), placement(19, 0, "fixed")]);
    assert!(a.first_difference(&c).is_some(), "a different set differs");
}

#[test]
fn a_different_draw_order_between_images_is_a_difference() {
    let a = GraphicsDump::bounded(vec![placement(1, 0, "fixed"), placement(2, 0, "fixed")]);
    let b = GraphicsDump::bounded(vec![placement(2, 0, "fixed"), placement(1, 0, "fixed")]);
    assert!(a
        .first_difference(&b)
        .is_some_and(|d| d.starts_with("draw order")));
}
