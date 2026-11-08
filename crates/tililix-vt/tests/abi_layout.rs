//! Layout checks of `src/ffi.rs` against the ABI manifest upstream publishes
//! at the pinned tag. A separate test target from `abi_source`, so a type the
//! port has not written yet fails this one to compile while the source checks
//! still run.
//!
//! Only `x86_64-unknown-linux-gnu` has a manifest, and it is the only target
//! Tililix builds.
#![cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
#![allow(dead_code)]

#[path = "abi/consts.rs"]
mod consts;
#[path = "abi/layout.rs"]
mod layout;
#[path = "abi/manifest.rs"]
mod manifest;
#[path = "abi/rustsrc.rs"]
mod rustsrc;
