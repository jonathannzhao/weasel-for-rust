// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What takes longer than a blink is done on another thread, so that the window never stands still: building files, reading
//! documents, backups. The window looks at `Status` whenever it draws.
use crate::context::Context;
use crate::control::Effect;
use crate::engine;
use crate::levers::Levers;
use crate::program::Maintenance;
use doc_text::{Error, Progress};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use weasel_ipc::Client;

pub enum Job {
    Apply(Effect),
    /// Files and folders to learn from.
    Import(Vec<PathBuf>),
    /// A text that was learned, by the name of its file.
    Forget(String),
    /// Everything that was learned from the user, as one folder below this one.
    Backup(PathBuf),
    Restore(PathBuf),
}

/// How it went with one document.
#[derive(Clone, Debug, PartialEq)]
pub enum Fate {
    Waiting,
    /// 0 to 1.
    Reading(f32),
    Learned,
    Failed(Error),
}
#[derive(Clone, Debug)]
pub struct Document {
    pub name: String,
    pub fate: Fate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Doing {
    #[default]
    Nothing,
    Applying,
    Reading,
    Learning,
    Copying,
}
#[derive(Default)]
pub struct Status {
    pub doing: Doing,
    pub documents: Vec<Document>,
    /// Goes up by one when the texts of the user are others.
    pub changes: usize,
    /// How the last backup or restore went, until the window has shown it.
    pub done: Option<Result<PathBuf, String>>,
}

#[derive(Clone)]
pub struct Shared(Arc<Mutex<Status>>);
impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, Status> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The worker thread. It ends when this is dropped, after what it is doing.
pub struct Work {
    jobs: Option<Sender<Job>>,
    pub status: Shared,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Work {
    pub fn start(ctx: Context) -> Work {
        let (jobs, todo) = channel();
        let status = Shared(Arc::default());
        let mine = status.clone();
        let thread = std::thread::Builder::new().name("work".into()).stack_size(8 << 20).spawn(move || run(&ctx, &todo, &mine)).ok();
        Work { jobs: Some(jobs), status, thread }
    }
    pub fn add(&self, job: Job) {
        if let Some(j) = &self.jobs {
            let _ = j.send(job);
        }
    }
    pub fn is_busy(&self) -> bool {
        self.status.lock().doing != Doing::Nothing
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        self.jobs = None;
        // what was changed last has to reach the server also when the window is closed at once
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(ctx: &Context, todo: &Receiver<Job>, status: &Shared) {
    let mut levers = engine::open(ctx, &engine::default_log_dir());
    let mut next = None;
    while let Some(job) = next.take().or_else(|| todo.recv().ok()) {
        match job {
            Job::Apply(mut effect) => {
                status.lock().doing = Doing::Applying;
                // Somebody who tries one thing after another waits for the last one only.
                while let Ok(job) = todo.recv_timeout(std::time::Duration::from_millis(120)) {
                    match job {
                        Job::Apply(e) => effect = effect.max(e),
                        other => {
                            next = Some(other);
                            break;
                        }
                    }
                }
                apply(ctx, &mut levers, effect);
            }
            Job::Import(files) => import(ctx, &mut levers, files, status),
            Job::Forget(name) => {
                status.lock().doing = Doing::Learning;
                if let Some(folder) = levers.texts_folder() {
                    let _ = std::fs::remove_file(folder.join(Path::new(&name).file_name().unwrap_or_default()));
                }
                learn(ctx, &mut levers);
                status.lock().changes += 1;
            }
            Job::Backup(to) => {
                status.lock().doing = Doing::Copying;
                let done = backup(ctx, &to);
                status.lock().done = Some(done);
            }
            Job::Restore(from) => {
                status.lock().doing = Doing::Copying;
                let done = restore(ctx, &mut levers, &from);
                let mut s = status.lock();
                s.changes += 1;
                s.done = Some(done);
            }
        }
        status.lock().doing = Doing::Nothing;
    }
}

/// Files are rebuilt when their sources are of another time, in whole seconds, like in librime. Whoever clicks twice in a second
/// would see only the first click, so what has been built out of the settings goes first.
fn outdated(ctx: &Context, effect: Effect) {
    for f in std::fs::read_dir(&ctx.dirs.staging).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name == "weasel.yaml" || effect == Effect::Engine && (name == "default.yaml" || name.ends_with(".schema.yaml")) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Builds what depends on the settings and lets the server use it.
pub fn apply(ctx: &Context, levers: &mut dyn Levers, effect: Effect) -> bool {
    match effect {
        Effect::Look => {
            outdated(ctx, effect);
            let done = levers.deploy_config_file("weasel.yaml", "config_version");
            let mut client = Client::with_pipe_name(&ctx.pipe);
            if client.connect(None) {
                client.call("look");
            }
            done
        }
        Effect::Engine => {
            let Some(maintenance) = Maintenance::wait(ctx) else { return false };
            outdated(ctx, effect);
            let done = levers.deploy();
            levers.deploy_config_file("weasel.yaml", "config_version");
            drop(maintenance);
            done
        }
    }
}

fn learn(ctx: &Context, levers: &mut dyn Levers) -> bool {
    let Some(maintenance) = Maintenance::wait(ctx) else { return false };
    let done = levers.learn_texts().is_some();
    drop(maintenance);
    done
}

/// Is this something that a person has written to be read? Programs keep their settings and records in folders, too.
fn is_document(file: &Path) -> bool {
    const RECORDS: [&str; 8] = ["json", "yaml", "yml", "ini", "log", "csv", "tsv", "bib"];
    doc_text::format_of(file).is_some_and(|f| !f.endings.iter().any(|e| RECORDS.contains(e)))
}
/// Documents in a folder are found, whatever lies between them.
const DEEPEST: usize = 6;
const MOST: usize = 2000;
pub fn documents_in(files: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(at: &Path, depth: usize, chosen: bool, out: &mut Vec<PathBuf>) {
        if out.len() >= MOST {
            return;
        }
        if at.is_dir() {
            if depth < DEEPEST {
                let mut inside: Vec<PathBuf> = std::fs::read_dir(at).into_iter().flatten().flatten().map(|e| e.path()).collect();
                inside.sort();
                inside.iter().for_each(|f| walk(f, depth + 1, false, out));
            }
        // What lies in a folder has not been chosen by its name, so only documents are taken; "~$" are locks of Word.
        } else if (chosen || is_document(at)) && !at.file_name().is_some_and(|n| n.to_string_lossy().starts_with("~$")) {
            out.push(at.to_path_buf());
        }
    }
    let mut out = Vec::new();
    files.iter().for_each(|f| walk(f, 0, true, &mut out));
    out
}

/// The name under which the words of a document are kept: 论文.docx.txt, but for a plain text just its own name.
pub fn kept_name(file: &Path) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    if name.to_lowercase().ends_with(".txt") { name.into_owned() } else { format!("{name}.txt") }
}

/// Reads one document and puts its words into the folder.
pub fn take(file: &Path, folder: &Path, progress: &Progress) -> Result<usize, Error> {
    let text = match doc_text::extract(file, progress) {
        Err(Error::Scanned(_)) => crate::pictures::read(file, progress)?,
        other => other?,
    };
    let n = text.text.chars().filter(|c| c.is_alphabetic()).count();
    if n == 0 {
        return Err(Error::Damaged("there are no words in it".into()));
    }
    let io = |e: std::io::Error| Error::Io(e.to_string());
    std::fs::create_dir_all(folder).map_err(io)?;
    let to = folder.join(kept_name(file));
    let part = to.with_extension("part");
    std::fs::write(&part, &text.text).and_then(|_| std::fs::rename(&part, &to)).map_err(io)?;
    Ok(n)
}

fn import(ctx: &Context, levers: &mut dyn Levers, files: Vec<PathBuf>, status: &Shared) {
    let files = documents_in(&files);
    let from = {
        let mut s = status.lock();
        s.doing = Doing::Reading;
        s.documents = files
            .iter()
            .map(|f| Document { name: f.file_name().unwrap_or_default().to_string_lossy().into_owned(), fate: Fate::Waiting })
            .collect();
        0
    };
    let Some(folder) = levers.texts_folder() else { return };
    let good = AtomicUsize::new(0);
    // Each document uses several threads itself, so only a few at a time; the others stay free for the user.
    let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 8));
    let one = |(i, f): (usize, &PathBuf)| {
        let progress = Arc::new(Progress::default());
        let set = |fate: Fate| {
            if let Some(d) = status.lock().documents.get_mut(from + i) {
                d.fate = fate;
            }
        };
        set(Fate::Reading(0.0));
        let done = std::thread::scope(|s| {
            let (p, over) = (progress.clone(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
            let (end, set) = (over.clone(), &set);
            s.spawn(move || {
                while !end.load(Ordering::Relaxed) {
                    set(Fate::Reading(p.done() as f32 / 1000.0));
                    std::thread::park_timeout(std::time::Duration::from_millis(60));
                }
            });
            // one broken file must not stop the others
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| take(f, &folder, &progress)));
            over.store(true, Ordering::Relaxed);
            done.unwrap_or_else(|_| Err(Error::Damaged("internal error".into())))
        });
        match done {
            Ok(_) => {
                good.fetch_add(1, Ordering::Relaxed);
                set(Fate::Learned);
            }
            Err(e) => set(Fate::Failed(e)),
        }
    };
    match rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(8 << 20).build() {
        Ok(pool) => pool.install(|| files.par_iter().enumerate().for_each(one)),
        Err(_) => files.iter().enumerate().for_each(one),
    }
    if good.load(Ordering::Relaxed) > 0 {
        status.lock().doing = Doing::Learning;
        learn(ctx, levers);
        status.lock().changes += 1;
    }
}

/// What a backup consists of: what the user has typed, chosen and set. What can be built again is left out.
fn belongs(name: &str) -> bool {
    !matches!(name, "build" | "sync" | "installation.yaml" | "user.yaml") && !name.ends_with(".part")
}
/// Marks a folder that was made by `backup`.
const SIGN: &str = "weasel-backup.txt";

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(|_| ());
    }
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        // locks of an open dictionary cannot be read and are of no use
        if e.file_name() != "LOCK" {
            copy(&e.path(), &to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// Copies everything that belongs to the user to a new folder there.
pub fn backup(ctx: &Context, to: &Path) -> Result<PathBuf, String> {
    let Some(maintenance) = Maintenance::wait(ctx) else { return Err("busy".into()) };
    let day: String = rime_config::time_stamp().chars().filter(|c| !c.is_control()).collect();
    let name = |i: usize| to.join(format!("Rust小狼毫备份 {}{}", date(), if i == 0 { String::new() } else { format!(" ({i})") }));
    let to = (0..1000).map(name).find(|t| !t.exists()).ok_or("too many backups")?;
    let all = || -> std::io::Result<()> {
        std::fs::create_dir_all(&to)?;
        for e in std::fs::read_dir(&ctx.dirs.user)?.flatten() {
            if belongs(&e.file_name().to_string_lossy()) {
                copy(&e.path(), &to.join(e.file_name()))?;
            }
        }
        // last, so that a backup that was interrupted is not taken for a whole one
        std::fs::write(to.join(SIGN), day)
    };
    let done = all().map_err(|e| e.to_string());
    drop(maintenance);
    done.map(|_| to)
}
/// Takes back what `backup` has copied. What is there now is kept beside it.
pub fn restore(ctx: &Context, levers: &mut dyn Levers, from: &Path) -> Result<PathBuf, String> {
    if !from.join(SIGN).is_file() {
        return Err("not a backup".into());
    }
    let Some(maintenance) = Maintenance::wait(ctx) else { return Err("busy".into()) };
    let user = &ctx.dirs.user;
    let aside = user.join("sync").join(format!("before restoring {}", date()));
    let all = || -> std::io::Result<()> {
        for e in std::fs::read_dir(user)?.flatten() {
            if belongs(&e.file_name().to_string_lossy()) {
                let to = aside.join(e.file_name());
                std::fs::create_dir_all(&aside)?;
                if to.exists() {
                    continue;
                }
                std::fs::rename(e.path(), &to)?;
            }
        }
        for e in std::fs::read_dir(from)?.flatten() {
            if e.file_name() != SIGN && belongs(&e.file_name().to_string_lossy()) {
                copy(&e.path(), &user.join(e.file_name()))?;
            }
        }
        Ok(())
    };
    let done = all().map_err(|e| e.to_string());
    outdated(ctx, Effect::Engine);
    levers.deploy();
    levers.deploy_config_file("weasel.yaml", "config_version");
    drop(maintenance);
    done.map(|_| from.to_path_buf())
}
/// Today, as names of folders have it.
fn date() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
}
