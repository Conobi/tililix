//! When shader files are read, per profile. A file is read when it joins a used profile's
//! list (ticked, added by a config edit) or at the profile's first use (a pane attaches, or
//! the Shaders editor shows it); afterwards only Reload Shaders reads it again. Each read
//! carries a fresh `LoadTicket`, never reused, so a result names exactly one read. Pure: the
//! caller resolves paths and does the I/O.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::config::Config;
use crate::profile::{ShaderPath, ShaderPathError};

/// One read of one file for one profile; a later read of the same file gets another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LoadTicket(pub u64);

/// A file to read: `path` resolved; `optional` (a `?` entry) skips a missing file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadRequest {
    pub profile: String,
    pub path: PathBuf,
    pub optional: bool,
    pub ticket: LoadTicket,
}

/// What one update asks of the caller: files to read, reads whose result no longer matters,
/// and the profiles whose list changed (their panes take the new list once its reads end).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadChange {
    pub read: Vec<LoadRequest>,
    pub dropped: Vec<LoadTicket>,
    pub lists_changed: Vec<String>,
}

/// One entry of a profile's list: as written, where it resolved, and the read it uses
/// (`None` while the profile is unused or the entry does not resolve).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    pub entry: ShaderPath,
    pub path: Result<PathBuf, ShaderPathError>,
    pub ticket: Option<LoadTicket>,
}

/// Resolves an entry to the file it names (library names, `~/`, relative paths).
pub type Resolve<'a> = &'a dyn Fn(&ShaderPath) -> Result<PathBuf, ShaderPathError>;

/// One profile's list and its reads, one per (path, optional) pair it needs.
#[derive(Debug, Default)]
struct ProfileList {
    entries: Vec<ShaderPath>,
    paths: Vec<Result<PathBuf, ShaderPathError>>,
    used: bool,
    tickets: BTreeMap<(PathBuf, bool), LoadTicket>,
}

impl ProfileList {
    /// `entries` resolved with `resolve`; unused, no read yet.
    fn new(entries: &[ShaderPath], resolve: Resolve<'_>) -> Self {
        Self {
            entries: entries.to_vec(),
            paths: entries.iter().map(resolve).collect(),
            used: false,
            tickets: BTreeMap::new(),
        }
    }

    /// The (path, optional) pairs the list needs read, in list order, repeats included.
    fn wanted(&self) -> Vec<(PathBuf, bool)> {
        self.entries
            .iter()
            .zip(&self.paths)
            .filter_map(|(entry, path)| path.as_ref().ok().map(|p| (p.clone(), entry.optional)))
            .collect()
    }
}

/// Every profile's list and the reads it holds. Main-thread state of the app's shader
/// registry; never does I/O itself.
#[derive(Debug, Default)]
pub struct ShaderLoads {
    lists: BTreeMap<String, ProfileList>,
    last_ticket: u64,
}

impl ShaderLoads {
    /// No profile known yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Lists follow `new`. `old = None` (startup) re-seeds: every list starts unused, every
    /// held read is dropped, nothing is read. Otherwise a used profile reads only the files
    /// new to its list and drops the ones it lost; an unused one reads nothing. A renamed
    /// profile is a deleted one plus a new unused one. `old` is only checked for `None`:
    /// lists are compared with the ones held here.
    pub fn apply(
        &mut self,
        old: Option<&Config>,
        new: &Config,
        resolve: Resolve<'_>,
    ) -> LoadChange {
        let mut change = LoadChange::default();
        if old.is_none() {
            for list in std::mem::take(&mut self.lists).into_values() {
                change.dropped.extend(list.tickets.into_values());
            }
        }
        let gone: Vec<String> = self
            .lists
            .keys()
            .filter(|name| !new.profiles.contains_key(*name))
            .cloned()
            .collect();
        for name in gone {
            if let Some(list) = self.lists.remove(&name) {
                change.dropped.extend(list.tickets.into_values());
                change.lists_changed.push(name);
            }
        }
        let mut names: Vec<&String> = new.profiles.keys().collect();
        names.sort();
        for name in names {
            let entries = &new.profiles[name].custom_shaders;
            let previous = match self.lists.get(name) {
                Some(list) if &list.entries == entries => continue,
                _ => self.lists.remove(name),
            };
            let mut list = ProfileList::new(entries, resolve);
            if let Some(previous) = previous {
                list.used = previous.used;
                list.tickets = previous.tickets;
            }
            self.lists.insert(name.clone(), list);
            self.sync(name, &mut change);
            change.lists_changed.push(name.clone());
        }
        change.lists_changed.sort();
        change
    }

    /// First use of `profile` (a pane attaches, or the editor shows it): reads every file of
    /// its list. Nothing for an unknown or already used profile.
    pub fn use_profile(&mut self, profile: &str, resolve: Resolve<'_>) -> LoadChange {
        let mut change = LoadChange::default();
        let Some(list) = self.lists.get_mut(profile) else {
            return change;
        };
        if list.used {
            return change;
        }
        list.used = true;
        list.paths = list.entries.iter().map(resolve).collect();
        self.sync(profile, &mut change);
        change
    }

    /// Reload Shaders: every file of `profile` is read again under a new ticket, the old
    /// reads are dropped and the profile counts as changed. `None` for an unknown profile.
    pub fn reload(&mut self, profile: &str, resolve: Resolve<'_>) -> Option<LoadChange> {
        let list = self.lists.get_mut(profile)?;
        let mut change = LoadChange {
            dropped: std::mem::take(&mut list.tickets).into_values().collect(),
            lists_changed: vec![profile.to_owned()],
            ..LoadChange::default()
        };
        list.used = true;
        list.paths = list.entries.iter().map(resolve).collect();
        self.sync(profile, &mut change);
        Some(change)
    }

    /// The config has `profile` (its list is held here, used or not).
    pub fn knows(&self, profile: &str) -> bool {
        self.lists.contains_key(profile)
    }

    /// `profile`'s list in order; empty for an unknown profile.
    pub fn entries(&self, profile: &str) -> Vec<ListEntry> {
        let Some(list) = self.lists.get(profile) else {
            return Vec::new();
        };
        list.entries
            .iter()
            .zip(&list.paths)
            .map(|(entry, path)| ListEntry {
                entry: entry.clone(),
                path: path.clone(),
                ticket: path
                    .as_ref()
                    .ok()
                    .and_then(|p| list.tickets.get(&(p.clone(), entry.optional)).copied()),
            })
            .collect()
    }

    /// A used list gets a ticket (and a read) for each needed file without one; reads of files
    /// it no longer lists are dropped. An unused list holds none.
    fn sync(&mut self, name: &str, change: &mut LoadChange) {
        let Some(list) = self.lists.get_mut(name) else {
            return;
        };
        let wanted = if list.used { list.wanted() } else { Vec::new() };
        let stale: Vec<(PathBuf, bool)> = list
            .tickets
            .keys()
            .filter(|key| !wanted.contains(key))
            .cloned()
            .collect();
        for key in stale {
            if let Some(ticket) = list.tickets.remove(&key) {
                change.dropped.push(ticket);
            }
        }
        for (path, optional) in wanted {
            if list.tickets.contains_key(&(path.clone(), optional)) {
                continue;
            }
            self.last_ticket += 1;
            let ticket = LoadTicket(self.last_ticket);
            list.tickets.insert((path.clone(), optional), ticket);
            change.read.push(LoadRequest {
                profile: name.to_owned(),
                path,
                optional,
                ticket,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{resolve_shader_path, Profile};
    use proptest::prelude::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    /// Names → `/cfg/shaders/<name>.glsl`; there is no `$HOME`, so `~/` never resolves.
    fn resolve(entry: &ShaderPath) -> Result<PathBuf, ShaderPathError> {
        resolve_shader_path(&entry.raw, None, Path::new("/cfg"))
    }

    /// A config with one profile per `(name, entries)`.
    fn config(profiles: &[(&str, &[&str])]) -> Config {
        let mut config = Config::default();
        for (name, entries) in profiles {
            config.profiles.insert(
                (*name).to_owned(),
                Profile {
                    custom_shaders: entries
                        .iter()
                        .map(|e| ShaderPath::parse(e).expect("a valid entry"))
                        .collect(),
                    ..Profile::default()
                },
            );
        }
        config
    }

    /// The files a change reads, with their profile.
    fn reads(change: &LoadChange) -> Vec<(&str, &Path)> {
        change
            .read
            .iter()
            .map(|r| (r.profile.as_str(), r.path.as_path()))
            .collect()
    }

    /// `profile`'s tickets, in list order.
    fn tickets(loads: &ShaderLoads, profile: &str) -> Vec<Option<LoadTicket>> {
        loads.entries(profile).iter().map(|e| e.ticket).collect()
    }

    /// Profile `dev` listing `entries`, seeded then used: every file read once.
    fn used_dev(entries: &[&str]) -> (ShaderLoads, Config) {
        let cfg = config(&[("dev", entries)]);
        let mut loads = ShaderLoads::new();
        loads.apply(None, &cfg, &resolve);
        loads.use_profile("dev", &resolve);
        (loads, cfg)
    }

    #[test]
    fn seeding_reads_nothing() {
        let cfg = config(&[("dev", &["crt", "/abs/a.glsl"]), ("plain", &[])]);
        let mut loads = ShaderLoads::new();
        let change = loads.apply(None, &cfg, &resolve);
        assert!(change.read.is_empty(), "{change:?}");
        assert_eq!(change.lists_changed, ["dev", "plain"]);
        assert_eq!(tickets(&loads, "dev"), [None, None]);
        assert_eq!(
            loads.entries("dev")[0].path,
            Ok(PathBuf::from("/cfg/shaders/crt.glsl"))
        );
    }

    /// A pane attaching and the editor showing the profile are the same first use.
    #[test]
    fn first_use_reads_every_file_once() {
        let cfg = config(&[("dev", &["crt", "/abs/a.glsl", "crt"])]);
        let mut loads = ShaderLoads::new();
        loads.apply(None, &cfg, &resolve);
        let change = loads.use_profile("dev", &resolve);
        assert_eq!(
            reads(&change),
            [
                ("dev", Path::new("/cfg/shaders/crt.glsl")),
                ("dev", Path::new("/abs/a.glsl"))
            ],
            "a file listed twice is read once"
        );
        let t = tickets(&loads, "dev");
        assert!(t.iter().all(Option::is_some), "{t:?}");
        assert_eq!(t[0], t[2]);
        assert_eq!(
            loads.use_profile("dev", &resolve),
            LoadChange::default(),
            "a second use reads nothing"
        );
        assert_eq!(loads.use_profile("absent", &resolve), LoadChange::default());
    }

    #[test]
    fn a_file_added_to_a_used_list_is_read_alone() {
        let (mut loads, old) = used_dev(&["crt"]);
        let before = tickets(&loads, "dev")[0];
        let new = config(&[("dev", &["crt", "glow"])]);
        let change = loads.apply(Some(&old), &new, &resolve);
        assert_eq!(
            reads(&change),
            [("dev", Path::new("/cfg/shaders/glow.glsl"))]
        );
        assert!(change.dropped.is_empty(), "{change:?}");
        assert_eq!(change.lists_changed, ["dev"]);
        assert_eq!(tickets(&loads, "dev")[0], before, "crt keeps its read");
    }

    #[test]
    fn reordering_and_unticking_read_nothing() {
        let (mut loads, old) = used_dev(&["crt", "glow"]);
        let t = tickets(&loads, "dev");
        let (crt, glow) = (t[0], t[1]);
        let reordered = config(&[("dev", &["glow", "crt"])]);
        let change = loads.apply(Some(&old), &reordered, &resolve);
        assert!(
            change.read.is_empty() && change.dropped.is_empty(),
            "{change:?}"
        );
        assert_eq!(change.lists_changed, ["dev"]);
        assert_eq!(tickets(&loads, "dev"), [glow, crt]);
        let unticked = config(&[("dev", &["glow"])]);
        let change = loads.apply(Some(&reordered), &unticked, &resolve);
        assert!(change.read.is_empty(), "{change:?}");
        assert_eq!(change.dropped, [crt.expect("crt was read")]);
        assert_eq!(
            loads.apply(Some(&unticked), &unticked, &resolve),
            LoadChange::default(),
            "a save that changes nothing"
        );
    }

    #[test]
    fn an_unused_profile_reads_nothing_until_used() {
        let cfg = config(&[("ops", &["crt"])]);
        let mut loads = ShaderLoads::new();
        loads.apply(None, &cfg, &resolve);
        let edited = config(&[("ops", &["crt", "vhs"])]);
        let change = loads.apply(Some(&cfg), &edited, &resolve);
        assert!(change.read.is_empty(), "{change:?}");
        assert_eq!(change.lists_changed, ["ops"]);
        assert_eq!(loads.use_profile("ops", &resolve).read.len(), 2);
    }

    #[test]
    fn reload_reads_every_file_again_under_new_tickets() {
        let (mut loads, _) = used_dev(&["crt", "?gone"]);
        let old: Vec<LoadTicket> = tickets(&loads, "dev").into_iter().flatten().collect();
        let change = loads.reload("dev", &resolve).expect("dev exists");
        assert_eq!(change.dropped, old);
        assert_eq!(change.lists_changed, ["dev"]);
        assert_eq!(change.read.len(), 2);
        assert!(
            change.read.iter().all(|r| !old.contains(&r.ticket)),
            "{change:?}"
        );
        assert!(change.read[1].optional);
        assert_eq!(loads.reload("absent", &resolve), None);
    }

    #[test]
    fn a_renamed_profile_is_a_new_unused_profile() {
        let (mut loads, old) = used_dev(&["crt"]);
        let dev = tickets(&loads, "dev")[0].expect("crt was read");
        let renamed = config(&[("night", &["crt"])]);
        let change = loads.apply(Some(&old), &renamed, &resolve);
        assert_eq!(change.dropped, [dev]);
        assert!(change.read.is_empty(), "night is not used yet: {change:?}");
        assert_eq!(change.lists_changed, ["dev", "night"]);
        assert!(loads.entries("dev").is_empty());
        assert!(!loads.knows("dev") && loads.knows("night"));
        assert_eq!(tickets(&loads, "night"), [None]);
    }

    #[test]
    fn deleting_a_profile_drops_its_reads() {
        let (mut loads, old) = used_dev(&["crt", "glow"]);
        let all: Vec<LoadTicket> = tickets(&loads, "dev").into_iter().flatten().collect();
        let change = loads.apply(Some(&old), &Config::default(), &resolve);
        let mut dropped = change.dropped.clone();
        dropped.sort();
        assert_eq!(dropped, all);
        assert_eq!(change.lists_changed, ["dev"]);
        assert_eq!(loads.reload("dev", &resolve), None);
    }

    #[test]
    fn the_optional_mark_is_its_own_read() {
        let (mut loads, old) = used_dev(&["crt"]);
        let required = tickets(&loads, "dev")[0].expect("crt was read");
        let optional = config(&[("dev", &["?crt"])]);
        let change = loads.apply(Some(&old), &optional, &resolve);
        assert_eq!(change.dropped, [required]);
        assert_eq!(change.read.len(), 1);
        assert!(change.read[0].optional);
    }

    #[test]
    fn an_unresolvable_entry_is_never_read() {
        let (loads, _) = used_dev(&["~/a.glsl", "crt"]);
        let entries = loads.entries("dev");
        assert_eq!(entries[0].path, Err(ShaderPathError::NoHome));
        assert_eq!(entries[0].ticket, None);
        assert!(entries[1].ticket.is_some());
    }

    #[test]
    fn seeding_again_drops_every_read() {
        let (mut loads, cfg) = used_dev(&["crt"]);
        let change = loads.apply(None, &cfg, &resolve);
        assert_eq!(change.dropped.len(), 1);
        assert!(change.read.is_empty());
        assert_eq!(tickets(&loads, "dev"), [None]);
    }

    /// One step of the ticket property test.
    #[derive(Debug, Clone)]
    enum Step {
        /// Profile `p<n>` lists `k` shaders, for each `n → k`.
        Apply(BTreeMap<u8, u8>),
        Use(u8),
        Reload(u8),
    }

    /// The config a [`Step::Apply`] describes.
    fn stepped(profiles: &BTreeMap<u8, u8>) -> Config {
        let mut config = Config::default();
        for (&n, &k) in profiles {
            let shaders = (0..k)
                .map(|i| ShaderPath {
                    raw: format!("s{i}"),
                    optional: false,
                })
                .collect();
            config.profiles.insert(
                format!("p{n}"),
                Profile {
                    custom_shaders: shaders,
                    ..Profile::default()
                },
            );
        }
        config
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// Whatever happens, a ticket is handed out once, only live tickets are dropped, and
        /// every ticket a list holds is live.
        #[test]
        fn tickets_are_never_reused(
            steps in prop::collection::vec(
                prop_oneof![
                    prop::collection::btree_map(0u8..3, 0u8..3, 0..3).prop_map(Step::Apply),
                    (0u8..3).prop_map(Step::Use),
                    (0u8..3).prop_map(Step::Reload),
                ],
                1..24,
            )
        ) {
            let mut loads = ShaderLoads::new();
            let mut previous: Option<Config> = None;
            let mut handed = BTreeSet::new();
            let mut live = BTreeSet::new();
            for step in steps {
                let change = match step {
                    Step::Apply(profiles) => {
                        let cfg = stepped(&profiles);
                        let change = loads.apply(previous.as_ref(), &cfg, &resolve);
                        previous = Some(cfg);
                        change
                    }
                    Step::Use(n) => loads.use_profile(&format!("p{n}"), &resolve),
                    Step::Reload(n) => loads.reload(&format!("p{n}"), &resolve).unwrap_or_default(),
                };
                for ticket in &change.dropped {
                    prop_assert!(live.remove(ticket), "dropped {ticket:?}, not live");
                }
                for request in &change.read {
                    prop_assert!(handed.insert(request.ticket), "reused {:?}", request.ticket);
                    live.insert(request.ticket);
                }
                for n in 0u8..3 {
                    for entry in loads.entries(&format!("p{n}")) {
                        if let Some(ticket) = entry.ticket {
                            prop_assert!(live.contains(&ticket), "{ticket:?} held but not live");
                        }
                    }
                }
            }
        }
    }
}
