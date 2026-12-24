// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Executes plans and takes them back. All contact with the machine goes through [`System`],
//! so the logic here runs in tests on an invented one.
use crate::plan::{Action, RegKey, RegValue, Shortcut};
use std::path::{Path, PathBuf};

pub type Result<T = ()> = std::result::Result<T, String>;

/// Whether something disappeared at once or only will at the next start of Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone {
    Now,
    AfterRestart,
}

pub trait System {
    fn is_file(&self, path: &Path) -> bool;
    fn is_dir(&self, path: &Path) -> bool;
    fn same_file(&self, a: &Path, b: &Path) -> bool;
    /// Names of the files directly in a folder, in any order; nothing if there is no folder.
    fn files_in(&self, dir: &Path) -> Vec<String>;
    fn read_file(&self, path: &Path) -> Option<String>;
    fn create_dir(&mut self, path: &Path) -> Result;
    /// Leaves a folder that is not empty and tells so.
    fn remove_dir(&mut self, path: &Path) -> Result<bool>;
    fn copy_file(&mut self, from: &Path, to: &Path) -> Result;
    fn write_file(&mut self, path: &Path, text: &str) -> Result;
    /// Works for a DLL that programs have loaded, too.
    fn rename(&mut self, from: &Path, to: &Path) -> Result;
    /// A file in use disappears from its folder at once and from the disk later.
    fn delete_file(&mut self, path: &Path) -> Result<Gone>;
    fn delete_tree(&mut self, path: &Path) -> Result;
    fn create_shortcut(&mut self, shortcut: &Shortcut) -> Result;

    fn key_exists(&self, key: &RegKey) -> bool;
    fn get_value(&self, key: &RegKey, name: &str) -> Option<RegValue>;
    /// Creates the key if necessary.
    fn set_value(&mut self, key: &RegKey, name: &str, value: &RegValue) -> Result;
    fn delete_value(&mut self, key: &RegKey, name: &str) -> Result;
    /// With all subkeys. No key is no error.
    fn delete_key(&mut self, key: &RegKey) -> Result;
    /// False when it still has values or subkeys.
    fn delete_empty_key(&mut self, key: &RegKey) -> Result<bool>;

    /// The languages in the current user's list.
    fn user_languages(&self) -> Vec<u16>;
    /// Whether the current user's list has our keyboard under that language.
    fn has_keyboard(&self, lang: u16) -> bool;
    fn service_registered(&self) -> bool;
    /// The actions about classes, profiles, categories and keyboards.
    fn text_service(&mut self, action: &Action) -> Result;
    fn stop_server(&mut self);
}

/// How to take one executed step back.
#[derive(Debug)]
enum Undo {
    DeleteFile(PathBuf),
    /// Puts a replaced or deleted file back.
    Rename { from: PathBuf, to: PathBuf },
    RemoveDir(PathBuf),
    Value { key: RegKey, name: &'static str, old: Option<RegValue> },
    EmptyKey(RegKey),
    TextService(Action),
}

/// What an executed plan has done so far.
#[derive(Default, Debug)]
pub struct Journal {
    steps: Vec<Undo>,
    /// Updating writes over the registration of the installed version, which stays valid when
    /// that fails: then there is nothing to unregister.
    update: bool,
    /// Replaced and deleted files under temporary names.
    set_aside: Vec<PathBuf>,
}

impl Journal {
    /// Takes everything back, last step first. Goes on after a failure and reports it.
    pub fn undo(self, sys: &mut dyn System) -> Vec<String> {
        let mut failures = Vec::new();
        for step in self.steps.into_iter().rev() {
            let done = match &step {
                Undo::DeleteFile(p) if !sys.is_file(p) => Ok(()), // never came into being
                Undo::DeleteFile(p) => sys.delete_file(p).map(|_| ()),
                Undo::Rename { from, to } => sys.rename(from, to),
                Undo::RemoveDir(p) => sys.remove_dir(p).map(|_| ()),
                Undo::Value { key, name, old: Some(old) } => sys.set_value(key, name, old),
                Undo::Value { key, name, old: None } => sys.delete_value(key, name),
                Undo::EmptyKey(key) => sys.delete_empty_key(key).map(|_| ()),
                Undo::TextService(a) => sys.text_service(a),
            };
            if let Err(e) = done {
                failures.push(format!("{step:?}: {e}"));
            }
        }
        failures
    }

    /// The point of no return: replaced files are deleted for good.
    pub fn commit(self, sys: &mut dyn System) -> Gone {
        let mut gone = Gone::Now;
        for file in self.set_aside {
            if sys.delete_file(&file) != Ok(Gone::Now) {
                gone = Gone::AfterRestart;
            }
        }
        gone
    }

    /// Moves a file out of the way, under a name that is still free.
    fn set_file_aside(&mut self, sys: &mut dyn System, path: &Path) -> Result {
        let name = path.file_name().ok_or("no file name")?.to_string_lossy().into_owned();
        let old = (0..1000).map(|i| path.with_file_name(format!("{name}.old.{i}"))).find(|p| !sys.is_file(p));
        let old = old.ok_or_else(|| format!("{}: too many old copies", path.display()))?;
        sys.rename(path, &old)?;
        self.steps.push(Undo::Rename { from: old.clone(), to: path.to_path_buf() });
        self.set_aside.push(old);
        Ok(())
    }

    fn set_value(&mut self, sys: &mut dyn System, key: &RegKey, name: &'static str, value: &RegValue) -> Result {
        // Keys that come into being on the way: undoing removes the innermost one first.
        let mut path = key.path.as_str();
        let mut missing = Vec::new();
        while !path.is_empty() {
            let k = RegKey { root: key.root, path: path.to_string() };
            if sys.key_exists(&k) {
                break;
            }
            missing.push(Undo::EmptyKey(k));
            path = path.rsplit_once('\\').map_or("", |(parent, _)| parent);
        }
        self.steps.extend(missing.into_iter().rev());
        self.steps.push(Undo::Value { key: key.clone(), name, old: sys.get_value(key, name) });
        sys.set_value(key, name, value)
    }

    fn register(&mut self, sys: &mut dyn System, action: &Action, undo: Action) -> Result {
        if !self.update {
            self.steps.push(Undo::TextService(undo));
        }
        sys.text_service(action)
    }

    fn execute(&mut self, action: &Action, sys: &mut dyn System) -> Result {
        match action {
            Action::StopServer => sys.stop_server(),
            Action::CreateDir(p) => {
                if !sys.is_dir(p) {
                    sys.create_dir(p)?;
                    self.steps.push(Undo::RemoveDir(p.clone()));
                }
            }
            Action::CopyFile { to, .. } | Action::WriteFile { to, .. } => {
                if sys.is_file(to) {
                    self.set_file_aside(sys, to)?;
                }
                // noted first: a copy that breaks off half-way leaves a file behind
                self.steps.push(Undo::DeleteFile(to.clone()));
                match action {
                    Action::CopyFile { from, .. } => sys.copy_file(from, to)?,
                    Action::WriteFile { text, .. } => sys.write_file(to, text)?,
                    _ => {}
                }
            }
            Action::CreateShortcut(s) => {
                if sys.is_file(&s.link) {
                    self.set_file_aside(sys, &s.link)?;
                }
                self.steps.push(Undo::DeleteFile(s.link.clone()));
                sys.create_shortcut(s)?;
            }
            Action::SetValue { key, name, value } => self.set_value(sys, key, name, value)?,
            Action::RegisterClass(_) => self.register(sys, action, Action::UnregisterClasses)?,
            Action::RegisterProfiles { .. } => self.register(sys, action, Action::UnregisterProfiles)?,
            Action::RegisterCategories => self.register(sys, action, Action::UnregisterCategories)?,
            // vanishes together with the profiles
            Action::EnableProfiles(_) => sys.text_service(action)?,
            Action::AddKeyboard(lang) => {
                self.steps.push(Undo::TextService(Action::RemoveKeyboard(*lang)));
                sys.text_service(action)?;
            }
            Action::RemoveKeyboard(lang) => {
                self.steps.push(Undo::TextService(Action::AddKeyboard(*lang)));
                sys.text_service(action)?;
            }
            Action::DeleteFile(p) => {
                if sys.is_file(p) {
                    self.set_file_aside(sys, p)?;
                }
            }
            Action::RemoveDir(p) => {
                if sys.is_dir(p) {
                    sys.remove_dir(p)?;
                }
            }
            Action::DeleteLogs(p) => {
                if sys.is_dir(p) {
                    sys.delete_tree(p)?;
                }
            }
            Action::DeleteValue { key, name } => {
                if let Some(old) = sys.get_value(key, name) {
                    sys.delete_value(key, name)?;
                    self.steps.push(Undo::Value { key: key.clone(), name, old: Some(old) });
                }
            }
            Action::DeleteKey(k) => sys.delete_key(k)?,
            Action::DeleteEmptyKey(k) => {
                sys.delete_empty_key(k)?;
            }
            Action::UnregisterProfiles | Action::UnregisterCategories | Action::UnregisterClasses => {
                sys.text_service(action)?
            }
        }
        Ok(())
    }
}

/// Executes a plan completely or not at all. On failure everything done so far is taken back
/// and the message tells which step failed.
pub fn execute(plan: &[Action], sys: &mut dyn System) -> Result<Journal> {
    let mut journal = Journal { update: sys.service_registered(), ..Default::default() };
    for action in plan {
        if let Err(e) = journal.execute(action, sys) {
            let mut message = format!("{action}\n{e}");
            for f in journal.undo(sys) {
                message.push_str(&format!("\nnot taken back: {f}"));
            }
            return Err(message);
        }
    }
    Ok(journal)
}

/// For removing: one obstacle must not keep all the rest in place. Doing it again picks up what
/// was left. Files are deleted at once, so that their folders are empty in time.
pub fn execute_all(plan: &[Action], sys: &mut dyn System) -> (Vec<String>, Gone) {
    let mut failures = Vec::new();
    let mut gone = Gone::Now;
    for action in plan {
        let done = match action {
            Action::DeleteFile(p) if !sys.is_file(p) => Ok(()),
            Action::DeleteFile(p) => sys.delete_file(p).map(|g| {
                if g == Gone::AfterRestart {
                    gone = g;
                }
            }),
            _ => Journal::default().execute(action, sys),
        };
        if let Err(e) = done {
            failures.push(format!("{action}\n{e}"));
        }
    }
    (failures, gone)
}
