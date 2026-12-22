//! Budgets and coalescing of `Effects`.

use std::borrow::Cow;

use tililix_engine::effects::{
    ClipboardLocation, ClipboardWrite, DrainBudget, Effect, EffectRef, Effects, Notification,
    ProgressState,
};

fn note(n: usize) -> Notification<'static> {
    Notification {
        title: Cow::Owned(format!("t{n}")),
        body: Cow::Borrowed("b"),
    }
}

fn write(location: ClipboardLocation, text: &str) -> ClipboardWrite {
    ClipboardWrite {
        location,
        text: Some(text.to_owned()),
    }
}

#[test]
fn title_pwd_progress_last_wins() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for i in 0..1_000_000 {
        if i % 100_000 == 0 {
            fx.set_title(format!("title {i}"));
            fx.set_pwd(format!("/p/{i}").into_bytes());
        }
        fx.set_progress(ProgressState::Set((i % 100) as u8));
        fx.set_resize(24, (i % 200) as u16);
    }
    let all: Vec<_> = fx.iter().collect();
    assert_eq!(all.len(), 4, "{all:?}");
    assert!(matches!(&all[0], EffectRef::Title("title 900000")));
    assert!(matches!(&all[1], EffectRef::Pwd(p) if *p == b"/p/900000"));
    assert!(matches!(
        all[2],
        EffectRef::Progress(ProgressState::Set(99))
    ));
    assert!(matches!(
        all[3],
        EffectRef::Resize {
            rows: 24,
            cols: 199
        }
    ));
    assert!(fx.stats().titles_coalesced > 0);
}

#[test]
fn bell_capped() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for _ in 0..1_000_000 {
        fx.ring_bell();
    }
    assert_eq!(fx.iter().count(), 1);
    assert_eq!(fx.stats().bells_coalesced, 999_999);
}

#[test]
fn notifications_capped_at_sixteen_keeping_the_newest() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    assert!((0..100).all(|n| fx.push_notification(note(n))));
    assert_eq!(fx.iter().count(), 16);
    assert_eq!(fx.stats().notifications_dropped, 84);
    let titles: Vec<String> = fx
        .iter()
        .map(|e| match e {
            EffectRef::Notify(n) => n.title.to_string(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        titles,
        (84..100).map(|n| format!("t{n}")).collect::<Vec<_>>(),
        "the newest 16, in order"
    );
}

#[test]
fn a_custom_budget_is_honoured_and_refilled_by_drain() {
    let mut fx = Effects::new(DrainBudget {
        notifications: 2,
        clipboard_write_bytes: 8,
    });
    assert!(fx.push_notification(note(0)) && fx.push_notification(note(1)));
    assert!(fx.push_notification(note(2)), "the oldest makes room");
    assert_eq!(fx.stats().notifications_dropped, 1);
    let kept: Vec<String> = fx
        .drain()
        .map(|e| match e {
            Effect::Notify(n) => n.title.to_string(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(kept, ["t1", "t2"]);
    assert!(fx.push_notification(note(3)), "a drain starts a new budget");
    let mut none = Effects::new(DrainBudget {
        notifications: 0,
        clipboard_write_bytes: 8,
    });
    assert!(
        !none.push_notification(note(0)),
        "a zero budget keeps nothing"
    );
    assert_eq!(none.stats().notifications_dropped, 1);
}

#[test]
fn an_oversized_notification_is_refused_and_counted() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let big = Notification {
        title: Cow::Owned("x".repeat(8193)),
        body: Cow::Borrowed(""),
    };
    assert!(!fx.push_notification(big));
    assert_eq!(fx.stats().notifications_oversized, 1);
    assert!(fx.push_notification(Notification {
        title: Cow::Owned("x".repeat(8192)),
        body: Cow::Borrowed("")
    }));
}

#[test]
fn clipboard_writes_coalesce_per_location() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    fx.set_clipboard_write(write(ClipboardLocation::Standard, "one"));
    fx.set_clipboard_write(write(ClipboardLocation::Standard, "two"));
    fx.set_clipboard_write(write(ClipboardLocation::Primary, "p"));
    fx.set_clipboard_write(ClipboardWrite {
        location: ClipboardLocation::Selection,
        text: None,
    });
    let got: Vec<_> = fx
        .iter()
        .map(|e| match e {
            EffectRef::ClipboardWrite(w) => (w.location, w.text.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        got,
        [
            (ClipboardLocation::Standard, Some("two".to_owned())),
            (ClipboardLocation::Selection, None),
            (ClipboardLocation::Primary, Some("p".to_owned())),
        ]
    );
    assert_eq!(fx.stats().clipboard_writes_coalesced, 1);
}

#[test]
fn a_clipboard_write_over_the_budget_is_refused_and_the_old_one_kept() {
    let mut fx = Effects::new(DrainBudget {
        notifications: 16,
        clipboard_write_bytes: 4,
    });
    fx.set_clipboard_write(write(ClipboardLocation::Standard, "okay"));
    fx.set_clipboard_write(write(ClipboardLocation::Standard, "too long"));
    assert_eq!(fx.stats().clipboard_writes_refused, 1);
    assert!(
        matches!(fx.iter().next(), Some(EffectRef::ClipboardWrite(w)) if w.text.as_deref() == Some("okay"))
    );
}

#[test]
fn title_cut_at_char_boundary() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let title = format!("{}\u{1F600}{}", "a".repeat(1023), "b".repeat(470));
    assert_eq!(title.len(), 1497);
    fx.set_title(title);
    assert!(matches!(fx.iter().next(), Some(EffectRef::Title(t)) if t.len() == 1023));
    assert_eq!(fx.stats().titles_cut, 1);
    fx.set_title("é".repeat(600));
    assert!(matches!(fx.iter().next(), Some(EffectRef::Title(t)) if t.len() == 1024));
}

#[test]
fn a_pwd_over_4096_bytes_is_refused_and_the_old_one_kept() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    fx.set_pwd(b"/ok".to_vec());
    fx.set_pwd(vec![b'a'; 4097]);
    assert!(matches!(fx.iter().next(), Some(EffectRef::Pwd(p)) if p == b"/ok"));
    assert_eq!(fx.stats().pwds_refused, 1);
    fx.set_pwd(vec![b'a'; 4096]);
    assert!(matches!(fx.iter().next(), Some(EffectRef::Pwd(p)) if p.len() == 4096));
}

#[test]
fn sync_changed_is_one_coalesced_bit() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for _ in 0..1_000_000 {
        fx.mark_sync_changed();
    }
    assert_eq!(fx.iter().count(), 1);
    assert!(matches!(fx.iter().next(), Some(EffectRef::SyncModeChanged)));
}

#[test]
fn delivery_order_is_fixed() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    fx.mark_sync_changed();
    fx.set_clipboard_write(write(ClipboardLocation::Primary, "p"));
    fx.set_clipboard_write(write(ClipboardLocation::Standard, "c"));
    fx.set_resize(10, 20);
    fx.set_progress(ProgressState::Indeterminate);
    fx.set_pwd(b"/".to_vec());
    fx.set_title("t".to_owned());
    fx.ring_bell();
    fx.push_notification(note(0));
    let names: Vec<&str> = fx
        .drain()
        .map(|e| match e {
            Effect::Notify(_) => "notify",
            Effect::Bell => "bell",
            Effect::Title(_) => "title",
            Effect::Pwd(_) => "pwd",
            Effect::Progress(_) => "progress",
            Effect::Resize { .. } => "resize",
            Effect::ClipboardWrite(w) if w.location == ClipboardLocation::Standard => {
                "clip-standard"
            }
            Effect::ClipboardWrite(_) => "clip-primary",
            Effect::SyncModeChanged => "sync",
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        names,
        [
            "notify",
            "bell",
            "title",
            "pwd",
            "progress",
            "resize",
            "clip-standard",
            "clip-primary",
            "sync"
        ]
    );
}

#[test]
fn drain_and_clear_empty_it_and_it_can_be_reused() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    fx.ring_bell();
    fx.set_title("a".to_owned());
    assert_eq!(fx.drain().count(), 2);
    assert!(fx.is_empty());
    fx.set_title("b".to_owned());
    fx.ring_bell();
    fx.clear();
    assert!(fx.is_empty());
    assert_eq!(
        fx.stats().bells_coalesced,
        0,
        "the second bell was the first of its drain"
    );
}

#[test]
fn only_a_column_mode_resize_is_marked_as_one() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    fx.set_resize(10, 20);
    assert!(!fx.resize_is_column_mode());
    fx.set_column_resize(24, 132);
    assert!(fx.resize_is_column_mode());
    fx.set_resize(30, 40);
    assert!(!fx.resize_is_column_mode(), "the last request decides");
    fx.set_column_resize(24, 80);
    assert_eq!(fx.take_resize(), Some((24, 80)));
    assert!(!fx.resize_is_column_mode(), "taken");
}
