// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The command line. Whatever the window can do can be done here as well, through the same `control` and `work`, so that
//! scripts and tests need no mouse.
use crate::app::Page;
use crate::context::Context;
use crate::control::{Control, SETTINGS, describe};
use crate::levers::Levers;
use crate::work;
use doc_text::Progress;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use weasel_ipc::{Client, Request};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::HSTRING;

const USAGE_ERROR: i32 = 2;

fn is(arg: &str, option: &str) -> bool {
    arg.eq_ignore_ascii_case(option)
}

/// What a command line asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// The window, with this page open.
    Window(Page),
    /// Work without a window. `console`: the result is printed.
    Work { console: bool },
}
pub fn way(args: &[String]) -> Way {
    let Some(first) = args.first() else { return Way::Window(Page::Look) };
    let more = args.len() > 1;
    match first.to_ascii_lowercase().as_str() {
        "/deploy" | "/sync" | "/install" => Way::Work { console: false },
        "/dict" | "/learn" if more => Way::Work { console: true },
        "/list" | "/get" | "/set" | "/?" | "/help" => Way::Work { console: true },
        "/dict" => Way::Window(Page::Backup),
        "/learn" => Way::Window(Page::Learn),
        "/show" => Way::Window(args.get(1).and_then(|p| Page::from_name(p)).unwrap_or(Page::Look)),
        // files that somebody has dropped on the program, or "open with"
        _ if Path::new(first).exists() => Way::Window(Page::Learn),
        _ => Way::Window(Page::Look),
    }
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

/// While this exists the server keeps its hands off the user's files. Dropping it resumes the service, also after a failure:
/// the original forgot that when synchronizing failed.
pub struct Maintenance {
    mutex: Option<NamedMutex>,
    pipe: String,
}
impl Maintenance {
    /// `None` when somebody else is at work.
    pub fn begin(ctx: &Context) -> Option<Maintenance> {
        let mutex = NamedMutex::create(&ctx.deployer_mutex)?;
        tell_server(&ctx.pipe, Request::StartMaintenance);
        Some(Maintenance { mutex: Some(mutex), pipe: ctx.pipe.clone() })
    }
    /// Waits until the others are ready. What the user has chosen must not be lost because of that.
    pub fn wait(ctx: &Context) -> Option<Maintenance> {
        let began = Instant::now();
        loop {
            match Maintenance::begin(ctx) {
                None if began.elapsed() < Duration::from_secs(120) => std::thread::sleep(Duration::from_millis(50)),
                other => return other,
            }
        }
    }
}
impl Drop for Maintenance {
    fn drop(&mut self) {
        // The server looks for the mutex before it opens its files again.
        self.mutex = None;
        tell_server(&self.pipe, Request::EndMaintenance);
    }
}
/// A new connection each time: the server may have been restarted in between.
fn tell_server(pipe: &str, request: Request) {
    let mut client = Client::with_pipe_name(pipe);
    if client.connect(None) {
        client.send(request);
    }
}

/// Does what the command line says and returns the exit code.
pub fn run(ctx: &Context, levers: &mut dyn Levers, args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    for file in ["default.custom.yaml", "weasel.custom.yaml"] {
        create_if_missing(&ctx.dirs.user.join(file));
    }
    match args {
        [a] if is(a, "/deploy") || is(a, "/install") => deploy(ctx, levers, err),
        [a] if is(a, "/sync") => with_files(ctx, err, || levers.sync_user_data()),
        [a, rest @ ..] if is(a, "/dict") && !rest.is_empty() => dictionary_command(ctx, levers, rest, out, err),
        [a, files @ ..] if is(a, "/learn") && !files.is_empty() => learn(ctx, levers, files, out, err),
        [a] if is(a, "/list") => {
            let control = Control::open(ctx);
            for s in SETTINGS {
                let value = control.get(s.name).unwrap_or_default();
                let _ = writeln!(out, "{} = {value}\n    {} ({})", s.name, s.about, describe(s));
            }
            0
        }
        [a, name] if is(a, "/get") => match Control::open(ctx).get(name) {
            Some(v) => {
                let _ = writeln!(out, "{v}");
                0
            }
            None => failed(err, &format!("there is no setting {name}; /list shows all")),
        },
        [a, pairs @ ..] if is(a, "/set") && !pairs.is_empty() && pairs.len() % 2 == 0 => {
            let mut control = Control::open(ctx);
            for p in pairs.chunks_exact(2) {
                if let Err(e) = control.set(&p[0], &p[1]) {
                    return failed(err, &e);
                }
            }
            control.save();
            match control.waiting {
                Some(effect) if !work::apply(ctx, levers, effect) => failed(err, "written, but not everything could be built; the log tells why"),
                _ => 0,
            }
        }
        [a] if is(a, "/?") || is(a, "/help") => {
            let _ = out.write_all(USAGE.as_bytes());
            0
        }
        _ => {
            let _ = err.write_all(USAGE.as_bytes());
            USAGE_ERROR
        }
    }
}
fn failed(err: &mut dyn Write, why: &str) -> i32 {
    let _ = writeln!(err, "{why}");
    1
}
fn with_files(ctx: &Context, err: &mut dyn Write, f: impl FnOnce() -> bool) -> i32 {
    let Some(maintenance) = Maintenance::begin(ctx) else { return failed(err, "another deployment is running") };
    let done = f();
    drop(maintenance);
    !done as i32
}
fn deploy(ctx: &Context, levers: &mut dyn Levers, err: &mut dyn Write) -> i32 {
    with_files(ctx, err, || {
        // like the original, success is not checked: whatever could be built is used
        levers.deploy();
        levers.deploy_config_file("weasel.yaml", "config_version");
        true
    })
}

/// Learns from these files; a folder stands for all documents in it.
fn learn(ctx: &Context, levers: &mut dyn Levers, files: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let Some(folder) = levers.texts_folder() else {
        return failed(err, "none of the selected schemas learns from texts; /set type.schemas smart_pinyin");
    };
    let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    let mut good = 0;
    for f in work::documents_in(&files) {
        match work::take(&f, &folder, &Progress::default()) {
            Ok(n) => {
                good += 1;
                let _ = writeln!(out, "{}: {n} characters", f.display());
            }
            Err(e) => _ = writeln!(err, "{}: {e:?}", f.display()),
        }
    }
    if good == 0 {
        return 1;
    }
    let Some(maintenance) = Maintenance::wait(ctx) else { return failed(err, "another deployment is running") };
    let learned = levers.learn_texts();
    drop(maintenance);
    match learned {
        Some(l) => {
            let _ = writeln!(
                out,
                "{} texts, {} characters, {} words, {} new terms: {}",
                l.texts,
                l.characters,
                l.words,
                l.terms,
                l.examples.join(" ")
            );
            0
        }
        None => failed(err, "it did not work; the log tells why"),
    }
}

fn dictionary_command(ctx: &Context, levers: &mut dyn Levers, args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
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
    let Some(maintenance) = Maintenance::begin(ctx) else { return failed(err, "another deployment is running") };
    levers.installation_update();
    let done = match command.as_str() {
        "list" => {
            let dicts = levers.user_dict_list();
            dicts.iter().for_each(|d| _ = writeln!(out, "{d}"));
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
            let count =
                if command == "export" { levers.export_user_dict(&args[1], file) } else { levers.import_user_dict(&args[1], file) };
            if let Some(count) = count {
                let _ = writeln!(out, "{count}");
            }
            count.is_some()
        }
    };
    drop(maintenance);
    if !done {
        let _ = writeln!(err, "/dict {command}: failed");
    }
    !done as i32
}

const DICT_USAGE: &str = "Usage: WeaselRsDeployer.exe /dict <command> [arguments]\n\
    Commands:\n\
    \x20 list\n\
    \x20 backup <dict-name>\n\
    \x20 restore <snapshot-file>\n\
    \x20 export <dict-name> <text-file>\n\
    \x20 import <dict-name> <text-file>\n";

const USAGE: &str = "Usage: WeaselRsDeployer.exe [option]\n\
    without an option       opens the settings\n\
    /show <page>            opens a page: look, type, learn, mind, backup\n\
    /list                   shows all settings and what they may be\n\
    /get <name>             shows a setting\n\
    /set <name> <value>...  changes settings, at once and everywhere\n\
    /learn <file>...        learns from documents or folders\n\
    /deploy                 builds everything again\n\
    /sync                   synchronizes user dictionaries\n\
    /dict list | backup <dict> | restore <file> | export <dict> <file> | import <dict> <file>\n";

/// The customization files must exist, or loading the settings reports a failure.
fn create_if_missing(file: &Path) {
    if !file.is_file() {
        let _ = std::fs::OpenOptions::new().append(true).create(true).open(file);
    }
}
