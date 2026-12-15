//! The value types every subject shares, and the event normalisation both sides apply.

use tililix_conformance::types::{normalise_events, DefaultColours, NormEvent, Rgb, SubjectConfig};

fn note(title: &str) -> NormEvent {
    NormEvent::Notification {
        title: title.into(),
        body: String::new(),
    }
}

#[test]
fn the_last_title_wins_and_the_bell_rings_once() {
    let events = vec![
        NormEvent::Bell,
        NormEvent::Title("a".into()),
        NormEvent::Bell,
        NormEvent::Title("b".into()),
    ];
    assert_eq!(
        normalise_events(events),
        vec![NormEvent::Bell, NormEvent::Title("b".into())]
    );
}

#[test]
fn pwd_and_progress_coalesce_and_the_rest_keeps_its_order() {
    let events = vec![
        note("first"),
        NormEvent::Pwd(b"/a".to_vec()),
        NormEvent::Progress("Set(10)".into()),
        note("second"),
        NormEvent::Pwd(b"/b".to_vec()),
        NormEvent::Progress("Set(20)".into()),
    ];
    assert_eq!(
        normalise_events(events),
        vec![
            NormEvent::Pwd(b"/b".to_vec()),
            NormEvent::Progress("Set(20)".into()),
            note("first"),
            note("second"),
        ]
    );
}

#[test]
fn clipboard_writes_coalesce_per_target_last_wins() {
    let w = |target: &str, text: &str| NormEvent::ClipboardWrite {
        target: target.into(),
        text: Some(text.into()),
    };
    let events = vec![
        w("Primary", "p1"),
        w("Standard", "s1"),
        w("Primary", "p2"),
        w("Standard", "s2"),
    ];
    assert_eq!(
        normalise_events(events),
        vec![w("Standard", "s2"), w("Primary", "p2")]
    );
}

#[test]
fn the_default_config_is_deterministic() {
    let cfg = SubjectConfig::default();
    assert_eq!(cfg.scrollback, Some(1000));
    assert!(cfg.modes_2027);
    assert_eq!(cfg.xt_checksum_extension, None);
    assert_eq!(
        cfg.colours,
        DefaultColours {
            foreground: Rgb(0xdd, 0xdd, 0xdd),
            background: Rgb(0x11, 0x11, 0x11),
            cursor: None
        }
    );
}
