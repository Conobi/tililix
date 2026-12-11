//! Raises the GTK main thread to nice −10, so input and Ctrl+C stay prompt while panes hog
//! the CPU, and each parse thread to −5, so a flooding pane is not preempted inside the
//! terminal lock by nice-0 work while the main thread waits for it. rtkit is the backend outside
//! a Flatpak; inside one, the xdg-desktop-portal Realtime portal is, behind the same trait.
//! Children and threads created after a boost start at nice 0: rtkit sets
//! SCHED_RESET_ON_FORK, the PTY child resets its nice before exec, and a parse thread resets
//! itself before it is boosted.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gio::prelude::*;

/// The GTK main thread's target nice. rtkit allows down to −15 by default;
/// −10 keeps headroom below mutter's KMS thread.
pub(crate) const MAIN_THREAD_NICE: i32 = -10;

/// A parse thread's target nice: 5 levels below the main thread and 5 above nice-0 work.
pub(crate) const PARSE_THREAD_NICE: i32 = -5;

/// Which thread a boost is for; it decides how the answer is logged and counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoostTarget {
    Main,
    Parse,
}

/// Set once a parse-thread refusal was logged at info.
static PARSE_REFUSAL_LOGGED: AtomicBool = AtomicBool::new(false);

/// Why the boost did not happen; startup carries on unboosted in every case.
#[derive(Debug)]
pub(crate) enum BoostError {
    /// No backend to ask: no system bus, rtkit not installed or not running.
    Unavailable(String),
    /// The backend answered no (policy, rate limit, RLIMIT_NICE interplay).
    Refused(String),
    /// No answer within the call timeout.
    Timeout,
}

impl fmt::Display for BoostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "no priority service ({why})"),
            Self::Refused(why) => write!(f, "the priority service refused ({why})"),
            Self::Timeout => f.write_str("the priority service did not answer in time"),
        }
    }
}

/// One way to raise a thread's priority: rtkit outside a Flatpak, the Realtime
/// portal inside one.
pub(crate) trait PriorityBackend {
    /// Asynchronous; `done` runs once, on the main context. Must never block startup.
    fn boost(&self, tid: u64, nice: i32, done: Box<dyn FnOnce(Result<(), BoostError>)>);
}

/// Called once from `Application::startup`, on the main thread: asks for
/// [`MAIN_THREAD_NICE`] for this thread, logs success at debug and failure
/// once at info.
pub(crate) fn boost_main_thread(backend: &dyn PriorityBackend) {
    let tid = crate::ffi::current_tid();
    let Ok(thread) = u64::try_from(tid) else {
        log::info!("main thread runs at normal priority: invalid thread id {tid}");
        return;
    };
    boost_thread(backend, thread, MAIN_THREAD_NICE, BoostTarget::Main);
}

/// Asks `backend` for `nice` on `tid`; never blocks. Main: logged as before. Parse: first
/// refusal per process at info, later ones at debug; bench builds count ok/refused. No retry.
pub(crate) fn boost_thread(backend: &dyn PriorityBackend, tid: u64, nice: i32, what: BoostTarget) {
    backend.boost(
        tid,
        nice,
        Box::new(move |outcome| match what {
            BoostTarget::Main => report_main(tid, outcome),
            BoostTarget::Parse => report_parse(tid, nice, outcome),
        }),
    );
}

/// Logs the main thread's boost with the nice the kernel now reports.
fn report_main(tid: u64, outcome: Result<(), BoostError>) {
    match outcome {
        Ok(()) => match i32::try_from(tid).ok().map(crate::ffi::thread_nice) {
            Some(Ok(nice)) => log::debug!("main thread {tid} raised to nice {nice}"),
            Some(Err(e)) => log::debug!("main thread {tid} raised; its nice is unreadable: {e}"),
            None => log::debug!("main thread {tid} raised"),
        },
        Err(e) => log::info!("main thread runs at normal priority: {e}"),
    }
}

/// Counts a parse thread's boost (bench) and logs it.
fn report_parse(tid: u64, nice: i32, outcome: Result<(), BoostError>) {
    #[cfg(feature = "bench")]
    crate::bench::record_boost(outcome.is_ok());
    match outcome {
        Ok(()) => log::debug!("parse thread {tid} raised to nice {nice}"),
        Err(e) => log::log!(
            parse_refusal_level(&PARSE_REFUSAL_LOGGED, thread_alive(tid)),
            "parse thread {tid} runs at normal priority: {e}"
        ),
    }
}

/// Info for the first refusal of a live thread, debug for the rest and for threads already
/// gone (their pane closed before the answer); a dead thread leaves `logged` alone.
fn parse_refusal_level(logged: &AtomicBool, alive: bool) -> log::Level {
    if alive && !logged.swap(true, Ordering::Relaxed) {
        log::Level::Info
    } else {
        log::Level::Debug
    }
}

/// Whether thread `tid` of this process still exists.
fn thread_alive(tid: u64) -> bool {
    std::path::Path::new(&format!("/proc/self/task/{tid}")).exists()
}

/// Sorts a D-Bus call failure: a timeout, a missing service, or a refusal.
fn classify(error: &glib::Error) -> BoostError {
    let timed_out = error.matches(gio::IOErrorEnum::TimedOut)
        || error.matches(gio::DBusError::Timeout)
        || error.matches(gio::DBusError::TimedOut)
        || error.matches(gio::DBusError::NoReply);
    if timed_out {
        return BoostError::Timeout;
    }
    let missing = [
        gio::DBusError::ServiceUnknown,
        gio::DBusError::NameHasNoOwner,
        gio::DBusError::UnknownMethod,
        gio::DBusError::UnknownObject,
        gio::DBusError::UnknownInterface,
        gio::DBusError::SpawnServiceNotFound,
    ];
    if missing.into_iter().any(|kind| error.matches(kind)) {
        BoostError::Unavailable(error.message().to_owned())
    } else {
        BoostError::Refused(error.message().to_owned())
    }
}

/// rtkit's well-known name, object path and interface on the system bus.
const RTKIT_NAME: &str = "org.freedesktop.RealtimeKit1";
const RTKIT_PATH: &str = "/org/freedesktop/RealtimeKit1";
const RTKIT_IFACE: &str = "org.freedesktop.RealtimeKit1";
/// rtkit answers in milliseconds; past this the boost is abandoned.
const RTKIT_TIMEOUT: Duration = Duration::from_secs(2);

/// `org.freedesktop.RealtimeKit1.MakeThreadHighPriority` on the system bus
/// (gio, no zbus). rtkit sets SCHED_RESET_ON_FORK on the thread, so what it
/// later forks or spawns starts at nice 0.
pub(crate) struct Rtkit;

impl PriorityBackend for Rtkit {
    fn boost(&self, tid: u64, nice: i32, done: Box<dyn FnOnce(Result<(), BoostError>)>) {
        gio::bus_get(
            gio::BusType::System,
            gio::Cancellable::NONE,
            move |bus| match bus {
                Ok(connection) => make_thread_high_priority(
                    &connection,
                    RTKIT_NAME,
                    tid,
                    nice,
                    RTKIT_TIMEOUT,
                    done,
                ),
                Err(e) => done(Err(BoostError::Unavailable(format!(
                    "no system bus: {}",
                    e.message()
                )))),
            },
        );
    }
}

/// Sends the rtkit call to `bus_name` without waiting; `done` gets its outcome.
fn make_thread_high_priority(
    connection: &gio::DBusConnection,
    bus_name: &str,
    tid: u64,
    nice: i32,
    timeout: Duration,
    done: Box<dyn FnOnce(Result<(), BoostError>)>,
) {
    let timeout_ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    connection.call(
        Some(bus_name),
        RTKIT_PATH,
        RTKIT_IFACE,
        "MakeThreadHighPriority",
        Some(&(tid, nice).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        timeout_ms,
        gio::Cancellable::NONE,
        move |reply| done(reply.map(|_| ()).map_err(|e| classify(&e))),
    );
}

/// The Realtime portal's name, object path and interface on the session bus.
const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_IFACE: &str = "org.freedesktop.portal.Realtime";
/// The portal asks rtkit on the host; past this the boost is abandoned.
const PORTAL_TIMEOUT: Duration = Duration::from_secs(2);

/// `org.freedesktop.portal.Realtime.MakeThreadHighPriorityWithPID` on the
/// session bus: the way a sandboxed process raises a thread's priority, since
/// rtkit is not reachable from the sandbox. The pid and thread id are the
/// sandbox's own; the portal maps them to the host's.
pub(crate) struct RealtimePortal;

impl PriorityBackend for RealtimePortal {
    fn boost(&self, tid: u64, nice: i32, done: Box<dyn FnOnce(Result<(), BoostError>)>) {
        gio::bus_get(
            gio::BusType::Session,
            gio::Cancellable::NONE,
            move |bus| match bus {
                Ok(connection) => make_thread_high_priority_with_pid(
                    &connection,
                    PORTAL_NAME,
                    u64::from(std::process::id()),
                    tid,
                    nice,
                    PORTAL_TIMEOUT,
                    done,
                ),
                Err(e) => done(Err(BoostError::Unavailable(format!(
                    "no session bus: {}",
                    e.message()
                )))),
            },
        );
    }
}

/// Sends the portal call to `bus_name` without waiting; `done` gets its outcome.
fn make_thread_high_priority_with_pid(
    connection: &gio::DBusConnection,
    bus_name: &str,
    pid: u64,
    tid: u64,
    nice: i32,
    timeout: Duration,
    done: Box<dyn FnOnce(Result<(), BoostError>)>,
) {
    let timeout_ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    connection.call(
        Some(bus_name),
        PORTAL_PATH,
        PORTAL_IFACE,
        "MakeThreadHighPriorityWithPID",
        Some(&(pid, tid, nice).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        timeout_ms,
        gio::Cancellable::NONE,
        move |reply| done(reply.map(|_| ()).map_err(|e| classify(&e))),
    );
}

/// Which service raises priorities in this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackendKind {
    Rtkit,
    Portal,
}

/// The portal inside a Flatpak sandbox, rtkit anywhere else.
pub(crate) fn backend_kind(in_flatpak: bool) -> BackendKind {
    if in_flatpak {
        BackendKind::Portal
    } else {
        BackendKind::Rtkit
    }
}

/// The backend for this process; decided by the presence of `/.flatpak-info`.
pub(crate) fn system_backend() -> &'static dyn PriorityBackend {
    static RTKIT: Rtkit = Rtkit;
    static PORTAL: RealtimePortal = RealtimePortal;
    let in_flatpak = std::path::Path::new(tililix_pty::agent_start::FLATPAK_INFO).exists();
    match backend_kind(in_flatpak) {
        BackendKind::Portal => &PORTAL,
        BackendKind::Rtkit => &RTKIT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Records each request and refuses it at once.
    struct FakeBackend {
        calls: Rc<RefCell<Vec<(u64, i32)>>>,
    }

    impl PriorityBackend for FakeBackend {
        fn boost(&self, tid: u64, nice: i32, done: Box<dyn FnOnce(Result<(), BoostError>)>) {
            self.calls.borrow_mut().push((tid, nice));
            done(Err(BoostError::Unavailable("fake".to_owned())));
        }
    }

    #[test]
    fn the_main_thread_asks_for_nice_minus_10_for_itself() {
        let calls = Rc::default();
        boost_main_thread(&FakeBackend {
            calls: Rc::clone(&calls),
        });
        let tid = u64::try_from(crate::ffi::current_tid()).expect("a thread id is positive");
        assert_eq!(*calls.borrow(), vec![(tid, -10)]);
    }

    #[test]
    fn parse_thread_boost_asks_for_nice_minus_5() {
        let calls = Rc::default();
        boost_thread(
            &FakeBackend {
                calls: Rc::clone(&calls),
            },
            4242,
            PARSE_THREAD_NICE,
            BoostTarget::Parse,
        );
        assert_eq!(*calls.borrow(), vec![(4242, -5)]);
    }

    /// One info line per process for a live thread; the rest, and threads already gone (their
    /// pane closed before rtkit answered), at debug.
    #[test]
    fn parse_boost_refusal_is_logged_once() {
        let logged = AtomicBool::new(false);
        assert_eq!(parse_refusal_level(&logged, true), log::Level::Info);
        assert_eq!(parse_refusal_level(&logged, true), log::Level::Debug);
        let fresh = AtomicBool::new(false);
        assert_eq!(parse_refusal_level(&fresh, false), log::Level::Debug);
        assert_eq!(
            parse_refusal_level(&fresh, true),
            log::Level::Info,
            "a dead thread used up the info line"
        );
    }

    #[test]
    fn a_flatpak_uses_the_portal_and_everything_else_rtkit() {
        assert_eq!(backend_kind(true), BackendKind::Portal);
        assert_eq!(backend_kind(false), BackendKind::Rtkit);
    }

    #[test]
    fn errors_sort_into_unavailable_refused_and_timeout() {
        let kind = |e: glib::Error| classify(&e);
        assert!(matches!(
            kind(glib::Error::new(gio::IOErrorEnum::TimedOut, "t")),
            BoostError::Timeout
        ));
        assert!(matches!(
            kind(glib::Error::new(gio::DBusError::NoReply, "t")),
            BoostError::Timeout
        ));
        assert!(matches!(
            kind(glib::Error::new(gio::DBusError::Timeout, "t")),
            BoostError::Timeout
        ));
        for missing in [
            gio::DBusError::ServiceUnknown,
            gio::DBusError::NameHasNoOwner,
            gio::DBusError::UnknownMethod,
            gio::DBusError::UnknownObject,
            gio::DBusError::UnknownInterface,
        ] {
            assert!(
                matches!(
                    kind(glib::Error::new(missing, "x")),
                    BoostError::Unavailable(_)
                ),
                "{missing:?}"
            );
        }
        assert!(matches!(
            kind(glib::Error::new(gio::DBusError::AccessDenied, "no")),
            BoostError::Refused(why) if why == "no"
        ));
        assert!(matches!(
            kind(glib::Error::new(gio::DBusError::Failed, "busy")),
            BoostError::Refused(_)
        ));
    }

    #[test]
    fn every_error_reads_as_one_log_line() {
        for e in [
            BoostError::Unavailable("no rtkit".to_owned()),
            BoostError::Refused("denied".to_owned()),
            BoostError::Timeout,
        ] {
            let line = e.to_string();
            assert!(!line.is_empty() && !line.contains('\n'), "{line:?}");
        }
    }

    /// Against a fake rtkit on a private bus. Run via `scripts/bus-test.sh`.
    mod bus_tests {
        use super::*;
        use std::time::{Duration, Instant};

        const RTKIT_XML: &str = r#"<node>
  <interface name="org.freedesktop.RealtimeKit1">
    <method name="MakeThreadHighPriority">
      <arg type="t" direction="in"/><arg type="i" direction="in"/>
    </method>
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

        #[derive(Clone, Copy)]
        enum Answer {
            Accept,
            Deny,
            Silent,
        }

        /// Records each request; answers per `Answer`, or keeps it unanswered.
        struct FakeRtkit {
            connection: gio::DBusConnection,
            calls: Rc<RefCell<Vec<(u64, i32)>>>,
            _unanswered: Rc<RefCell<Vec<gio::DBusMethodInvocation>>>,
            registration: Option<gio::RegistrationId>,
        }

        /// Unregisters and drains the test's context, so the method closure
        /// (thread-bound by glib) is freed here, not by whichever thread
        /// next iterates a shared context.
        impl Drop for FakeRtkit {
            fn drop(&mut self) {
                if let Some(id) = self.registration.take() {
                    let _ = self.connection.unregister_object(id);
                }
                let ctx = glib::MainContext::ref_thread_default();
                while ctx.iteration(false) {}
            }
        }

        impl FakeRtkit {
            fn start(answer: Answer) -> Self {
                let connection = private_bus();
                let info = gio::DBusNodeInfo::for_xml(RTKIT_XML)
                    .expect("valid XML")
                    .lookup_interface(RTKIT_IFACE)
                    .expect("the XML declares the interface");
                let calls: Rc<RefCell<Vec<(u64, i32)>>> = Rc::default();
                let unanswered: Rc<RefCell<Vec<gio::DBusMethodInvocation>>> = Rc::default();
                let (log, keep) = (Rc::clone(&calls), Rc::clone(&unanswered));
                let registration = connection
                    .register_object(RTKIT_PATH, &info)
                    .method_call(move |_, _, _, _, _, params, invocation| {
                        if let Some(args) = params.get::<(u64, i32)>() {
                            log.borrow_mut().push(args);
                        }
                        match answer {
                            Answer::Accept => invocation.return_value(None),
                            Answer::Deny => invocation.return_dbus_error(
                                "org.freedesktop.DBus.Error.AccessDenied",
                                "not allowed",
                            ),
                            Answer::Silent => keep.borrow_mut().push(invocation),
                        }
                    })
                    .build()
                    .expect("register the fake rtkit");
                Self {
                    connection,
                    calls,
                    _unanswered: unanswered,
                    registration: Some(registration),
                }
            }

            fn name(&self) -> String {
                self.connection
                    .unique_name()
                    .expect("a bus connection has a unique name")
                    .to_string()
            }
        }

        /// Asks `bus_name` to boost thread 4242 and pumps until it answers (5 s cap).
        fn ask(bus_name: &str, timeout: Duration) -> Result<(), BoostError> {
            let client = private_bus();
            let outcome: Rc<RefCell<Option<Result<(), BoostError>>>> = Rc::default();
            let sink = Rc::clone(&outcome);
            make_thread_high_priority(
                &client,
                bus_name,
                4242,
                MAIN_THREAD_NICE,
                timeout,
                Box::new(move |r| *sink.borrow_mut() = Some(r)),
            );
            let ctx = glib::MainContext::ref_thread_default();
            let deadline = Instant::now() + Duration::from_secs(5);
            while outcome.borrow().is_none() && Instant::now() < deadline {
                ctx.iteration(false);
                std::thread::sleep(Duration::from_millis(1));
            }
            let answered = outcome.borrow_mut().take();
            answered.expect("the call completes within 5 s")
        }

        const PORTAL_XML: &str = r#"<node>
  <interface name="org.freedesktop.portal.Realtime">
    <method name="MakeThreadHighPriorityWithPID">
      <arg type="t" direction="in"/><arg type="t" direction="in"/><arg type="i" direction="in"/>
    </method>
  </interface>
</node>"#;

        /// Records `(pid, tid, nice)`; answers per `Answer`.
        struct FakePortal {
            connection: gio::DBusConnection,
            calls: Rc<RefCell<Vec<(u64, u64, i32)>>>,
            _unanswered: Rc<RefCell<Vec<gio::DBusMethodInvocation>>>,
            registration: Option<gio::RegistrationId>,
        }

        impl Drop for FakePortal {
            fn drop(&mut self) {
                if let Some(id) = self.registration.take() {
                    let _ = self.connection.unregister_object(id);
                }
                let ctx = glib::MainContext::ref_thread_default();
                while ctx.iteration(false) {}
            }
        }

        impl FakePortal {
            fn start(answer: Answer) -> Self {
                let connection = private_bus();
                let info = gio::DBusNodeInfo::for_xml(PORTAL_XML)
                    .expect("valid XML")
                    .lookup_interface(PORTAL_IFACE)
                    .expect("the XML declares the interface");
                let calls: Rc<RefCell<Vec<(u64, u64, i32)>>> = Rc::default();
                let unanswered: Rc<RefCell<Vec<gio::DBusMethodInvocation>>> = Rc::default();
                let (log, keep) = (Rc::clone(&calls), Rc::clone(&unanswered));
                let registration = connection
                    .register_object(PORTAL_PATH, &info)
                    .method_call(move |_, _, _, _, _, params, invocation| {
                        if let Some(args) = params.get::<(u64, u64, i32)>() {
                            log.borrow_mut().push(args);
                        }
                        match answer {
                            Answer::Accept => invocation.return_value(None),
                            Answer::Deny => invocation.return_dbus_error(
                                "org.freedesktop.DBus.Error.AccessDenied",
                                "not allowed",
                            ),
                            Answer::Silent => keep.borrow_mut().push(invocation),
                        }
                    })
                    .build()
                    .expect("register the fake portal");
                Self {
                    connection,
                    calls,
                    _unanswered: unanswered,
                    registration: Some(registration),
                }
            }

            fn name(&self) -> String {
                self.connection
                    .unique_name()
                    .expect("a bus connection has a unique name")
                    .to_string()
            }
        }

        /// Asks the fake portal named `bus_name` to boost thread 4242 of process 777; pumps until it answers.
        fn ask_portal(bus_name: &str, timeout: Duration) -> Result<(), BoostError> {
            let client = private_bus();
            let outcome: Rc<RefCell<Option<Result<(), BoostError>>>> = Rc::default();
            let sink = Rc::clone(&outcome);
            make_thread_high_priority_with_pid(
                &client,
                bus_name,
                777,
                4242,
                MAIN_THREAD_NICE,
                timeout,
                Box::new(move |r| *sink.borrow_mut() = Some(r)),
            );
            let ctx = glib::MainContext::ref_thread_default();
            let deadline = Instant::now() + Duration::from_secs(5);
            while outcome.borrow().is_none() && Instant::now() < deadline {
                ctx.iteration(false);
                std::thread::sleep(Duration::from_millis(1));
            }
            let answered = outcome.borrow_mut().take();
            answered.expect("the call completes within 5 s")
        }

        #[test]
        #[ignore = "needs the private bus; run via scripts/bus-test.sh priority"]
        fn the_portal_call_carries_pid_tid_and_nice() {
            on_own_context(|| {
                let portal = FakePortal::start(Answer::Accept);
                assert!(ask_portal(&portal.name(), PORTAL_TIMEOUT).is_ok());
                assert_eq!(*portal.calls.borrow(), vec![(777, 4242, -10)]);
            });
        }

        #[test]
        #[ignore = "needs the private bus; run via scripts/bus-test.sh priority"]
        fn a_portal_refusal_a_missing_portal_and_a_silent_one_are_told_apart() {
            on_own_context(|| {
                let denying = FakePortal::start(Answer::Deny);
                assert!(matches!(
                    ask_portal(&denying.name(), PORTAL_TIMEOUT),
                    Err(BoostError::Refused(_))
                ));
                drop(denying);
                assert!(matches!(
                    ask_portal(PORTAL_NAME, PORTAL_TIMEOUT),
                    Err(BoostError::Unavailable(_))
                ));
                let silent = FakePortal::start(Answer::Silent);
                assert!(matches!(
                    ask_portal(&silent.name(), Duration::from_millis(200)),
                    Err(BoostError::Timeout)
                ));
            });
        }

        /// Runs `body` on a fresh thread-default context: libtest gives each
        /// test its own thread, and glib's thread-bound closures must be
        /// dispatched and freed on the thread that made them.
        fn on_own_context(body: impl FnOnce()) {
            glib::MainContext::new()
                .with_thread_default(body)
                .expect("own the test's main context");
        }

        #[test]
        #[ignore = "needs the private bus; run via scripts/bus-test.sh priority"]
        fn an_accepted_boost_carries_the_thread_and_the_nice() {
            on_own_context(|| {
                let rtkit = FakeRtkit::start(Answer::Accept);
                assert!(ask(&rtkit.name(), RTKIT_TIMEOUT).is_ok());
                assert_eq!(*rtkit.calls.borrow(), vec![(4242, -10)]);
            });
        }

        #[test]
        #[ignore = "needs the private bus; run via scripts/bus-test.sh priority"]
        fn a_denied_boost_is_refused() {
            on_own_context(|| {
                let rtkit = FakeRtkit::start(Answer::Deny);
                assert!(matches!(
                    ask(&rtkit.name(), RTKIT_TIMEOUT),
                    Err(BoostError::Refused(_))
                ));
            });
        }

        #[test]
        #[ignore = "needs the private bus; run via scripts/bus-test.sh priority"]
        fn a_bus_without_rtkit_is_unavailable() {
            on_own_context(|| {
                assert!(matches!(
                    ask(RTKIT_NAME, RTKIT_TIMEOUT),
                    Err(BoostError::Unavailable(_))
                ));
            });
        }

        #[test]
        #[ignore = "needs the private bus; run via scripts/bus-test.sh priority"]
        fn a_silent_rtkit_times_out() {
            on_own_context(|| {
                let rtkit = FakeRtkit::start(Answer::Silent);
                let started = Instant::now();
                assert!(matches!(
                    ask(&rtkit.name(), Duration::from_millis(200)),
                    Err(BoostError::Timeout)
                ));
                assert!(
                    started.elapsed() < Duration::from_secs(2),
                    "the call timeout bounds the wait"
                );
            });
        }

        /// Asks the fake rtkit named `name` on the private bus.
        struct PrivateRtkit {
            client: gio::DBusConnection,
            name: String,
        }

        impl PriorityBackend for PrivateRtkit {
            fn boost(&self, tid: u64, nice: i32, done: Box<dyn FnOnce(Result<(), BoostError>)>) {
                make_thread_high_priority(&self.client, &self.name, tid, nice, RTKIT_TIMEOUT, done);
            }
        }

        #[test]
        #[ignore = "needs the private bus; run via scripts/bus-test.sh priority::tests::bus_tests"]
        fn a_parse_thread_boost_reaches_rtkit() {
            on_own_context(|| {
                let rtkit = FakeRtkit::start(Answer::Accept);
                let backend = PrivateRtkit {
                    client: private_bus(),
                    name: rtkit.name(),
                };
                boost_thread(&backend, 4242, PARSE_THREAD_NICE, BoostTarget::Parse);
                let ctx = glib::MainContext::ref_thread_default();
                let deadline = Instant::now() + Duration::from_secs(5);
                while rtkit.calls.borrow().is_empty() && Instant::now() < deadline {
                    ctx.iteration(false);
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert_eq!(*rtkit.calls.borrow(), vec![(4242, PARSE_THREAD_NICE)]);
            });
        }
    }

    /// The kernel half of the design, on this machine's own rtkit: once the
    /// thread is boosted, a thread it creates and a process it forks start
    /// at nice 0 (SCHED_RESET_ON_FORK), while it stays at −10.
    #[test]
    #[ignore = "asks the system rtkit to boost this thread; run via scripts/bus-test.sh system_rtkit"]
    fn system_rtkit_boost_leaves_new_threads_and_children_at_nice_0() {
        use std::time::{Duration, Instant};
        assert_eq!(
            std::env::var("TILILIX_TEST_BUS").as_deref(),
            Ok("1"),
            "run through scripts/bus-test.sh"
        );
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(|| {
            let tid = crate::ffi::current_tid();
            let outcome: Rc<RefCell<Option<Result<(), BoostError>>>> = Rc::default();
            let sink = Rc::clone(&outcome);
            Rtkit.boost(
                u64::try_from(tid).expect("a thread id is positive"),
                MAIN_THREAD_NICE,
                Box::new(move |r| *sink.borrow_mut() = Some(r)),
            );
            let deadline = Instant::now() + Duration::from_secs(5);
            while outcome.borrow().is_none() && Instant::now() < deadline {
                ctx.iteration(false);
                std::thread::sleep(Duration::from_millis(1));
            }
            let answered = outcome.borrow_mut().take();
            if let Err(e) = answered.expect("rtkit answers within 5 s") {
                panic!("the system rtkit must accept the boost: {e}");
            }
            assert_eq!(
                crate::ffi::thread_nice(tid).expect("own nice"),
                MAIN_THREAD_NICE
            );

            let new_thread =
                std::thread::spawn(|| crate::ffi::thread_nice(crate::ffi::current_tid()))
                    .join()
                    .expect("the probe thread")
                    .expect("its nice");
            assert_eq!(
                new_thread, 0,
                "a thread created after the boost starts at 0"
            );

            let stat = std::process::Command::new("cat")
                .arg("/proc/self/stat")
                .output()
                .expect("run cat")
                .stdout;
            let text = String::from_utf8_lossy(&stat);
            let child: i32 = text[text.rfind(')').expect("comm field") + 1..]
                .split_whitespace()
                .nth(16)
                .expect("nice field")
                .parse()
                .expect("nice is an integer");
            assert_eq!(child, 0, "a process forked after the boost starts at 0");
        })
        .expect("own the test's main context");
    }
}
