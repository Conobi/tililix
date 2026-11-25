//! Maps an `Exec` string (as stored by KDE or Cinnamon) to an installed application's desktop id.

use gio::prelude::*;
use tililix_core::default_terminal::exec_matches;

/// Desktop id of the first installed application whose executable matches `exec` by basename.
/// Only feeds the row subtitle; `None` shows "Another terminal". `gio::DesktopAppInfo` is not
/// available here, so the `TerminalEmulator` category cannot be checked.
pub(super) fn terminal_id_for_exec(exec: &str) -> Option<String> {
    if exec.trim().is_empty() {
        return None;
    }
    gio::AppInfo::all()
        .into_iter()
        .find(|info| exec_matches(exec, &info.executable().to_string_lossy()))
        .and_then(|info| info.id())
        .map(|id| id.to_string())
}
