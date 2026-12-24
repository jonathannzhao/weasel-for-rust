// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Loads the look of the candidate window from weasel.yaml and from schemas.
//!
//! Behaviour follows RimeWithWeasel.cpp, `WeaselStyleColor.h` and `WeaselStyleKeys.h` of
//! Weasel 0.18 line by line: users keep their configuration files.
mod color;
mod keys;
mod load;
mod options;

pub use color::*;
pub use keys::*;
pub use load::{load_base_style, load_schema_style, load_ui_style, remove_space_around, update_ui_style_color};
pub use options::*;
pub use rime_config::Config;
