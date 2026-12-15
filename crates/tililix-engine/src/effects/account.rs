//! The queue's byte accounting as pure functions, so the flood bound is provable without
//! modelling a 256 KiB queue.

/// Outcome of [`account`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accounted {
    /// The item may be queued.
    pub accepted: bool,
    /// The queue's byte count afterwards.
    pub bytes: usize,
    /// The dropping state afterwards.
    pub dropping: bool,
}

/// Admits an item of `cost` bytes into a queue holding `bytes` (at most `cap`). An item that does
/// not fit, or any item while dropping, is refused and (re)starts the dropping state.
pub const fn account(bytes: usize, cap: usize, cost: usize, dropping: bool) -> Accounted {
    if dropping {
        return Accounted {
            accepted: false,
            bytes,
            dropping: true,
        };
    }
    match bytes.checked_add(cost) {
        Some(total) if total <= cap => Accounted {
            accepted: true,
            bytes: total,
            dropping: false,
        },
        _ => Accounted {
            accepted: false,
            bytes,
            dropping: true,
        },
    }
}

/// The dropping state after the host consumed bytes: it ends only when the queue holds no byte
/// and no slot.
pub const fn drain_reset(bytes: usize, slots: usize, dropping: bool) -> bool {
    dropping && !(bytes == 0 && slots == 0)
}

#[cfg(kani)]
#[path = "../../kani/reply_accounting.rs"]
mod proofs;
