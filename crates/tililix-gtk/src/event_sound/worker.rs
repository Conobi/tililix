//! The event-sound worker thread. It owns the libcanberra context, so no
//! sound-server round trip, sample upload or file read ever runs on the GTK
//! thread. It checks each file and each theme id just before playing, and
//! a new sound cancels the one still playing of the same kind.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tililix_core::notify::sound_theme::Sound;
use tililix_core::notify::{
    context_props, play_props, EventSound, FileStamp, PlayKind, PlaySource, SoundChoice,
    XDG_THEME_NAME,
};

use super::file::{self, FileProblem};
use super::theme::ThemeFiles;
use crate::ffi::{CaError, Canberra, Context};

/// Commands waiting for the worker, at most. More are dropped: bells are
/// already rate-limited, so a full queue means the worker is stuck.
const QUEUE: usize = 16;
/// Environment variables only the test wrappers export.
const TEST_RUN_VARS: [&str; 2] = ["TILILIX_TEST_DISPLAY", "TILILIX_TEST_BUS"];
/// After a failed open, a play request opens again at most this often.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// The worker's time source; injected so tests can move it.
pub(crate) type Clock = Box<dyn Fn() -> Instant>;

/// What the GTK thread asks of the worker.
pub(crate) enum Command {
    Play {
        kind: PlayKind,
        sound: EventSound,
    },
    /// Checks a custom file for the GTK thread, which never reads files.
    /// Answered even while sounds are off.
    Check {
        path: PathBuf,
        reply: tokio::sync::oneshot::Sender<Result<FileStamp, FileProblem>>,
    },
    /// Resolves a notification's sound for the GTK thread
    /// ([`super::resolve_notification_sound`]). Answered even while sounds
    /// are off.
    Resolve {
        sound: SoundChoice,
        reply: tokio::sync::oneshot::Sender<super::Resolved>,
    },
    /// `gtk-sound-theme-name` changed.
    SetTheme(String),
    /// Opens the output if needed and reports the worker's state.
    #[cfg(test)]
    Status(mpsc::Sender<Status>),
}

/// Where sounds go: libcanberra in the app, a recorder in tests.
pub(crate) trait Output {
    fn set_theme(&mut self, theme: &str) -> Result<(), CaError>;
    /// Stops what plays under `id`; nothing playing is not an error.
    fn stop(&mut self, id: u32);
    fn start(&mut self, id: u32, props: &[(&str, &str)]) -> Result<(), CaError>;
}

impl Output for Context {
    fn set_theme(&mut self, theme: &str) -> Result<(), CaError> {
        self.change_props(&[(XDG_THEME_NAME, theme)])
    }

    fn stop(&mut self, id: u32) {
        if let Err(e) = self.cancel(id) {
            log::debug!("cancelling event sound {id}: {e}");
        }
    }

    fn start(&mut self, id: u32, props: &[(&str, &str)]) -> Result<(), CaError> {
        self.play(id, props)
    }
}

/// An output and the driver it runs on.
pub(crate) struct Opened {
    pub driver: &'static str,
    pub output: Box<dyn Output>,
}

/// Opens the output for a sound theme; `Err` says why sounds are off.
pub(crate) type Opener = Box<dyn FnMut(&str) -> Result<Opened, String>>;

/// The libcanberra drivers the worker may open, in order. Never `gstreamer`
/// (it would decode through GStreamer again), and never none (libcanberra
/// would then try every installed backend).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drivers {
    /// PulseAudio (or pipewire-pulse), with its sample cache, then ALSA.
    Desktop,
    /// libcanberra's silent driver: a test run never makes a sound.
    Null,
}

impl Drivers {
    pub(crate) fn names(self) -> &'static [&'static str] {
        match self {
            Self::Desktop => &["pulse", "alsa"],
            Self::Null => &["null"],
        }
    }

    /// `Null` when a test wrapper started this process, `Desktop` otherwise.
    pub(crate) fn for_session(is_set: impl Fn(&str) -> bool) -> Self {
        if TEST_RUN_VARS.iter().any(|var| is_set(var)) {
            Self::Null
        } else {
            Self::Desktop
        }
    }
}

enum State {
    /// Not opened yet: the first command that needs the output opens it.
    Closed,
    Ready(Box<dyn Output>),
    /// Opening failed at `since`; a play request after [`RETRY_AFTER`]
    /// tries again.
    Disabled {
        reason: String,
        since: Instant,
    },
}

/// What the worker reports to tests.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    Ready(&'static str),
    Disabled(String),
}

/// Plays sounds on one thread. Built on that thread (its output is not `Send`).
pub(crate) struct Worker {
    open: Opener,
    clock: Clock,
    state: State,
    driver: &'static str,
    theme: String,
    themes: ThemeFiles,
    /// Files already reported as unusable.
    warned: HashSet<PathBuf>,
}

impl Worker {
    pub(crate) fn new(open: Opener, theme: String, themes: ThemeFiles, clock: Clock) -> Self {
        Self {
            open,
            clock,
            state: State::Closed,
            driver: "none",
            theme,
            themes,
            warned: HashSet::new(),
        }
    }

    /// A worker on libcanberra `soname`, trying `drivers` in order on first use.
    pub(crate) fn canberra(
        soname: &'static str,
        drivers: Drivers,
        app_id: String,
        theme: String,
        themes: ThemeFiles,
    ) -> Self {
        let open = move |theme: &str| -> Result<Opened, String> {
            let lib = Canberra::load(soname).map_err(|e| e.to_string())?;
            let props = context_props(&app_id, theme);
            let props: Vec<(&str, &str)> = props.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let mut failures = Vec::new();
            for &driver in drivers.names() {
                match Context::open(&lib, driver, &props) {
                    Ok(context) => {
                        return Ok(Opened {
                            driver,
                            output: Box::new(context),
                        })
                    }
                    Err(e) => failures.push(format!("{driver}: {e}")),
                }
            }
            Err(format!(
                "no libcanberra driver opened ({})",
                failures.join("; ")
            ))
        };
        Self::new(Box::new(open), theme, themes, Box::new(Instant::now))
    }

    pub(crate) fn handle(&mut self, command: Command) {
        match command {
            Command::Play { kind, sound } => self.play(kind, &sound),
            Command::SetTheme(theme) => self.set_theme(theme),
            Command::Check { path, reply } => {
                // The GTK side may have given up waiting; nothing to do then.
                let _ = reply.send(file::check_choice(&path));
            }
            Command::Resolve { sound, reply } => {
                let _ = reply.send(self.themes.resolve(&self.theme, sound));
            }
            #[cfg(test)]
            Command::Status(reply) => {
                let ready = self.output().is_some();
                let status = match &self.state {
                    _ if ready => Status::Ready(self.driver),
                    State::Disabled { reason, .. } => Status::Disabled(reason.clone()),
                    State::Closed | State::Ready(_) => Status::Disabled("closed".into()),
                };
                let _ = reply.send(status);
            }
        }
    }

    fn set_theme(&mut self, theme: String) {
        if let State::Ready(output) = &mut self.state {
            if let Err(e) = output.set_theme(&theme) {
                log::debug!("sound theme {theme}: {e}");
            }
        }
        self.theme = theme;
    }

    fn play(&mut self, kind: PlayKind, sound: &EventSound) {
        if self.output().is_none() {
            return;
        }
        let props = match sound {
            EventSound::Theme(id) => match self.themes.find(&self.theme, id) {
                Some(Sound::File(_)) => play_props(kind, &PlaySource::Theme(id)),
                found => {
                    log::debug!(
                        "{kind:?} sound {id}: not in the {} theme ({found:?})",
                        self.theme
                    );
                    return;
                }
            },
            EventSound::File(path) => match file::check_file(path) {
                Ok(stamp) => play_props(kind, &PlaySource::File(path, stamp)),
                Err(problem) => {
                    if self.warned.insert(path.clone()) {
                        log::warn!("sound file {}: {problem}; not played", path.display());
                    }
                    return;
                }
            },
        };
        let Some(props) = props else {
            return;
        };
        let props: Vec<(&str, &str)> = props.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let driver = self.driver;
        let Some(output) = self.output() else {
            return;
        };
        output.stop(kind.id());
        if let Err(e) = output.start(kind.id(), &props) {
            log::debug!("{kind:?} sound on the {driver} driver: {e}");
        }
    }

    /// The output, opened on first use. A failure turns sounds off; a later
    /// request retries at most once per [`RETRY_AFTER`]. One log line per
    /// state change, none per retry that fails for the same reason.
    fn output(&mut self) -> Option<&mut dyn Output> {
        let now = (self.clock)();
        let due = match &self.state {
            State::Closed => true,
            State::Disabled { since, .. } => now.saturating_duration_since(*since) >= RETRY_AFTER,
            State::Ready(_) => false,
        };
        if due {
            let previous = match &self.state {
                State::Disabled { reason, .. } => Some(reason.clone()),
                State::Closed | State::Ready(_) => None,
            };
            self.state = match (self.open)(&self.theme) {
                Ok(Opened { driver, output }) => {
                    log::info!("event sounds: libcanberra, {driver} driver");
                    self.driver = driver;
                    State::Ready(output)
                }
                Err(reason) => {
                    if previous.as_ref() != Some(&reason) {
                        log::warn!(
                            "event sounds disabled: {reason}; retrying at most once a minute"
                        );
                    }
                    State::Disabled { reason, since: now }
                }
            };
        }
        match &mut self.state {
            State::Ready(output) => Some(output.as_mut()),
            State::Closed | State::Disabled { .. } => None,
        }
    }
}

/// The GTK thread's end of the worker.
pub(crate) struct Handle {
    tx: mpsc::SyncSender<Command>,
}

impl Handle {
    /// Builds the worker with `make` on a new thread and feeds it until the
    /// handle is dropped.
    pub(crate) fn spawn(make: impl FnOnce() -> Worker + Send + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let started = std::thread::Builder::new()
            .name("tililix-sound".into())
            .spawn(move || {
                let mut worker = make();
                for command in rx {
                    worker.handle(command);
                }
            });
        if let Err(e) = started {
            log::warn!("event sounds disabled: cannot start their thread: {e}");
        }
        Self { tx }
    }

    /// Queues `command`; drops it if the worker is busy or gone.
    pub(crate) fn send(&self, command: Command) {
        if self.try_send(command).is_err() {
            log::debug!("event sound dropped: the sound thread is busy or gone");
        }
    }

    /// Queues `command`, or hands it back when the queue is full or the
    /// thread never started or has ended.
    pub(crate) fn try_send(&self, command: Command) -> Result<(), Command> {
        self.tx.try_send(command).map_err(|e| match e {
            mpsc::TrySendError::Full(c) | mpsc::TrySendError::Disconnected(c) => c,
        })
    }

    /// The worker's state, once it has answered.
    #[cfg(test)]
    pub(crate) fn status(&self) -> Option<Status> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Command::Status(tx)).ok()?;
        rx.recv_timeout(Duration::from_secs(10)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_sound::test_files::{id3_mp3, ogg_vorbis, TempDir};
    use crate::ffi::CANBERRA_SONAME;
    use std::cell::{Cell, RefCell};
    use std::os::unix::ffi::OsStrExt;
    use std::rc::Rc;

    const STEREO: &[u8] = b"[Sound Theme]\nDirectories=stereo\n[stereo]\nOutputProfile=stereo\n";

    type Log = Rc<RefCell<Vec<String>>>;

    /// Records what the worker asked libcanberra for.
    struct Recorder(Log);

    impl Output for Recorder {
        fn set_theme(&mut self, theme: &str) -> Result<(), CaError> {
            self.0.borrow_mut().push(format!("theme {theme}"));
            Ok(())
        }

        fn stop(&mut self, id: u32) {
            self.0.borrow_mut().push(format!("stop {id}"));
        }

        fn start(&mut self, id: u32, props: &[(&str, &str)]) -> Result<(), CaError> {
            let props: Vec<String> = props.iter().map(|(k, v)| format!("{k}={v}")).collect();
            self.0
                .borrow_mut()
                .push(format!("start {id} {}", props.join(" ")));
            Ok(())
        }
    }

    /// A recording worker over a freedesktop theme that has `bell`.
    fn recorded() -> (Worker, Log, TempDir) {
        let dir = TempDir::new();
        dir.write("sounds/freedesktop/index.theme", STEREO);
        dir.write("sounds/freedesktop/stereo/bell.oga", &ogg_vorbis());
        let log: Log = Rc::default();
        let open = {
            let log = Rc::clone(&log);
            move |theme: &str| -> Result<Opened, String> {
                log.borrow_mut().push(format!("open {theme}"));
                Ok(Opened {
                    driver: "test",
                    output: Box::new(Recorder(Rc::clone(&log))),
                })
            }
        };
        let themes = ThemeFiles::new(vec![dir.0.clone()], None);
        let worker = Worker::new(
            Box::new(open),
            "freedesktop".into(),
            themes,
            Box::new(Instant::now),
        );
        (worker, log, dir)
    }

    fn play(worker: &mut Worker, kind: PlayKind, sound: EventSound) {
        worker.handle(Command::Play { kind, sound });
    }

    fn theme(id: &str) -> EventSound {
        EventSound::Theme(id.into())
    }

    #[test]
    fn a_new_sound_cancels_only_its_own_kind() {
        let (mut w, log, _dir) = recorded();
        play(&mut w, PlayKind::Bell, theme("bell"));
        play(&mut w, PlayKind::Bell, theme("bell"));
        play(&mut w, PlayKind::Notification, theme("bell"));
        assert_eq!(
            *log.borrow(),
            [
                "open freedesktop",
                "stop 1",
                "start 1 media.role=event canberra.cache-control=permanent event.id=bell",
                "stop 1",
                "start 1 media.role=event canberra.cache-control=permanent event.id=bell",
                "stop 2",
                "start 2 media.role=event canberra.cache-control=volatile event.id=bell",
            ]
        );
    }

    #[test]
    fn an_id_missing_from_the_theme_plays_nothing() {
        let (mut w, log, _dir) = recorded();
        play(&mut w, PlayKind::Notification, theme("tililix-absent"));
        play(&mut w, PlayKind::Bell, theme("bell-terminal"));
        assert_eq!(
            *log.borrow(),
            ["open freedesktop"],
            "no shortened stand-in either"
        );
    }

    #[test]
    fn the_id3_mp3_never_reaches_libcanberra() {
        let (mut w, log, dir) = recorded();
        let mp3 = dir.write("notif-msn.mp3", &id3_mp3());
        let renamed = dir.write("notif-msn.ogg", &id3_mp3());
        for kind in [PlayKind::Notification, PlayKind::Bell, PlayKind::Preview] {
            play(&mut w, kind, EventSound::File(mp3.clone()));
            play(&mut w, kind, EventSound::File(renamed.clone()));
        }
        assert_eq!(*log.borrow(), ["open freedesktop"]);
    }

    #[test]
    fn a_checked_file_plays_under_a_cache_name_that_follows_it() {
        let (mut w, log, dir) = recorded();
        let ding = dir.write("ding.oga", &ogg_vorbis());
        play(&mut w, PlayKind::Bell, EventSound::File(ding.clone()));
        play(&mut w, PlayKind::Preview, EventSound::File(ding.clone()));
        let mut longer = ogg_vorbis();
        longer.extend([0; 8]);
        dir.write("ding.oga", &longer);
        play(&mut w, PlayKind::Bell, EventSound::File(ding.clone()));
        let log = log.borrow();
        let filename = format!("media.filename={}", ding.display());
        let cached =
            "start 1 media.role=event canberra.cache-control=volatile event.id=tililix-file-";
        assert!(
            log[2].starts_with(cached) && log[2].ends_with(&filename),
            "{}",
            log[2]
        );
        assert_eq!(
            log[4],
            format!("start 3 media.role=event canberra.cache-control=never {filename}")
        );
        assert!(log[6].starts_with(cached), "{}", log[6]);
        assert_ne!(log[2], log[6], "an edited file gets a new cache name");
    }

    #[test]
    fn the_theme_follows_the_desktop_before_and_after_opening() {
        let (mut w, log, _dir) = recorded();
        w.handle(Command::SetTheme("ocean".into()));
        assert!(log.borrow().is_empty(), "nothing opens for a theme change");
        play(&mut w, PlayKind::Bell, theme("bell"));
        w.handle(Command::SetTheme("freedesktop".into()));
        let log = log.borrow();
        assert_eq!(
            log[0], "open ocean",
            "a theme without an index falls back to freedesktop's sounds"
        );
        assert_eq!(log.last().map(String::as_str), Some("theme freedesktop"));
    }

    #[test]
    fn notification_sounds_resolve_against_the_current_theme() {
        let (mut w, _log, _dir) = recorded();
        let mut ask = |sound: SoundChoice| {
            let (reply, mut answer) = tokio::sync::oneshot::channel();
            w.handle(Command::Resolve { sound, reply });
            answer.try_recv().expect("answered at once").sound
        };
        let bell = SoundChoice::Theme("bell".into());
        assert_eq!(ask(bell.clone()), bell);
        assert_eq!(
            ask(SoundChoice::Theme("message-new-instant".into())),
            SoundChoice::None,
            "missing from the theme"
        );
    }

    #[test]
    fn a_failed_open_retries_at_most_once_a_minute() {
        let start = Instant::now();
        let now = Rc::new(Cell::new(start));
        let tries = Rc::new(Cell::new(0));
        let log: Log = Rc::default();
        let open = {
            let (tries, log) = (Rc::clone(&tries), Rc::clone(&log));
            move |_: &str| -> Result<Opened, String> {
                tries.set(tries.get() + 1);
                if tries.get() < 3 {
                    return Err("no driver".into());
                }
                Ok(Opened {
                    driver: "test",
                    output: Box::new(Recorder(Rc::clone(&log))),
                })
            }
        };
        let clock: Clock = {
            let now = Rc::clone(&now);
            Box::new(move || now.get())
        };
        let mut w = Worker::new(
            Box::new(open),
            "freedesktop".into(),
            ThemeFiles::default(),
            clock,
        );
        let at = |secs: u64| now.set(start + Duration::from_secs(secs));
        play(&mut w, PlayKind::Bell, theme("bell"));
        assert_eq!(tries.get(), 1);
        at(30);
        play(&mut w, PlayKind::Notification, theme("bell"));
        w.handle(Command::SetTheme("ocean".into()));
        assert_eq!(
            tries.get(),
            1,
            "no retry within a minute, and none for a theme change"
        );
        at(60);
        play(&mut w, PlayKind::Bell, theme("bell"));
        assert_eq!(tries.get(), 2, "a play a minute later retries");
        at(119);
        play(&mut w, PlayKind::Bell, theme("bell"));
        assert_eq!(tries.get(), 2, "the minute counts from the last try");
        at(120);
        play(&mut w, PlayKind::Bell, theme("bell"));
        assert_eq!(tries.get(), 3, "the third try opens");
        at(500);
        play(&mut w, PlayKind::Bell, theme("bell"));
        assert_eq!(tries.get(), 3, "an open output is kept");
    }

    #[test]
    fn file_checks_are_answered_even_while_sounds_are_off() {
        let open = |_: &str| -> Result<Opened, String> { Err("no driver".into()) };
        let mut w = Worker::new(
            Box::new(open),
            "freedesktop".into(),
            ThemeFiles::default(),
            Box::new(Instant::now),
        );
        let dir = TempDir::new();
        let mut ask = |path: PathBuf| {
            let (reply, mut answer) = tokio::sync::oneshot::channel();
            w.handle(Command::Check { path, reply });
            answer.try_recv().expect("answered at once")
        };
        assert_eq!(
            ask(dir.write("notif-msn.mp3", &id3_mp3())),
            Err(FileProblem::Unsupported("MP3"))
        );
        assert!(ask(dir.write("ding.oga", &ogg_vorbis())).is_ok());
        let not_utf8 = std::ffi::OsStr::from_bytes(b"/tmp/\xffding.ogg");
        assert_eq!(ask(PathBuf::from(not_utf8)), Err(FileProblem::NotUtf8));
    }

    #[test]
    fn a_bogus_soname_disables_sounds_without_a_panic() {
        let handle = Handle::spawn(|| {
            Worker::canberra(
                "libtililix-no-such-canberra.so.0",
                Drivers::Null,
                "bi.cono.tililix.Test".into(),
                "freedesktop".into(),
                ThemeFiles::default(),
            )
        });
        match handle.status() {
            Some(Status::Disabled(reason)) => {
                assert!(
                    reason.contains("libtililix-no-such-canberra.so.0"),
                    "{reason}"
                )
            }
            other => panic!("{other:?}"),
        }
        handle.send(Command::Play {
            kind: PlayKind::Bell,
            sound: theme("bell"),
        });
        assert!(
            matches!(handle.status(), Some(Status::Disabled(_))),
            "still disabled, still answering"
        );
    }

    #[test]
    fn the_null_driver_opens_silently() {
        let handle = Handle::spawn(|| {
            Worker::canberra(
                CANBERRA_SONAME,
                Drivers::Null,
                "bi.cono.tililix.Test".into(),
                "freedesktop".into(),
                ThemeFiles::for_session(),
            )
        });
        match handle.status() {
            Some(Status::Ready(driver)) => assert_eq!(driver, "null"),
            Some(Status::Disabled(reason)) => eprintln!("skipped: {reason}"),
            None => panic!("the sound thread did not answer"),
        }
        handle.send(Command::Play {
            kind: PlayKind::Bell,
            sound: theme("bell"),
        });
        assert!(handle.status().is_some(), "the worker survives a play");
    }

    /// Set only in the child process [`canberra_driver_cannot_override_the_pin`] starts.
    const ENV_CHILD: &str = "TILILIX_CANBERRA_ENV_CHILD";

    /// In the child: `CANBERRA_DRIVER` names a driver, yet the worker opens
    /// the one it pins. Outside the child it returns at once.
    #[test]
    fn canberra_driver_env_child() {
        if std::env::var_os(ENV_CHILD).is_none() {
            return;
        }
        let handle = Handle::spawn(|| {
            Worker::canberra(
                CANBERRA_SONAME,
                Drivers::Null,
                "bi.cono.tililix.Test".into(),
                "freedesktop".into(),
                ThemeFiles::default(),
            )
        });
        match handle.status() {
            Some(Status::Ready(driver)) => assert_eq!(driver, "null"),
            Some(Status::Disabled(reason)) if reason.contains(CANBERRA_SONAME) => {
                eprintln!("skipped: {reason}")
            }
            other => panic!("the environment's driver won: {other:?}"),
        }
    }

    #[test]
    fn canberra_driver_cannot_override_the_pin() {
        let exe = std::env::current_exe().expect("test binary");
        for driver in ["gstreamer", "tililix-no-such-driver"] {
            let out = std::process::Command::new(&exe)
                .args([
                    "--exact",
                    "event_sound::worker::tests::canberra_driver_env_child",
                    "--nocapture",
                ])
                .env(ENV_CHILD, "1")
                .env("CANBERRA_DRIVER", driver)
                .output()
                .expect("run the child");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && text.contains("1 passed"),
                "CANBERRA_DRIVER={driver}: {text}{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn drivers_are_pinned_and_test_runs_are_silent() {
        for drivers in [Drivers::Desktop, Drivers::Null] {
            assert!(!drivers.names().is_empty(), "{drivers:?}");
            assert!(!drivers.names().contains(&"gstreamer"), "{drivers:?}");
        }
        assert_eq!(Drivers::Desktop.names(), ["pulse", "alsa"]);
        assert_eq!(Drivers::for_session(|_| false), Drivers::Desktop);
        assert_eq!(
            Drivers::for_session(|v| v == "TILILIX_TEST_DISPLAY"),
            Drivers::Null
        );
        assert_eq!(
            Drivers::for_session(|v| v == "TILILIX_TEST_BUS"),
            Drivers::Null
        );
    }
}
