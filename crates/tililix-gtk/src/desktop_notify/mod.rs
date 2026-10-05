//! Desktop notification delivery: backend selection, the notification's
//! sound routing and the X11 urgency hint.
//!
//! The backend is chosen at startup and again whenever a notification
//! service appears on or vanishes from the session bus:
//! - GNotification when sandboxed (GLib routes it to the portal) or when
//!   `org.gtk.Notifications` has an owner (GNOME Shell).
//! - Our fd.o client ([`fdo`]) when only `org.freedesktop.Notifications` has
//!   one, or when the bus can start a server for it on the first post.
//! - None otherwise: panes keep their in-app marks only.

pub(crate) mod fdo;
mod gnotification;
pub(crate) mod urgency;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::notify::{
    route_sound, DesktopNotification, EventSound, PlayKind, ServerSound, SoundChoice, SoundHint,
    SoundRoute,
};
use tililix_core::PaneId;

use crate::application::Application;
use crate::desktop_sink::DesktopSink;

const GTK_NOTIFICATIONS: &str = "org.gtk.Notifications";

/// Whether the GNotification server plays a sound of its own. GNOME Shell 50
/// reads no sound field from `org.gtk.Notifications`, so Tililix plays it.
/// If a GNOME release turns out to play one, flip this to `true` so the
/// sound is not doubled.
const GNOTIFICATION_SERVER_PLAYS_SOUND: bool = false;

/// Which backend posts desktop notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackendKind {
    GNotification,
    Fdo,
    InAppOnly,
}

/// The selection rule, given who owns which name.
pub(crate) fn choose(sandboxed: bool, gtk_owned: bool, fdo_owned: bool) -> BackendKind {
    if sandboxed || gtk_owned {
        BackendKind::GNotification
    } else if fdo_owned {
        BackendKind::Fdo
    } else {
        BackendKind::InAppOnly
    }
}

/// Whether the fd.o client should post: its name has an owner, or nothing
/// outranks it and the bus can start a server. `activatable` is a synchronous
/// bus call, so it runs only when its answer decides, and is not cached: a
/// server installed after startup is picked up at the next reselection.
pub(crate) fn wants_fdo(
    fdo_owned: bool,
    gnotification: bool,
    activatable: impl FnOnce() -> bool,
) -> bool {
    fdo_owned || (!gnotification && activatable())
}

/// What an fd.o client does when the server's owner changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FdoStep {
    Keep,
    /// An unbound client's auto-started server appeared.
    Bind,
    /// The bound server is gone or was replaced.
    Replace,
}

/// The step for a client bound to `bound`, now that `owner` owns the name.
pub(crate) fn fdo_step(bound: Option<&str>, owner: Option<&str>) -> FdoStep {
    match (bound, owner) {
        (None, None) => FdoStep::Keep,
        (None, Some(_)) => FdoStep::Bind,
        (Some(b), Some(o)) if b == o => FdoStep::Keep,
        _ => FdoStep::Replace,
    }
}

/// Flatpak (`/.flatpak-info`, `FLATPAK_ID`) or Snap (`SNAP`). Empty
/// variables do not count.
pub(crate) fn is_sandboxed(
    flatpak_info: bool,
    flatpak_id: Option<&OsStr>,
    snap: Option<&OsStr>,
) -> bool {
    let set = |v: Option<&OsStr>| v.is_some_and(|v| !v.is_empty());
    flatpak_info || set(flatpak_id) || set(snap)
}

/// Whether `<data dir>/applications/<app_id>.desktop` exists in any of `dirs`.
pub(crate) fn desktop_entry_installed(
    app_id: &str,
    dirs: &[PathBuf],
    exists: &dyn Fn(&Path) -> bool,
) -> bool {
    let file = format!("{app_id}.desktop");
    dirs.iter()
        .any(|dir| exists(&dir.join("applications").join(&file)))
}

/// GNOME Shell silently drops the notifications of an app whose desktop
/// entry it cannot find, so say so once at startup.
fn warn_if_desktop_entry_missing(app_id: &str) {
    let mut dirs = vec![glib::user_data_dir()];
    dirs.extend(glib::system_data_dirs());
    if !desktop_entry_installed(app_id, &dirs, &|p| p.is_file()) {
        log::warn!(
            "no {app_id}.desktop in $XDG_DATA_HOME or $XDG_DATA_DIRS: GNOME Shell will drop \
             desktop notifications (from a source checkout, run scripts/install-desktop-file.sh)"
        );
    }
}

enum Backend {
    InAppOnly,
    Gio(gnotification::GioSink),
    Fdo(Rc<fdo::FdoClient>),
}

impl Backend {
    fn kind(&self) -> BackendKind {
        match self {
            Self::InAppOnly => BackendKind::InAppOnly,
            Self::Gio(_) => BackendKind::GNotification,
            Self::Fdo(_) => BackendKind::Fdo,
        }
    }

    fn withdraw(&self, pane: PaneId) {
        match self {
            Self::InAppOnly => {}
            Self::Gio(sink) => sink.withdraw(pane),
            Self::Fdo(client) => client.withdraw(pane),
        }
    }

    fn withdraw_all(&self) {
        match self {
            Self::InAppOnly => {}
            Self::Gio(sink) => sink.withdraw_all(),
            Self::Fdo(client) => client.withdraw_all(),
        }
    }
}

/// Which pending post of a pane is still wanted. A post takes a ticket; a
/// withdraw, a withdraw-all or a newer post for the pane makes older
/// tickets stale, so a file check that answers late posts nothing.
#[derive(Default)]
pub(crate) struct PostGenerations {
    next: Cell<u64>,
    live: RefCell<HashMap<PaneId, u64>>,
}

impl PostGenerations {
    pub(crate) fn issue(&self, pane: PaneId) -> u64 {
        let ticket = self.next.get() + 1;
        self.next.set(ticket);
        self.live.borrow_mut().insert(pane, ticket);
        ticket
    }

    /// Whether `ticket` is still `pane`'s live post; consumes it if so.
    pub(crate) fn take_if_live(&self, pane: PaneId, ticket: u64) -> bool {
        let mut live = self.live.borrow_mut();
        let current = live.get(&pane) == Some(&ticket);
        if current {
            live.remove(&pane);
        }
        current
    }

    pub(crate) fn revoke(&self, pane: PaneId) {
        self.live.borrow_mut().remove(&pane);
    }

    pub(crate) fn revoke_all(&self) {
        self.live.borrow_mut().clear();
    }
}

/// Runs `deliver` with `sound` once it is checked on the sound worker, if
/// the ticket is still live then; a stale reply is dropped silently.
async fn deliver_when_checked(
    generations: &PostGenerations,
    pane: PaneId,
    ticket: u64,
    sound: SoundChoice,
    deliver: impl FnOnce(&SoundChoice),
) {
    let sound = crate::event_sound::checked_notification_sound(sound).await;
    if generations.take_if_live(pane, ticket) {
        deliver(&sound);
    }
}

/// The application's [`DesktopSink`]: the current backend, plus the sound and
/// the X11 urgency hint, which work the same whatever the backend.
pub(crate) struct DesktopNotifier {
    app: glib::WeakRef<Application>,
    connection: Option<gio::DBusConnection>,
    sandboxed: bool,
    /// `org.gtk.Notifications` has an owner.
    gtk_owned: Cell<bool>,
    /// The unique name that owns `org.freedesktop.Notifications`.
    fdo_owner: RefCell<Option<String>>,
    /// Cloned out before every call, so a backend may re-enter the notifier.
    backend: RefCell<Rc<Backend>>,
    /// Stops each bus-name watch. (The watcher id type is not nameable:
    /// gio 0.20 shadows it with another `WatcherId`.)
    unwatch: RefCell<Vec<Box<dyn FnOnce()>>>,
    /// Which pending custom-sound post of each pane is still wanted.
    generations: Rc<PostGenerations>,
}

/// Builds the notifier, installs it as the application's desktop sink and
/// watches the bus for notification services coming and going. Call once
/// the application is registered (it needs the bus connection).
pub(crate) fn install(app: &Application) {
    warn_if_desktop_entry_missing(&crate::application::app_id());
    let sandboxed = is_sandboxed(
        Path::new("/.flatpak-info").exists(),
        std::env::var_os("FLATPAK_ID").as_deref(),
        std::env::var_os("SNAP").as_deref(),
    );
    let notifier = Rc::new(DesktopNotifier {
        app: app.downgrade(),
        connection: app.dbus_connection(),
        sandboxed,
        gtk_owned: Cell::new(false),
        fdo_owner: RefCell::new(None),
        backend: RefCell::new(Rc::new(Backend::InAppOnly)),
        unwatch: RefCell::default(),
        generations: Rc::default(),
    });
    // In a sandbox GLib sends GNotification to the portal, and the bus is
    // filtered: there is nothing to watch.
    if let (false, Some(connection)) = (sandboxed, notifier.connection.clone()) {
        notifier
            .gtk_owned
            .set(name_owner(&connection, GTK_NOTIFICATIONS).is_some());
        *notifier.fdo_owner.borrow_mut() = name_owner(&connection, fdo::BUS_NAME);
        notifier.watch(&connection);
    }
    notifier.reselect();
    app.attention().set_desktop_sink(notifier);
}

/// A synchronous call to the bus daemon (as GLib makes when it picks its
/// own backend). `None` on any error.
fn ask_bus(
    connection: &gio::DBusConnection,
    method: &str,
    args: Option<&glib::Variant>,
    reply: &str,
) -> Option<glib::Variant> {
    connection
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            method,
            args,
            Some(glib::VariantTy::new(reply).expect("a valid reply type")),
            gio::DBusCallFlags::NONE,
            1_000,
            gio::Cancellable::NONE,
        )
        .ok()
}

/// The unique name owning `name`; `None` when unowned.
fn name_owner(connection: &gio::DBusConnection, name: &str) -> Option<String> {
    ask_bus(
        connection,
        "GetNameOwner",
        Some(&(name,).to_variant()),
        "(s)",
    )?
    .get::<(String,)>()
    .map(|(owner,)| owner)
}

/// Whether the bus can start an fd.o notification server on demand (mako,
/// dunst and swaync ship D-Bus `.service` files).
pub(crate) fn activatable(connection: &gio::DBusConnection) -> bool {
    ask_bus(connection, "ListActivatableNames", None, "(as)")
        .and_then(|v| v.get::<(Vec<String>,)>())
        .is_some_and(|(names,)| names.iter().any(|n| n == fdo::BUS_NAME))
}

/// A click relayed by the fd.o client: hand the token to the pane's window,
/// then focus the pane.
fn activate(app: &Application, activation: fdo::Activation) {
    if let Some(token) = &activation.token {
        if let Some(window) = crate::notifications::window_for_target(app, &activation.target) {
            window.set_startup_id(token);
        }
    }
    app.activate_action("focus-pane", Some(&activation.target.to_variant()));
}

impl DesktopNotifier {
    fn watch(self: &Rc<Self>, connection: &gio::DBusConnection) {
        for name in [GTK_NOTIFICATIONS, fdo::BUS_NAME] {
            let (appeared, vanished) = (Rc::downgrade(self), Rc::downgrade(self));
            let id = gio::bus_watch_name_on_connection(
                connection,
                name,
                gio::BusNameWatcherFlags::NONE,
                move |_, name, owner| {
                    if let Some(notifier) = appeared.upgrade() {
                        notifier.owner_changed(name, Some(owner));
                    }
                },
                move |_, name| {
                    if let Some(notifier) = vanished.upgrade() {
                        notifier.owner_changed(name, None);
                    }
                },
            );
            self.unwatch
                .borrow_mut()
                .push(Box::new(move || gio::bus_unwatch_name(id)));
        }
    }

    fn owner_changed(&self, name: &str, owner: Option<&str>) {
        if name == GTK_NOTIFICATIONS {
            self.gtk_owned.set(owner.is_some());
        } else {
            *self.fdo_owner.borrow_mut() = owner.map(str::to_owned);
        }
        self.reselect();
    }

    /// Replaces the backend when the owners call for another one, or when the
    /// fd.o server restarted under a new unique name; binds an unbound fd.o
    /// client once its auto-started server appears. A replaced backend's
    /// notifications are withdrawn first.
    fn reselect(&self) {
        let owner = self.fdo_owner.borrow().clone();
        let gnotification = self.sandboxed || self.gtk_owned.get();
        let fdo = wants_fdo(owner.is_some(), gnotification, || {
            self.connection.as_ref().is_some_and(activatable)
        });
        let kind = choose(self.sandboxed, self.gtk_owned.get(), fdo);
        let current = Rc::clone(&self.backend.borrow());
        let unchanged = match (&*current, kind) {
            (Backend::InAppOnly, BackendKind::InAppOnly)
            | (Backend::Gio(_), BackendKind::GNotification) => true,
            (Backend::Fdo(client), BackendKind::Fdo) => {
                match (
                    fdo_step(client.server().as_deref(), owner.as_deref()),
                    &owner,
                ) {
                    (FdoStep::Keep, _) => true,
                    (FdoStep::Bind, Some(owner)) => {
                        client.bind(owner.clone());
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if unchanged {
            return;
        }
        current.withdraw_all();
        let next = match (kind, owner, self.connection.clone(), self.app.upgrade()) {
            (BackendKind::GNotification, _, _, Some(app)) => {
                Backend::Gio(gnotification::GioSink::new(&app))
            }
            (BackendKind::Fdo, owner, Some(connection), Some(_)) => {
                let app = self.app.clone();
                Backend::Fdo(fdo::FdoClient::new(
                    connection,
                    owner,
                    crate::application::app_id(),
                    Box::new(move |activation| {
                        if let Some(app) = app.upgrade() {
                            activate(&app, activation);
                        }
                    }),
                ))
            }
            _ => Backend::InAppOnly,
        };
        log::info!("desktop notifications: {kind:?}");
        *self.backend.borrow_mut() = Rc::new(next);
    }
}

impl Drop for DesktopNotifier {
    fn drop(&mut self) {
        for unwatch in self.unwatch.get_mut().drain(..) {
            unwatch();
        }
    }
}

/// The effects of one Desktop delivery. [`dispatch_post`] decides which run;
/// [`LiveEffects`] performs them, and tests record them.
trait PostEffects {
    /// Posts through GNotification.
    fn gio_post(&self);
    /// Posts through the fd.o client with `hint`, then plays `on_posted`
    /// locally once the server accepted the notification.
    fn fdo_post(&self, hint: SoundHint, on_posted: Option<EventSound>);
    /// Plays `sound` now.
    fn play_now(&self, sound: EventSound);
    /// Sets the X11 urgency hint on the pane's window (a no-op when active).
    fn mark_urgent(&self);
}

/// Routes one Desktop delivery: the backend posts, the sound plays once
/// (server or local, never without a post), and the window is marked urgent
/// whatever the backend, even with no notification server.
fn dispatch_post(
    kind: BackendKind,
    fdo_plays_sound: bool,
    sound: &SoundChoice,
    has_window: bool,
    effects: &impl PostEffects,
) {
    match kind {
        BackendKind::InAppOnly => {}
        BackendKind::GNotification => {
            effects.gio_post();
            if !GNOTIFICATION_SERVER_PLAYS_SOUND {
                if let Some(local) = route_sound(sound, ServerSound::NoHints).local {
                    effects.play_now(local);
                }
            }
        }
        BackendKind::Fdo => {
            let server = if fdo_plays_sound {
                ServerSound::Plays
            } else {
                ServerSound::Ignores
            };
            let SoundRoute { hint, local } = route_sound(sound, server);
            effects.fdo_post(hint, local);
        }
    }
    if has_window {
        effects.mark_urgent();
    }
}

/// [`PostEffects`] on the real backend, sound player and window.
struct LiveEffects<'a> {
    backend: &'a Backend,
    notification: &'a DesktopNotification,
    target: &'a str,
    window: Option<&'a crate::window::Window>,
}

impl PostEffects for LiveEffects<'_> {
    fn gio_post(&self) {
        if let Backend::Gio(sink) = self.backend {
            sink.post(self.notification, self.target);
        }
    }

    fn fdo_post(&self, hint: SoundHint, on_posted: Option<EventSound>) {
        if let Backend::Fdo(client) = self.backend {
            client.post(self.notification, self.target, &hint, move || {
                if let Some(sound) = on_posted {
                    crate::event_sound::play(PlayKind::Notification, sound);
                }
            });
        }
    }

    fn play_now(&self, sound: EventSound) {
        crate::event_sound::play(PlayKind::Notification, sound);
    }

    fn mark_urgent(&self) {
        if let Some(window) = self.window {
            urgency::mark(window);
        }
    }
}

impl DesktopSink for DesktopNotifier {
    fn post(
        &self,
        notification: &DesktopNotification,
        target: &str,
        window: Option<&crate::window::Window>,
    ) {
        let backend = Rc::clone(&self.backend.borrow());
        // Every post takes a ticket, so a newer post supersedes a pending one.
        let ticket = self.generations.issue(notification.pane);
        if matches!(
            notification.sound,
            SoundChoice::None | SoundChoice::DesktopBell
        ) {
            self.generations.take_if_live(notification.pane, ticket);
            deliver(&backend, notification, target, window, &notification.sound);
            return;
        }
        // The GTK thread never reads the disk: the sound worker checks the
        // file or the theme id, and the post follows its answer, unless it
        // was withdrawn or superseded meanwhile.
        let (notification, target) = (notification.clone(), target.to_owned());
        let window = window.map(|w| w.downgrade());
        let generations = Rc::clone(&self.generations);
        glib::spawn_future_local(async move {
            let pane = notification.pane;
            let sound = notification.sound.clone();
            deliver_when_checked(&generations, pane, ticket, sound, |sound| {
                let window = window.and_then(|w| w.upgrade());
                deliver(&backend, &notification, &target, window.as_ref(), sound);
            })
            .await;
        });
    }

    fn available(&self) -> bool {
        self.backend.borrow().kind() != BackendKind::InAppOnly
    }

    fn withdraw(&self, pane: PaneId) {
        self.generations.revoke(pane);
        let backend = Rc::clone(&self.backend.borrow());
        backend.withdraw(pane);
    }

    fn withdraw_all(&self) {
        self.generations.revoke_all();
        let backend = Rc::clone(&self.backend.borrow());
        backend.withdraw_all();
    }
}

/// Posts `notification` on `backend` with `sound`: the sound plays once
/// (server or local), and the window is marked urgent.
fn deliver(
    backend: &Backend,
    notification: &DesktopNotification,
    target: &str,
    window: Option<&crate::window::Window>,
    sound: &SoundChoice,
) {
    if matches!(backend, Backend::InAppOnly) {
        log::debug!(
            "no notification server: pane {} keeps its in-app marks",
            notification.pane
        );
    }
    let fdo_plays_sound = matches!(backend, Backend::Fdo(client) if client.capabilities().sound);
    let effects = LiveEffects {
        backend,
        notification,
        target,
        window,
    };
    dispatch_post(
        backend.kind(),
        fdo_plays_sound,
        sound,
        window.is_some(),
        &effects,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnotification_wins_when_sandboxed_or_on_gnome() {
        for fdo in [false, true] {
            assert_eq!(choose(true, false, fdo), BackendKind::GNotification);
            assert_eq!(choose(false, true, fdo), BackendKind::GNotification);
        }
        assert_eq!(choose(false, false, true), BackendKind::Fdo);
        assert_eq!(choose(false, false, false), BackendKind::InAppOnly);
    }

    /// Records what one post did.
    #[derive(Default)]
    struct Recorder(RefCell<Vec<String>>);

    impl PostEffects for Recorder {
        fn gio_post(&self) {
            self.0.borrow_mut().push("gio".into());
        }
        fn fdo_post(&self, hint: SoundHint, on_posted: Option<EventSound>) {
            self.0
                .borrow_mut()
                .push(format!("fdo {hint:?} then {on_posted:?}"));
        }
        fn play_now(&self, sound: EventSound) {
            self.0.borrow_mut().push(format!("play {sound:?}"));
        }
        fn mark_urgent(&self) {
            self.0.borrow_mut().push("urgent".into());
        }
    }

    fn post_with(
        kind: BackendKind,
        fdo_plays: bool,
        sound: &SoundChoice,
        window: bool,
    ) -> Vec<String> {
        let recorder = Recorder::default();
        dispatch_post(kind, fdo_plays, sound, window, &recorder);
        recorder.0.into_inner()
    }

    fn message() -> SoundChoice {
        SoundChoice::Theme("message-new-instant".into())
    }

    #[test]
    fn each_backend_gets_the_post_and_the_sound_is_routed_once() {
        let complete = SoundChoice::Theme("complete".into());
        let file = SoundChoice::File("/s/a.ogg".into());
        assert_eq!(
            post_with(BackendKind::GNotification, false, &message(), true),
            ["gio", "play Theme(\"message-new-instant\")", "urgent"]
        );
        assert_eq!(
            post_with(BackendKind::GNotification, false, &SoundChoice::None, true),
            ["gio", "urgent"]
        );
        assert_eq!(
            post_with(BackendKind::Fdo, true, &complete, true),
            ["fdo Name(\"complete\") then None", "urgent"]
        );
        assert_eq!(
            post_with(BackendKind::Fdo, true, &file, true),
            ["fdo File(\"/s/a.ogg\") then None", "urgent"]
        );
        assert_eq!(
            post_with(BackendKind::Fdo, false, &file, true),
            ["fdo None then Some(File(\"/s/a.ogg\"))", "urgent"]
        );
        assert_eq!(
            post_with(BackendKind::Fdo, true, &SoundChoice::None, true),
            ["fdo Suppress then None", "urgent"]
        );
    }

    #[test]
    fn urgency_follows_the_window_not_the_server() {
        assert_eq!(
            post_with(BackendKind::InAppOnly, false, &message(), true),
            ["urgent"],
            "no server: still urgent"
        );
        assert_eq!(
            post_with(BackendKind::InAppOnly, false, &message(), false),
            Vec::<String>::new()
        );
        assert_eq!(
            post_with(BackendKind::GNotification, false, &message(), false),
            ["gio", "play Theme(\"message-new-instant\")"]
        );
    }

    /// Starts a custom-sound post for `pane`, lets `meanwhile` run before
    /// the check's answer is awaited, and returns what was delivered.
    fn post_with_meanwhile(
        generations: &PostGenerations,
        pane: PaneId,
        meanwhile: impl FnOnce(),
    ) -> Option<SoundChoice> {
        let dir = crate::event_sound::test_files::TempDir::new();
        let ding = dir.write("ding.oga", &crate::event_sound::test_files::ogg_vorbis());
        let ticket = generations.issue(pane);
        let delivered = RefCell::new(None);
        let future =
            deliver_when_checked(generations, pane, ticket, SoundChoice::File(ding), |s| {
                *delivered.borrow_mut() = Some(s.clone())
            });
        meanwhile();
        glib::MainContext::new().block_on(future);
        delivered.into_inner()
    }

    #[test]
    fn a_checked_post_is_delivered_only_while_still_live() {
        let generations = PostGenerations::default();
        let pane = PaneId(uuid::Uuid::new_v4());
        assert!(
            matches!(
                post_with_meanwhile(&generations, pane, || {}),
                Some(SoundChoice::File(_))
            ),
            "a live post is delivered"
        );
        assert_eq!(
            post_with_meanwhile(&generations, pane, || generations.revoke(pane)),
            None,
            "withdrawn between request and reply: nothing posted"
        );
        assert_eq!(
            post_with_meanwhile(&generations, pane, || generations.revoke_all()),
            None,
            "withdraw-all between request and reply: nothing posted"
        );
        assert_eq!(
            post_with_meanwhile(&generations, pane, || {
                generations.issue(pane);
            }),
            None,
            "a newer post for the pane supersedes it"
        );
        let other = PaneId(uuid::Uuid::new_v4());
        assert!(
            post_with_meanwhile(&generations, pane, || generations.revoke(other)).is_some(),
            "another pane's withdraw does not touch it"
        );
    }

    #[test]
    fn an_fdo_client_binds_once_and_is_replaced_when_its_server_goes() {
        assert_eq!(
            fdo_step(None, None),
            FdoStep::Keep,
            "still waiting for auto-start"
        );
        assert_eq!(fdo_step(None, Some(":1.7")), FdoStep::Bind);
        assert_eq!(fdo_step(Some(":1.7"), Some(":1.7")), FdoStep::Keep);
        assert_eq!(fdo_step(Some(":1.7"), Some(":1.9")), FdoStep::Replace);
        assert_eq!(fdo_step(Some(":1.7"), None), FdoStep::Replace);
    }

    #[test]
    fn activatability_is_asked_on_every_reselection_that_needs_it() {
        let asked = Cell::new(0);
        let answers = [false, true];
        let ask = |i: usize| {
            asked.set(asked.get() + 1);
            answers[i]
        };
        assert!(!wants_fdo(false, false, || ask(0)));
        assert!(
            wants_fdo(false, false, || ask(1)),
            "a server installed since the last selection counts"
        );
        assert_eq!(asked.get(), 2);
        assert!(wants_fdo(true, false, || ask(0)), "an owner suffices");
        assert!(!wants_fdo(false, true, || ask(1)), "GNotification wins");
        assert_eq!(asked.get(), 2, "the bus is not asked when it cannot matter");
    }

    #[test]
    fn sandboxes_are_recognised() {
        let s = |v: &'static str| Some(OsStr::new(v));
        assert!(is_sandboxed(true, None, None));
        assert!(is_sandboxed(false, s("bi.cono.tililix.Tililix"), None));
        assert!(is_sandboxed(false, None, s("/snap/tililix/1")));
        assert!(!is_sandboxed(false, None, None));
        assert!(
            !is_sandboxed(false, s(""), s("")),
            "empty variables do not count"
        );
    }

    #[test]
    fn the_desktop_entry_is_looked_up_in_every_data_dir() {
        let dirs = [PathBuf::from("/xdg-data-home"), PathBuf::from("/usr/share")];
        let only = |found: &'static str| move |p: &Path| p == Path::new(found);
        let id = "bi.cono.tililix.Tililix";
        assert!(desktop_entry_installed(
            id,
            &dirs,
            &only("/usr/share/applications/bi.cono.tililix.Tililix.desktop")
        ));
        assert!(desktop_entry_installed(
            id,
            &dirs,
            &only("/xdg-data-home/applications/bi.cono.tililix.Tililix.desktop")
        ));
        assert!(!desktop_entry_installed(
            id,
            &dirs,
            &only("/usr/share/applications/tililix.desktop")
        ));
        assert!(!desktop_entry_installed(id, &[], &|_| true));
    }
}
