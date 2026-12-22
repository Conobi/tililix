//! The ordered, bounded, coalescing list of effects a feed produces besides replies.

use super::kitty_stubs::{ClipboardLocation, ClipboardWrite};
use super::request::{Request, RequestId};
use super::types::{Notification, ProgressState};

/// Longest title kept, in bytes (cut at a char boundary).
pub const TITLE_MAX: usize = 1024;
/// Longest working-directory payload kept, in bytes.
pub const PWD_MAX: usize = 4096;
/// Largest notification (title plus body), in bytes.
pub const NOTIFICATION_MAX: usize = 8192;

/// Per-drain limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrainBudget {
    /// Notifications kept per drain; past it the oldest queued one is dropped, so the newest stay.
    pub notifications: u8,
    /// Largest clipboard write text per location slot, in bytes.
    pub clipboard_write_bytes: u32,
}

impl DrainBudget {
    /// 16 notifications and 8 MiB per clipboard slot.
    pub const DEFAULT: DrainBudget = DrainBudget {
        notifications: 16,
        clipboard_write_bytes: 8_388_608,
    };
}

impl Default for DrainBudget {
    fn default() -> DrainBudget {
        DrainBudget::DEFAULT
    }
}

/// Counters over the life of the `Effects`, not reset by a drain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectStats {
    /// Notifications dropped for the per-drain count (the oldest queued one goes).
    pub notifications_dropped: u64,
    /// Notifications over [`NOTIFICATION_MAX`].
    pub notifications_oversized: u64,
    /// Bells folded into the pending one.
    pub bells_coalesced: u64,
    /// Titles replaced before delivery.
    pub titles_coalesced: u64,
    /// Titles cut to [`TITLE_MAX`].
    pub titles_cut: u64,
    /// Working directories replaced before delivery.
    pub pwds_coalesced: u64,
    /// Working directories over [`PWD_MAX`].
    pub pwds_refused: u64,
    /// Progress states replaced before delivery.
    pub progress_coalesced: u64,
    /// Resize requests replaced before delivery.
    pub resizes_coalesced: u64,
    /// Clipboard writes replaced before delivery.
    pub clipboard_writes_coalesced: u64,
    /// Clipboard writes over the slot budget.
    pub clipboard_writes_refused: u64,
    /// Sync-mode change marks folded into the pending one.
    pub sync_changes_coalesced: u64,
}

/// One delivered effect, owned.
#[derive(Debug)]
pub enum Effect {
    /// OSC 9, 777.
    Notify(Notification<'static>),
    /// The host must act, then `Engine::answer`.
    Request(RequestId, Request),
    /// A request was cancelled; close its dialog.
    RequestCancelled(RequestId),
    /// Ring the bell.
    Bell,
    /// New title, at most 1024 bytes.
    Title(String),
    /// New working directory, raw and untrusted.
    Pwd(Vec<u8>),
    /// New progress state.
    Progress(ProgressState),
    /// Write the clipboard.
    ClipboardWrite(ClipboardWrite),
    /// CSI 8 t or DECCOLM: the host decides, normally refuses.
    Resize {
        /// Requested rows.
        rows: u16,
        /// Requested columns.
        cols: u16,
    },
    /// Mode 2026 changed at least once; read `Engine::sync_output()`.
    SyncModeChanged,
}

/// One effect, borrowed.
#[derive(Debug)]
pub enum EffectRef<'a> {
    /// See [`Effect::Notify`].
    Notify(&'a Notification<'static>),
    /// See [`Effect::Request`].
    Request(RequestId, &'a Request),
    /// See [`Effect::RequestCancelled`].
    RequestCancelled(RequestId),
    /// See [`Effect::Bell`].
    Bell,
    /// See [`Effect::Title`].
    Title(&'a str),
    /// See [`Effect::Pwd`].
    Pwd(&'a [u8]),
    /// See [`Effect::Progress`].
    Progress(ProgressState),
    /// See [`Effect::ClipboardWrite`].
    ClipboardWrite(&'a ClipboardWrite),
    /// See [`Effect::Resize`].
    Resize {
        /// Requested rows.
        rows: u16,
        /// Requested columns.
        cols: u16,
    },
    /// See [`Effect::SyncModeChanged`].
    SyncModeChanged,
}

fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

fn ordered_ref(effect: &Effect) -> Option<EffectRef<'_>> {
    match effect {
        Effect::Notify(n) => Some(EffectRef::Notify(n)),
        Effect::Request(id, r) => Some(EffectRef::Request(*id, r)),
        Effect::RequestCancelled(id) => Some(EffectRef::RequestCancelled(*id)),
        _ => None,
    }
}

/// Everything a feed asks of the host besides replies. Delivery order: ordered effects (notify,
/// request, cancelled) in byte order, then bell, title, pwd, progress, resize, clipboard writes
/// (standard, selection, primary), sync bit. The host drains it after every feed; memory is
/// bounded whatever the input. It never touches the reply queue, the request table or the sync mode.
#[derive(Debug)]
pub struct Effects {
    budget: DrainBudget,
    ordered: Vec<Effect>,
    notifications: u8,
    bell: bool,
    title: Option<String>,
    pwd: Option<Vec<u8>>,
    progress: Option<ProgressState>,
    resize: Option<(u16, u16)>,
    /// The pending resize came from DECCOLM, not from CSI 8 t.
    resize_column_mode: bool,
    clip_standard: Option<ClipboardWrite>,
    clip_selection: Option<ClipboardWrite>,
    clip_primary: Option<ClipboardWrite>,
    sync_changed: bool,
    stats: EffectStats,
}

impl Effects {
    /// An empty list with `budget`.
    pub fn new(budget: DrainBudget) -> Effects {
        Effects {
            budget,
            ordered: Vec::new(),
            notifications: 0,
            bell: false,
            title: None,
            pwd: None,
            progress: None,
            resize: None,
            resize_column_mode: false,
            clip_standard: None,
            clip_selection: None,
            clip_primary: None,
            sync_changed: false,
            stats: EffectStats::default(),
        }
    }

    /// Queues a notification. Past the per-drain budget the oldest queued notification is dropped
    /// (counted in `notifications_dropped`) so the newest ones are the ones delivered. `false` only
    /// for an oversized notification, or when the budget is zero.
    pub fn push_notification(&mut self, n: Notification<'static>) -> bool {
        if n.len() > NOTIFICATION_MAX {
            bump(&mut self.stats.notifications_oversized);
            return false;
        }
        if self.budget.notifications == 0 {
            bump(&mut self.stats.notifications_dropped);
            return false;
        }
        if self.notifications >= self.budget.notifications {
            let oldest = self
                .ordered
                .iter()
                .position(|e| matches!(e, Effect::Notify(_)));
            if let Some(at) = oldest {
                self.ordered.remove(at);
                self.notifications = self.notifications.saturating_sub(1);
            }
            bump(&mut self.stats.notifications_dropped);
        }
        self.notifications = self.notifications.saturating_add(1);
        self.ordered.push(Effect::Notify(n));
        true
    }

    /// Last wins; cut to 1024 bytes at a char boundary.
    pub fn set_title(&mut self, mut title: String) {
        if title.len() > TITLE_MAX {
            let mut end = TITLE_MAX;
            while !title.is_char_boundary(end) {
                end = end.saturating_sub(1);
            }
            title.truncate(end);
            bump(&mut self.stats.titles_cut);
        }
        if self.title.replace(title).is_some() {
            bump(&mut self.stats.titles_coalesced);
        }
    }

    /// Last wins; a payload over 4096 bytes is refused and the previous one kept.
    pub fn set_pwd(&mut self, pwd: Vec<u8>) {
        if pwd.len() > PWD_MAX {
            bump(&mut self.stats.pwds_refused);
            return;
        }
        if self.pwd.replace(pwd).is_some() {
            bump(&mut self.stats.pwds_coalesced);
        }
    }

    /// Last wins.
    pub fn set_progress(&mut self, p: ProgressState) {
        if self.progress.replace(p).is_some() {
            bump(&mut self.stats.progress_coalesced);
        }
    }

    /// At most one bell per drain.
    pub fn ring_bell(&mut self) {
        if self.bell {
            bump(&mut self.stats.bells_coalesced);
        }
        self.bell = true;
    }

    /// A resize the program asked for with CSI 8 t. Last wins.
    pub fn set_resize(&mut self, rows: u16, cols: u16) {
        self.resize_column_mode = false;
        if self.resize.replace((rows, cols)).is_some() {
            bump(&mut self.stats.resizes_coalesced);
        }
    }

    /// The width a DECCOLM switch asks for. Last wins; see [`resize_is_column_mode`](Self::resize_is_column_mode).
    pub fn set_column_resize(&mut self, rows: u16, cols: u16) {
        self.set_resize(rows, cols);
        self.resize_column_mode = true;
    }

    /// Whether the pending resize came from DECCOLM rather than CSI 8 t, so the host applies only
    /// the former.
    pub fn resize_is_column_mode(&self) -> bool {
        self.resize.is_some() && self.resize_column_mode
    }

    /// The pending host resize, removed so `drain` does not deliver it again.
    pub fn take_resize(&mut self) -> Option<(u16, u16)> {
        self.resize_column_mode = false;
        self.resize.take()
    }

    /// Whether a host resize waits for [`take_resize`](Self::take_resize) or `drain`.
    pub(crate) fn resize_pending(&self) -> bool {
        self.resize.is_some()
    }

    /// Last wins per location; text over the slot budget is refused and the previous write kept.
    pub fn set_clipboard_write(&mut self, w: ClipboardWrite) {
        let size = w.text.as_ref().map_or(0, String::len);
        if size > usize::try_from(self.budget.clipboard_write_bytes).unwrap_or(usize::MAX) {
            bump(&mut self.stats.clipboard_writes_refused);
            return;
        }
        let slot = match w.location {
            ClipboardLocation::Standard => &mut self.clip_standard,
            ClipboardLocation::Selection => &mut self.clip_selection,
            ClipboardLocation::Primary => &mut self.clip_primary,
        };
        if slot.replace(w).is_some() {
            bump(&mut self.stats.clipboard_writes_coalesced);
        }
    }

    /// Marks that mode 2026 changed; one bit per drain.
    pub fn mark_sync_changed(&mut self) {
        if self.sync_changed {
            bump(&mut self.stats.sync_changes_coalesced);
        }
        self.sync_changed = true;
    }

    /// `id` comes from the engine's `RequestTable`. The table bounds the requests outstanding at once, not
    /// the effects of one undrained feed: a request that a RIS cancels frees its slot for the next one.
    /// What bounds the list is the reply queue, which every request reserves an entry in (about 13,000
    /// effects at the 256 KiB cap), and the host draining after every feed.
    pub(crate) fn push_request(&mut self, id: RequestId, r: Request) {
        self.ordered.push(Effect::Request(id, r));
    }

    /// Queues the cancellation of request `id`.
    pub(crate) fn push_cancelled(&mut self, id: RequestId) {
        self.ordered.push(Effect::RequestCancelled(id));
    }

    /// Borrowed effects in delivery order.
    pub fn iter(&self) -> impl Iterator<Item = EffectRef<'_>> + '_ {
        self.ordered
            .iter()
            .filter_map(ordered_ref)
            .chain(self.bell.then_some(EffectRef::Bell))
            .chain(self.title.as_deref().map(EffectRef::Title))
            .chain(self.pwd.as_deref().map(EffectRef::Pwd))
            .chain(self.progress.map(EffectRef::Progress))
            .chain(
                self.resize
                    .map(|(rows, cols)| EffectRef::Resize { rows, cols }),
            )
            .chain(self.clip_standard.as_ref().map(EffectRef::ClipboardWrite))
            .chain(self.clip_selection.as_ref().map(EffectRef::ClipboardWrite))
            .chain(self.clip_primary.as_ref().map(EffectRef::ClipboardWrite))
            .chain(self.sync_changed.then_some(EffectRef::SyncModeChanged))
    }

    /// Owned effects in delivery order; leaves the list empty (capacity kept) and starts a new
    /// notification budget.
    pub fn drain(&mut self) -> std::vec::IntoIter<Effect> {
        let mut out: Vec<Effect> = Vec::with_capacity(self.ordered.len().saturating_add(9));
        out.append(&mut self.ordered);
        if std::mem::take(&mut self.bell) {
            out.push(Effect::Bell);
        }
        out.extend(self.title.take().map(Effect::Title));
        out.extend(self.pwd.take().map(Effect::Pwd));
        out.extend(self.progress.take().map(Effect::Progress));
        out.extend(
            self.resize
                .take()
                .map(|(rows, cols)| Effect::Resize { rows, cols }),
        );
        out.extend(self.clip_standard.take().map(Effect::ClipboardWrite));
        out.extend(self.clip_selection.take().map(Effect::ClipboardWrite));
        out.extend(self.clip_primary.take().map(Effect::ClipboardWrite));
        if std::mem::take(&mut self.sync_changed) {
            out.push(Effect::SyncModeChanged);
        }
        self.notifications = 0;
        out.into_iter()
    }

    /// Empties it, keeping capacity. Never touches the reply queue, the request table or the sync mode.
    pub fn clear(&mut self) {
        self.ordered.clear();
        self.notifications = 0;
        self.bell = false;
        self.title = None;
        self.pwd = None;
        self.progress = None;
        self.resize = None;
        self.resize_column_mode = false;
        self.clip_standard = None;
        self.clip_selection = None;
        self.clip_primary = None;
        self.sync_changed = false;
    }

    /// Whether nothing is pending.
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    /// Counters.
    pub fn stats(&self) -> &EffectStats {
        &self.stats
    }
}
