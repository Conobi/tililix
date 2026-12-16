//! Title, title stack, working directory, notifications, hyperlinks and OSC 133 prompt marks.

use super::cursor;
use super::scroll::{self, Ctx};
use super::state::{Term, MAX_PWD_BYTES, MAX_TITLE_BYTES};
use crate::effects::Effects;
use crate::parser::{Link, PromptKind, PromptLine, PromptMark, WindowOp};
use crate::storage::{RowPrompt, Semantic};

/// `text` cut to at most `max` bytes at a char boundary.
fn cut(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default()
}

/// Sets the title (cut to the cap) and tells the host.
pub(crate) fn set_title(term: &mut Term, fx: &mut Effects, title: &str) {
    let title = cut(title, MAX_TITLE_BYTES);
    term.title.clear();
    term.title.push_str(title);
    fx.set_title(title.to_owned());
}

/// Title stack operations; the resize form is the facade's.
pub(crate) fn window_title(term: &mut Term, fx: &mut Effects, op: WindowOp) {
    match op {
        WindowOp::TitlePush => term.title_stack.push(&term.title),
        WindowOp::TitlePop => {
            if let Some(title) = term.title_stack.pop() {
                set_title(term, fx, &title);
            }
        }
        WindowOp::ResizeChars { .. } => {}
    }
}

/// Stores the working directory (cut to the cap) and tells the host.
pub(crate) fn set_pwd(term: &mut Term, fx: &mut Effects, pwd: &[u8]) {
    let pwd = pwd.get(..pwd.len().min(MAX_PWD_BYTES)).unwrap_or_default();
    term.pwd.clear();
    term.pwd.extend_from_slice(pwd);
    fx.set_pwd(pwd.to_vec());
}

/// OSC 8: opens a link on the pen (id and uri interned by the screen's tables) or closes it. The link is not
/// part of the saved cursor and survives SGR resets; screen switches and RIS end it.
pub(crate) fn hyperlink(cx: &mut Ctx<'_>, link: Option<Link<'_>>) {
    let pen = &mut cx.term.screen_state_mut().pen.style;
    match link {
        Some(l) => pen.set_link(cx.tables, l.id, l.uri),
        None => pen.clear_link(),
    }
}

/// Moves to the start of a line unless already there (at the left margin, or at column 0 when left of it), otherwise a
/// carriage return and an index (which scrolls at the bottom margin).
fn fresh_line(cx: &mut Ctx<'_>) {
    let c = cx.term.screen_state().cursor;
    // A cursor left of the margin counts as at column 0, so it still moves down.
    let start = if c.col < cx.term.region.left {
        0
    } else {
        cx.term.region.left
    };
    if c.col == start {
        return;
    }
    cursor::carriage_return(cx.term);
    scroll::index(cx);
}

fn row_mark(line: Option<PromptLine>) -> RowPrompt {
    match line {
        None | Some(PromptLine::Initial | PromptLine::Right) => RowPrompt::Prompt,
        Some(PromptLine::Continuation | PromptLine::Secondary) => RowPrompt::Continuation,
    }
}

/// Prompt content: the pen writes prompt cells, the cursor row is marked, and `prompt_seen` is set.
fn mark_prompt(cx: &mut Ctx<'_>, line: Option<PromptLine>) {
    let st = cx.term.screen_state_mut();
    st.prompt_seen = true;
    st.pen.semantic = Semantic::Prompt;
    st.pen.semantic_clear_eol = false;
    let row = st.cursor.row;
    let flags = cx
        .screen
        .grid()
        .row_flags(row)
        .with_semantic_prompt(row_mark(line));
    cx.screen.grid_mut().set_row_flags(row, flags);
}

/// OSC 133, following the reference terminal's rules for each letter.
pub(crate) fn prompt(cx: &mut Ctx<'_>, mark: PromptMark<'_>) {
    match mark.kind {
        PromptKind::FreshLine => fresh_line(cx),
        PromptKind::PromptStart | PromptKind::NewCommand => {
            fresh_line(cx);
            mark_prompt(cx, mark.prompt_line);
            if let Some(redraw) = mark.redraw {
                cx.term.shell_redraws_prompt = redraw;
            }
        }
        PromptKind::PromptText => mark_prompt(cx, mark.prompt_line),
        PromptKind::InputStart | PromptKind::InputToEol => {
            let st = cx.term.screen_state_mut();
            st.prompt_seen = true;
            st.pen.semantic = Semantic::Input;
            st.pen.semantic_clear_eol = mark.kind == PromptKind::InputToEol;
        }
        PromptKind::OutputStart => {
            let st = cx.term.screen_state_mut();
            st.pen.semantic = Semantic::Output;
            st.pen.semantic_clear_eol = false;
            let (row, col) = (st.cursor.row, st.cursor.col);
            let flags = cx.screen.grid().row_flags(row);
            if col == 0 && flags.semantic_prompt() != RowPrompt::None {
                let cleared = flags.with_semantic_prompt(RowPrompt::None);
                cx.screen.grid_mut().set_row_flags(row, cleared);
            }
        }
        PromptKind::CommandEnd => {
            let st = cx.term.screen_state_mut();
            st.pen.semantic = Semantic::Output;
            st.pen.semantic_clear_eol = false;
        }
    }
}
