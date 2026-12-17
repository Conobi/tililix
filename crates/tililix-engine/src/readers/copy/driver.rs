//! `copy`: take, finish, renew while the held-memory cap revokes, restart once after a clear.

use super::cut::{CopyCut, CopyLimits, Renewed, Step};
use super::CopyError;
use crate::readers::selection::Selection;
use crate::storage::{BlockCache, ScreenSet};

/// Copies `selection`'s text: `lock` runs a closure with the terminal locked. `Ok(None)`: no
/// selection, nothing selected, or only blanks. Two clears in a row are `Err(Retry)`.
pub fn copy<L>(lock: L, cache: &mut BlockCache) -> Result<Option<String>, CopyError>
where
    L: FnMut(&mut dyn FnMut(&mut ScreenSet, &mut Selection)),
{
    copy_with(CopyLimits::default(), lock, cache)
}

/// [`copy`] with explicit caps.
pub fn copy_with<L>(
    limits: CopyLimits,
    mut lock: L,
    cache: &mut BlockCache,
) -> Result<Option<String>, CopyError>
where
    L: FnMut(&mut dyn FnMut(&mut ScreenSet, &mut Selection)),
{
    for _ in 0..2 {
        let mut taken = None;
        lock(&mut |set, sel| taken = Some(CopyCut::take_with(set, sel, limits)));
        let mut cut = match taken {
            Some(Ok(Some(c))) => c,
            Some(Err(e)) => return Err(e),
            Some(Ok(None)) | None => return Ok(None),
        };
        let mut renewals = 0_u32;
        loop {
            match cut.read(cache)? {
                Step::Done(t) => return Ok(t),
                Step::Revoked { cleared: true } => break,
                Step::NeedsCut => {
                    let mut r = Ok(Renewed::Discard);
                    lock(&mut |set, _| r = cut.cut_more(set));
                    if r? == Renewed::Discard {
                        break;
                    }
                }
                Step::Revoked { cleared: false } => {
                    renewals = renewals.saturating_add(1);
                    if renewals > limits.renew_max {
                        return Err(CopyError::Retry);
                    }
                    let mut r = Renewed::Discard;
                    lock(&mut |set, _| r = cut.renew(set));
                    if r == Renewed::Discard {
                        break;
                    }
                }
            }
        }
    }
    Err(CopyError::Retry)
}
