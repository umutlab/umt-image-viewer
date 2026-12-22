//! UMT Image Viewer: a small, fast photo viewer built directly on Windows components.
//!
//! Every picture on screen is a pure function of a file path and a list of edits.
//! Worker threads compute it; the window thread only draws.

pub mod app;
pub mod codec;
pub mod dialogs;
pub mod error;
pub mod folder;
pub mod geom;
pub mod i18n;
pub mod loader;
pub mod pixels;
pub mod render;
pub mod save;
pub mod shell;
pub mod ui;
