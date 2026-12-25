// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
use std::process::ExitCode;
use weasel_deployer::context::{Context, ui_language};
use weasel_deployer::program::{self, NamedMutex, Way};
use weasel_deployer::{app, engine, windows_setup};

win7_compat::install!();

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    // a copy in a folder of its own, for tests
    let sandbox = (args.len() > 1 && args[0] == "/sandbox").then(|| args.drain(..2).nth(1)).flatten();
    let way = program::way(&args);
    if way != (Way::Work { console: true }) {
        windows_setup::detach_console();
    }
    windows_setup::prepare_thread(ui_language());
    let ctx = sandbox.map_or_else(Context::installed, |root| Context::sandbox(root.as_ref()));
    let _ = std::fs::create_dir_all(&ctx.dirs.user);
    match way {
        Way::Window(page) => {
            let files = args.iter().map(Into::into).filter(|f: &std::path::PathBuf| f.exists()).collect();
            ExitCode::from(!app::show(&ctx, page, files) as u8)
        }
        Way::Work { console } => {
            let Some(_running) = NamedMutex::create(&ctx.exclusive_mutex) else {
                if console {
                    eprintln!("another one is at work");
                }
                return ExitCode::from(1);
            };
            let mut levers = engine::open(&ctx, &engine::default_log_dir());
            let code = program::run(&ctx, &mut levers, &args, &mut std::io::stdout(), &mut std::io::stderr());
            app::tell_window(&ctx, "reload");
            ExitCode::from(code.clamp(0, 255) as u8)
        }
    }
}
