// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The server process: it owns the engine and answers the text service that runs inside every
//! program, shows tips and the tray icon, and starts the settings program.
//!
//! * `server` is the engine thread's side: sessions, answers, notifications, maintenance.
//! * `desk` is the main thread's side: windows, the tray icon, messages from Windows.
//! * `app` ties the two together and handles the command line.
//!
//! The engine thread never waits for the other one: it sends orders and goes on.
mod answer;
mod calls;
mod app;
mod desk;
mod errors;
pub mod days;
pub mod leftovers;
pub mod log;
pub mod maintenance;
pub mod place;
pub mod server;
mod tray;
pub mod menu;

pub fn main() -> std::process::ExitCode {
    app::run()
}
