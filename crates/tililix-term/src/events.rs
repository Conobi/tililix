//! What the parse thread hands to the main thread: a bounded, coalesced merge of
//! terminal events, applied in a fixed order.

use std::collections::VecDeque;

use tililix_engine::clipboard::{ClipboardLocation, ClipboardTarget, ClipboardWrite};
use tililix_engine::effects::{ProgressState, RequestId};
use tililix_engine::parser::Terminator;

use crate::shared::EventStats;

/// A clipboard read a program asked for (OSC 52 `?`); it waits for [`Term::answer`](crate::term::Term::answer)
/// or [`Term::cancel_request`](crate::term::Term::cancel_request) with this `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingClipboardRead {
    /// The engine request to resolve.
    pub id: RequestId,
    /// Which clipboard the program asked for.
    pub location: ClipboardLocation,
    /// How the answer must end.
    pub terminator: Terminator,
}

/// What the terminal raised for the main thread. Raw and untrusted: consumers sanitise before display.
#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    /// OSC 0/2.
    TitleChanged(String),
    /// BEL.
    Bell,
    /// OSC 7 / 9;9: the raw report, not yet validated.
    PwdReported(Vec<u8>),
    /// OSC 9 / 777.
    DesktopNotification {
        /// Title, possibly empty.
        title: String,
        /// Body, possibly empty.
        body: String,
    },
    /// OSC 9;4.
    Progress(ProgressState),
    /// OSC 52 write.
    ClipboardWrite(ClipboardWrite),
    /// OSC 52 read, waiting for an answer.
    ClipboardRead(PendingClipboardRead),
    /// A clipboard read ended without the host's answer (reset, resize, the host's own cancel):
    /// close its dialog, whichever wake delivered the read.
    ClipboardReadCancelled(RequestId),
    /// Mode 2026 changed at least once since the last drain.
    SyncModeChanged,
}

/// Bytes kept of a window title (OSC 0/2).
pub const TITLE_CAP: usize = 4 * 1024;
/// Bytes kept of a desktop notification's title (OSC 777).
pub const NOTIFICATION_TITLE_CAP: usize = 256;
/// Bytes kept of a desktop notification's body (OSC 9/777).
///
/// The engine already bounds a notification; the cap bounds what piles up
/// between two wakes.
pub const NOTIFICATION_BODY_CAP: usize = 4 * 1024;
/// Notifications kept per wake: the newest. The engine keeps the newest
/// `DrainBudget::notifications` of each drain; this keeps the newest across the drains of one wake.
/// Older ones are dropped, counted in `EventStats::notifications_dropped` and logged once per take.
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
/// flag, the latest clipboard write per target, the clipboard reads, a sync
/// flag and the exit marker. Strings are capped on entry, so its size stays near
/// `TITLE_CAP + MAX_NOTIFICATIONS * (NOTIFICATION_TITLE_CAP + NOTIFICATION_BODY_CAP)`
/// plus two clipboard writes of at most `tililix_engine::clipboard::WRITE_MAX_BYTES`
/// each (the engine's `DrainBudget::DEFAULT` slot), whatever the program prints.
/// Reads are small and at most `tililix_engine::effects::DEFAULT_MAX_READS`
/// are outstanding. Lives behind `TerminalShared`'s events mutex, never locked
/// with the terminal lock held.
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
    clipboard_reads: Vec<PendingClipboardRead>,
    /// Cancels of reads an earlier take already handed out; a cancel of a read still here just
    /// removes it.
    cancelled_reads: Vec<RequestId>,
    /// Mode 2026 changed since the last take; however many times, one flag.
    sync_changed: bool,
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
            TerminalEvent::ClipboardWrite(write) => match write.location.target() {
                ClipboardTarget::Clipboard => self.clipboard_write = Some(write),
                ClipboardTarget::Primary => self.primary_write = Some(write),
            },
            TerminalEvent::ClipboardRead(read) => self.clipboard_reads.push(read),
            TerminalEvent::ClipboardReadCancelled(id) => {
                let before = self.clipboard_reads.len();
                self.clipboard_reads.retain(|read| read.id != id);
                if self.clipboard_reads.len() == before {
                    self.cancelled_reads.push(id);
                }
            }
            TerminalEvent::SyncModeChanged => self.sync_changed = true,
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
            log::debug!(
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
            cancelled_reads: std::mem::take(&mut self.cancelled_reads),
            sync_changed: std::mem::take(&mut self.sync_changed),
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
            + self.clipboard_reads.capacity() * std::mem::size_of::<PendingClipboardRead>()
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
    pub clipboard_reads: Vec<PendingClipboardRead>,
    /// Reads cancelled after an earlier wake delivered them: the main thread closes their dialogs.
    /// A read cancelled before it was delivered is simply absent from `clipboard_reads`.
    pub cancelled_reads: Vec<RequestId>,
    /// Mode 2026 changed; the fed wake already redraws, so nothing applies it separately.
    pub sync_changed: bool,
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
    ClipboardReadCancelled(RequestId),
    ClipboardRead(PendingClipboardRead),
    Exited,
}

impl EventBatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Fixed order: pwd, title, progress, notifications, bell, clipboard
    /// writes, read cancels, clipboard reads, then exited last.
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
                self.cancelled_reads
                    .into_iter()
                    .map(AppliedEvent::ClipboardReadCancelled),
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

    fn location_of(target: ClipboardTarget) -> ClipboardLocation {
        match target {
            ClipboardTarget::Clipboard => ClipboardLocation::Standard,
            ClipboardTarget::Primary => ClipboardLocation::Primary,
        }
    }

    fn write(target: ClipboardTarget, text: Option<&str>) -> TerminalEvent {
        TerminalEvent::ClipboardWrite(ClipboardWrite {
            location: location_of(target),
            text: text.map(str::to_owned),
        })
    }

    fn written(target: ClipboardTarget, text: Option<&str>) -> ClipboardWrite {
        ClipboardWrite {
            location: location_of(target),
            text: text.map(str::to_owned),
        }
    }

    fn read_of(location: ClipboardLocation) -> PendingClipboardRead {
        PendingClipboardRead {
            id: RequestId(location as u64),
            location,
            terminator: Terminator::Bel,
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
                written(ClipboardTarget::Clipboard, Some("two")),
                written(ClipboardTarget::Primary, Some("prim")),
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
            [written(ClipboardTarget::Clipboard, None)]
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
                AppliedEvent::ClipboardWrite(written(ClipboardTarget::Clipboard, Some("w"))),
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

    #[test]
    fn sync_changes_merge_to_one_flag() {
        let mut p = PendingEvents::default();
        for _ in 0..5 {
            p.merge(TerminalEvent::SyncModeChanged);
        }
        assert!(p.take().sync_changed);
        assert!(!p.take().sync_changed, "a take empties the flag");
    }

    #[test]
    fn a_clipboard_read_cancel_removes_its_read() {
        let mut p = PendingEvents::default();
        let first = read_of(ClipboardLocation::Standard);
        let second = read_of(ClipboardLocation::Primary);
        p.merge(TerminalEvent::ClipboardRead(first));
        p.merge(TerminalEvent::ClipboardRead(second));
        p.merge(TerminalEvent::ClipboardReadCancelled(first.id));
        assert_eq!(p.take().clipboard_reads, [second]);
    }

    #[test]
    fn a_cancel_of_a_read_a_wake_already_took_still_reaches_the_ui() {
        let mut p = PendingEvents::default();
        let read = read_of(ClipboardLocation::Standard);
        p.merge(TerminalEvent::ClipboardRead(read));
        assert_eq!(p.take().clipboard_reads, [read]);
        p.merge(TerminalEvent::ClipboardReadCancelled(read.id));
        let batch = p.take();
        assert_eq!(batch.cancelled_reads, [read.id]);
        assert!(batch
            .into_ordered()
            .any(|e| e == AppliedEvent::ClipboardReadCancelled(read.id)));
    }

    #[test]
    fn a_cancel_of_an_undelivered_read_leaves_nothing_to_close() {
        let mut p = PendingEvents::default();
        let read = read_of(ClipboardLocation::Standard);
        p.merge(TerminalEvent::ClipboardRead(read));
        p.merge(TerminalEvent::ClipboardReadCancelled(read.id));
        assert!(p.take().is_empty());
    }
}
