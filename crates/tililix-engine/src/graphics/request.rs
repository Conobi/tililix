//! What the loader asks of the host and of the facade: file reads, the request sink, the step
//! result of a pipeline call.

use crate::effects::{Request, RequestId};
use crate::graphics::budget::{ChargeKind, Charger, GraphicsPool, Lease, NoEvictor, PaneShare};
use crate::graphics::limits::GraphicsLimits;
use crate::graphics::response::KittyResponse;
use crate::storage::ScreenKey;
use crate::sync::atomic::AtomicBool;
use crate::sync::Arc;

/// Kitty file medium kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileMedium {
    /// `t=f`.
    File,
    /// `t=t`: deleted by the host after a validated read.
    TempFile,
}

/// A host file read. The engine checked the switch, the path length, the absence of NUL and the
/// budget before issuing it; the host owns every other policy.
#[derive(Debug)]
pub struct MediumRead {
    /// Medium kind.
    pub medium: FileMedium,
    /// Path bytes: 1 to 4096, no NUL.
    pub path: Box<[u8]>,
    /// `O=`.
    pub offset: u32,
    /// `S=`; 0 reads to the end.
    pub size: u32,
    /// The host must never read more than this.
    pub max_bytes: u32,
    /// Charged for `max_bytes` before the request; travels with the bytes, so a cancel does not
    /// release it, the worker's drop does.
    pub lease: Lease,
    /// Set by a cancel; the reader polls it between chunks.
    pub cancel: Arc<AtomicBool>,
}

/// The host's answer to a file read.
#[derive(Debug)]
pub enum FileAnswer {
    /// The bytes read and the lease that travelled with the request.
    Bytes {
        /// The bytes.
        buf: Vec<u8>,
        /// The lease of the [`MediumRead`], returned.
        lease: Lease,
    },
    /// One failure value: the host's reason is never forwarded to the program.
    Failed,
}

/// The runtime switch for `t=f` and `t=t`; off unless the host turns it on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileMediums {
    /// Refused with `EINVAL: unsupported medium`, no request.
    #[default]
    Off,
    /// Allowed.
    On,
}

/// What the request sink answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issued {
    /// The request is outstanding under this id.
    Id(RequestId),
    /// The table refused it (ids exhausted or a second suspending request).
    Refused,
}

/// Where the loader sends the suspending requests it raises; the facade implements it over the
/// request table, the reply queue and the effects list.
pub trait RequestSink {
    /// Issues `r`; on `Refused` the request (and the leases inside it) is dropped.
    fn issue(&mut self, r: Request) -> Issued;
}

/// The result of one loader call.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The command is over; the reply, if it is visible (not quiet, an id to name).
    Resolved(Option<KittyResponse>),
    /// A chunk was stored for later; nothing to say.
    More,
    /// A `ReadFile` or `Decode` was issued under this id; `feed` stops.
    Suspended(RequestId),
}

/// A lease on a private pool, for tests of types that carry one.
#[doc(hidden)]
// Test fixture: the pool is the default size and `bytes` is a few bytes in every caller.
#[allow(clippy::expect_used)]
pub fn test_lease(bytes: u64) -> Lease {
    let limits = GraphicsLimits::default();
    let (pool, pane) = (
        GraphicsPool::new(limits.pool_bytes()),
        PaneShare::new(&limits),
    );
    let mut none = NoEvictor;
    Charger::new(&pool, &pane, ScreenKey::Primary, &mut none, None)
        .charge(bytes, ChargeKind::Upload)
        .expect("a test lease fits an empty default pool")
}
