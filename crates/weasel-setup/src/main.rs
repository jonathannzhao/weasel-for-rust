// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
#![windows_subsystem = "windows"]
use std::cell::RefCell;
use std::process::ExitCode;
use weasel_deployer::context::ui_language;
use weasel_deployer::windows_setup::prepare_thread;
use weasel_setup::private_copy;
use weasel_setup::real::{Desktop, Machine, layout, no_layout};
use weasel_setup::setup::Setup;
use weasel_style::UiLang;

win7_compat::install!();

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if let Some(code) = private_copy::leave(&args) {
        std::process::exit(code);
    }
    let asked_by = private_copy::has_left(&mut args);
    let lang = ui_language();
    prepare_thread(lang);
    let lang = UiLang::from_langid(lang);
    let Some(at) = layout(lang) else {
        no_layout(lang);
        return ExitCode::FAILURE;
    };
    // This process must not keep the folder from being removed that it was started in.
    let _ = std::env::set_current_dir(&at.system);
    let machine = RefCell::new(Machine::new());
    let code = Setup { sys: &machine, host: &Desktop, at }.run(&args);
    if let Some(file) = asked_by {
        private_copy::answer(&file, code);
    }
    // more than a byte: installers say 3010 for "done, please restart"
    std::process::exit(code)
}
