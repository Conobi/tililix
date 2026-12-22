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
        let mut screens = |f: &mut dyn FnMut(&mut ScreenSet)| lock(&mut |set, _| f(set));
        if let Pass::Done(t) = run_cut(limits, &mut cut, &mut screens, cache)? {
            return Ok(t);
        }
    }
    Err(CopyError::Retry)
}

/// What one pass over a cut ended with.
enum Pass {
    Done(Option<String>),
    /// A clear, or a snapshot that could not be renewed: the cut's text is gone.
    Discarded,
}

/// Reads `cut` to its end, renewing and cutting more through `lock` (screens only: no selection).
fn run_cut<L>(
    limits: CopyLimits,
    cut: &mut CopyCut,
    lock: &mut L,
    cache: &mut BlockCache,
) -> Result<Pass, CopyError>
where
    L: FnMut(&mut dyn FnMut(&mut ScreenSet)),
{
    let mut renewals = 0_u32;
    loop {
        match cut.read(cache)? {
            Step::Done(t) => return Ok(Pass::Done(t)),
            Step::Revoked { cleared: true } => return Ok(Pass::Discarded),
            Step::NeedsCut => {
                let mut r = Ok(Renewed::Discard);
                lock(&mut |set| r = cut.cut_more(set));
                if r? == Renewed::Discard {
                    return Ok(Pass::Discarded);
                }
            }
            Step::Revoked { cleared: false } => {
                renewals = renewals.saturating_add(1);
                if renewals > limits.renew_max {
                    return Err(CopyError::Retry);
                }
                let mut r = Renewed::Discard;
                lock(&mut |set| r = cut.renew(set));
                if r == Renewed::Discard {
                    return Ok(Pass::Discarded);
                }
            }
        }
    }
}

/// Runs a cut taken elsewhere to its end; `lock` hands over the screens for each renewal.
///
/// `Err(Retry)` means the text was cleared or could not be renewed: the caller takes again, at
/// most once more, and treats a second `Retry` as a failure (as [`copy_with`] does).
pub fn finish_with<L>(
    limits: CopyLimits,
    mut cut: CopyCut,
    mut lock: L,
    cache: &mut BlockCache,
) -> Result<Option<String>, CopyError>
where
    L: FnMut(&mut dyn FnMut(&mut ScreenSet)),
{
    match run_cut(limits, &mut cut, &mut lock, cache)? {
        Pass::Done(t) => Ok(t),
        Pass::Discarded => Err(CopyError::Retry),
    }
}
