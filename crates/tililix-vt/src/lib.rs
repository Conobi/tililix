//! Safe Rust wrapper over libghostty-vt (Ghostty's VT engine).
//!
//! Provides Terminal, Screen, Cell, and Input types that wrap the
//! libghostty-vt C API behind a safe Rust interface. All unsafe FFI
//! is isolated in the private `ffi` module.
