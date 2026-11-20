//! Running a program without a shell: fixed argv, a deadline, bounded output.

use std::time::Duration;

/// How long any one subprocess may take before it is killed and counted as a failure.
pub(crate) const RUN_TIMEOUT: Duration = Duration::from_secs(5);
