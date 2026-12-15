//! With `kernel-trace`, the production tables reach the sweep kernel.
#![cfg(feature = "kernel-trace")]

use tililix_engine::storage::kernels::trace::{calls, reset, Kernel};
use tililix_engine::storage::{Color, Style, StyleBudget, TableBudgets, Tables};

#[test]
fn a_sweep_calls_the_sweep_kernel_once_per_table() {
    reset();
    let mut t = Tables::new(
        TableBudgets {
            styles: StyleBudget { max_ids: 2 },
            ..TableBudgets::default()
        },
        1,
    );
    let _ = t.intern_style(Style {
        fg: Color::Palette(1),
        ..Default::default()
    });
    let _ = t.intern_style(Style {
        fg: Color::Palette(2),
        ..Default::default()
    });
    assert!(t.sweep_due());
    assert_eq!(calls(Kernel::SweepPlan), 0);
    let marks = t.marks();
    let _ = t.sweep(&marks);
    assert_eq!(
        calls(Kernel::SweepPlan),
        3,
        "styles, links and clusters each ask the kernel"
    );
}
