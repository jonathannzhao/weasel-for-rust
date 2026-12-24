// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
use std::cell::RefCell;
use std::process::ExitCode;
use weasel_deployer::context::{Context, EXCLUSIVE_MUTEX, ui_language};
use weasel_deployer::program::{NamedMutex, Program, uses_console};
use weasel_deployer::shell::WindowsShell;
use weasel_deployer::{engine, windows_setup};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if !uses_console(&args) {
        windows_setup::detach_console();
    }
    windows_setup::prepare_thread(ui_language());

    let ctx = Context::installed();
    let _ = std::fs::create_dir(&ctx.dirs.user);
    let Some(_running) = NamedMutex::create(EXCLUSIVE_MUTEX) else {
        return ExitCode::from(1); // one settings program at a time
    };
    let levers = RefCell::new(engine::open(&ctx, &engine::default_log_dir()));
    let program = Program { ctx: &ctx, levers: &levers, shell: &WindowsShell };
    let code = program.run(&args, &mut std::io::stdout(), &mut std::io::stderr());
    ExitCode::from(code.clamp(0, 255) as u8)
}
