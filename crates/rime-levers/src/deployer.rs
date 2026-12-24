// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! deployer.{h,cc}, setup.cc and the maintenance functions of rime_api_impl.h.
use rime_config::{Config, DataDirs, DistributionInfo};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// Receives what librime logs as errors and warnings, and the few lines that say how a deployment went.
pub type Logger = Arc<dyn Fn(&str) + Send + Sync>;

/// A piece of work for the maintenance thread; returns whether it succeeded.
pub type Job = Box<dyn FnOnce(&mut Deployer) -> bool + Send>;

/// What a frontend says about itself at the start (`RimeTraits`).
#[derive(Clone, Debug, Default)]
pub struct Traits {
    pub shared_data_dir: PathBuf,
    pub user_data_dir: PathBuf,
    /// `<shared>/build` if not given.
    pub prebuilt_data_dir: Option<PathBuf>,
    /// `<user>/build` if not given.
    pub staging_dir: Option<PathBuf>,
    pub distribution: DistributionInfo,
    /// The names of log files begin with this.
    pub app_name: String,
    /// Where old log files are removed; nowhere if not given.
    pub log_dir: Option<PathBuf>,
}

pub struct Deployer {
    pub dirs: DataDirs,
    /// Snapshots of all devices, one folder each. Valid after [`Deployer::installation_update`], like `user_id`.
    pub sync_dir: PathBuf,
    /// The installation id.
    pub user_id: String,
    pub distribution: DistributionInfo,
    pub app_name: String,
    pub log_dir: Option<PathBuf>,
    /// `backup_config_files` in installation.yaml.
    pub backup_enabled: bool,
    logger: Logger,
    queue: Arc<Mutex<Queue>>,
    thread: Option<JoinHandle<Finished>>,
    maintenance_mode: bool,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// A thread is there that will not leave before the queue is empty.
    running: bool,
}

/// What the thread has found out for the deployer that started it.
struct Finished {
    sync_dir: PathBuf,
    user_id: String,
    backup_enabled: bool,
    success: bool,
}

impl Deployer {
    pub fn new(traits: Traits) -> Deployer {
        let Traits { shared_data_dir: shared, user_data_dir: user, .. } = traits;
        let dirs = DataDirs {
            prebuilt: traits.prebuilt_data_dir.unwrap_or_else(|| shared.join("build")),
            staging: traits.staging_dir.unwrap_or_else(|| user.join("build")),
            shared,
            user,
        };
        Deployer {
            sync_dir: dirs.user.join("sync"),
            dirs,
            user_id: "unknown".to_string(),
            distribution: traits.distribution,
            app_name: traits.app_name,
            log_dir: traits.log_dir,
            backup_enabled: true,
            logger: Arc::new(|_| {}),
            queue: Default::default(),
            thread: None,
            maintenance_mode: false,
        }
    }

    pub fn with_logger(mut self, logger: impl Fn(&str) + Send + Sync + 'static) -> Deployer {
        self.logger = Arc::new(logger);
        self
    }

    pub(crate) fn log(&self, message: impl AsRef<str>) {
        (self.logger)(message.as_ref());
    }

    pub(crate) fn logger(&self) -> &Logger {
        &self.logger
    }

    /// `<sync dir>/<installation id>`: where this device leaves its snapshots for the others.
    pub fn user_data_sync_dir(&self) -> PathBuf {
        self.sync_dir.join(&self.user_id)
    }

    /// A file of the user, else the one that came with the program.
    pub(crate) fn source_file(&self, name: &str) -> Option<PathBuf> {
        first_existing([&self.dirs.user, &self.dirs.shared], name)
    }

    /// A compiled file of the user, else one that came with the program.
    pub(crate) fn deployed_file(&self, name: &str) -> Option<PathBuf> {
        first_existing([&self.dirs.staging, &self.dirs.prebuilt], name)
    }

    /// Settings that the engine reads as well; both have to open user dictionaries in the same way.
    pub(crate) fn discard_aged_words(&self) -> bool {
        let default = rime_config::load_deployed(&self.dirs, "default").unwrap_or_default();
        default.get_bool("user_dict/discard_aged").unwrap_or(false)
    }

    // ---- the C API ----

    /// `RimeStartMaintenance`: checks for changes, or not if `full_check` is set, and deploys on a thread of its own.
    /// False if there is nothing to do. `notify` receives ("deploy", "start"), then "success" or "failure".
    pub fn start_maintenance(&mut self, full_check: bool, notify: impl Fn(&str, &str) + Send + 'static) -> bool {
        self.clean_old_log_files();
        if !self.installation_update() {
            return false;
        }
        if !full_check {
            if !self.detect_modifications() {
                return false;
            }
            self.log("changes detected; starting maintenance.");
        }
        self.schedule(|d| d.workspace_update());
        self.schedule(|d| d.user_dict_upgrade() & d.adopt_words() & d.learn_texts());
        self.schedule(|d| d.cleanup_trash());
        self.start_work(true, notify);
        true
    }

    /// `RimeDeployWorkspace`: the same without a thread and without messages.
    pub fn deploy_workspace(&mut self) -> bool {
        self.installation_update() && self.workspace_update() && self.user_dict_upgrade() && self.adopt_words() && self.learn_texts() && self.cleanup_trash()
    }

    /// `RimeSyncUserData`: backs up the user's configuration and merges the dictionaries of all devices, on a thread.
    pub fn sync_user_data(&mut self, notify: impl Fn(&str, &str) + Send + 'static) -> bool {
        self.schedule(|d| d.installation_update());
        self.schedule(|d| d.backup_config_files());
        self.schedule(|d| d.user_dict_sync());
        self.start_work(true, notify)
    }

    /// `RimeRunTask`. Tasks that need arguments cannot be run by name.
    pub fn run_task(&mut self, name: &str) -> bool {
        match name {
            "installation_update" => self.installation_update(),
            "workspace_update" => self.workspace_update(),
            "prebuild_all_schemas" => self.prebuild_all_schemas(),
            "user_dict_upgrade" => self.user_dict_upgrade(),
            "adopt_words" => self.adopt_words(),
            "learn_texts" => self.learn_texts(),
            "cleanup_trash" => self.cleanup_trash(),
            "user_dict_sync" => self.user_dict_sync(),
            "backup_config_files" => self.backup_config_files(),
            "clean_old_log_files" => self.clean_old_log_files(),
            _ => {
                self.log(format!("unknown deployment task: {name}"));
                false
            }
        }
    }

    // ---- the thread ----

    /// Puts a job at the end of the queue. A thread that is already at work takes it as well.
    pub fn schedule(&self, job: impl FnOnce(&mut Deployer) -> bool + Send + 'static) {
        lock(&self.queue).jobs.push_back(Box::new(job));
    }

    /// Runs the queue on a new thread. False if there is no job, or if a thread is at work already.
    pub fn start_work(&mut self, maintenance_mode: bool, notify: impl Fn(&str, &str) + Send + 'static) -> bool {
        {
            let mut queue = lock(&self.queue);
            if queue.running {
                drop(queue);
                self.log("a work thread is already running.");
                return false;
            }
            self.maintenance_mode = maintenance_mode;
            if queue.jobs.is_empty() {
                return false;
            }
            queue.running = true;
        }
        self.join_maintenance_thread(); // the last one is past its last job
        let mut worker = Deployer {
            dirs: self.dirs.clone(),
            sync_dir: self.sync_dir.clone(),
            user_id: self.user_id.clone(),
            distribution: self.distribution.clone(),
            app_name: self.app_name.clone(),
            log_dir: self.log_dir.clone(),
            backup_enabled: self.backup_enabled,
            logger: self.logger.clone(),
            queue: self.queue.clone(),
            thread: None,
            maintenance_mode,
        };
        let thread = std::thread::Builder::new().name("deploy".to_string()).spawn(move || {
            let success = catch_unwind(AssertUnwindSafe(|| worker.run(&notify))).unwrap_or(false);
            lock(&worker.queue).running = false; // it still is after a panic in `notify`
            Finished {
                sync_dir: std::mem::take(&mut worker.sync_dir),
                user_id: std::mem::take(&mut worker.user_id),
                backup_enabled: worker.backup_enabled,
                success,
            }
        });
        match thread {
            Ok(thread) => self.thread = Some(thread),
            Err(e) => {
                lock(&self.queue).running = false;
                self.log(format!("cannot start a thread: {e}"));
            }
        }
        self.thread.is_some()
    }

    /// `Deployer::Run`
    fn run(&mut self, notify: &dyn Fn(&str, &str)) -> bool {
        notify("deploy", "start");
        let (mut success, mut failure) = (0, 0);
        loop {
            // not in the condition of a loop: the queue must not stay locked while the job runs
            let job = lock(&self.queue).jobs.pop_front();
            if let Some(job) = job {
                match catch_unwind(AssertUnwindSafe(|| job(self))) {
                    Ok(true) => success += 1,
                    Ok(false) => failure += 1,
                    Err(_) => {
                        failure += 1;
                        self.log("a deployment task has panicked.");
                    }
                }
                continue;
            }
            self.log(format!("{} tasks ran: {success} success, {failure} failure.", success + failure));
            notify("deploy", if failure == 0 { "success" } else { "failure" });
            // jobs may have been added while the message was sent
            let mut queue = lock(&self.queue);
            if queue.jobs.is_empty() {
                queue.running = false;
                return failure == 0;
            }
        }
    }

    pub fn is_working(&self) -> bool {
        lock(&self.queue).running
    }

    /// `RimeIsMaintenancing`
    pub fn is_maintenance_mode(&self) -> bool {
        self.maintenance_mode && self.is_working()
    }

    pub fn has_pending_jobs(&self) -> bool {
        !lock(&self.queue).jobs.is_empty()
    }

    /// Waits for the thread, if there is one, and takes over what it has read from installation.yaml. Returns whether
    /// all of its jobs succeeded; true if there was no thread.
    pub fn join_maintenance_thread(&mut self) -> bool {
        let Some(thread) = self.thread.take() else { return true };
        let Ok(finished) = thread.join() else { return false };
        self.sync_dir = finished.sync_dir;
        self.user_id = finished.user_id;
        self.backup_enabled = finished.backup_enabled;
        finished.success
    }
}

impl Drop for Deployer {
    fn drop(&mut self) {
        self.join_maintenance_thread();
    }
}

fn lock(queue: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    queue.lock().unwrap_or_else(PoisonError::into_inner)
}

fn first_existing(dirs: [&PathBuf; 2], name: &str) -> Option<PathBuf> {
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.exists())
}

/// `Config::LoadFromFile` where a missing or unreadable file counts as an empty one.
pub(crate) fn load_or_default(path: &Path) -> Config {
    Config::load(path).unwrap_or_default()
}
