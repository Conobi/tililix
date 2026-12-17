//! What one `feed` call reports, and how a file or decode answer ends its command. The loop is in `apply`.

use crate::effects::RequestId;
use crate::graphics::response::KittyResponse;

#[cfg(test)]
mod tests;

/// What one `feed` call did with its input.
///
/// A host keeps `bytes[consumed..]` when `suspended` is set and feeds them again once the request
/// is answered or cancelled; with `suspended` unset the whole input was consumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fed {
    /// Bytes taken from the front of the input.
    pub consumed: usize,
    /// The outstanding suspending request: nothing is consumed until it is resolved.
    pub suspended: Option<RequestId>,
}

/// How a file or decode answer ended its command.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answered {
    /// The command is over; the reply for its slot, `None` when it is quiet.
    Done(Option<KittyResponse>),
    /// The answer issued the next suspending request of the same command; the slot stays pending.
    Chained,
}
