//! Every cell attribute survives freezing: styles, links, marks, clusters and wide cells, over
//! wrapped lines that cross batch boundaries and mix fast-path and slow-path rows.

use proptest::prelude::*;
use tililix_engine::storage::wrap::Wrapped;
use tililix_engine::storage::{
    Attrs, Cell, CellAttrs, Color, Fill, FreezeLimits, FrozenLine, Region, RowFlags, Screen,
    ScreenKey, Semantic, Size, Style, StyleId, TableBudgets, Tables, Wide,
};
use tililix_engine::unicode::WidthMode;

/// What one expected cell looks like after a freeze.
#[derive(Clone, PartialEq, Debug)]
struct Want {
    text: String,
    cells: u32,
    style: Style,
    link: Option<(Option<String>, String)>,
    semantic: Semantic,
}

#[derive(Clone, Debug)]
enum CellSpec {
    Skip,
    Ascii(u8, u8),
    Blank(u8),
    Wide(u8),
    Cluster(u8),
    Marked(u8),
}

#[derive(Clone, Debug)]
struct RowSpec {
    simple: Option<(u8, u8, u8)>,
    cells: Vec<CellSpec>,
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint bans.
#[allow(clippy::disallowed_types)]
fn cell_spec() -> impl Strategy<Value = CellSpec> {
    prop_oneof![
        2 => Just(CellSpec::Skip),
        4 => (b'a'..=b'z', 0_u8..6).prop_map(|(c, s)| CellSpec::Ascii(c, s)),
        2 => (0_u8..6).prop_map(CellSpec::Blank),
        1 => (0_u8..6).prop_map(CellSpec::Wide),
        1 => (0_u8..6).prop_map(CellSpec::Cluster),
        1 => (0_u8..3).prop_map(CellSpec::Marked),
    ]
}

fn row_spec() -> impl Strategy<Value = RowSpec> {
    (
        prop::option::of((b'a'..=b'z', 0_u8..6, 0_u8..8)),
        prop::collection::vec(cell_spec(), 0..8),
    )
        .prop_map(|(simple, cells)| RowSpec { simple, cells })
}

fn styles(t: &mut Tables) -> Vec<StyleId> {
    let link_a = t
        .intern_link(Some("k"), "https://a.example/")
        .expect("link");
    let link_b = t.intern_link(None, "https://b.example/").expect("link");
    let red = Style {
        fg: Color::Palette(1),
        ..Style::default()
    };
    let rich = Style {
        fg: Color::Rgb(1, 2, 3),
        bg: Color::Palette(4),
        underline_color: Color::Rgb(9, 8, 7),
        attrs: Attrs::default().with_bold(true).with_italic(true),
        ..Style::default()
    };
    vec![
        StyleId::DEFAULT,
        t.intern_style(red),
        t.intern_style(rich),
        t.intern_style(Style {
            link: link_a,
            ..Style::default()
        }),
        t.intern_style(Style {
            link: link_b,
            ..red
        }),
        t.intern_style(Style {
            bg: Color::Palette(2),
            ..Style::default()
        }),
    ]
}

fn semantic(n: u8) -> Semantic {
    match n {
        0 => Semantic::None,
        1 => Semantic::Prompt,
        _ => Semantic::Output,
    }
}

fn write_row(s: &mut Screen, t: &mut Tables, ids: &[StyleId], r: u16, spec: &RowSpec, cols: u16) {
    if let Some((ch, st, len)) = spec.simple {
        let len = usize::from(len).min(usize::from(cols));
        let text = vec![ch; len];
        s.grid_mut()
            .put_ascii(r, 0, &text, ids[usize::from(st)], CellAttrs::NONE);
        return;
    }
    let mut col = 0_u16;
    for c in &spec.cells {
        if col >= cols {
            break;
        }
        let none = CellAttrs::NONE;
        match *c {
            CellSpec::Skip => {}
            CellSpec::Ascii(ch, st) => {
                let _ = s
                    .grid_mut()
                    .put(r, col, char::from(ch), 1, ids[usize::from(st)], none);
            }
            CellSpec::Blank(st) => {
                let _ = s.grid_mut().put(r, col, ' ', 1, ids[usize::from(st)], none);
            }
            CellSpec::Wide(st) => {
                if col + 2 < cols {
                    let _ = s
                        .grid_mut()
                        .put(r, col, '\u{4E16}', 2, ids[usize::from(st)], none);
                    col += 1;
                }
            }
            CellSpec::Cluster(st) => {
                let _ =
                    s.grid_mut()
                        .put_cluster(t, r, col, "e\u{301}", 1, ids[usize::from(st)], none);
            }
            CellSpec::Marked(m) => {
                let attrs = CellAttrs {
                    protected: m == 2,
                    semantic: semantic(m),
                };
                let _ = s.grid_mut().put(r, col, '$', 1, StyleId::DEFAULT, attrs);
            }
        }
        col += 1;
    }
}

fn trimmable(c: &Cell) -> bool {
    c.style() == StyleId::DEFAULT
        && c.semantic() == Semantic::None
        && match c.wide() {
            Wide::Narrow => c.cluster_index().is_none() && c.scalar().is_none_or(|x| x == ' '),
            Wide::SpacerHead => true,
            Wide::Wide | Wide::SpacerTail => false,
        }
}

fn expected_cell(c: &Cell, t: &Tables) -> Option<Want> {
    let (text, cells) = match c.wide() {
        Wide::SpacerTail | Wide::SpacerHead => return None,
        Wide::Wide => (c.scalar().map(String::from).unwrap_or_default(), 2),
        Wide::Narrow => match (c.scalar(), c.cluster_index()) {
            (Some(ch), _) => (String::from(ch), 1),
            (None, Some(i)) => (t.cluster(i).to_owned(), 1),
            (None, None) => (" ".to_owned(), 1),
        },
    };
    let style = t.style(c.style());
    let link = t
        .link(style.link)
        .map(|l| (l.id.map(str::to_owned), l.uri.to_owned()));
    Some(Want {
        text,
        cells,
        style: Style {
            link: tililix_engine::storage::LinkId::NONE,
            ..style
        },
        link,
        semantic: c.semantic(),
    })
}

/// Expected cells of each hard line, from the rows as the grid holds them.
fn model(s: &Screen, t: &Tables, lines: &[Vec<u16>]) -> Vec<Vec<Want>> {
    lines
        .iter()
        .map(|rows| {
            let mut out = Vec::new();
            for (n, &r) in rows.iter().enumerate() {
                let cells = s.grid().row_cells(r);
                let end = if n + 1 == rows.len() {
                    cells
                        .iter()
                        .rposition(|c| !trimmable(c))
                        .map_or(0, |i| i + 1)
                } else {
                    cells.len()
                };
                out.extend(cells.iter().take(end).filter_map(|c| expected_cell(c, t)));
            }
            out
        })
        .collect()
}

fn actual(l: &FrozenLine) -> Vec<Want> {
    let mut out = Vec::new();
    for seg in Wrapped::new(&l.text, WidthMode::Grapheme, u16::MAX) {
        let run = l.runs.iter().rev().find(|r| r.start <= seg.cell);
        out.push(Want {
            text: seg.text.to_owned(),
            cells: u32::from(seg.cells),
            style: run.map_or(Style::default(), |r| r.style),
            link: run
                .and_then(|r| r.link.as_ref())
                .map(|k| (k.id.clone(), k.uri.clone())),
            semantic: run.map_or(Semantic::None, |r| r.semantic),
        });
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Axes varied: 1..=3 hard lines of 1..=3 rows each (wrapped and continued), 3..=7 columns,
    /// six styles (default, colours, rich attributes, a link with an id, a link without),
    /// OSC 133 marks, protected cells, wide cells, clusters, styled blanks, gaps, SIMPLE rows in
    /// any style, and batch sizes 1, 2 and 64. Axes fixed: no spacer heads (a wide cell never
    /// sits in the last column), no resize, default codec. Catches: a style, link or mark
    /// attributed to the wrong cell, a run lost or carried across a row or batch boundary.
    #[test]
    fn every_attribute_survives_freezing(
        cols in 3_u16..=7,
        batch in prop::sample::select(vec![1_usize, 2, 64]),
        shape in prop::collection::vec(prop::collection::vec(row_spec(), 1..=3), 1..=3),
    ) {
        let total: usize = shape.iter().map(Vec::len).sum();
        let rows = u16::try_from(total + 1).unwrap();
        let mut s = Screen::new(ScreenKey::Primary, Size { rows, cols }).unwrap();
        let mut t = Tables::new(TableBudgets::default(), 5);
        s.frozen_mut().set_limits(FreezeLimits { batch_rows: batch, ..FreezeLimits::default() });
        let ids = styles(&mut t);
        let mut lines = Vec::new();
        let mut r = 0_u16;
        for line in &shape {
            let mut mine = Vec::new();
            for (n, spec) in line.iter().enumerate() {
                write_row(&mut s, &mut t, &ids, r, spec, cols);
                let f = RowFlags::EMPTY
                    .with_wrap(n + 1 < line.len())
                    .with_wrap_continuation(n > 0);
                s.grid_mut().set_row_flags(r, f);
                mine.push(r);
                r += 1;
            }
            lines.push(mine);
        }
        let want = model(&s, &t, &lines);
        let full = Region::full(s.size());
        s.scroll_up(&t, full, u16::try_from(total).unwrap(), Fill::BLANK);
        s.settle(&t);
        let f = s.frozen();
        let mut got = Vec::new();
        let mut id = f.first_line();
        while id < f.frozen_end() {
            got.push(actual(&f.line(id).unwrap().unwrap()));
            id = id.saturating_add(1);
        }
        prop_assert_eq!(got, want);
    }
}
