//! OSC 5522 aliases and size limits on hand-built stream events.

mod clipboard_support;

use clipboard_support::{b64, write_of, Machine};
use tililix_engine::clipboard::{ClipboardLocation::Standard, ReadPolicy, WRITE_MAX_BYTES};

const EFBIG: &str = "\x1b]5522;type=write:status=EFBIG:id=t\x1b\\";
const EINVAL: &str = "\x1b]5522;type=write:status=EINVAL:id=t\x1b\\";
const DONE: &str = "\x1b]5522;type=write:status=DONE:id=t\x1b\\";

fn open() -> Machine {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.k5522("type=write:id=t", None);
    m
}

fn data(m: &mut Machine, mime: &str, payload: &str) -> bool {
    m.k5522(
        &format!("type=wdata:mime={}", b64(mime.as_bytes())),
        Some(payload),
    )
}

fn alias(m: &mut Machine, target: &str, names: &str) -> bool {
    m.k5522(
        &format!("type=walias:mime={}", b64(target.as_bytes())),
        Some(&b64(names.as_bytes())),
    )
}

fn commit(m: &mut Machine) {
    m.k5522("type=wdata", None);
}

#[test]
fn an_alias_gives_a_text_name_to_other_data() {
    let mut m = open();
    data(&mut m, "text/html", &b64(b"<b>x</b>"));
    assert!(!alias(&mut m, "text/html", "text/plain"));
    assert!(
        m.take_replies().is_empty(),
        "an alias packet is not answered"
    );
    commit(&mut m);
    assert_eq!(m.take_writes(), [write_of(Standard, "<b>x</b>")]);
    assert_eq!(m.take_replies(), [DONE]);
}

#[test]
fn aliases_chain_in_order_and_an_alias_may_overwrite_a_name() {
    let mut m = open();
    data(&mut m, "image/png", &b64(b"png"));
    data(&mut m, "text/plain", &b64(b"orig"));
    alias(&mut m, "image/png", "a b");
    alias(&mut m, "b", "STRING");
    alias(&mut m, "STRING", "text/plain");
    commit(&mut m);
    assert_eq!(
        m.take_writes(),
        [write_of(Standard, "png")],
        "text/plain now names the png bytes"
    );
}

#[test]
fn an_alias_of_a_missing_target_is_dropped_at_commit() {
    let mut m = open();
    data(&mut m, "text/html", &b64(b"<b>"));
    alias(&mut m, "missing/type", "text/plain");
    commit(&mut m);
    assert_eq!(m.take_replies(), [EINVAL], "there is still no text entry");
}

#[test]
fn an_alias_packet_with_no_mime_or_a_bad_list_fails_the_transaction() {
    let mut m = open();
    m.k5522("type=walias", Some("YQ=="));
    assert_eq!(m.take_replies(), [EINVAL]);
    assert!(!m.streams.has_transaction());

    let mut m = open();
    data(&mut m, "text/html", "aGk=");
    alias(&mut m, "text/html", "ok");
    m.k5522(
        &format!("type=walias:mime={}", b64(b"text/html")),
        Some("@@@@"),
    );
    assert_eq!(m.take_replies(), [EINVAL]);

    let mut m = open();
    m.k5522(
        &format!("type=walias:mime={}", b64(b"text/html")),
        Some("//4="),
    );
    assert_eq!(m.take_replies(), [EINVAL], "the list is UTF-8 text");
}

#[test]
fn mime_and_alias_counts_are_exact_at_64() {
    let mut m = open();
    for i in 0..64 {
        assert!(!data(&mut m, &format!("x/{i}"), "QQ=="), "{i}");
    }
    assert!(m.take_replies().is_empty());
    assert!(m.streams.has_transaction());
    data(&mut m, "x/64", "QQ==");
    assert_eq!(m.take_replies(), [EFBIG], "the 65th MIME");
    assert!(!m.streams.has_transaction());

    let mut m = open();
    data(&mut m, "text/plain", &b64(b"t"));
    let names: Vec<String> = (0..64).map(|i| format!("n{i}")).collect();
    alias(&mut m, "text/plain", &names.join(" "));
    assert!(m.take_replies().is_empty(), "exactly 64 aliases");
    alias(&mut m, "text/plain", "one-more");
    assert_eq!(m.take_replies(), [EFBIG], "the 65th alias");
}

#[test]
fn returning_to_a_mime_is_not_a_new_name_but_regions_are_capped() {
    let mut m = open();
    for round in 0..1_024 {
        data(&mut m, if round % 2 == 0 { "a/a" } else { "b/b" }, "QQ==");
    }
    assert!(m.take_replies().is_empty());
    assert!(m.streams.has_transaction());
    data(&mut m, "a/a", "QQ==");
    assert_eq!(
        m.take_replies(),
        [EFBIG],
        "the 1025th region: alternating MIMEs cannot grow the list without bound"
    );
}

#[test]
fn names_are_capped_at_255_bytes() {
    let mut m = open();
    data(&mut m, &"a".repeat(255), "QQ==");
    assert!(m.take_replies().is_empty());
    alias(&mut m, &"a".repeat(255), &"n".repeat(255));
    assert!(m.take_replies().is_empty());
    alias(&mut m, &"a".repeat(255), &"n".repeat(256));
    assert_eq!(m.take_replies(), [EFBIG]);
    let mut m = open();
    data(&mut m, &"a".repeat(256), "QQ==");
    assert_eq!(m.take_replies(), [EFBIG]);
}

#[test]
fn an_alias_list_over_24_kib_is_efbig() {
    let mut m = open();
    data(&mut m, "text/plain", "QQ==");
    alias(&mut m, "text/plain", &"x ".repeat(12 * 1024 + 1));
    assert_eq!(m.take_replies(), [EFBIG]);
}

#[test]
fn osc5522_over_8_mib_is_efbig() {
    let mib = 1024 * 1024;
    let chunk = |len: usize| b64(&vec![b'a'; len]);
    let mut m = open();
    m.step = 1 << 20;
    for len in [3 * mib, 3 * mib, 2 * mib] {
        assert!(!data(&mut m, "text/plain", &chunk(len)));
    }
    assert!(
        m.take_replies().is_empty(),
        "exactly {WRITE_MAX_BYTES} bytes are accepted"
    );
    commit(&mut m);
    let writes = m.take_writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].text.as_ref().map(String::len), Some(8 * mib));
    assert_eq!(m.take_replies(), [DONE]);

    let mut m = open();
    m.step = 1 << 20;
    data(&mut m, "text/plain", &chunk(3 * mib));
    data(&mut m, "text/plain", &chunk(3 * mib));
    data(&mut m, "text/plain", &chunk(2 * mib + 3));
    assert_eq!(m.take_replies(), [EFBIG], "one group over the cap");
    assert!(m.host.writes.is_empty());
    assert!(!m.streams.has_transaction());
    assert_eq!(
        m.streams.held_bytes(),
        0,
        "the spool is freed with the transaction"
    );
}

#[test]
fn the_cap_covers_every_mime_together() {
    let mib = 1024 * 1024;
    let mut m = open();
    m.step = 1 << 20;
    data(&mut m, "a/a", &b64(&vec![b'a'; 4 * mib]));
    data(&mut m, "b/b", &b64(&vec![b'a'; 4 * mib]));
    assert!(m.take_replies().is_empty());
    data(&mut m, "c/c", "QUFB");
    assert_eq!(m.take_replies(), [EFBIG]);
}
