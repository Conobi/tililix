//! What the parse thread hands to the main thread: a bounded, coalesced merge of
//! terminal events, applied in a fixed order.

use std::collections::VecDeque;

use tililix_vt::clipboard::{ClipboardRead, ClipboardTarget, ClipboardWrite};
use tililix_vt::{ProgressState, TerminalEvent};

use crate::shared::EventStats;

/// Bytes kept of a window title (OSC 0/2).
pub const TITLE_CAP: usize = 4 * 1024;
/// Bytes kept of a desktop notification's title (OSC 777).
pub const NOTIFICATION_TITLE_CAP: usize = 256;
/// Bytes kept of a desktop notification's body (OSC 9/777).
///
/// libghostty drops OSC 9/777 sequences over its 2 KiB fixed buffer today;
/// the cap still bounds memory if a later version accepts longer ones.
pub const NOTIFICATION_BODY_CAP: usize = 4 * 1024;
/// Notifications kept per wake; older ones are dropped and counted.
pub const MAX_NOTIFICATIONS: usize = 8;

/// Truncates at a char boundary at or below `max_bytes`.
///
/// Also gives back excess capacity (over twice the cap), so a truncated
/// multi-MiB string does not keep its allocation.
pub fn truncate_utf8(s: &mut String, max_bytes: usize) {
    if s.len() > max_bytes {
        let mut cut = max_bytes;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    if s.capacity() > 2 * max_bytes.max(1) {
        s.shrink_to_fit();
    }
}

/// A desktop notification after capping (raw: consumers sanitise before display).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
}

/// Bounded per-pane merge of everything the parse thread saw since the last wake.
///
/// Latest title and progress, a bell count, the newest notifications, a pwd
/// flag, the latest clipboard write per target, the clipboard reads and the
/// exit marker. Strings are capped on entry, so its size stays near
/// `TITLE_CAP + MAX_NOTIFICATIONS * (NOTIFICATION_TITLE_CAP + NOTIFICATION_BODY_CAP)`
/// plus two clipboard writes of at most `tililix_vt::clipboard::WRITE_MAX_BYTES`
/// each (OSC 52 text stays under 6 MiB, libghostty's sequence limit), whatever
/// the program prints. Reads are small and at most
/// `tililix_vt::clipboard::MAX_PENDING_READS`. Lives behind `TerminalShared`'s
/// events mutex, never locked with the terminal lock held.
#[derive(Debug, Default)]
pub struct PendingEvents {
    title: Option<String>,
    pwd_changed: bool,
    bells: u64,
    progress: Option<ProgressState>,
    notifications: VecDeque<Notification>,
    /// Notifications dropped since the last take, for its log line.
    dropped: u64,
    /// The latest write to the clipboard; a clear counts as a write.
    clipboard_write: Option<ClipboardWrite>,
    /// The latest write to the primary selection.
    primary_write: Option<ClipboardWrite>,
    /// Read requests, oldest first; each one waits for its answer.
    clipboard_reads: Vec<ClipboardRead>,
    exited: bool,
    stats: EventStats,
}

impl PendingEvents {
    /// Folds one event in, capping its strings.
    pub fn merge(&mut self, event: TerminalEvent) {
        match event {
            TerminalEvent::TitleChanged(mut title) => {
                truncate_utf8(&mut title, TITLE_CAP);
                self.title = Some(title);
            }
            TerminalEvent::Bell => self.bells = self.bells.saturating_add(1),
            TerminalEvent::PwdReported(_) => self.pwd_changed = true,
            TerminalEvent::DesktopNotification {
                mut title,
                mut body,
            } => {
                truncate_utf8(&mut title, NOTIFICATION_TITLE_CAP);
                truncate_utf8(&mut body, NOTIFICATION_BODY_CAP);
                if self.notifications.len() == MAX_NOTIFICATIONS {
                    self.notifications.pop_front();
                    self.dropped += 1;
                    self.stats.notifications_dropped += 1;
                }
                self.notifications.push_back(Notification { title, body });
            }
            TerminalEvent::Progress(progress) => self.progress = Some(progress),
            TerminalEvent::ClipboardWrite(write) => match write.target {
                ClipboardTarget::Clipboard => self.clipboard_write = Some(write),
                ClipboardTarget::Primary => self.primary_write = Some(write),
            },
            TerminalEvent::ClipboardRead(read) => self.clipboard_reads.push(read),
        }
        self.stats.high_water_bytes = self.stats.high_water_bytes.max(self.approx_bytes());
    }

    /// Records that the child's output ended; applied after everything merged.
    pub fn mark_exited(&mut self) {
        self.exited = true;
    }

    /// Everything merged since the last take; leaves only the lifetime stats.
    pub fn take(&mut self) -> EventBatch {
        if self.bells > 1 {
            self.stats.bells_coalesced += self.bells - 1;
        }
        if self.dropped > 0 {
            log::info!(
                "dropped {} desktop notifications: more than {MAX_NOTIFICATIONS} arrived between two wakes",
                self.dropped
            );
            self.dropped = 0;
        }
        let batch = EventBatch {
            pwd_changed: std::mem::take(&mut self.pwd_changed),
            title: self.title.take(),
            progress: self.progress.take(),
            notifications: self.notifications.drain(..).collect(),
            bell: self.bells > 0,
            clipboard_writes: self
                .clipboard_write
                .take()
                .into_iter()
                .chain(self.primary_write.take())
                .collect(),
            clipboard_reads: std::mem::take(&mut self.clipboard_reads),
            exited: std::mem::take(&mut self.exited),
        };
        self.bells = 0;
        batch
    }

    /// Heap held (string, queue and clipboard capacities) plus the struct itself.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.title.as_ref().map_or(0, String::capacity)
            + self.notifications.capacity() * std::mem::size_of::<Notification>()
            + self
                .notifications
                .iter()
                .map(|n| n.title.capacity() + n.body.capacity())
                .sum::<usize>()
            + [&self.clipboard_write, &self.primary_write]
                .into_iter()
                .flatten()
                .filter_map(|w| w.text.as_ref())
                .map(String::capacity)
                .sum::<usize>()
            + self.clipboard_reads.capacity() * std::mem::size_of::<ClipboardRead>()
    }

    /// Lifetime counters, read under the same mutex as the merge.
    pub(crate) fn stats(&self) -> EventStats {
        self.stats
    }
}

/// One wake's worth of events, taken from `PendingEvents`.
#[derive(Debug, Default, PartialEq)]
pub struct EventBatch {
    pub pwd_changed: bool,
    pub title: Option<String>,
    pub progress: Option<ProgressState>,
    pub notifications: Vec<Notification>,
    /// At most one bell per wake.
    pub bell: bool,
    /// At most one per target, the clipboard's first.
    pub clipboard_writes: Vec<ClipboardWrite>,
    /// In the order the program sent them.
    pub clipboard_reads: Vec<ClipboardRead>,
    pub exited: bool,
}

/// One thing the main thread applies, in `EventBatch::into_ordered` order.
#[derive(Debug, PartialEq)]
pub enum AppliedEvent {
    PwdChanged,
    Title(String),
    Progress(ProgressState),
    Notification(Notification),
    Bell,
    ClipboardWrite(ClipboardWrite),
    ClipboardRead(ClipboardRead),
    Exited,
}

impl EventBatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Fixed order: pwd, title, progress, notifications, bell, clipboard
    /// writes, clipboard reads, then exited last.
    ///
    /// Interleaving across kinds within one wake is not preserved; `Exited`
    /// always comes after this wake's other events.
    pub fn into_ordered(self) -> impl Iterator<Item = AppliedEvent> {
        self.pwd_changed
            .then_some(AppliedEvent::PwdChanged)
            .into_iter()
            .chain(self.title.map(AppliedEvent::Title))
            .chain(self.progress.map(AppliedEvent::Progress))
            .chain(
                self.notifications
                    .into_iter()
                    .map(AppliedEvent::Notification),
            )
            .chain(self.bell.then_some(AppliedEvent::Bell))
            .chain(
                self.clipboard_writes
                    .into_iter()
                    .map(AppliedEvent::ClipboardWrite),
            )
            .chain(
                self.clipboard_reads
                    .into_iter()
                    .map(AppliedEvent::ClipboardRead),
            )
            .chain(self.exited.then_some(AppliedEvent::Exited))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation_stops_at_a_char_boundary() {
        let mut s = String::from("aé"); // 'é' is bytes 1..3
        truncate_utf8(&mut s, 2);
        assert_eq!(s, "a");
        let mut s = String::from("abc");
        truncate_utf8(&mut s, 3);
        assert_eq!(s, "abc");
        let mut s = String::from("abc");
        truncate_utf8(&mut s, 0);
        assert_eq!(s, "");
    }

    #[test]
    fn truncation_gives_back_a_huge_capacity() {
        let mut s = "x".repeat(3 << 20);
        truncate_utf8(&mut s, NOTIFICATION_BODY_CAP);
        assert_eq!(s.len(), NOTIFICATION_BODY_CAP);
        assert!(
            s.capacity() <= 2 * NOTIFICATION_BODY_CAP,
            "capacity {}",
            s.capacity()
        );
    }

    use tililix_vt::{ProgressState, TerminalEvent};

    fn note(title: &str, body: &str) -> TerminalEvent {
        TerminalEvent::DesktopNotification {
            title: title.into(),
            body: body.into(),
        }
    }

    #[test]
    fn only_the_latest_title_and_progress_survive() {
        let mut p = PendingEvents::default();
        p.merge(TerminalEvent::TitleChanged("one".into()));
        p.merge(TerminalEvent::Progress(ProgressState::Set(10)));
        p.merge(TerminalEvent::TitleChanged("two".into()));
        p.merge(TerminalEvent::Progress(ProgressState::Indeterminate));
        let batch = p.take();
        assert_eq!(batch.title.as_deref(), Some("two"));
        assert_eq!(batch.progress, Some(ProgressState::Indeterminate));
    }

    #[test]
    fn many_bells_ring_once_and_the_rest_are_counted() {
        let mut p = PendingEvents::default();
        for _ in 0..5 {
            p.merge(TerminalEvent::Bell);
        }
        assert!(p.take().bell);
        assert_eq!(p.stats().bells_coalesced, 4);
        assert!(!p.take().bell, "a take empties the bell count");
    }

    #[test]
    fn a_pwd_report_only_raises_a_flag() {
        let mut p = PendingEvents::default();
        p.merge(TerminalEvent::PwdReported(b"file:///tmp".to_vec()));
        assert!(p.take().pwd_changed);
        assert!(!p.take().pwd_changed);
    }

    #[test]
    fn the_newest_notifications_are_kept_and_the_rest_counted() {
        let mut p = PendingEvents::default();
        for i in 0..11 {
            p.merge(note("t", &format!("n{i}")));
        }
        let bodies: Vec<String> = p.take().notifications.into_iter().map(|n| n.body).collect();
        assert_eq!(bodies, (3..11).map(|i| format!("n{i}")).collect::<Vec<_>>());
        assert_eq!(p.stats().notifications_dropped, 3);
    }

    #[test]
    fn a_batch_applies_in_fixed_order_with_exited_last() {
        let mut p = PendingEvents::default();
        p.mark_exited();
        p.merge(TerminalEvent::Bell);
        p.merge(note("a", "b"));
        p.merge(TerminalEvent::Progress(ProgressState::Remove));
        p.merge(TerminalEvent::TitleChanged("t".into()));
        p.merge(TerminalEvent::PwdReported(Vec::new()));
        let order: Vec<AppliedEvent> = p.take().into_ordered().collect();
        assert_eq!(
            order,
            [
                AppliedEvent::PwdChanged,
                AppliedEvent::Title("t".into()),
                AppliedEvent::Progress(ProgressState::Remove),
                AppliedEvent::Notification(Notification {
                    title: "a".into(),
                    body: "b".into()
                }),
                AppliedEvent::Bell,
                AppliedEvent::Exited,
            ]
        );
    }

    #[test]
    fn a_take_leaves_nothing_behind() {
        let mut p = PendingEvents::default();
        assert!(p.take().is_empty());
        p.merge(TerminalEvent::Bell);
        p.mark_exited();
        assert!(!p.take().is_empty());
        assert!(p.take().is_empty());
    }

    /// Every capped string at up to twice its cap, plus queue and struct overhead.
    const BOUND: usize = 2
        * (TITLE_CAP + MAX_NOTIFICATIONS * (NOTIFICATION_TITLE_CAP + NOTIFICATION_BODY_CAP))
        + 16 * 1024;

    #[test]
    fn multi_mib_notifications_stay_within_the_bound() {
        let mut p = PendingEvents::default();
        let huge = "a".repeat(3 << 20);
        for _ in 0..10 {
            p.merge(TerminalEvent::DesktopNotification {
                title: huge.clone(),
                body: huge.clone(),
            });
        }
        assert!(p.approx_bytes() <= BOUND, "{} bytes", p.approx_bytes());
        assert!(p.stats().high_water_bytes <= BOUND, "{:?}", p.stats());
        let batch = p.take();
        assert_eq!(batch.notifications.len(), MAX_NOTIFICATIONS);
        assert!(batch
            .notifications
            .iter()
            .all(|n| n.title.len() == NOTIFICATION_TITLE_CAP
                && n.body.len() == NOTIFICATION_BODY_CAP));
    }

    #[test]
    fn a_title_flood_stays_within_the_bound() {
        let mut p = PendingEvents::default();
        // Larger than BOUND on its own, so an uncapped title breaks the bound.
        let big = "T".repeat(4 * BOUND);
        for i in 0..2_000 {
            let title = if i % 2 == 0 {
                big.clone()
            } else {
                format!("t{i}")
            };
            p.merge(TerminalEvent::TitleChanged(title));
        }
        assert!(p.stats().high_water_bytes <= BOUND, "{:?}", p.stats());
        assert_eq!(p.take().title.as_deref(), Some("t1999"));
    }

    #[test]
    fn a_bell_flood_is_one_counter() {
        let mut p = PendingEvents::default();
        for _ in 0..1_000_000 {
            p.merge(TerminalEvent::Bell);
        }
        assert_eq!(p.approx_bytes(), std::mem::size_of::<PendingEvents>());
        assert!(p.take().bell);
        assert_eq!(p.stats().bells_coalesced, 999_999);
    }

    use tililix_vt::clipboard::{
        ClipboardLocation, ClipboardRead, ClipboardTarget, ClipboardWrite, OscTerminator,
    };

    fn write(target: ClipboardTarget, text: Option<&str>) -> TerminalEvent {
        TerminalEvent::ClipboardWrite(ClipboardWrite {
            target,
            text: text.map(str::to_owned),
        })
    }

    fn read_of(location: ClipboardLocation) -> ClipboardRead {
        ClipboardRead {
            location,
            terminator: OscTerminator::Bel,
        }
    }

    #[test]
    fn the_latest_clipboard_write_per_target_is_kept() {
        let mut p = PendingEvents::default();
        p.merge(write(ClipboardTarget::Clipboard, Some("one")));
        p.merge(write(ClipboardTarget::Primary, Some("sel")));
        p.merge(write(ClipboardTarget::Clipboard, Some("two")));
        p.merge(write(ClipboardTarget::Primary, Some("prim")));
        assert_eq!(
            p.take().clipboard_writes,
            [
                ClipboardWrite {
                    target: ClipboardTarget::Clipboard,
                    text: Some("two".into())
                },
                ClipboardWrite {
                    target: ClipboardTarget::Primary,
                    text: Some("prim".into())
                },
            ]
        );
        assert!(p.take().clipboard_writes.is_empty(), "a take empties them");
    }

    #[test]
    fn a_clear_counts_as_a_write() {
        let mut p = PendingEvents::default();
        p.merge(write(ClipboardTarget::Clipboard, Some("secret")));
        p.merge(write(ClipboardTarget::Clipboard, None));
        assert_eq!(
            p.take().clipboard_writes,
            [ClipboardWrite {
                target: ClipboardTarget::Clipboard,
                text: None
            }]
        );
    }

    #[test]
    fn clipboard_reads_keep_their_order() {
        let mut p = PendingEvents::default();
        for location in [
            ClipboardLocation::Primary,
            ClipboardLocation::Standard,
            ClipboardLocation::Selection,
        ] {
            p.merge(TerminalEvent::ClipboardRead(read_of(location)));
        }
        assert_eq!(
            p.take().clipboard_reads,
            [
                read_of(ClipboardLocation::Primary),
                read_of(ClipboardLocation::Standard),
                read_of(ClipboardLocation::Selection),
            ]
        );
    }

    #[test]
    fn clipboard_events_apply_after_the_bell_writes_first_and_before_exited() {
        let mut p = PendingEvents::default();
        p.mark_exited();
        p.merge(TerminalEvent::ClipboardRead(read_of(
            ClipboardLocation::Standard,
        )));
        p.merge(write(ClipboardTarget::Clipboard, Some("w")));
        p.merge(TerminalEvent::Bell);
        let order: Vec<AppliedEvent> = p.take().into_ordered().collect();
        assert_eq!(
            order,
            [
                AppliedEvent::Bell,
                AppliedEvent::ClipboardWrite(ClipboardWrite {
                    target: ClipboardTarget::Clipboard,
                    text: Some("w".into())
                }),
                AppliedEvent::ClipboardRead(read_of(ClipboardLocation::Standard)),
                AppliedEvent::Exited,
            ]
        );
    }

    #[test]
    fn clipboard_writes_count_toward_the_size() {
        let mut p = PendingEvents::default();
        let empty = p.approx_bytes();
        p.merge(write(
            ClipboardTarget::Clipboard,
            Some(&"x".repeat(1 << 20)),
        ));
        p.merge(write(ClipboardTarget::Primary, Some(&"y".repeat(1 << 20))));
        assert!(
            p.approx_bytes() >= empty + (2 << 20),
            "{}",
            p.approx_bytes()
        );
        assert!(p.stats().high_water_bytes >= 2 << 20, "{:?}", p.stats());
    }
}
