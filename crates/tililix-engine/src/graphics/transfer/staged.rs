//! The payload of one transfer: base64 decoded into a Vec whose size a lease pays for.
//!
//! The lease grows by a step or by a quarter, whichever is more, as a function of the number of
//! payload characters seen only, so a payload is refused at the same point however it was sliced;
//! the Vec is reserved to the lease, so real memory never exceeds the charge and the buffer is
//! reallocated a logarithmic number of times.

use super::plan::Plan;
use crate::graphics::base64::{is_whitespace, B64Error, B64Stream};
use crate::graphics::budget::{Charger, Lease};
use crate::graphics::kernels::{b64_decoded_len, b64_max_decoded, staging_next};

/// How the lease grows; both numbers come from the limits once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageParams {
    /// Granularity of the charge: 64 KiB, or half the transfer cap when that is smaller.
    pub step: u64,
    /// The per-transfer cap (`LOADING_MAX`).
    pub loading_max: u64,
}

/// Why a chunk of payload was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The budget refused the charge (or the allocation failed): `ENOSPC`.
    NoSpace,
    /// The payload passed the size its command declared: the plan's `over` reply.
    Over,
    /// Not strict base64: `EINVAL: invalid data`.
    Base64,
}

/// Decoded payload so far, its lease and the base64 carry.
#[derive(Debug)]
pub struct Staged {
    b64: B64Stream,
    data: Vec<u8>,
    lease: Lease,
    total: u64,
    /// Whitespace characters among the `total` bytes: skipped, so never data.
    skipped: u64,
    /// Times the buffer's capacity changed, each one a possible copy of everything staged so far.
    copies: u64,
    /// Length of the run of `=` that ends the stream so far: padding is not data, wherever the
    /// slices cut the stream.
    padding: u64,
}

impl Staged {
    /// An empty buffer paid by `lease` (normally an empty `Upload` lease).
    pub fn new(lease: Lease) -> Staged {
        Staged {
            b64: B64Stream::skipping_whitespace(),
            data: Vec::new(),
            lease,
            total: 0,
            skipped: 0,
            copies: 0,
            padding: 0,
        }
    }

    /// Bytes the lease holds.
    pub fn held(&self) -> u64 {
        self.lease.bytes()
    }

    /// Capacity of the decoded buffer; never above [`Staged::held`].
    pub fn capacity(&self) -> usize {
        self.data.capacity()
    }

    /// Times the buffer grew: the cost of staging, linear in the payload only if this stays
    /// logarithmic in it.
    pub fn staging_copies(&self) -> u64 {
        self.copies
    }

    /// Decodes `bytes` (any slice of the payload, even inside a group of four).
    ///
    /// Order: the charge up to the declared cap (which may evict the pane's own images), the quick
    /// cap on the character count, the reservation, the decode, the exact cap on the decoded count.
    pub fn feed(
        &mut self,
        bytes: &[u8],
        plan: &Plan,
        charger: &mut Charger<'_>,
        params: StageParams,
    ) -> Result<(), Fail> {
        let blanks = bytes.iter().filter(|&&b| is_whitespace(b)).count() as u64;
        let skipped = self.skipped.saturating_add(blanks);
        let total = self
            .total
            .saturating_add(bytes.len() as u64)
            .saturating_sub(skipped);
        let needed = u64::try_from(b64_max_decoded(
            usize::try_from(total).unwrap_or(usize::MAX),
        ))
        .unwrap_or(u64::MAX);
        // Nothing is charged past the cap (the three bytes are the padding slack), and the refusal
        // for a payload past it comes after the charge up to it, so a whole feed and a sliced one
        // hit the same refusal.
        let cap = plan.declared_cap.saturating_add(3);
        let chargeable = needed.min(cap);
        while self.lease.bytes() < chargeable {
            let held = self.lease.bytes();
            let next = staging_next(held, chargeable, params.step, params.loading_max);
            // Charged a quarter ahead (never past the declared size), so the buffer, which is
            // reserved to the lease, grows geometrically and not once per step.
            let ahead = held
                .saturating_add(held / 4)
                .min(cap)
                .min(params.loading_max.max(chargeable));
            let next = next.max(ahead);
            charger
                .grow(&mut self.lease, next.saturating_sub(held))
                .map_err(|_| Fail::NoSpace)?;
        }
        if needed > cap {
            return Err(Fail::Over);
        }
        // `=` is legal only as the last two characters of the stream. Anywhere else the decoder
        // would refuse it, so it is refused here, before the size is judged by it.
        let last_data = bytes.iter().rposition(|&b| b != b'=' && !is_whitespace(b));
        let padding = match last_data {
            None => self
                .padding
                .saturating_add(bytes.iter().filter(|&&b| b == b'=').count() as u64),
            Some(last) => {
                let interior =
                    self.padding > 0 || bytes.get(..last).is_some_and(|head| head.contains(&b'='));
                if interior {
                    return Err(Fail::Base64);
                }
                bytes
                    .get(last..)
                    .map_or(0, |tail| tail.iter().filter(|&&b| b == b'=').count())
                    as u64
            }
        };
        if padding > 2 {
            return Err(Fail::Base64);
        }
        // What the decode can write at most: the data characters so far. Past the declared size it
        // is refused before decoding, so the buffer reserved below, and charged for, never has to
        // grow.
        let data_chars = usize::try_from(total.saturating_sub(padding)).unwrap_or(usize::MAX);
        let writes = b64_decoded_len(data_chars).map_or(needed, |n| n as u64);
        if writes > plan.declared_cap {
            return Err(Fail::Over);
        }
        // Reserve no more than the declared size: for a raw image that is its exact length, so the
        // buffer becomes the image without a reallocation under the lock.
        let room = usize::try_from(self.lease.bytes().min(plan.declared_cap))
            .unwrap_or(usize::MAX)
            .saturating_sub(self.data.len());
        let before = self.data.capacity();
        self.data
            .try_reserve_exact(room)
            .map_err(|_| Fail::NoSpace)?;
        if self.data.capacity() != before {
            self.copies = self.copies.saturating_add(1);
        }
        self.total = total.saturating_add(skipped);
        self.skipped = skipped;
        self.padding = padding;
        self.b64
            .feed(bytes, &mut self.data)
            .map_err(|_| Fail::Base64)?;
        if self.data.len() as u64 > plan.declared_cap {
            Err(Fail::Over)
        } else {
            Ok(())
        }
    }

    /// Ends the base64 stream: the carry must be empty or an unpadded tail of 2 or 3 characters.
    pub fn finish(&mut self) -> Result<(), B64Error> {
        std::mem::take(&mut self.b64).finish(&mut self.data)
    }

    /// The decoded bytes and the lease that pays for them.
    pub fn into_parts(self) -> (Vec<u8>, Lease) {
        (self.data, self.lease)
    }
}
