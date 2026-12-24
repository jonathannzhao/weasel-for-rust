// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The settings program of the input method: which schemas to use, how the candidate window
//! looks, user dictionaries, and rebuilding everything after a change.
//!
//! The program file only prepares the process and calls [`program::Program::run`]. Dialogs
//! are plain Win32; what they decide lives in modules without windows, where it can be tested.
pub mod context;
pub mod dialog;
pub mod dict_dialog;
pub mod engine;
pub mod font_dialog;
pub mod font_face;
pub mod font_preview;
pub mod levers;
pub mod program;
pub mod shell;
pub mod style_dialog;
pub mod style_settings;
pub mod switcher_dialog;
pub mod text;
pub mod texts_dialog;
pub mod windows_setup;
