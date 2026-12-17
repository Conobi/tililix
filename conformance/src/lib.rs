//! `tililix-conformance`: the differential harness that compares the libghostty-vt oracle
//! with `tililix-engine`.
//!
//! Every comparison is generic over [`subject::Subject`], so the runner, the probes, the
//! seeded defects and the esctest pump written against the oracle serve the engine unchanged.
#![forbid(unsafe_code)]
// `Subject::resize` returns `Result<(), ()>`: the signature the behaviour contract fixes.
#![allow(clippy::result_unit_err)]

pub mod checksum_rect;
pub mod cli;
pub mod compare;
pub mod corpus;
pub mod coverage;
pub mod ddmin;
pub mod diff;
pub mod differential;
pub mod divergence;
pub mod dump;
pub mod dump_graphics;
pub mod engine;
pub mod esctest;
pub mod esctest_runs;
pub mod expected;
pub mod fetch;
pub mod gate;
pub mod grammar;
pub mod intercept;
pub mod mutant;
pub mod oracle;
pub mod probe;
pub mod resize_matrix;
pub mod runner;
pub mod scanner;
pub mod scratch;
pub mod shapes;
pub mod speed;
pub mod subject;
pub mod types;

/// Type names of one type from each subject crate, resolved through the path
/// dependencies: the oracle's `Terminal` and the engine's `sync::Mutex`.
pub fn subject_types() -> (&'static str, &'static str) {
    (
        std::any::type_name::<tililix_vt::Terminal>(),
        std::any::type_name::<tililix_engine::sync::Mutex<u8>>(),
    )
}
