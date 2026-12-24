// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the program does for each command line: port of WeaselDeployer.cpp and Configurator.cpp.
use crate::context::Context;
use crate::dialog::{OK_BUTTON, Icon, Shell};
use crate::levers::{Levers, SwitcherSettings};
use crate::style_settings::StyleSettings;
use crate::text::{self, ui_lang};
use crate::texts_dialog::{self, Texts};
use crate::{dict_dialog, style_dialog, switcher_dialog};
use rime_levers::Learned;
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use weasel_ipc::{Client, Request};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::HSTRING;

const USAGE_ERROR: i32 = 2;

fn is(arg: &str, option: &str) -> bool {
    arg.eq_ignore_ascii_case(option)
}

/// `/dict <command>` and `/learn <file>` print their results, so only then the console is wanted.
pub fn uses_console(args: &[String]) -> bool {
    args.len() > 1 && (is(&args[0], "/dict") || is(&args[0], "/learn"))
}

/// A named mutex whose mere existence is the message.
pub struct NamedMutex(HANDLE);
impl NamedMutex {
    /// `None` when somebody else has it.
    pub fn create(name: &str) -> Option<NamedMutex> {
        unsafe {
            let mutex = NamedMutex(CreateMutexW(None, true, &HSTRING::from(name)).ok()?);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(mutex)
        }
    }
}
impl Drop for NamedMutex {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// While this exists the server keeps its hands off the user's files. Dropping it resumes
/// the service, also after a failure: the original forgot that when synchronizing failed.
struct Maintenance<'a> {
    mutex: Option<NamedMutex>,
    pipe: &'a str,
}
impl<'a> Maintenance<'a> {
    fn begin(ctx: &'a Context) -> Option<Maintenance<'a>> {
        let mutex = NamedMutex::create(&ctx.deployer_mutex)?;
        tell_server(&ctx.pipe, Request::StartMaintenance);
        Some(Maintenance { mutex: Some(mutex), pipe: &ctx.pipe })
    }
}
impl Drop for Maintenance<'_> {
    fn drop(&mut self) {
        // The server looks for the mutex before it opens its files again.
        self.mutex = None;
        tell_server(self.pipe, Request::EndMaintenance);
    }
}
/// A new connection each time: the server may have been restarted in between.
fn tell_server(pipe: &str, request: Request) {
    let mut client = Client::with_pipe_name(pipe);
    if client.connect(None) {
        client.send(request);
    }
}

pub struct Program<'a> {
    pub ctx: &'a Context,
    pub levers: &'a RefCell<dyn Levers + 'a>,
    pub shell: &'a dyn Shell,
}

impl Program<'_> {
    pub fn run(&self, args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
        if let [only] = args
            && (is(only, "/?") || is(only, "/help"))
        {
            self.shell.message(HWND::default(), &help_text(), "Weasel Deployer", Icon::Information);
            return 0;
        }
        for file in ["default.custom.yaml", "weasel.custom.yaml"] {
            create_if_missing(&self.ctx.dirs.user.join(file));
        }
        match args {
            [] => self.settings(false),
            [a] if is(a, "/deploy") => self.update_workspace(false),
            [a] if is(a, "/dict") => self.dictionaries(),
            [a, rest @ ..] if is(a, "/dict") => self.dictionary_command(rest, out, err),
            [a, files @ ..] if is(a, "/learn") => self.texts(files, out, err),
            [a] if is(a, "/sync") => self.sync(),
            // any other option opens the settings, too
            _ => self.settings(args.len() == 1 && is(&args[0], "/install")),
        }
    }

    /// Schema list, then look. During installation only what was never configured is asked.
    fn settings(&self, installing: bool) -> i32 {
        let mut schemas = SwitcherSettings::new(&self.ctx.dirs, &self.ctx.info);
        let mut style = StyleSettings::new(&self.ctx.dirs, &self.ctx.info);
        let skip_schemas = installing && !schemas.is_first_run();
        let skip_style = installing && !style.is_first_run();
        let mut reconfigured = false;

        // Closing the first dialog skips the second one.
        let mut go_on = true;
        if !skip_schemas {
            go_on = schemas.load();
            if go_on {
                let state = RefCell::new(schemas);
                go_on = switcher_dialog::show(&state, self.shell) == OK_BUTTON as isize;
                reconfigured |= go_on && state.borrow_mut().save();
            }
        }
        if go_on && !skip_style && style.load() {
            let state = RefCell::new(style);
            if style_dialog::show(&state, self.shell) == OK_BUTTON as isize {
                reconfigured |= state.borrow_mut().save();
            }
        }
        if installing || reconfigured { self.update_workspace(reconfigured) } else { 0 }
    }

    pub fn update_workspace(&self, report_errors: bool) -> i32 {
        let Some(maintenance) = Maintenance::begin(self.ctx) else {
            if report_errors {
                self.tell(text::DEPLOYING_RESTARTREQ);
            }
            return 1;
        };
        let mut levers = self.levers.borrow_mut();
        // like the original, success is not checked: whatever could be built is used
        levers.deploy();
        levers.deploy_config_file("weasel.yaml", "config_version");
        drop(maintenance);
        0
    }

    fn dictionaries(&self) -> i32 {
        let Some(maintenance) = Maintenance::begin(self.ctx) else {
            self.tell(text::DEPLOYING_WAIT);
            return 1;
        };
        self.levers.borrow_mut().installation_update();
        dict_dialog::show(self.levers, self.shell);
        drop(maintenance);
        0
    }

    /// Learns from texts: these, or those that the user chooses in a window.
    fn texts(&self, files: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
        let Some(folder) = self.levers.borrow().texts_folder() else {
            match files {
                [] => self.tell(text::TEXTS_NO_SCHEMA),
                _ => _ = writeln!(err, "{}", text::TEXTS_NO_SCHEMA.get(ui_lang())),
            }
            return 1;
        };
        let shelf = Shelf { program: self, folder };
        if files.is_empty() {
            texts_dialog::show(&shelf, self.shell);
            return 0;
        }
        if let Err(e) = texts_dialog::add_all(&shelf.folder, files) {
            let _ = writeln!(err, "{e}");
            return 1;
        }
        match shelf.learn() {
            Some(l) => _ = writeln!(out, "{}", texts_dialog::report(&l, ui_lang())),
            None => _ = writeln!(err, "{}", text::TEXTS_FAILED.get(ui_lang())),
        }
        0
    }

    fn sync(&self) -> i32 {
        let Some(maintenance) = Maintenance::begin(self.ctx) else {
            self.tell(text::DEPLOYING_WAIT);
            return 1;
        };
        let ok = self.levers.borrow_mut().sync_user_data();
        drop(maintenance);
        !ok as i32
    }

    fn dictionary_command(&self, args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
        let command = args[0].to_ascii_lowercase();
        let expected = match command.as_str() {
            "help" => {
                let _ = err.write_all(DICT_USAGE.as_bytes());
                return if args.len() == 1 { 0 } else { USAGE_ERROR };
            }
            "list" => 1,
            "backup" | "restore" => 2,
            "export" | "import" => 3,
            _ => 0,
        };
        if args.len() != expected {
            let _ = err.write_all(DICT_USAGE.as_bytes());
            return USAGE_ERROR;
        }
        let Some(maintenance) = Maintenance::begin(self.ctx) else {
            let _ = writeln!(err, "another deployment is running");
            return 1;
        };
        let mut levers = self.levers.borrow_mut();
        levers.installation_update();
        let done = match command.as_str() {
            "list" => {
                let dicts = levers.user_dict_list();
                dicts.iter().for_each(|d| {
                    let _ = writeln!(out, "{d}");
                });
                // no dictionary at all counts as a failure to enumerate them
                !dicts.is_empty()
            }
            "backup" => {
                let ok = levers.backup_user_dict(&args[1]);
                if ok {
                    let file = levers.user_data_sync_dir().join(format!("{}.userdb.txt", args[1]));
                    let _ = writeln!(out, "{}", file.display());
                }
                ok
            }
            "restore" => levers.restore_user_dict(Path::new(&args[1])),
            _ => {
                let file = Path::new(&args[2]);
                let count = if command == "export" {
                    levers.export_user_dict(&args[1], file)
                } else {
                    levers.import_user_dict(&args[1], file)
                };
                if let Some(count) = count {
                    let _ = writeln!(out, "{count}");
                }
                count.is_some()
            }
        };
        drop(levers);
        drop(maintenance);
        if !done {
            let _ = writeln!(err, "/dict {command}: failed");
        }
        !done as i32
    }

    fn tell(&self, message: weasel_style::Label) {
        let lang = ui_lang();
        self.shell.message(HWND::default(), message.get(lang), text::WEASEL.get(lang), Icon::Information);
    }
}

/// The texts of the user. The server lets go of its files only while something is learned.
struct Shelf<'a, 'p> {
    program: &'a Program<'p>,
    folder: PathBuf,
}
impl Texts for Shelf<'_, '_> {
    fn folder(&self) -> &Path {
        &self.folder
    }
    fn learn(&self) -> Option<Learned> {
        let maintenance = Maintenance::begin(self.program.ctx)?;
        let learned = self.program.levers.borrow_mut().learn_texts();
        drop(maintenance);
        learned
    }
}

const DICT_USAGE: &str = "Usage: WeaselRsDeployer.exe /dict <command> [arguments]\n\
    Commands:\n\
    \x20 list\n\
    \x20 backup <dict-name>\n\
    \x20 restore <snapshot-file>\n\
    \x20 export <dict-name> <text-file>\n\
    \x20 import <dict-name> <text-file>\n";

fn help_text() -> String {
    format!(
        "{}\n\n/dict list - List user dictionaries\n\
         /dict backup <dict> - Backup a user dictionary\n\
         /dict restore <file> - Restore a user dictionary snapshot\n\
         /dict export <dict> <file> - Export a user dictionary\n\
         /dict import <dict> <file> - Import a user dictionary\n\
         /learn <file>... - Learn from texts",
        text::HELP.get(ui_lang())
    )
}

/// The customization files must exist, or loading the settings reports a failure.
fn create_if_missing(file: &Path) {
    if !file.is_file() {
        let _ = std::fs::OpenOptions::new().append(true).create(true).open(file);
    }
}
