//! Box drawing U+2500–U+257F with Ghostty's geometry: straight arms as whole-px boxes, dashes
//! that tile, and arcs and diagonals stroked past the cell edges so they join their neighbours.

use super::canvas::{Canvas, FULL};
use super::SpriteCell;

/// Style of one arm, from a cell edge to the centre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Empty,
    Light,
    Heavy,
    Double,
}

/// The four arms of a straight-arm character.
#[derive(Debug, Clone, Copy)]
struct Lines {
    up: Style,
    right: Style,
    down: Style,
    left: Style,
}

/// Draws box character `c` over the whole span.
pub(super) fn draw(c: char, cell: &SpriteCell, canvas: &Canvas) -> Result<(), cairo::Error> {
    if let Some(lines) = arms(c) {
        return lines_char(cell, canvas, lines);
    }
    let (light, heavy) = (cell.light, 2 * cell.light);
    let wide_gap = light.max(4);
    match c {
        '┄' => dash_horizontal(cell, canvas, 3, light, wide_gap),
        '┅' => dash_horizontal(cell, canvas, 3, heavy, wide_gap),
        '┆' => dash_vertical(cell, canvas, 3, light, wide_gap),
        '┇' => dash_vertical(cell, canvas, 3, heavy, wide_gap),
        '┈' => dash_horizontal(cell, canvas, 4, light, wide_gap),
        '┉' => dash_horizontal(cell, canvas, 4, heavy, wide_gap),
        '┊' => dash_vertical(cell, canvas, 4, light, wide_gap),
        '┋' => dash_vertical(cell, canvas, 4, heavy, wide_gap),
        '╌' => dash_horizontal(cell, canvas, 2, light, light),
        '╍' => dash_horizontal(cell, canvas, 2, heavy, heavy),
        '╎' => dash_vertical(cell, canvas, 2, light, heavy),
        '╏' => dash_vertical(cell, canvas, 2, heavy, heavy),
        '╭' => arc(cell, canvas, Corner::BottomRight),
        '╮' => arc(cell, canvas, Corner::BottomLeft),
        '╯' => arc(cell, canvas, Corner::TopLeft),
        '╰' => arc(cell, canvas, Corner::TopRight),
        '╱' => diagonal(cell, canvas, false),
        '╲' => diagonal(cell, canvas, true),
        '╳' => diagonal(cell, canvas, false).and_then(|()| diagonal(cell, canvas, true)),
        _ => Ok(()),
    }
}

/// Arms (up, right, down, left) of the straight-arm characters; None for dashes, arcs and
/// diagonals.
fn arms(c: char) -> Option<Lines> {
    use Style::{Double as D, Empty as N, Heavy as H, Light as L};
    let l = |up, right, down, left| {
        Some(Lines {
            up,
            right,
            down,
            left,
        })
    };
    match c {
        '─' => l(N, L, N, L),
        '━' => l(N, H, N, H),
        '│' => l(L, N, L, N),
        '┃' => l(H, N, H, N),
        '┌' => l(N, L, L, N),
        '┍' => l(N, H, L, N),
        '┎' => l(N, L, H, N),
        '┏' => l(N, H, H, N),
        '┐' => l(N, N, L, L),
        '┑' => l(N, N, L, H),
        '┒' => l(N, N, H, L),
        '┓' => l(N, N, H, H),
        '└' => l(L, L, N, N),
        '┕' => l(L, H, N, N),
        '┖' => l(H, L, N, N),
        '┗' => l(H, H, N, N),
        '┘' => l(L, N, N, L),
        '┙' => l(L, N, N, H),
        '┚' => l(H, N, N, L),
        '┛' => l(H, N, N, H),
        '├' => l(L, L, L, N),
        '┝' => l(L, H, L, N),
        '┞' => l(H, L, L, N),
        '┟' => l(L, L, H, N),
        '┠' => l(H, L, H, N),
        '┡' => l(H, H, L, N),
        '┢' => l(L, H, H, N),
        '┣' => l(H, H, H, N),
        '┤' => l(L, N, L, L),
        '┥' => l(L, N, L, H),
        '┦' => l(H, N, L, L),
        '┧' => l(L, N, H, L),
        '┨' => l(H, N, H, L),
        '┩' => l(H, N, L, H),
        '┪' => l(L, N, H, H),
        '┫' => l(H, N, H, H),
        '┬' => l(N, L, L, L),
        '┭' => l(N, L, L, H),
        '┮' => l(N, H, L, L),
        '┯' => l(N, H, L, H),
        '┰' => l(N, L, H, L),
        '┱' => l(N, L, H, H),
        '┲' => l(N, H, H, L),
        '┳' => l(N, H, H, H),
        '┴' => l(L, L, N, L),
        '┵' => l(L, L, N, H),
        '┶' => l(L, H, N, L),
        '┷' => l(L, H, N, H),
        '┸' => l(H, L, N, L),
        '┹' => l(H, L, N, H),
        '┺' => l(H, H, N, L),
        '┻' => l(H, H, N, H),
        '┼' => l(L, L, L, L),
        '┽' => l(L, L, L, H),
        '┾' => l(L, H, L, L),
        '┿' => l(L, H, L, H),
        '╀' => l(H, L, L, L),
        '╁' => l(L, L, H, L),
        '╂' => l(H, L, H, L),
        '╃' => l(H, L, L, H),
        '╄' => l(H, H, L, L),
        '╅' => l(L, L, H, H),
        '╆' => l(L, H, H, L),
        '╇' => l(H, H, L, H),
        '╈' => l(L, H, H, H),
        '╉' => l(H, L, H, H),
        '╊' => l(H, H, H, L),
        '╋' => l(H, H, H, H),
        '═' => l(N, D, N, D),
        '║' => l(D, N, D, N),
        '╒' => l(N, D, L, N),
        '╓' => l(N, L, D, N),
        '╔' => l(N, D, D, N),
        '╕' => l(N, N, L, D),
        '╖' => l(N, N, D, L),
        '╗' => l(N, N, D, D),
        '╘' => l(L, D, N, N),
        '╙' => l(D, L, N, N),
        '╚' => l(D, D, N, N),
        '╛' => l(L, N, N, D),
        '╜' => l(D, N, N, L),
        '╝' => l(D, N, N, D),
        '╞' => l(L, D, L, N),
        '╟' => l(D, L, D, N),
        '╠' => l(D, D, D, N),
        '╡' => l(L, N, L, D),
        '╢' => l(D, N, D, L),
        '╣' => l(D, N, D, D),
        '╤' => l(N, D, L, D),
        '╥' => l(N, L, D, L),
        '╦' => l(N, D, D, D),
        '╧' => l(L, D, N, D),
        '╨' => l(D, L, N, L),
        '╩' => l(D, D, N, D),
        '╪' => l(L, D, L, D),
        '╫' => l(D, L, D, L),
        '╬' => l(D, D, D, D),
        '╴' => l(N, N, N, L),
        '╵' => l(L, N, N, N),
        '╶' => l(N, L, N, N),
        '╷' => l(N, N, L, N),
        '╸' => l(N, N, N, H),
        '╹' => l(H, N, N, N),
        '╺' => l(N, H, N, N),
        '╻' => l(N, N, H, N),
        '╼' => l(N, H, N, L),
        '╽' => l(L, N, H, N),
        '╾' => l(N, L, N, H),
        '╿' => l(H, N, L, N),
        _ => None,
    }
}

/// Ghostty's `linesChar`: each arm is a box from its edge to the centre, centred on the
/// light/heavy/double band. Where arms cross, the stem stops at the far side of the
/// crossing stroke, or short of it when doubles have to stay open.
fn lines_char(cell: &SpriteCell, canvas: &Canvas, lines: Lines) -> Result<(), cairo::Error> {
    use Style::{Double, Empty, Heavy, Light};
    let (w, h) = (cell.width, cell.height);
    let (light, heavy) = (cell.light, 2 * cell.light);

    let h_light_top = (h - light).max(0) / 2;
    let h_light_bottom = h_light_top + light;
    let h_heavy_top = (h - heavy).max(0) / 2;
    let h_heavy_bottom = h_heavy_top + heavy;
    let h_double_top = (h_light_top - light).max(0);
    let h_double_bottom = h_light_bottom + light;

    let v_light_left = (w - light).max(0) / 2;
    let v_light_right = v_light_left + light;
    let v_heavy_left = (w - heavy).max(0) / 2;
    let v_heavy_right = v_heavy_left + heavy;
    let v_double_left = (v_light_left - light).max(0);
    let v_double_right = v_light_right + light;

    let up_bottom = if lines.left == Heavy || lines.right == Heavy {
        h_heavy_bottom
    } else if lines.left != lines.right || lines.down == lines.up {
        if lines.left == Double || lines.right == Double {
            h_double_bottom
        } else {
            h_light_bottom
        }
    } else if lines.left == Empty && lines.right == Empty {
        h_light_bottom
    } else {
        h_light_top
    };
    let down_top = if lines.left == Heavy || lines.right == Heavy {
        h_heavy_top
    } else if lines.left != lines.right || lines.up == lines.down {
        if lines.left == Double || lines.right == Double {
            h_double_top
        } else {
            h_light_top
        }
    } else if lines.left == Empty && lines.right == Empty {
        h_light_top
    } else {
        h_light_bottom
    };
    let left_right = if lines.up == Heavy || lines.down == Heavy {
        v_heavy_right
    } else if lines.up != lines.down || lines.left == lines.right {
        if lines.up == Double || lines.down == Double {
            v_double_right
        } else {
            v_light_right
        }
    } else if lines.up == Empty && lines.down == Empty {
        v_light_right
    } else {
        v_light_left
    };
    let right_left = if lines.up == Heavy || lines.down == Heavy {
        v_heavy_left
    } else if lines.up != lines.down || lines.right == lines.left {
        if lines.up == Double || lines.down == Double {
            v_double_left
        } else {
            v_light_left
        }
    } else if lines.up == Empty && lines.down == Empty {
        v_light_left
    } else {
        v_light_right
    };

    match lines.up {
        Empty => {}
        Light => canvas.fill_box(v_light_left, 0, v_light_right, up_bottom, FULL)?,
        Heavy => canvas.fill_box(v_heavy_left, 0, v_heavy_right, up_bottom, FULL)?,
        Double => {
            let left_bottom = if lines.left == Double {
                h_light_top
            } else {
                up_bottom
            };
            let right_bottom = if lines.right == Double {
                h_light_top
            } else {
                up_bottom
            };
            canvas.fill_box(v_double_left, 0, v_light_left, left_bottom, FULL)?;
            canvas.fill_box(v_light_right, 0, v_double_right, right_bottom, FULL)?;
        }
    }
    match lines.right {
        Empty => {}
        Light => canvas.fill_box(right_left, h_light_top, w, h_light_bottom, FULL)?,
        Heavy => canvas.fill_box(right_left, h_heavy_top, w, h_heavy_bottom, FULL)?,
        Double => {
            let top_left = if lines.up == Double {
                v_light_right
            } else {
                right_left
            };
            let bottom_left = if lines.down == Double {
                v_light_right
            } else {
                right_left
            };
            canvas.fill_box(top_left, h_double_top, w, h_light_top, FULL)?;
            canvas.fill_box(bottom_left, h_light_bottom, w, h_double_bottom, FULL)?;
        }
    }
    match lines.down {
        Empty => {}
        Light => canvas.fill_box(v_light_left, down_top, v_light_right, h, FULL)?,
        Heavy => canvas.fill_box(v_heavy_left, down_top, v_heavy_right, h, FULL)?,
        Double => {
            let left_top = if lines.left == Double {
                h_light_bottom
            } else {
                down_top
            };
            let right_top = if lines.right == Double {
                h_light_bottom
            } else {
                down_top
            };
            canvas.fill_box(v_double_left, left_top, v_light_left, h, FULL)?;
            canvas.fill_box(v_light_right, right_top, v_double_right, h, FULL)?;
        }
    }
    match lines.left {
        Empty => {}
        Light => canvas.fill_box(0, h_light_top, left_right, h_light_bottom, FULL)?,
        Heavy => canvas.fill_box(0, h_heavy_top, left_right, h_heavy_bottom, FULL)?,
        Double => {
            let top_right = if lines.up == Double {
                v_light_left
            } else {
                left_right
            };
            let bottom_right = if lines.down == Double {
                v_light_left
            } else {
                left_right
            };
            canvas.fill_box(0, h_double_top, top_right, h_light_top, FULL)?;
            canvas.fill_box(0, h_light_bottom, bottom_right, h_double_bottom, FULL)?;
        }
    }
    Ok(())
}

/// Ghostty's horizontal dashes: `count` dashes `thick` px tall. Gaps are at most
/// `desired_gap` and never more than half the cell. The line starts half a gap in, so
/// repeated cells keep one gap size. Leftover px widen the first dashes. A cell too narrow
/// for the dashes gets a solid light line.
fn dash_horizontal(
    cell: &SpriteCell,
    canvas: &Canvas,
    count: i32,
    thick: i32,
    desired_gap: i32,
) -> Result<(), cairo::Error> {
    let (w, h) = (cell.width, cell.height);
    if w < 2 * count {
        let y = (h - cell.light).max(0) / 2;
        return canvas.fill_box(0, y, w, y + cell.light, FULL);
    }
    let gap = desired_gap.min(w / (2 * count));
    let total = w - count * gap;
    let (dash, mut extra) = (total / count, total % count);
    let y = (h - thick).max(0) / 2;
    let mut x = gap / 2;
    for _ in 0..count {
        let mut x1 = x + dash;
        if extra > 0 {
            extra -= 1;
            x1 += 1;
        }
        canvas.fill_box(x, y, x1, y + thick, FULL)?;
        x = x1 + gap;
    }
    Ok(())
}

/// Ghostty's vertical dashes: like the horizontal ones, but the line starts at the cell top
/// and ends on a whole gap, so it joins solid characters above without a half gap.
fn dash_vertical(
    cell: &SpriteCell,
    canvas: &Canvas,
    count: i32,
    thick: i32,
    desired_gap: i32,
) -> Result<(), cairo::Error> {
    let (w, h) = (cell.width, cell.height);
    if h < 2 * count {
        let x = (w - cell.light).max(0) / 2;
        return canvas.fill_box(x, 0, x + cell.light, h, FULL);
    }
    let gap = desired_gap.min(h / (2 * count));
    let total = h - count * gap;
    let (dash, mut extra) = (total / count, total % count);
    let x = (w - thick).max(0) / 2;
    let mut y = 0;
    for _ in 0..count {
        let mut y1 = y + dash;
        if extra > 0 {
            extra -= 1;
            y1 += 1;
        }
        canvas.fill_box(x, y, x + thick, y1, FULL)?;
        y = y1 + gap;
    }
    Ok(())
}

/// The quadrant an arc bends through, e.g. ╭ is `BottomRight` (arms down and right).
#[derive(Debug, Clone, Copy)]
enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Ghostty's rounded corner. It runs straight from one edge to a radius off the centre, then
/// a cubic to the other axis, then straight to that edge. It is centred on the light bands,
/// so its ends match `─` and `│`.
fn arc(cell: &SpriteCell, canvas: &Canvas, corner: Corner) -> Result<(), cairo::Error> {
    use Corner::{BottomLeft, BottomRight, TopLeft, TopRight};
    let t = cell.light;
    let (w, h, tf) = (f64::from(cell.width), f64::from(cell.height), f64::from(t));
    let cx = f64::from((cell.width - t).max(0) / 2) + tf / 2.0;
    let cy = f64::from((cell.height - t).max(0) / 2) + tf / 2.0;
    let r = w.min(h) / 2.0;
    let s = 0.25;
    let (edge_y, dy) = match corner {
        TopLeft | TopRight => (0.0, -1.0),
        BottomLeft | BottomRight => (h, 1.0),
    };
    let (edge_x, dx) = match corner {
        TopLeft | BottomLeft => (0.0, -1.0),
        TopRight | BottomRight => (w, 1.0),
    };
    canvas.stroke(tf, |ctx| {
        ctx.move_to(cx, edge_y);
        ctx.line_to(cx, cy + dy * r);
        ctx.curve_to(cx, cy + dy * s * r, cx + dx * s * r, cy, cx + dx * r, cy);
        ctx.line_to(edge_x, cy);
    })
}

/// Ghostty's light diagonal, corner to corner. The stroke overshoots both corners by half a
/// px along its slope and is clipped at the cell, so it meets the diagonal neighbour at full
/// width. `descending` = ╲ (top-left to bottom-right), else ╱.
fn diagonal(cell: &SpriteCell, canvas: &Canvas, descending: bool) -> Result<(), cairo::Error> {
    let (w, h) = (f64::from(cell.width), f64::from(cell.height));
    let (sx, sy) = ((w / h).min(1.0), (h / w).min(1.0));
    let (start_y, end_y) = if descending {
        (-0.5 * sy, h + 0.5 * sy)
    } else {
        (h + 0.5 * sy, -0.5 * sy)
    };
    canvas.stroke(f64::from(cell.light), |ctx| {
        ctx.move_to(-0.5 * sx, start_y);
        ctx.line_to(w + 0.5 * sx, end_y);
    })
}
