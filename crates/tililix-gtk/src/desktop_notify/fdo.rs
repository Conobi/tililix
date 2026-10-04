//! A small `org.freedesktop.Notifications` client on GIO's D-Bus.
//!
//! Used instead of GLib's own fd.o backend because that backend drops the
//! `ActivationToken` signal: on Wayland a click could then only mark the
//! window as demanding attention. Here the token reaches
//! `gtk::Window::set_startup_id` before `app.focus-pane` runs.
//!
//! A client is bound to one server: the unique bus name that owned
//! `org.freedesktop.Notifications` when it was built. Calls go to that name,
//! and signals from any other sender, or for ids this client did not get
//! back from `Notify`, are ignored. A server restart means a new client.
//! Calls are asynchronous; replies and signals are handled on the main
//! context that was current when the client was built (GTK's).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use glib::prelude::*;
use tililix_core::notify::{DesktopNotification, SoundHint};
use tililix_core::PaneId;

/// The well-known name of the notification server.
pub(crate) const BUS_NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";
const CALL_TIMEOUT_MS: i32 = 5_000;
/// Longer activation tokens are dropped; real ones are tens of bytes.
const MAX_TOKEN_LEN: usize = 512;

/// A click on the body of one of our notifications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Activation {
    /// The `app.focus-pane` parameter it was posted with.
    pub target: String,
    /// From `ActivationToken`, when the server sent one first.
    pub token: Option<String>,
}

/// The server capabilities this client acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Capabilities {
    /// The server parses markup in the body, so the body is escaped.
    pub body_markup: bool,
    /// The server plays sound hints.
    pub sound: bool,
}

impl Capabilities {
    /// Assumed until `GetCapabilities` answers. Escaping a body the server
    /// shows verbatim only costs visible entities; not escaping one it parses
    /// lets a program inject links.
    pub(crate) const UNKNOWN: Self = Self {
        body_markup: true,
        sound: false,
    };

    pub(crate) fn from_list(capabilities: &[String]) -> Self {
        let has = |name: &str| capabilities.iter().any(|c| c == name);
        Self {
            body_markup: has("body-markup"),
            sound: has("sound"),
        }
    }
}

/// A pane's notification: a `Notify` in flight, by sequence number, or the
/// id the server returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Pending(u64),
    Live(u32),
}

/// A notification the server holds for us.
struct Issued {
    pane: PaneId,
    target: String,
}

/// A client bound to one server (see the module doc).
pub(crate) struct FdoClient {
    connection: gio::DBusConnection,
    /// The server's unique bus name.
    server: String,
    app_id: String,
    capabilities: Cell<Option<Capabilities>>,
    slots: RefCell<HashMap<PaneId, Slot>>,
    issued: RefCell<HashMap<u32, Issued>>,
    tokens: RefCell<HashMap<u32, String>>,
    sequence: Cell<u64>,
    subscriptions: RefCell<Vec<gio::SignalSubscriptionId>>,
    /// The first refused `Notify` is logged at warn level, later ones at debug.
    refused: Cell<bool>,
    on_activate: Box<dyn Fn(Activation)>,
}

impl FdoClient {
    /// Subscribes to `server`'s signals and asks for its capabilities.
    /// `on_activate` is called with no borrow of the client held, so it may
    /// call back into it.
    pub(crate) fn new(
        connection: gio::DBusConnection,
        server: String,
        app_id: String,
        on_activate: Box<dyn Fn(Activation)>,
    ) -> Rc<Self> {
        let client = Rc::new(Self {
            connection,
            server,
            app_id,
            capabilities: Cell::new(None),
            slots: RefCell::default(),
            issued: RefCell::default(),
            tokens: RefCell::default(),
            sequence: Cell::new(0),
            subscriptions: RefCell::default(),
            refused: Cell::new(false),
            on_activate,
        });
        for member in ["ActionInvoked", "ActivationToken", "NotificationClosed"] {
            let weak = Rc::downgrade(&client);
            let id = client.connection.signal_subscribe(
                Some(&client.server),
                Some(IFACE),
                Some(member),
                Some(PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |_, _, _, _, signal, params| {
                    if let Some(client) = weak.upgrade() {
                        client.on_signal(signal, params);
                    }
                },
            );
            client.subscriptions.borrow_mut().push(id);
        }
        let weak = Rc::downgrade(&client);
        client.call("GetCapabilities", None, "(as)", move |reply| {
            let list = reply.ok().and_then(|v| v.get::<(Vec<String>,)>());
            if let (Some(client), Some((list,))) = (weak.upgrade(), list) {
                client
                    .capabilities
                    .set(Some(Capabilities::from_list(&list)));
            }
        });
        client
    }

    /// The unique bus name this client talks to.
    pub(crate) fn server(&self) -> &str {
        &self.server
    }

    pub(crate) fn capabilities(&self) -> Capabilities {
        self.capabilities.get().unwrap_or(Capabilities::UNKNOWN)
    }

    /// Posts `notification`, replacing the pane's live one. `on_posted` runs
    /// once the server has accepted it, and never if it was refused, or
    /// withdrawn or superseded while in flight.
    pub(crate) fn post(
        self: &Rc<Self>,
        notification: &DesktopNotification,
        target: &str,
        sound: &SoundHint,
        on_posted: impl FnOnce() + 'static,
    ) {
        let pane = notification.pane;
        let replaces = match self.slots.borrow().get(&pane) {
            Some(Slot::Live(id)) => *id,
            _ => 0,
        };
        let sequence = self.sequence.get() + 1;
        self.sequence.set(sequence);
        self.slots
            .borrow_mut()
            .insert(pane, Slot::Pending(sequence));
        let params = notify_params(
            &self.app_id,
            replaces,
            notification,
            self.capabilities(),
            sound,
        );
        let weak = Rc::downgrade(self);
        let target = target.to_owned();
        self.call("Notify", Some(&params), "(u)", move |reply| {
            let Some(client) = weak.upgrade() else {
                return;
            };
            let id = reply.map_err(|e| e.to_string()).and_then(|v| {
                v.get::<(u32,)>()
                    .map(|(id,)| id)
                    .ok_or_else(|| "no id".to_owned())
            });
            match id {
                Ok(id) => client.accepted(pane, sequence, replaces, id, target, on_posted),
                Err(error) => client.refused(pane, sequence, &error),
            }
        });
    }

    /// Closes the pane's notification, live or in flight.
    pub(crate) fn withdraw(&self, pane: PaneId) {
        self.slots.borrow_mut().remove(&pane);
        let ids: Vec<u32> = self
            .issued
            .borrow()
            .iter()
            .filter(|(_, issued)| issued.pane == pane)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.forget(id);
            self.close(id);
        }
    }

    /// Closes everything, and pushes the calls out at once: this runs at
    /// shutdown, after which the main loop never runs again.
    pub(crate) fn withdraw_all(&self) {
        self.slots.borrow_mut().clear();
        self.tokens.borrow_mut().clear();
        let ids: Vec<u32> = self.issued.borrow_mut().drain().map(|(id, _)| id).collect();
        for id in ids {
            self.close(id);
        }
        if let Err(e) = self.connection.flush_sync(gio::Cancellable::NONE) {
            log::debug!("could not flush notification withdrawals: {e}");
        }
    }

    fn accepted(
        &self,
        pane: PaneId,
        sequence: u64,
        replaced: u32,
        id: u32,
        target: String,
        on_posted: impl FnOnce(),
    ) {
        if self.slots.borrow().get(&pane) != Some(&Slot::Pending(sequence)) {
            // Withdrawn or superseded in flight: take it down again, unless a
            // newer post from the pane already holds this id.
            if self.slots.borrow().get(&pane) != Some(&Slot::Live(id)) {
                self.forget(id);
                self.close(id);
            }
            return;
        }
        if replaced != 0 && replaced != id {
            self.forget(replaced);
        }
        self.slots.borrow_mut().insert(pane, Slot::Live(id));
        self.issued.borrow_mut().insert(id, Issued { pane, target });
        on_posted();
    }

    fn refused(&self, pane: PaneId, sequence: u64, error: &str) {
        if self.slots.borrow().get(&pane) == Some(&Slot::Pending(sequence)) {
            self.slots.borrow_mut().remove(&pane);
        }
        if self.refused.replace(true) {
            log::debug!("notification server refused a notification: {error}");
        } else {
            log::warn!("notification server refused a notification: {error}");
        }
    }

    fn on_signal(&self, signal: &str, params: &glib::Variant) {
        match signal {
            "ActivationToken" => {
                let Some((id, token)) = params.get::<(u32, String)>() else {
                    return;
                };
                if token.len() <= MAX_TOKEN_LEN && self.issued.borrow().contains_key(&id) {
                    self.tokens.borrow_mut().insert(id, token);
                }
            }
            "ActionInvoked" => {
                let Some((id, key)) = params.get::<(u32, String)>() else {
                    return;
                };
                let target = self.issued.borrow().get(&id).map(|i| i.target.clone());
                let Some(target) = target.filter(|_| key == "default") else {
                    return;
                };
                let token = self.tokens.borrow_mut().remove(&id);
                (self.on_activate)(Activation { target, token });
            }
            "NotificationClosed" => {
                if let Some((id, _reason)) = params.get::<(u32, u32)>() {
                    self.forget(id);
                }
            }
            _ => {}
        }
    }

    /// Drops what we know about `id`, and the pane's slot if it held it.
    fn forget(&self, id: u32) {
        self.tokens.borrow_mut().remove(&id);
        let issued = self.issued.borrow_mut().remove(&id);
        if let Some(issued) = issued {
            let mut slots = self.slots.borrow_mut();
            if slots.get(&issued.pane) == Some(&Slot::Live(id)) {
                slots.remove(&issued.pane);
            }
        }
    }

    fn close(&self, id: u32) {
        let params = (id,).to_variant();
        self.call("CloseNotification", Some(&params), "()", |_| {});
    }

    fn call(
        &self,
        method: &str,
        params: Option<&glib::Variant>,
        reply_type: &str,
        done: impl FnOnce(Result<glib::Variant, glib::Error>) + 'static,
    ) {
        let reply_type = glib::VariantTy::new(reply_type).expect("a valid reply type");
        self.connection.call(
            Some(&self.server),
            PATH,
            IFACE,
            method,
            params,
            Some(reply_type),
            gio::DBusCallFlags::NO_AUTO_START,
            CALL_TIMEOUT_MS,
            gio::Cancellable::NONE,
            done,
        );
    }
}

impl Drop for FdoClient {
    fn drop(&mut self) {
        for id in self.subscriptions.take() {
            self.connection.signal_unsubscribe(id);
        }
    }
}

/// `&`, `<` and `>` as entities: enough for the markup subset fd.o servers
/// parse. Quotes stay, as they mean nothing outside a tag.
pub(crate) fn escape_body(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for c in body.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// `Notify`'s hints: normal urgency (critical would bypass Do Not Disturb),
/// our desktop entry (grouping, per-app policy, and the app id Plasma
/// requests the activation token for), and at most one sound hint.
pub(crate) fn hints(app_id: &str, sound: &SoundHint) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    dict.insert_value("urgency", &1u8.to_variant());
    dict.insert_value("desktop-entry", &app_id.to_variant());
    match sound {
        SoundHint::None => {}
        SoundHint::Name(name) => dict.insert_value("sound-name", &name.to_variant()),
        // UTF-8 by construction (`has_sound_file_shape`).
        SoundHint::File(path) => {
            dict.insert_value("sound-file", &path.to_string_lossy().to_variant())
        }
        SoundHint::Suppress => dict.insert_value("suppress-sound", &true.to_variant()),
    }
    dict.end()
}

/// `Notify`'s arguments. The summary is sent verbatim (servers never parse
/// it), the body escaped when the server parses markup. The one action is
/// the click on the body.
pub(crate) fn notify_params(
    app_id: &str,
    replaces: u32,
    notification: &DesktopNotification,
    capabilities: Capabilities,
    sound: &SoundHint,
) -> glib::Variant {
    let body = if capabilities.body_markup {
        escape_body(&notification.body)
    } else {
        notification.body.clone()
    };
    glib::Variant::tuple_from_iter([
        "Tililix".to_variant(),
        replaces.to_variant(),
        app_id.to_variant(),
        notification.summary.to_variant(),
        body.to_variant(),
        vec!["default", "Show"].to_variant(),
        hints(app_id, sound),
        (-1i32).to_variant(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use uuid::Uuid;

    /// `Notify`'s arguments, decoded.
    #[derive(Debug)]
    pub(super) struct NotifyArgs {
        pub app_name: String,
        pub replaces: u32,
        pub icon: String,
        pub summary: String,
        pub body: String,
        pub actions: Vec<String>,
        pub hints: HashMap<String, glib::Variant>,
        pub timeout: i32,
    }

    pub(super) fn decode(params: &glib::Variant) -> NotifyArgs {
        let (app_name, replaces, icon, summary, body, actions, hints, timeout) = params
            .get::<(
                String,
                u32,
                String,
                String,
                String,
                Vec<String>,
                HashMap<String, glib::Variant>,
                i32,
            )>()
            .expect("Notify takes (susssasa{sv}i)");
        NotifyArgs {
            app_name,
            replaces,
            icon,
            summary,
            body,
            actions,
            hints,
            timeout,
        }
    }

    pub(super) fn message(pane: PaneId) -> DesktopNotification {
        DesktopNotification {
            pane,
            summary: "<b>build</b> & co — done".to_owned(),
            body: "a < b & c > d \"q\"".to_owned(),
            sound: Default::default(),
        }
    }

    const APP: &str = "bi.cono.tililix.Tililix";

    #[test]
    fn markup_is_escaped_only_in_the_body_and_only_when_parsed() {
        assert_eq!(
            escape_body("a < b & c > d \"q\" 'r'"),
            "a &lt; b &amp; c &gt; d \"q\" 'r'"
        );
        let pane = PaneId(Uuid::from_u128(1));
        let markup = Capabilities {
            body_markup: true,
            sound: false,
        };
        let args = decode(&notify_params(
            APP,
            0,
            &message(pane),
            markup,
            &SoundHint::None,
        ));
        assert_eq!(
            args.summary, "<b>build</b> & co — done",
            "the summary is never markup"
        );
        assert_eq!(args.body, "a &lt; b &amp; c &gt; d \"q\"");
        let plain = Capabilities {
            body_markup: false,
            sound: false,
        };
        let args = decode(&notify_params(
            APP,
            0,
            &message(pane),
            plain,
            &SoundHint::None,
        ));
        assert_eq!(args.body, "a < b & c > d \"q\"");
    }

    #[test]
    fn notify_names_tililix_and_offers_one_default_action() {
        let pane = PaneId(Uuid::from_u128(1));
        let params = notify_params(
            APP,
            7,
            &message(pane),
            Capabilities::UNKNOWN,
            &SoundHint::None,
        );
        assert_eq!(params.type_().as_str(), "(susssasa{sv}i)");
        let args = decode(&params);
        assert_eq!(
            (args.app_name.as_str(), args.icon.as_str()),
            ("Tililix", APP)
        );
        assert_eq!(args.replaces, 7);
        assert_eq!(args.actions, ["default", "Show"]);
        assert_eq!(args.timeout, -1);
        assert_eq!(
            args.hints["urgency"].get::<u8>(),
            Some(1),
            "normal: never bypasses DND"
        );
        assert_eq!(
            args.hints["desktop-entry"].get::<String>().as_deref(),
            Some(APP)
        );
        assert_eq!(
            args.body, "a &lt; b &amp; c &gt; d \"q\"",
            "unknown servers get an escaped body"
        );
    }

    #[test]
    fn each_sound_hint_sends_exactly_its_key() {
        let keys = ["sound-name", "sound-file", "suppress-sound"];
        let cases = [
            (SoundHint::None, None),
            (
                SoundHint::Name("message-new-instant"),
                Some(("sound-name", "message-new-instant".to_variant())),
            ),
            (
                SoundHint::File("/s/a b.ogg".into()),
                Some(("sound-file", "/s/a b.ogg".to_variant())),
            ),
            (
                SoundHint::Suppress,
                Some(("suppress-sound", true.to_variant())),
            ),
        ];
        for (hint, want) in cases {
            let dict = glib::VariantDict::new(Some(&hints(APP, &hint)));
            let present: Vec<&str> = keys
                .iter()
                .copied()
                .filter(|k| dict.lookup_value(k, None).is_some())
                .collect();
            match want {
                None => assert!(present.is_empty(), "{hint:?}: {present:?}"),
                Some((key, value)) => {
                    assert_eq!(present, [key], "{hint:?}");
                    assert_eq!(dict.lookup_value(key, None), Some(value), "{hint:?}");
                }
            }
        }
    }

    #[test]
    fn capabilities_are_read_from_the_list() {
        let caps = |l: &[&str]| {
            Capabilities::from_list(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(
            caps(&["actions", "body"]),
            Capabilities {
                body_markup: false,
                sound: false
            }
        );
        assert_eq!(
            caps(&["body", "body-markup", "sound", "persistence"]),
            Capabilities {
                body_markup: true,
                sound: true
            }
        );
    }

    /// Against a fake server on a private bus. Run via `scripts/bus-test.sh`.
    mod bus_tests {
        use super::*;
        use std::time::{Duration, Instant};

        const SERVER_XML: &str = r#"<node>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities"><arg type="as" direction="out"/></method>
    <method name="Notify">
      <arg type="s" direction="in"/><arg type="u" direction="in"/>
      <arg type="s" direction="in"/><arg type="s" direction="in"/>
      <arg type="s" direction="in"/><arg type="as" direction="in"/>
      <arg type="a{sv}" direction="in"/><arg type="i" direction="in"/>
      <arg type="u" direction="out"/>
    </method>
    <method name="CloseNotification"><arg type="u" direction="in"/></method>
    <signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
    <signal name="ActivationToken"><arg type="u"/><arg type="s"/></signal>
    <signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
  </interface>
</node>"#;

        /// A fresh connection to the private bus `scripts/bus-test.sh` started.
        fn private_bus() -> gio::DBusConnection {
            assert_eq!(
                std::env::var("TILILIX_TEST_BUS").as_deref(),
                Ok("1"),
                "D-Bus tests run only through scripts/bus-test.sh, on a private bus"
            );
            let address = std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .expect("dbus-run-session sets the bus address");
            gio::DBusConnection::for_address_sync(
                &address,
                gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                    | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
                None,
                gio::Cancellable::NONE,
            )
            .expect("connect to the private bus")
        }

        /// Records every call. `Notify` answers its `replaces_id`, or the next
        /// id counting from 1.
        struct FakeServer {
            connection: gio::DBusConnection,
            calls: Rc<RefCell<Vec<(String, glib::Variant)>>>,
            _registration: gio::RegistrationId,
        }

        impl FakeServer {
            fn start(capabilities: &[&str]) -> Self {
                let connection = private_bus();
                let info = gio::DBusNodeInfo::for_xml(SERVER_XML)
                    .expect("valid XML")
                    .lookup_interface(IFACE)
                    .expect("the XML declares the interface");
                let calls: Rc<RefCell<Vec<(String, glib::Variant)>>> = Rc::default();
                let next = Rc::new(Cell::new(0u32));
                let capabilities: Vec<String> =
                    capabilities.iter().map(|c| c.to_string()).collect();
                let log = Rc::clone(&calls);
                let registration = connection
                    .register_object(PATH, &info)
                    .method_call(move |_, _, _, _, method, params, invocation| {
                        log.borrow_mut().push((method.to_owned(), params.clone()));
                        match method {
                            "GetCapabilities" => {
                                invocation.return_value(Some(&(capabilities.clone(),).to_variant()))
                            }
                            "Notify" => {
                                let replaces = params.child_value(1).get::<u32>().unwrap_or(0);
                                let id = if replaces != 0 {
                                    replaces
                                } else {
                                    next.set(next.get() + 1);
                                    next.get()
                                };
                                invocation.return_value(Some(&(id,).to_variant()))
                            }
                            _ => invocation.return_value(None),
                        }
                    })
                    .build()
                    .expect("register the fake server");
                Self {
                    connection,
                    calls,
                    _registration: registration,
                }
            }

            fn name(&self) -> String {
                self.connection
                    .unique_name()
                    .expect("a bus connection has a unique name")
                    .to_string()
            }

            fn emit(&self, signal: &str, args: glib::Variant) {
                self.connection
                    .emit_signal(None, PATH, IFACE, signal, Some(&args))
                    .expect("emit");
            }

            fn calls_to(&self, method: &str) -> Vec<glib::Variant> {
                self.calls
                    .borrow()
                    .iter()
                    .filter(|(m, _)| m == method)
                    .map(|(_, p)| p.clone())
                    .collect()
            }

            fn closed_ids(&self) -> Vec<u32> {
                self.calls_to("CloseNotification")
                    .iter()
                    .filter_map(|p| p.get::<(u32,)>().map(|(id,)| id))
                    .collect()
            }
        }

        struct Harness {
            ctx: glib::MainContext,
            server: FakeServer,
            client: Rc<FdoClient>,
            activations: Rc<RefCell<Vec<Activation>>>,
            posted: Rc<Cell<u32>>,
        }

        impl Harness {
            /// Iterates the context until `done`, for at most 5 s.
            fn pump_until(&self, mut done: impl FnMut() -> bool) -> bool {
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if done() {
                        return true;
                    }
                    self.ctx.iteration(false);
                    std::thread::sleep(Duration::from_millis(1));
                }
                done()
            }

            /// Iterates for `ms`, so that something that must not happen has had the chance.
            fn settle(&self, ms: u64) {
                let deadline = Instant::now() + Duration::from_millis(ms);
                while Instant::now() < deadline {
                    self.ctx.iteration(false);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }

            fn post(&self, pane: PaneId) {
                let posted = Rc::clone(&self.posted);
                self.client
                    .post(&message(pane), &target(pane), &SoundHint::None, move || {
                        posted.set(posted.get() + 1)
                    });
            }

            /// Posts and waits until the server's id is live.
            fn post_live(&self, pane: PaneId) -> u32 {
                let before = self.posted.get();
                self.post(pane);
                assert!(
                    self.pump_until(|| self.posted.get() > before),
                    "Notify answered"
                );
                match self.client.slots.borrow().get(&pane) {
                    Some(Slot::Live(id)) => *id,
                    other => panic!("pane not live: {other:?}"),
                }
            }
        }

        fn target(pane: PaneId) -> String {
            format!("n0nce:{pane}")
        }

        fn pane(n: u128) -> PaneId {
            PaneId(Uuid::from_u128(n))
        }

        fn run(capabilities: &[&str], test: impl FnOnce(&Harness)) {
            let ctx = glib::MainContext::new();
            ctx.with_thread_default(|| {
                let server = FakeServer::start(capabilities);
                let activations: Rc<RefCell<Vec<Activation>>> = Rc::default();
                let sink = Rc::clone(&activations);
                let client = FdoClient::new(
                    private_bus(),
                    server.name(),
                    APP.to_owned(),
                    Box::new(move |a| sink.borrow_mut().push(a)),
                );
                let h = Harness {
                    ctx: ctx.clone(),
                    server,
                    client,
                    activations,
                    posted: Rc::default(),
                };
                assert!(
                    h.pump_until(|| h.client.capabilities.get().is_some()),
                    "GetCapabilities answered"
                );
                test(&h);
            })
            .expect("own the test's main context");
        }

        #[test]
        #[ignore = "needs a private bus; run via scripts/bus-test.sh"]
        fn capabilities_decide_escaping_and_sound() {
            run(&["actions", "body", "body-markup", "sound"], |h| {
                assert_eq!(
                    h.client.capabilities(),
                    Capabilities {
                        body_markup: true,
                        sound: true
                    }
                );
                h.post_live(pane(1));
                let args = decode(&h.server.calls_to("Notify")[0]);
                assert_eq!(args.body, "a &lt; b &amp; c &gt; d \"q\"");
                assert_eq!(args.summary, "<b>build</b> & co — done");
            });
            run(&["actions", "body"], |h| {
                assert_eq!(
                    h.client.capabilities(),
                    Capabilities {
                        body_markup: false,
                        sound: false
                    }
                );
                h.post_live(pane(1));
                assert_eq!(
                    decode(&h.server.calls_to("Notify")[0]).body,
                    "a < b & c > d \"q\""
                );
            });
        }

        #[test]
        #[ignore = "needs a private bus; run via scripts/bus-test.sh"]
        fn a_pane_replaces_its_own_notification_only() {
            run(&["actions"], |h| {
                let first = h.post_live(pane(1));
                let again = h.post_live(pane(1));
                let other = h.post_live(pane(2));
                let notifies: Vec<u32> = h
                    .server
                    .calls_to("Notify")
                    .iter()
                    .map(|p| decode(p).replaces)
                    .collect();
                assert_eq!(notifies, [0, first, 0]);
                assert_eq!(again, first);
                assert_ne!(other, first);
                assert_eq!(h.posted.get(), 3, "on_posted runs once per accepted Notify");
            });
        }

        #[test]
        #[ignore = "needs a private bus; run via scripts/bus-test.sh"]
        fn only_our_server_and_our_ids_activate() {
            run(&["actions"], |h| {
                let id = h.post_live(pane(1));
                let spoofer = private_bus();
                for (signal, args) in [
                    ("ActivationToken", (id, "evil").to_variant()),
                    ("ActionInvoked", (id, "default").to_variant()),
                ] {
                    spoofer
                        .emit_signal(None, PATH, IFACE, signal, Some(&args))
                        .expect("emit");
                }
                h.server
                    .emit("ActionInvoked", (id + 99, "default").to_variant());
                h.server.emit("ActionInvoked", (id, "other").to_variant());
                h.settle(200);
                assert!(
                    h.activations.borrow().is_empty(),
                    "{:?}",
                    h.activations.borrow()
                );

                h.server.emit("ActivationToken", (id, "tok-1").to_variant());
                h.server.emit("ActionInvoked", (id, "default").to_variant());
                assert!(h.pump_until(|| h.activations.borrow().len() == 1));
                assert_eq!(
                    h.activations.borrow()[0],
                    Activation {
                        target: target(pane(1)),
                        token: Some("tok-1".to_owned())
                    }
                );
                h.server.emit("ActionInvoked", (id, "default").to_variant());
                assert!(h.pump_until(|| h.activations.borrow().len() == 2));
                assert_eq!(
                    h.activations.borrow()[1].token,
                    None,
                    "a token is used once"
                );
            });
        }

        #[test]
        #[ignore = "needs a private bus; run via scripts/bus-test.sh"]
        fn a_closed_notification_is_forgotten() {
            run(&["actions"], |h| {
                let first = h.post_live(pane(1));
                h.server
                    .emit("NotificationClosed", (first, 2u32).to_variant());
                assert!(h.pump_until(|| h.client.issued.borrow().is_empty()));
                h.server
                    .emit("ActionInvoked", (first, "default").to_variant());
                let second = h.post_live(pane(1));
                assert_eq!(decode(&h.server.calls_to("Notify")[1]).replaces, 0);
                h.client.withdraw(pane(1));
                assert!(h.pump_until(|| !h.server.closed_ids().is_empty()));
                assert_eq!(h.server.closed_ids(), [second]);
                assert!(
                    h.activations.borrow().is_empty(),
                    "a closed id no longer activates"
                );
            });
        }

        #[test]
        #[ignore = "needs a private bus; run via scripts/bus-test.sh"]
        fn a_reply_after_withdrawal_is_closed_at_once() {
            run(&["actions"], |h| {
                h.post(pane(1));
                h.client.withdraw(pane(1));
                assert!(h.pump_until(|| h.server.closed_ids() == [1]));
                assert_eq!(
                    h.posted.get(),
                    0,
                    "on_posted never runs for a withdrawn post"
                );
                assert!(h.client.issued.borrow().is_empty());
            });
        }

        #[test]
        #[ignore = "needs a private bus; run via scripts/bus-test.sh"]
        fn withdraw_all_closes_every_live_notification() {
            run(&["actions"], |h| {
                let a = h.post_live(pane(1));
                let b = h.post_live(pane(2));
                h.client.withdraw_all();
                assert!(h.pump_until(|| h.server.closed_ids().len() == 2));
                let mut closed = h.server.closed_ids();
                closed.sort_unstable();
                assert_eq!(closed, [a, b]);
            });
        }
    }
}
