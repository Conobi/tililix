//! Any schedule of writes, scrolls, settles, maintains, resizes, truncates and snapshots stores the lines that
//! freezing every row at once stores.

mod batch_support;
use batch_support::*;
use proptest::prelude::*;
use tililix_engine::storage::batch::MaintainBudget;
use tililix_engine::storage::{
    Color, FreezeLimits, FrozenLine, HistorySnapshot, LineId, PromptRedraw, ResizeOpts, RowFlags,
    Screen, Size, Style, Tables,
};

#[derive(Clone, Debug)]
enum Op {
    Put { row: u16, text: String },
    Styled { row: u16 },
    Wide { row: u16 },
    Flags { row: u16, wrap: bool, cont: bool },
    Scroll(u16),
    Settle,
    Maintain { busy: bool, compress: u32 },
    FreezePending,
    Resize { rows: u16, cols: u16 },
    TruncateTail { back: u8 },
    Snapshot,
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint bans.
#[allow(clippy::disallowed_types)]
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (0_u16..8, "[a-d ]{1,8}").prop_map(|(row, text)| Op::Put { row, text }),
        2 => (0_u16..8).prop_map(|row| Op::Styled { row }),
        2 => (0_u16..8).prop_map(|row| Op::Wide { row }),
        2 => (0_u16..8, any::<bool>(), any::<bool>()).prop_map(|(row, wrap, cont)| Op::Flags { row, wrap, cont }),
        6 => (1_u16..8).prop_map(Op::Scroll),
        1 => Just(Op::Settle),
        3 => (any::<bool>(), prop_oneof![Just(0_u32), Just(1), Just(1 << 20)])
            .prop_map(|(busy, compress)| Op::Maintain { busy, compress }),
        1 => Just(Op::FreezePending),
        1 => (2_u16..7, 6_u16..=10).prop_map(|(rows, cols)| Op::Resize { rows, cols }),
        1 => (0_u8..6).prop_map(|back| Op::TruncateTail { back }),
        2 => Just(Op::Snapshot),
    ]
}

/// A snapshot with what it read when it was taken, line by line.
struct Held {
    snap: HistorySnapshot,
    read: Vec<(LineId, String)>,
}

struct Run {
    s: Screen,
    t: Tables,
    held: Vec<Held>,
    subject: bool,
}

/// The reference freezes every row at once and encodes it in the open tail; the subject uses the product limits
/// with a small batch so staging, raw sealing and `maintain` all take part.
fn limits(subject: bool) -> FreezeLimits {
    if subject {
        FreezeLimits {
            batch_rows: 3,
            compress_at_seal: false,
            seal_lines: 2,
            ..FreezeLimits::default()
        }
    } else {
        FreezeLimits {
            batch_rows: 1,
            compress_at_seal: true,
            max_staged_bytes: 0,
            use_simple_flag: false,
            seal_lines: 2,
            ..FreezeLimits::default()
        }
    }
}

fn start(subject: bool) -> Run {
    let (mut s, t) = world(4, 8);
    s.frozen_mut().set_limits(limits(subject));
    Run {
        s,
        t,
        held: Vec::new(),
        subject,
    }
}

fn id_at(raw: u64) -> LineId {
    LineId::ORIGIN.saturating_add(raw.saturating_sub(LineId::ORIGIN.get()))
}

fn read_all(snap: &HistorySnapshot) -> Vec<(LineId, String)> {
    (snap.first_line().get()..snap.sealed_end().get())
        .map(|raw| (id_at(raw), format!("{:?}", snap.line(id_at(raw)))))
        .collect()
}

impl Run {
    fn apply(&mut self, o: &Op) {
        let rows = self.s.size().rows;
        match o {
            Op::Put { row, text } => put(&mut self.s, row % rows, text),
            Op::Styled { row } => {
                let st = self.t.intern_style(Style {
                    bg: Color::Palette(2),
                    ..Style::default()
                });
                self.s.grid_mut().put_ascii(row % rows, 0, b"sty", st, NONE);
            }
            Op::Wide { row } => {
                let _ = self.s.grid_mut().put(row % rows, 0, '世', 2, D, NONE);
            }
            Op::Flags { row, wrap, cont } => {
                let f = RowFlags::EMPTY
                    .with_wrap(*wrap)
                    .with_wrap_continuation(*cont);
                self.s.grid_mut().set_row_flags(row % rows, f);
            }
            Op::Scroll(n) => scroll(&mut self.s, &self.t, (*n).min(rows)),
            Op::Settle => {
                self.s.settle(&self.t);
            }
            Op::Maintain { busy, compress } => {
                if self.subject {
                    let budget = MaintainBudget {
                        fed_bytes: if *busy { 1_000 } else { 0 },
                        compress_bytes: *compress,
                        width_scan_bytes: 0,
                    };
                    let _ = self.s.maintain(&self.t, budget);
                }
            }
            Op::FreezePending => {
                self.s.freeze_batch(usize::MAX, &self.t);
            }
            Op::Resize { rows, cols } => {
                let opts = ResizeOpts {
                    reflow: true,
                    pull_history: true,
                    prompt: PromptRedraw::None,
                };
                let _ = self.s.resize(
                    &mut self.t,
                    Size {
                        rows: *rows,
                        cols: *cols,
                    },
                    opts,
                    &mut [],
                );
            }
            Op::TruncateTail { back } => {
                self.s.settle(&self.t);
                let end = self.s.frozen().frozen_end().get();
                let _ = self
                    .s
                    .truncate_tail(id_at(end.saturating_sub(u64::from(*back))), false);
            }
            Op::Snapshot => {
                if self.subject {
                    let snap = self.s.history();
                    let read = read_all(&snap);
                    if self.held.len() == 2 {
                        self.held.remove(0);
                    }
                    self.held.push(Held { snap, read });
                }
            }
        }
    }

    /// The store and grid invariants (the history ones are compared between the two runs instead).
    fn healthy(&self) -> Result<(), String> {
        self.s
            .frozen()
            .check()
            .map_err(|e| format!("frozen: {e}"))?;
        self.s
            .grid()
            .validate(&self.t)
            .map_err(|e| format!("grid: {e:?}"))
    }

    fn stored(&self) -> (Vec<FrozenLine>, LineId, LineId) {
        (
            lines(&self.s),
            self.s.first_live_line(),
            self.s.frozen().frozen_end(),
        )
    }
}

fn schedule(ops: &[Op]) -> Result<(), String> {
    let (mut sub, mut refr) = (start(true), start(false));
    for o in ops {
        sub.apply(o);
        refr.apply(o);
        let settled = matches!(o, Op::Settle | Op::Resize { .. } | Op::TruncateTail { .. });
        sub.healthy()
            .map_err(|e| format!("subject after {o:?}: {e}"))?;
        refr.healthy()
            .map_err(|e| format!("reference after {o:?}: {e}"))?;
        // The history invariants may fail after a resize of a wrapped row on the reference too: the subject must
        // only fail where the reference fails, with the same message.
        if settled && sub.s.check_history() != refr.s.check_history() {
            return Err(format!("history checks differ after {o:?}"));
        }
        if settled && sub.stored() != refr.stored() {
            return Err(format!("stored lines differ after {o:?}"));
        }
    }
    sub.apply(&Op::Settle);
    refr.apply(&Op::Settle);
    if sub.stored() != refr.stored() {
        return Err("stored lines differ at the end".into());
    }
    for h in &sub.held {
        if read_all(&h.snap) != h.read {
            return Err("a held snapshot reads different lines than when it was taken".into());
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Axes varied: 60 operations of eleven kinds over a 4x8 grid that resizes to 2..=6 rows by 6..=10 columns,
    /// batch size 3 against 1, stage on against off, raw against packed sealing, busy and idle maintains with a
    /// zero, tiny and large compress budget, up to two held snapshots. Axes fixed: lowercase text, one style, one
    /// wide scalar. Catches: a stage line lost or reordered across a resize, truncate or maintain, a seal that
    /// leaves a line out, a compressed block that reads differently, a snapshot that sees later writes.
    #[test]
    fn any_schedule_stores_what_per_row_freezing_stores(ops in prop::collection::vec(op(), 0..60)) {
        prop_assert_eq!(schedule(&ops), Ok(()));
    }
}

#[test]
fn resize_between_staged_lines_and_a_maintain() {
    let ops = [
        Op::Put {
            row: 0,
            text: "aaa".into(),
        },
        Op::Scroll(1),
        Op::Put {
            row: 0,
            text: "bbb".into(),
        },
        Op::Scroll(1),
        Op::Put {
            row: 0,
            text: "ccc".into(),
        },
        Op::Scroll(3),
        Op::Resize { rows: 5, cols: 8 },
        Op::Maintain {
            busy: false,
            compress: 0,
        },
        Op::Resize { rows: 4, cols: 8 },
        Op::Settle,
    ];
    assert_eq!(schedule(&ops), Ok(()));
    let mut r = start(true);
    for o in &ops[..4] {
        r.apply(o);
    }
    assert!(
        r.s.frozen().staged_lines() > 0 || r.s.pending_len() > 0,
        "the case really holds unencoded rows"
    );
}
