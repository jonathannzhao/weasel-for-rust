// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The settings program of the input method: one window for everything, and the same on the command line.
//!
//! * `control` — every setting in one table; the only place that knows which file and which key it is kept under
//! * `work` — what takes longer than a blink, on a thread of its own
//! * `app` — the window
//! * `program` — the command line
pub mod app;
pub mod context;
pub mod control;
pub mod dialog;
pub mod engine;
pub mod levers;
pub mod pictures;
pub mod program;
pub mod shell;
pub mod text;
pub mod windows_setup;
pub mod work;
