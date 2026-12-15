//! `tililix-conformance`: the differential harness that compares the libghostty-vt
//! oracle with `tililix-engine`.
//!
//! This crate only proves the workspace layout for now; the subjects, corpora and
//! comparison arrive with the harness plan.
#![forbid(unsafe_code)]

/// Type names of one type from each subject crate, resolved through the path
/// dependencies: the oracle's `Terminal` and the engine's `sync::Mutex`.
pub fn subject_types() -> (&'static str, &'static str) {
    (
        std::any::type_name::<tililix_vt::Terminal>(),
        std::any::type_name::<tililix_engine::sync::Mutex<u8>>(),
    )
}
