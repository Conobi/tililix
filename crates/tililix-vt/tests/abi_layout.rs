//! Layout checks of `src/ffi.rs` against the ABI manifest upstream publishes
//! at the pinned tag. A separate test target from `abi_source`, so a type the
//! port has not written yet fails this one to compile while the source checks
//! still run.
//!
//! Only `x86_64-unknown-linux-gnu` has a manifest. On `aarch64-unknown-linux-gnu`
//! it stands in for the layouts because the `runtime` test checks that the
//! library built for that target reports exactly the same types.
#![cfg(all(
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_os = "linux",
    target_env = "gnu"
))]
#![allow(dead_code)]

#[path = "abi/consts.rs"]
mod consts;
#[path = "abi/layout.rs"]
mod layout;
#[path = "abi/manifest.rs"]
mod manifest;
#[path = "abi/runtime.rs"]
mod runtime;
#[path = "abi/rustsrc.rs"]
mod rustsrc;
