//! Render-backend shim.
//!
//! The rich-text editor primitives (and the app mount, in `main.rs`) come from
//! `rinch-web` (browser DOM) on the web target and from `rinch` (the native
//! winit/wgpu shell) on desktop. App code imports the editor types from here so it
//! stays backend-agnostic; only this module and the entry point in `main.rs` know
//! which backend is active.

#[cfg(target_arch = "wasm32")]
pub use rinch_web::{Editor, EditorHandle, ScrollAlign, create_editor_with_schema};

#[cfg(not(target_arch = "wasm32"))]
pub use rinch::prelude::{Editor, EditorHandle, ScrollAlign, create_editor_with_schema};

/// An editor of a text of ours: its schema has the mark of a text preset (`plotweb_text`),
/// without which a text that has it would not open. Never one of
/// rinch's own `create_editor`.
pub fn create_editor() -> EditorHandle {
    create_editor_with_schema(std::rc::Rc::new(plotweb_text::schema()))
}
