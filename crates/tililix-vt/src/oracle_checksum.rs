//! Harness-only switch for libghostty's DECRQCRA answers (feature `oracle-checksum`).

use crate::{ffi, Terminal, VtError};

impl Terminal {
    /// Turns DECRQCRA answers on, with `extension` (the XTCHECKSUM bits, `0..=31`) as the
    /// calculation now and after every reset. Off by default: a program could read the whole
    /// screen back one cell at a time, so only the conformance harness calls this.
    ///
    /// # Errors
    ///
    /// [`VtError::InitFailed`] when libghostty refuses a value (above 31).
    pub fn enable_xt_checksum(&mut self, extension: u8) -> Result<(), VtError> {
        let handle = self.raw_handle_mut();
        let steps = [
            (
                "terminal_opt_xt_checksum_extension",
                ffi::terminal_opt_xt_checksum_extension(handle, &extension),
            ),
            (
                "terminal_opt_xt_checksum_report",
                ffi::terminal_opt_xt_checksum_report(handle, &true),
            ),
        ];
        for (step, rc) in steps {
            if rc != ffi::GHOSTTY_SUCCESS {
                return Err(VtError::InitFailed(step, rc));
            }
        }
        Ok(())
    }
}
