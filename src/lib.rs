//! shiori — a keyboard-first TUI reader for Obsidian vaults.
//!
//! The binary in `main.rs` is a thin shell around these modules; everything here
//! is usable from integration tests without a terminal.

pub mod app;
pub mod config;
pub mod editor;
pub mod images;
pub mod keys;
pub mod layout;
pub mod markdown;
pub mod plain;
pub mod render;
mod syntax;
pub mod theme;
pub mod util;
pub mod vault;
mod visual;
