//! PTY spawn and async I/O for Tililix.
//!
//! Handles shell process spawning via forkpty, asynchronous read/write
//! loops using tokio, and terminal resize via TIOCSWINSZ ioctl. No
//! terminal emulation or GTK code lives here.
