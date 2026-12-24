// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! [`Levers`] on top of the deployment half of the engine, crate `rime-levers`.
use crate::context::Context;
use crate::levers::Levers;
use rime_levers::{Deployer, Learned, Traits, UserDictManager};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Begins the names of log files; the one of their folder below %TEMP%.
const LOG_NAME: &str = "rime.weasel-rs";

pub struct Engine {
    deployer: Deployer,
}

/// Opens nothing yet: files and dictionaries are touched by the operations.
pub fn open(ctx: &Context, log_dir: &Path) -> Engine {
    let log = Log::new(log_dir, "deployer");
    let deployer = Deployer::new(Traits {
        shared_data_dir: ctx.dirs.shared.clone(),
        user_data_dir: ctx.dirs.user.clone(),
        prebuilt_data_dir: Some(ctx.dirs.prebuilt.clone()),
        staging_dir: Some(ctx.dirs.staging.clone()),
        distribution: ctx.info.clone(),
        app_name: LOG_NAME.to_string(),
        log_dir: Some(log_dir.to_path_buf()),
    });
    Engine { deployer: deployer.with_logger(move |line| log.write(line)) }
}
pub fn default_log_dir() -> PathBuf {
    std::env::temp_dir().join(LOG_NAME)
}

impl Engine {
    /// Callers run `installation_update` first; it knows the folder for synchronized data.
    fn dictionaries(&self) -> UserDictManager {
        UserDictManager::new(&self.deployer)
    }
}

impl Levers for Engine {
    fn installation_update(&mut self) -> bool {
        self.deployer.installation_update()
    }
    fn deploy(&mut self) -> bool {
        let done = self.deployer.deploy_workspace();
        if !done {
            // That ends with the first task that fails, and one schema in the list whose files are
            // missing is enough. The others have their dictionaries all the same, and the user's
            // words belong in them. Neither does anything twice.
            for task in ["user_dict_upgrade", "adopt_words", "learn_texts"] {
                self.deployer.run_task(task);
            }
        }
        done
    }
    fn deploy_config_file(&mut self, file_name: &str, version_key: &str) -> bool {
        self.deployer.config_file_update(file_name, version_key)
    }
    /// Tells whether the work could be started, like the original, not how it went.
    fn sync_user_data(&mut self) -> bool {
        let started = self.deployer.sync_user_data(|_, _| {});
        self.deployer.join_maintenance_thread();
        started
    }
    fn user_data_sync_dir(&self) -> PathBuf {
        self.deployer.user_data_sync_dir()
    }
    fn user_dict_list(&mut self) -> Vec<String> {
        self.dictionaries().list()
    }
    fn backup_user_dict(&mut self, dict: &str) -> bool {
        self.dictionaries().backup(dict)
    }
    fn restore_user_dict(&mut self, snapshot: &Path) -> bool {
        self.dictionaries().restore(snapshot)
    }
    fn export_user_dict(&mut self, dict: &str, file: &Path) -> Option<usize> {
        self.dictionaries().export(dict, file)
    }
    fn import_user_dict(&mut self, dict: &str, file: &Path) -> Option<usize> {
        self.dictionaries().import(dict, file)
    }
    fn texts_folder(&self) -> Option<PathBuf> {
        self.deployer.texts_folder()
    }
    fn learn_texts(&mut self) -> Option<Learned> {
        self.deployer.learn_texts_now()
    }
}

/// One file per run, created with the first line and open only while one is written: removing
/// the program removes this folder, too. The engine deletes the files of other days by their
/// names, which have to look like this.
pub struct Log {
    dir: PathBuf,
    /// Which of our programs writes it.
    program: &'static str,
    file: Mutex<Option<PathBuf>>,
}
impl Log {
    pub fn new(dir: &Path, program: &'static str) -> Log {
        Log { dir: dir.to_path_buf(), program, file: Mutex::new(None) }
    }
    pub fn write(&self, message: &str) {
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let t = unsafe { GetLocalTime() };
        let time = format!("{:02}{:02}{:02}", t.wHour, t.wMinute, t.wSecond);
        let path = file.get_or_insert_with(|| {
            let _ = std::fs::create_dir_all(&self.dir);
            let day = format!("{:04}{:02}{:02}", t.wYear, t.wMonth, t.wDay);
            self.dir.join(format!("{LOG_NAME}.{}.INFO.{day}-{time}.{}.log", self.program, std::process::id()))
        });
        if let Ok(mut file) = File::options().append(true).create(true).open(path) {
            let _ = write!(file, "{time} {message}\r\n");
        }
    }
}
