//! Source-level checks of `src/ffi.rs` against upstream's headers, symbol
//! list and ABI manifest: typed keys, C-evaluated macros, prototypes and
//! callbacks. See `abi_layout` for the struct layouts.
#![cfg(all(
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_os = "linux",
    target_env = "gnu"
))]
#![allow(dead_code)]

#[path = "abi/consts.rs"]
mod consts;
#[path = "abi/ctypes.rs"]
mod ctypes;
#[path = "abi/keys.rs"]
mod keys;
#[path = "abi/manifest.rs"]
mod manifest;
#[path = "abi/probe.rs"]
mod probe;
#[path = "abi/prototypes.rs"]
mod prototypes;
#[path = "abi/rustsrc.rs"]
mod rustsrc;
