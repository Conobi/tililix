//! Session persistence for Tililix.
//!
//! Serializes and deserializes session layouts (pane trees, working
//! directories, scroll positions) to JSON. Handles autosave on layout
//! changes and restore on application startup.
