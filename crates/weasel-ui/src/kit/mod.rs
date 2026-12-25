// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the settings window and the menu are drawn with.
//!
//! The candidate window has its own software renderer, because for something that small it is faster than Direct2D. The same
//! holds for a settings window that is opened now and then: there is no device to create, so it is on the screen at once, and no
//! driver that takes a hundred megabytes. It also shows real candidate windows as previews, drawn by the same code.
//!
//! * `paint` draws shapes, icons and text into memory, in units of 1/96 inch,
//! * `ui` is what controls are made of: where the mouse is, what has the focus, what is moving,
//! * `window` puts it on the screen.
mod icons;
mod paint;
mod path;
mod ui;
mod still;
mod window;

pub use icons::Icon;
pub use paint::{Align, Area, Color, Fill, Label, Painter, Tools, Type};
pub use ui::{Input, Key, Memory, Theme, Touch, Ui, id};
pub use still::Still;
pub use window::{Command, Frame, Scene, run};
