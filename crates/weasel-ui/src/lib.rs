// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The candidate window of the input method: a port of `upstream/weasel/WeaselUI`.
//!
//! The window lives inside every program the user types in, so it never takes the focus,
//! never waits for the screen, holds no global state that two threads could fight over, and
//! returns everything it took when it is destroyed.
//!
//! * `layout` computes rectangles, `paint` decides what is drawn; both are free of Windows.
//! * `text` measures text and turns it into masks, `raster` blends everything into a picture.
//! * `panel` is the window, `ui` the public interface.

mod color_text;
mod dib;
mod font;
mod geom;
mod glyphs;
mod icon;
pub mod kit;
mod layout;
#[doc(hidden)]
pub mod offscreen;
mod outline;
mod paint;
mod panel;
mod raster;
mod shadow;
mod sys;
mod text;
mod ui;

pub use sys::load_system_library;
pub use ui::{Ui, UiEvent};

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    /// Tests that use fonts, GDI or Direct3D run one at a time. Windows does not need this, but
    /// Wine 11 crashes, hangs or fails now and then if two threads begin or end that at once.
    pub fn alone() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
