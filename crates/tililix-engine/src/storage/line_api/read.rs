//! Text reads over a `LineSpace`: `read_lines`, `read_cells` and `line_chars`.

use super::rows::mode_of;
use super::space::{LineSpace, SpaceError};
use super::types::{LineRead, LineResume, ReadLimits, MAX_READ_BYTES};
use super::BlockCache;
use crate::storage::block::LineFlags;
use crate::storage::freeze::id_of;
use crate::storage::history::ReadError;
use crate::storage::ids::Pos;
use crate::storage::wrap::CLUSTER_LIMITS;
use crate::unicode::{clusters, WidthMode};

/// The first scalar of a Kitty placeholder cluster.
const PLACEHOLDER: char = '\u{10EEEE}';

/// The text of a line as readers see it: trailing spaces trimmed unless the line `continues`
/// into the next (a cut of an over-long line: its spaces are interior), every placeholder
/// cluster one space. Borrows `text` when nothing changes.
fn emitted<'t>(
    text: &'t str,
    mode: WidthMode,
    continues: bool,
    scratch: &'t mut String,
) -> Result<&'t str, ReadError> {
    let trim = |s: &'t str| {
        if continues {
            s
        } else {
            s.trim_end_matches(' ')
        }
    };
    if !text.contains(PLACEHOLDER) {
        return Ok(trim(text));
    }
    scratch.clear();
    scratch
        .try_reserve(text.len())
        .map_err(|_| ReadError::BudgetTooLarge)?;
    for (cl, _) in clusters(text, mode, CLUSTER_LIMITS) {
        if cl.starts_with(PLACEHOLDER) {
            scratch.push(' ');
        } else {
            scratch.push_str(cl);
        }
    }
    Ok(trim(scratch))
}

/// Whether `byte` is a cluster boundary of `s` (or its start or end).
fn is_boundary(s: &str, byte: usize, mode: WidthMode) -> bool {
    if byte == 0 || byte == s.len() {
        return true;
    }
    if byte > s.len() {
        return false;
    }
    if s.is_ascii() {
        return true;
    }
    let base = s.as_ptr() as usize;
    clusters(s, mode, CLUSTER_LIMITS)
        .map(|(c, _)| (c.as_ptr() as usize).saturating_sub(base))
        .take_while(|&b| b <= byte)
        .any(|b| b == byte)
}

/// The largest cluster boundary of `rest` that is at most `room` bytes in.
fn cut_boundary(rest: &str, room: usize, mode: WidthMode) -> usize {
    if room >= rest.len() {
        return rest.len();
    }
    if rest.is_ascii() {
        return room;
    }
    let base = rest.as_ptr() as usize;
    let mut best = 0;
    for (c, _) in clusters(rest, mode, CLUSTER_LIMITS) {
        let end = (c.as_ptr() as usize)
            .saturating_sub(base)
            .saturating_add(c.len());
        if end > room {
            break;
        }
        best = end;
    }
    best
}

/// The emitted byte where the cluster holding cell `off` starts (`start`) or ends (`!start`).
fn byte_of_cell(text: &str, mode: WidthMode, off: u32, start: bool, em_len: usize) -> usize {
    if text.is_ascii() {
        let o = usize::try_from(off).unwrap_or(usize::MAX);
        return if start {
            o.min(em_len)
        } else {
            o.saturating_add(1).min(em_len)
        };
    }
    let (mut cell, mut byte) = (0_u32, 0_usize);
    for (c, w) in clusters(text, mode, CLUSTER_LIMITS) {
        let cells = u32::from(w.clamp(1, 2));
        let len = if c.starts_with(PLACEHOLDER) {
            1
        } else {
            c.len()
        };
        if off < cell.saturating_add(cells) {
            return if start {
                byte.min(em_len)
            } else {
                byte.saturating_add(len).min(em_len)
            };
        }
        cell = cell.saturating_add(cells);
        byte = byte.saturating_add(len);
    }
    em_len
}

impl LineSpace<'_> {
    /// Appends lines from `first` as text; see [`super::LineSource::read_lines`].
    pub(crate) fn read_lines(
        &self,
        first: Pos,
        lim: &ReadLimits,
        resume: LineResume,
        cache: &mut BlockCache,
        out: &mut String,
    ) -> Result<LineRead, ReadError> {
        self.read_range(first, None, lim, resume, cache, out)
    }

    /// Appends the text from `first` to `last` (inclusive), newlines between lines only.
    pub(crate) fn read_cells(
        &self,
        first: Pos,
        last: Pos,
        lim: &ReadLimits,
        resume: LineResume,
        cache: &mut BlockCache,
        out: &mut String,
    ) -> Result<LineRead, ReadError> {
        if first > last {
            return Ok(LineRead {
                lines: 0,
                bytes: 0,
                next_line: first.line,
                next: LineResume::default(),
                decode_pending: false,
            });
        }
        if first.line.get() >= self.end() {
            return Err(ReadError::NotSealed {
                first_line: id_of(self.end()),
                end_line: id_of(self.end()),
            });
        }
        self.read_range(first, Some(last), lim, resume, cache, out)
    }

    fn read_range(
        &self,
        first: Pos,
        last: Option<Pos>,
        lim: &ReadLimits,
        resume: LineResume,
        cache: &mut BlockCache,
        out: &mut String,
    ) -> Result<LineRead, ReadError> {
        if lim.max_bytes > MAX_READ_BYTES {
            return Err(ReadError::BudgetTooLarge);
        }
        if resume.byte > 0 && first.off != 0 && last.is_none() {
            return Err(ReadError::BadResume);
        }
        let keep = out.len();
        let r = self.read_range_inner(first, last, lim, resume, cache, out);
        if r.is_err() {
            out.truncate(keep);
        }
        r
    }

    fn read_range_inner(
        &self,
        first: Pos,
        last: Option<Pos>,
        lim: &ReadLimits,
        resume: LineResume,
        cache: &mut BlockCache,
        out: &mut String,
    ) -> Result<LineRead, ReadError> {
        let mut line = first.line.get().max(self.first);
        let first_is_start = first.line.get() >= self.first;
        let mut left = lim.max_blocks_decoded.max(1);
        let (mut written, mut lines) = (0_usize, 0_usize);
        let mut next = LineResume::default();
        let mut pending = false;
        let mut scratch = String::new();
        while lines < lim.max_lines && line < self.end() {
            if last.is_some_and(|l| line > l.line.get()) {
                break;
            }
            let got = match self.line(line, cache, &mut left) {
                Ok(Some(g)) => g,
                Ok(None) => break,
                Err(SpaceError::DecodePending) => {
                    pending = true;
                    break;
                }
                Err(SpaceError::Read(e)) => return Err(e),
            };
            let mode = mode_of(got.flags());
            let continues = got.flags().has(LineFlags::CONTINUES);
            let em = emitted(got.text(), mode, continues, &mut scratch)?;
            let is_first = first_is_start && line == first.line.get();
            let is_last = last.is_some_and(|l| line == l.line.get());
            let lo = if is_first && resume.byte > 0 {
                resume.byte
            } else if is_first && first.off > 0 {
                byte_of_cell(got.text(), mode, first.off, true, em.len())
            } else {
                0
            };
            let hi = match last {
                Some(l) if is_last => byte_of_cell(got.text(), mode, l.off, false, em.len()),
                _ => em.len(),
            };
            let known = lo == 0 || cache.is_known_cut(line, lo);
            if lo > hi || !(known || is_boundary(em, lo, mode)) {
                return Err(ReadError::BadResume);
            }
            let rest = em.get(lo..hi).ok_or(ReadError::BadResume)?;
            let room = lim.max_bytes.saturating_sub(written);
            let newline = usize::from(!is_last);
            if rest.len().saturating_add(newline) <= room {
                out.try_reserve(rest.len().saturating_add(newline))
                    .map_err(|_| ReadError::BudgetTooLarge)?;
                out.push_str(rest);
                if !is_last {
                    out.push('\n');
                }
                written = written.saturating_add(rest.len()).saturating_add(newline);
                lines = lines.saturating_add(1);
                line = line.saturating_add(1);
                continue;
            }
            let cut = cut_boundary(rest, room, mode);
            if cut == 0 && written == 0 && !rest.is_empty() {
                return Err(ReadError::LineTooLong);
            }
            out.try_reserve(cut)
                .map_err(|_| ReadError::BudgetTooLarge)?;
            out.push_str(rest.get(..cut).unwrap_or(""));
            written = written.saturating_add(cut);
            next = LineResume {
                byte: lo.saturating_add(cut),
            };
            cache.note_cut(line, next.byte);
            return Ok(LineRead {
                lines,
                bytes: written,
                next_line: id_of(line),
                next,
                decode_pending: false,
            });
        }
        if line == first.line.get().max(self.first) && lines == 0 && first_is_start {
            next = resume;
        }
        Ok(LineRead {
            lines,
            bytes: written,
            next_line: id_of(line),
            next,
            decode_pending: pending,
        })
    }

    /// The clusters around `at`: up to `radius` on each side, a line break one `"\n"` cluster;
    /// returns the index of `at`'s own cluster in `out`.
    pub(crate) fn line_chars(
        &self,
        at: Pos,
        radius: u16,
        cache: &mut BlockCache,
        out: &mut Vec<String>,
    ) -> Result<usize, ReadError> {
        if radius > 4096 {
            return Err(ReadError::BudgetTooLarge);
        }
        let r = usize::from(radius);
        let id = at.line.get();
        let Some(got) = self.line_free(id, cache)? else {
            return Err(ReadError::NotReady);
        };
        let mode = mode_of(got.flags());
        let own: Vec<&str> = clusters(got.text(), mode, CLUSTER_LIMITS)
            .map(|(c, _)| c)
            .collect();
        let idx = {
            let mut cell = 0_u32;
            let mut found = own.len();
            for (i, (_, w)) in clusters(got.text(), mode, CLUSTER_LIMITS).enumerate() {
                let cells = u32::from(w.clamp(1, 2));
                if at.off < cell.saturating_add(cells) {
                    found = i;
                    break;
                }
                cell = cell.saturating_add(cells);
            }
            found
        };
        let mut before: Vec<String> = Vec::new();
        let mut want = r;
        let mut cur = idx;
        let mut cur_line = id;
        let mut cur_owned: Option<Vec<String>> = None;
        while want > 0 {
            if cur > 0 {
                let c = match &cur_owned {
                    Some(v) => v.get(cur.saturating_sub(1)).cloned(),
                    None => own.get(cur.saturating_sub(1)).map(|s| (*s).to_owned()),
                };
                before.push(c.unwrap_or_default());
                cur = cur.saturating_sub(1);
                want = want.saturating_sub(1);
                continue;
            }
            if cur_line <= self.first || self.continues(cur_line.saturating_sub(1))? {
                break;
            }
            before.push("\n".to_owned());
            want = want.saturating_sub(1);
            cur_line = cur_line.saturating_sub(1);
            let Some(g) = self.line_free(cur_line, cache)? else {
                break;
            };
            let m = mode_of(g.flags());
            let v: Vec<String> = clusters(g.text(), m, CLUSTER_LIMITS)
                .map(|(c, _)| c.to_owned())
                .collect();
            cur = v.len();
            cur_owned = Some(v);
        }
        let mut after: Vec<String> = Vec::new();
        let mut want = r;
        let mut cur = idx.saturating_add(1);
        let mut cur_line = id;
        let mut cur_owned: Option<Vec<String>> = None;
        while want > 0 {
            let len = cur_owned.as_ref().map_or(own.len(), Vec::len);
            if cur < len {
                let c = match &cur_owned {
                    Some(v) => v.get(cur).cloned(),
                    None => own.get(cur).map(|s| (*s).to_owned()),
                };
                after.push(c.unwrap_or_default());
                cur = cur.saturating_add(1);
                want = want.saturating_sub(1);
                continue;
            }
            if cur_line.saturating_add(1) >= self.end() || self.continues(cur_line)? {
                break;
            }
            after.push("\n".to_owned());
            want = want.saturating_sub(1);
            cur_line = cur_line.saturating_add(1);
            let Some(g) = self.line_free(cur_line, cache)? else {
                break;
            };
            let m = mode_of(g.flags());
            cur_owned = Some(
                clusters(g.text(), m, CLUSTER_LIMITS)
                    .map(|(c, _)| c.to_owned())
                    .collect(),
            );
            cur = 0;
        }
        let at_text = own
            .get(idx)
            .map_or_else(|| " ".to_owned(), |s| (*s).to_owned());
        let total = before.len().saturating_add(after.len()).saturating_add(1);
        out.try_reserve(total)
            .map_err(|_| ReadError::BudgetTooLarge)?;
        let index = before.len();
        out.extend(before.into_iter().rev());
        out.push(at_text);
        out.extend(after);
        Ok(index)
    }
}
