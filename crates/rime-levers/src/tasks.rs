// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! lever/deployment_tasks.cc
use crate::Deployer;
use crate::deployer::load_or_default;
use crate::dictionaries::{self, Unit};
use crate::system::{ctime, log_date, random_uuid, seconds, unix_time};
use crate::switcher::selected_schemas;
use crate::user_dicts::UserDictManager;
use rayon::prelude::*;
use rime_config::{Config, RIME_VERSION};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, DirEntry};
use std::io;
use std::path::{Path, PathBuf};

/// How far a schema got before its dictionary is compiled.
enum Prepared {
    NoDictionary,
    Failed,
    Compile(Unit),
}

fn entries(dir: &Path) -> impl Iterator<Item = DirEntry> {
    fs::read_dir(dir).into_iter().flatten().flatten()
}

fn name_of(entry: &DirEntry) -> String {
    entry.file_name().to_string_lossy().into_owned()
}

/// `fs::is_regular_file`, which looks at what a link points to.
fn is_file(entry: &DirEntry) -> bool {
    match entry.file_type() {
        Ok(t) if t.is_symlink() => entry.path().is_file(),
        Ok(t) => t.is_file(),
        Err(_) => false,
    }
}

/// The time of the last change of a folder or of a configuration file in it.
fn last_modified(dir: &Path) -> io::Result<i64> {
    let dir = dir.canonicalize()?;
    let changed = |path: &Path| Ok::<i64, io::Error>(seconds(fs::metadata(path)?.modified()?));
    let mut last = changed(&dir)?;
    if dir.is_dir() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_symlink() {
                path.canonicalize()?; // fails like librime when the link leads nowhere
            }
            if path.extension().is_some_and(|e| e == "yaml") && name_of(&entry) != "user.yaml" && is_file(&entry) {
                last = last.max(changed(&path)?);
            }
        }
    }
    Ok(last)
}

/// The backup of a file is up to date. (librime compares checksums.)
fn same_contents(a: &Path, b: &Path) -> bool {
    let size = |p: &Path| fs::metadata(p).map(|m| m.len()).ok();
    size(a).is_some() && size(a) == size(b) && matches!((fs::read(a), fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// A file that an old version of Rime made by applying a customization to a shared one.
fn is_customized_copy(path: &Path, name: &str) -> bool {
    name.ends_with(".yaml")
        && !name.ends_with(".custom.yaml")
        && load_or_default(path).get_string("customization").is_some()
}

impl Deployer {
    fn create_directory(&self, dir: &Path) -> bool {
        let created = fs::create_dir_all(dir);
        if let Err(e) = &created {
            self.log(format!("error creating directory '{}': {e}", dir.display()));
        }
        created.is_ok()
    }

    /// Reads installation.yaml, which names this device and the folder for synchronization; creates or updates it if
    /// this version of the program has not run here yet.
    pub fn installation_update(&mut self) -> bool {
        self.create_directory(&self.dirs.user);
        let path = self.dirs.user.join("installation.yaml");
        let mut config = Some(load_or_default(&path)).filter(|c| c.is_map("")).unwrap_or_default();
        let mut installation_id = config.get_string("installation_id").unwrap_or_default();
        if config.get_string("installation_id").is_some() {
            self.user_id = installation_id.clone();
        }
        self.sync_dir = match config.get_string("sync_dir") {
            Some(dir) => PathBuf::from(dir),
            None => self.dirs.user.join("sync"),
        };
        if let Some(enabled) = config.get_bool("backup_config_files") {
            self.backup_enabled = enabled;
        }
        let is = |key: &str, value: &str| config.get_string(key).unwrap_or_default() == value;
        if !installation_id.is_empty()
            && is("distribution_code_name", &self.distribution.code_name)
            && is("distribution_version", &self.distribution.version)
            && is("rime_version", RIME_VERSION)
        {
            return true;
        }
        if installation_id.is_empty() {
            installation_id = random_uuid();
            config.set_string("installation_id", &installation_id);
            config.set_string("install_time", &ctime());
            self.user_id = installation_id;
        } else {
            config.set_string("update_time", &ctime());
        }
        let d = &self.distribution;
        for (key, value) in
            [("distribution_name", &d.name), ("distribution_code_name", &d.code_name), ("distribution_version", &d.version)]
        {
            if !value.is_empty() {
                config.set_string(key, value);
            }
        }
        config.set_string("sync_dir", &self.sync_dir.to_string_lossy());
        config.set_bool("backup_config_files", self.backup_enabled);
        config.set_string("rime_version", RIME_VERSION);
        let saved = config.save_to(&path);
        if !saved {
            self.log(format!("error writing {}", path.display()));
        }
        saved
    }

    /// Whether the user or an update of the program changed any configuration since the last deployment.
    pub fn detect_modifications(&self) -> bool {
        let mut last = 0;
        for dir in [&self.dirs.user, &self.dirs.shared] {
            match last_modified(dir) {
                Ok(t) => last = last.max(t),
                Err(e) => {
                    self.log(format!("Error reading file information: {}: {e}", dir.display()));
                    return true;
                }
            }
        }
        let user = rime_config::load_user(&self.dirs, "user").unwrap_or_default();
        last > user.get_int("var/last_build_time").unwrap_or(0).into()
    }

    /// Compiles default.yaml, the selected schemas, the schemas they depend on, and all their dictionaries.
    pub fn workspace_update(&self) -> bool {
        self.config_file_update("default.yaml", "config_version");
        self.symlinking_prebuilt_dictionaries();
        let default = rime_config::load_deployed(&self.dirs, "default").unwrap_or_default();
        if default.get_list("schema_list").is_none() {
            self.log("schema list not defined.");
            return false;
        }

        // Everything a schema needs is in files of its own, so all can be done at once. Only one level of
        // dependencies counts, as in librime.
        let selected = unique(selected_schemas(&default).into_iter(), &mut HashSet::new());
        let prepare = |id: &String| -> (Option<Prepared>, Vec<String>) {
            let exists = self.source_file(&format!("{id}.schema.yaml")).is_some();
            let (prepared, config) = self.prepare_schema(id, exists);
            let dependencies = config.get_list("schema/dependencies").unwrap_or_default();
            (prepared, dependencies.iter().filter_map(|d| d.as_str().map(str::to_string)).collect())
        };
        let own: Vec<_> = selected.par_iter().map(prepare).collect();
        let mut seen: HashSet<String> = selected.iter().cloned().collect();
        let needed: Vec<Vec<String>> = own.iter().map(|(_, d)| unique(d.iter().cloned(), &mut seen)).collect();
        let dependencies: Vec<Vec<_>> =
            needed.par_iter().map(|ids| ids.par_iter().map(|id| prepare(id).0).collect()).collect();

        let (mut success, mut failure) = (0, 0);
        let mut units = Vec::new();
        for (((id, own), needed), dependencies) in selected.iter().zip(own).zip(&needed).zip(dependencies) {
            let own = (id, own.0, false);
            for (id, prepared, is_dependency) in
                std::iter::once(own).chain(needed.iter().zip(dependencies).map(|(id, p)| (id, p, true)))
            {
                match prepared {
                    Some(Prepared::NoDictionary) => success += 1,
                    Some(Prepared::Failed) => failure += 1,
                    Some(Prepared::Compile(unit)) => units.push(unit),
                    None if is_dependency => {
                        self.log(format!("missing input schema; skipped unsatisfied dependency: {id}"));
                    }
                    None => {
                        self.log(format!("missing input schema: {id}"));
                        failure += 1;
                    }
                }
            }
        }
        if !self.create_directory(&self.dirs.staging) {
            return false;
        }
        for (unit, result) in units.iter().zip(dictionaries::compile(self, &units)) {
            match result {
                Ok(()) => success += 1,
                Err(e) => {
                    self.log(format!("schema '{}' failed to compile: {e}", unit.schema));
                    failure += 1;
                }
            }
        }
        self.log(format!("finished updating schemas: {success} success, {failure} failure."));

        let mut user = rime_config::open_user(&self.dirs, "user");
        user.set_int("var/last_build_time", unix_time() as i32);
        user.save();
        failure == 0
    }

    /// Compiles the configuration of a schema. Returns `None` if there is no such schema, and what the engine will
    /// find for it, which may be an older build.
    fn prepare_schema(&self, id: &str, exists: bool) -> (Option<Prepared>, Config) {
        let updated = exists && self.config_file_update(&format!("{id}.schema.yaml"), "schema/version");
        let config = rime_config::load_deployed(&self.dirs, &format!("{id}.schema")).unwrap_or_default();
        let prepared = match Unit::new(id, &config) {
            _ if !exists => return (None, config),
            _ if !updated => Prepared::Failed,
            Ok(Some(unit)) => Prepared::Compile(unit),
            Ok(None) => Prepared::NoDictionary,
            Err(e) => {
                self.log(e);
                Prepared::Failed
            }
        };
        (Some(prepared), config)
    }

    /// Compiles one schema, given by its source file, and its dictionary.
    pub fn schema_update(&self, schema_file: &Path) -> bool {
        self.update_schema_files(&[schema_file.to_path_buf()])
    }

    /// For installers: compiles every schema that comes with the program.
    pub fn prebuild_all_schemas(&self) -> bool {
        if !self.dirs.shared.is_dir() {
            return false;
        }
        let schemas = entries(&self.dirs.shared).filter(|e| name_of(e).ends_with(".schema.yaml"));
        self.update_schema_files(&schemas.map(|e| e.path()).collect::<Vec<_>>())
    }

    fn update_schema_files(&self, files: &[PathBuf]) -> bool {
        let prepare = |file: &PathBuf| -> Prepared {
            let id = load_or_default(file).get_string("schema/schema_id").unwrap_or_default();
            if id.is_empty() {
                self.log(format!("invalid schema definition in '{}'.", file.display()));
                return Prepared::Failed;
            }
            // With an id that differs from the name of the file there is nothing to compile, which is no error.
            self.prepare_schema(&id, true).0.unwrap_or(Prepared::NoDictionary)
        };
        let prepared: Vec<Prepared> = files.par_iter().map(prepare).collect();
        let mut success = !prepared.iter().any(|p| matches!(p, Prepared::Failed));
        let units: Vec<Unit> =
            prepared.into_iter().filter_map(|p| if let Prepared::Compile(u) = p { Some(u) } else { None }).collect();
        if !units.is_empty() && !self.create_directory(&self.dirs.staging) {
            return false;
        }
        for (unit, result) in units.iter().zip(dictionaries::compile(self, &units)) {
            if let Err(e) = result {
                self.log(format!("schema '{}' failed to compile: {e}", unit.schema));
                success = false;
            }
        }
        success
    }

    /// Compiles one configuration file if any of its sources has changed. `version_key` is where the file has its
    /// version: a copy in the user's folder that is older than the shared file is moved to the trash.
    pub fn config_file_update(&self, file_name: &str, version_key: &str) -> bool {
        rime_config::deploy_config_file(&self.dirs, file_name, version_key)
    }

    /// Removes links to shared files that an earlier version of Rime made in the user's folder.
    pub fn symlinking_prebuilt_dictionaries(&self) -> bool {
        let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b);
        let (shared, user) = (&self.dirs.shared, &self.dirs.user);
        if !shared.is_dir() || !user.is_dir() || same(shared, user) {
            return false;
        }
        for entry in entries(user).filter(|e| e.file_type().is_ok_and(|t| t.is_symlink())) {
            let path = entry.path();
            let target = path.canonicalize();
            if target.as_ref().map_or(true, |t| t.parent().is_some_and(|p| same(shared, p))) {
                // a link to a folder is removed like one
                if let Err(e) = fs::remove_file(&path).or_else(|_| fs::remove_dir(&path)) {
                    self.log(format!("{}: {e}", path.display()));
                }
            }
        }
        false // whatever happened, as in librime
    }

    /// Converts dictionaries in older formats. For us that is librime's LevelDB, so that the first key after an
    /// upgrade does not have to wait for it.
    pub fn user_dict_upgrade(&self) -> bool {
        let manager = UserDictManager::new(self);
        // one failure must not keep the others from being converted
        manager.list().iter().filter(|dict| !manager.upgrade(dict)).count() == 0
    }

    /// Merges the snapshots of all devices into the dictionaries and writes our own.
    pub fn user_dict_sync(&self) -> bool {
        UserDictManager::new(self).synchronize_all()
    }

    /// Copies the user's configuration into the folder for synchronization, and how he chooses among candidates,
    /// which librime does not know.
    pub fn backup_config_files(&self) -> bool {
        if !self.backup_enabled {
            return true;
        }
        let dir = self.user_data_sync_dir();
        if !self.dirs.user.exists() || !self.create_directory(&dir) {
            return false;
        }
        let mut failure = 0;
        for entry in entries(&self.dirs.user).filter(is_file) {
            let (path, name) = (entry.path(), name_of(&entry));
            let backup = dir.join(entry.file_name());
            if !path.extension().is_some_and(|e| e == "yaml" || e == "txt" || e == "habits")
                || same_contents(&backup, &path)
                || is_customized_copy(&path, &name)
            {
                continue;
            }
            if let Err(e) = fs::copy(&path, &backup) {
                self.log(format!("error backing up file {}: {e}", backup.display()));
                failure += 1;
            }
        }
        failure == 0
    }

    /// Moves files that versions before 1.0 left in the user's folder to `trash`.
    pub fn cleanup_trash(&self) -> bool {
        if !self.dirs.user.exists() {
            return false;
        }
        const OLD: [&str; 4] = [".bin", ".reverse.kct", ".userdb.kct.old", ".userdb.kct.snapshot"];
        let trash = self.dirs.user.join("trash");
        let mut failure = 0;
        for entry in entries(&self.dirs.user).filter(is_file) {
            let name = name_of(&entry);
            if name != "rime.log" && !OLD.iter().any(|end| name.ends_with(end)) {
                continue;
            }
            if !self.create_directory(&trash) {
                return false;
            }
            if let Err(e) = fs::rename(entry.path(), trash.join(entry.file_name())) {
                self.log(format!("error clean up file {}: {e}", entry.path().display()));
                failure += 1;
            }
        }
        failure == 0
    }

    /// Removes the log files of other days.
    pub fn clean_old_log_files(&self) -> bool {
        let Some(dir) = &self.log_dir else { return true };
        let today = log_date();
        let ours = |name: &str| name.starts_with(&self.app_name) && name.ends_with(".log");
        let (mut old, mut in_use): (Vec<DirEntry>, HashSet<OsString>) = Default::default();
        for entry in entries(dir) {
            let Ok(kind) = entry.file_type() else { continue };
            let name = name_of(&entry);
            if kind.is_file() && ours(&name) && !name.contains(&today) {
                old.push(entry);
            } else if kind.is_symlink()
                && let Ok(target) = fs::read_link(entry.path())
                && let Some(name) = target.file_name().filter(|n| ours(&n.to_string_lossy()))
            {
                in_use.insert(name.to_os_string());
            }
        }
        let mut success = true;
        for file in old.iter().filter(|f| !in_use.contains(&f.file_name())) {
            if let Err(e) = fs::remove_file(file.path()) {
                self.log(format!("{}: {e}", file.path().display()));
                success = false;
            }
        }
        success
    }
}

/// Those that have not been seen before, in order.
fn unique(ids: impl Iterator<Item = String>, seen: &mut HashSet<String>) -> Vec<String> {
    ids.filter(|id| seen.insert(id.clone())).collect()
}
