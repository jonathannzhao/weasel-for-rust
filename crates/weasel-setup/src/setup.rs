// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the program does for each command line: port of WeaselSetup.cpp and imesetup.cpp, with
//! the steps of the original's NSIS script around them.
//!
//! Administrator rights are asked for once. The process the user started keeps his own rights,
//! shows all windows and writes his settings; the machine's part runs in a second, elevated
//! instance that takes a plain profile name and nothing else from the first. That way the
//! settings reach the right person even when somebody else's password is typed in.
use crate::migrate::{Official, Outcome};
use crate::plan::*;
use crate::product::*;
use crate::system::{Gone, Journal, System, execute, execute_all};
use crate::text;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use weasel_deployer::dialog::Icon;
use weasel_style::{Label, UiLang};

/// What the options dialog starts with.
pub struct Choice {
    pub profile: &'static Profile,
    /// Empty: the default folder.
    pub user_dir: String,
    /// Only the user folder can be changed.
    pub modify: bool,
    pub can_remove: bool,
}
pub struct Chosen {
    pub profile: &'static Profile,
    pub user_dir: String,
}
pub enum Answer {
    Ok(Chosen),
    Cancel,
}
/// How the options dialog goes on after its "delete" button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    /// Declined or failed.
    No,
    /// The program was started from a package, which can be installed again.
    MayInstall,
    /// The program has removed itself; there is nothing left to install.
    Finished,
}

/// Windows, processes and rights.
pub trait Host {
    fn is_elevated(&self) -> bool;
    /// Runs this program once more with administrator rights and waits for its exit code;
    /// `None` when the user declines. This is the only prompt.
    fn run_elevated(&self, args: &str) -> Option<i32>;
    /// Starts an installed program with the user's ordinary rights.
    fn start(&self, program: &Path, args: &str, wait: bool);
    fn message(&self, text: &str, caption: &str, icon: Icon);
    fn confirm(&self, text: &str, caption: &str) -> bool;
    /// `remove` uninstalls while the dialog is open.
    fn choose(&self, initial: Choice, remove: &dyn Fn() -> Removed) -> Answer;
    /// Tells the user to wait until the result is dropped.
    fn busy(&self, text: &str) -> Box<dyn Any>;
    /// Until the result is dropped, programs do not start the server when they miss it. The
    /// deployer cannot run during that time.
    fn keep_server_off(&self) -> Box<dyn Any>;
    /// Takes over the user's data from the official version and notes in the log how it went,
    /// see [`crate::migrate`].
    fn take_over(&self, official: &Official, target: &Path, again: bool) -> Outcome;
    fn print(&self, text: &str);
    /// One line in the log. With silent options it is the only place where a failure is told.
    fn log(&self, line: &str);
}

const DONE: i32 = 0;
const FAILED: i32 = 1;
/// Done, except that data of the official version are missing or incomplete.
const DONE_WITHOUT_ALL_DATA: i32 = 2;
/// Between the two instances: done, but some files disappear only when Windows restarts.
/// The number installers use for this.
const DONE_AFTER_RESTART: i32 = 3010;
const OLD_FILES_IN_USE: &str = "old files are in use and go when Windows restarts";

const MIGRATE: &str = "/migrate";
const MACHINE_INSTALL: &str = "/machine-install";
const MACHINE_UNINSTALL: &str = "/machine-uninstall";
/// No messages, not even about failures.
const QUIET: &str = "quiet";
const DRY_RUN: &str = "--dry-run";

pub struct Setup<'a> {
    pub sys: &'a RefCell<dyn System + 'a>,
    pub host: &'a dyn Host,
    pub at: Layout,
}

fn language_name(lang: UiLang) -> &'static str {
    match lang {
        UiLang::Hans => "chs",
        UiLang::Hant => "cht",
        UiLang::English => "eng",
    }
}

fn all_data(data: &Outcome) -> bool {
    match data {
        Outcome::NothingThere | Outcome::HasData => true,
        Outcome::Done(report) => report.is_complete(),
        Outcome::Failed(_) => false,
    }
}

impl Setup<'_> {
    /// Options are compared exactly, like the original does; anything else opens the dialog.
    pub fn run(&mut self, args: &[String]) -> i32 {
        let dry_run = args.iter().any(|a| a == DRY_RUN);
        let args: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != DRY_RUN).collect();
        match args.as_slice() {
            // what the first instance asks of the elevated one
            [MACHINE_INSTALL, profile, lang, rest @ ..] => {
                let known = [UiLang::Hans, UiLang::Hant, UiLang::English];
                self.at.lang = known.into_iter().find(|l| language_name(*l) == *lang).unwrap_or(self.at.lang);
                let profile = find_profile(profile);
                if dry_run {
                    return self.print_install(profile, None);
                }
                return self.machine_install(profile, rest.contains(&QUIET));
            }
            [MIGRATE, ..] if dry_run => {
                self.print_migration(true);
                return DONE;
            }
            [MIGRATE, rest @ ..] => return self.migrate_again(rest.contains(&QUIET)),
            [MACHINE_UNINSTALL, ..] if dry_run => return self.print_uninstall(),
            [MACHINE_UNINSTALL, rest @ ..] => return self.machine_uninstall(rest.contains(&QUIET)),
            _ => {}
        }
        let line = args.join(" ");
        let setting = |name: &'static str, value: &str| self.set_user_value(dry_run, REG_KEY, name, value);
        if let Some(dir) = line.strip_prefix("/userdir:") {
            return setting("RimeUserDir", dir);
        }
        match line.as_str() {
            "/?" | "/help" => {
                self.host.message(text::HELP.get(self.at.lang), "WeaselSetup", Icon::Information);
                DONE
            }
            "/ls" => setting("Language", "chs"),
            "/lt" => setting("Language", "cht"),
            "/le" => setting("Language", "eng"),
            "/eu" => self.set_user_value(dry_run, UPDATES_KEY, "CheckForUpdates", "1"),
            "/du" => self.set_user_value(dry_run, UPDATES_KEY, "CheckForUpdates", "0"),
            "/toggleime" => setting("ToggleImeOnOpenClose", "yes"),
            "/toggleascii" => setting("ToggleImeOnOpenClose", "no"),
            "/testing" => setting("UpdateChannel", "testing"),
            "/release" => setting("UpdateChannel", "release"),
            "/u" | "/uninstall" if dry_run => self.print_uninstall(),
            "/u" => self.uninstall(true),
            "/uninstall" => {
                let lang = self.at.lang;
                if !self.host.confirm(text::CONFIRM_UNINSTALL.get(lang), DISPLAY_NAME.get(lang)) {
                    return FAILED;
                }
                self.uninstall(false)
            }
            _ => {
                let direct =
                    [("/s", "hans"), ("/t", "hant"), ("/hk", "hongkong"), ("/mc", "macau"), ("/sg", "singapore")];
                match direct.iter().find(|(option, _)| *option == line) {
                    Some((_, profile)) if dry_run => self.print_install(find_profile(profile), None),
                    Some((_, profile)) => self.install(find_profile(profile), None, true),
                    None => self.custom_install(line == "/i", dry_run),
                }
            }
        }
    }

    fn installed(&self) -> bool {
        let sys = self.sys.borrow();
        sys.get_value(&machine(REG_KEY), "WeaselRoot").is_some() && sys.is_file(&self.at.program.join(SETUP_EXE))
    }

    /// Language and folder of an earlier installation; true when there was one.
    fn stored_choice(&self) -> (&'static Profile, String, bool) {
        let sys = self.sys.borrow();
        let get = |name| sys.get_value(&user(REG_KEY), name);
        let user_dir = match get("RimeUserDir") {
            Some(RegValue::Text(dir)) => dir,
            _ => String::new(),
        };
        match (get("Profile"), get("Hant")) {
            (Some(RegValue::Text(p)), _) if !p.is_empty() => (find_profile(&p), user_dir, true),
            (_, Some(RegValue::Number(hant))) => {
                (find_profile(if hant != 0 { "hant" } else { "hans" }), user_dir, true)
            }
            _ => (find_profile("hans"), user_dir, false),
        }
    }

    fn custom_install(&self, installing: bool, dry_run: bool) -> i32 {
        let (mut profile, mut user_dir, stored) = self.stored_choice();
        let in_place = self.at.in_place(&*self.sys.borrow());
        // Started from somewhere else, the program brings files to install.
        let modify = !installing && in_place && self.installed();
        if dry_run && modify {
            self.print_plan("as the user", &install_user(&*self.sys.borrow(), &self.at, profile, Some(&user_dir)));
            return DONE;
        }
        if dry_run {
            return self.print_install(profile, Some(&user_dir));
        }
        let silent = installing && stored;
        if !silent {
            let initial = Choice { profile, user_dir: user_dir.clone(), modify, can_remove: self.installed() };
            let finished = Cell::new(false);
            let remove = || match self.uninstall(false) {
                DONE if in_place => {
                    finished.set(true);
                    Removed::Finished
                }
                DONE => Removed::MayInstall,
                _ => Removed::No,
            };
            match self.host.choose(initial, &remove) {
                Answer::Ok(chosen) => (profile, user_dir) = (chosen.profile, chosen.user_dir),
                Answer::Cancel if finished.get() => return DONE,
                Answer::Cancel if !installing => return FAILED,
                // with /i, cancelling only means to keep what was proposed
                Answer::Cancel => {}
            }
        }
        if modify && self.installed() {
            self.modify(profile, &user_dir)
        } else {
            self.install(profile, Some(&user_dir), silent)
        }
    }

    fn fail(&self, silent: bool, caption: Label, details: &str) -> i32 {
        self.host.log(&format!("{}: {details}", caption.get(UiLang::English)));
        if !silent {
            self.host.message(details, caption.get(self.at.lang), Icon::Error);
        }
        FAILED
    }

    /// `user_dir` = `None` keeps the stored folder; "" is the default one.
    fn install(&self, profile: &'static Profile, user_dir: Option<&str>, silent: bool) -> i32 {
        let lang = self.at.lang;
        // Find out what is missing before anybody is asked for a password.
        if let Err(missing) = install_machine(&*self.sys.borrow(), &self.at, profile) {
            return self.fail(silent, text::INSTALL_FAILED, &format!("{}\n{missing}", text::MISSING_FILE.get(lang)));
        }
        let busy = (!silent).then(|| self.host.busy(text::INSTALLING.get(lang)));
        let off = self.host.keep_server_off();
        self.sys.borrow_mut().stop_server();
        let code = if self.host.is_elevated() {
            self.machine_install(profile, silent)
        } else {
            let args = format!("{MACHINE_INSTALL} {} {}", profile.value, language_name(lang));
            self.run_elevated(&args, silent).unwrap_or(FAILED)
        };
        if code != DONE && code != DONE_AFTER_RESTART {
            // The other instance has told why. An installed version goes on working.
            drop(off);
            self.start_server();
            return FAILED;
        }

        let settings = install_user(&*self.sys.borrow(), &self.at, profile, user_dir);
        if let Err(e) = self.apply(&settings) {
            return self.fail(silent, text::INSTALL_FAILED, &e);
        }
        // Before anything of ours makes files in the user folder.
        let data = self.host.take_over(&self.official(), &self.user_dir(), false);
        drop(off);
        // First its data are built, asking for schemas and look; then the server may use them. As
        // soon as there is a keyboard, programs start the server, so that comes later, too: a
        // server that is too early makes the dictionary which was to begin with the user's words.
        let deploy = if silent { "/deploy" } else { "/install" };
        self.host.start(&self.at.program.join(DEPLOYER_EXE), deploy, true);
        let keyboard = add_keyboard(&*self.sys.borrow(), profile);
        let warning = match keyboard {
            None => Some((text::LANGUAGE_NOT_FOUND, String::new())),
            Some(plan) => self.apply(&plan).err().map(|why| (text::KEYBOARD_FAILED, why)),
        };
        if let Some((warning, why)) = &warning {
            self.host.log(format!("{} {why}", warning.get(UiLang::English)).trim_end());
        }
        self.start_server();
        drop(busy);

        if !silent {
            if let Some((warning, _)) = warning {
                self.host.message(warning.get(lang), text::INSTALLED.get(lang), Icon::Warning);
            }
            let more = self.about_data(&data);
            if more.is_some() {
                self.done(text::INSTALLED_INFO, text::INSTALLED, code, more);
            }
            // The window tells that it is there better than words. Who has not given it anything to read sees where that goes.
            let page = if self.sys.borrow().is_dir(&self.user_dir().join("texts")) { "/show look" } else { "/show learn" };
            self.host.start(&self.at.program.join(DEPLOYER_EXE), page, false);
        }
        if all_data(&data) { DONE } else { DONE_WITHOUT_ALL_DATA }
    }

    fn done(&self, info: Label, caption: Label, code: i32, more: Option<String>) {
        let lang = self.at.lang;
        let mut message = info.get(lang).to_string();
        for part in more.into_iter().chain((code == DONE_AFTER_RESTART).then(|| text::AFTER_RESTART.get(lang).into())) {
            message += "\n\n";
            message += &part;
        }
        self.host.message(&message, caption.get(lang), Icon::Information);
    }

    // ---- data of the official version ----

    fn folder(&self, key: RegKey, name: &str) -> Option<PathBuf> {
        match self.sys.borrow().get_value(&key, name) {
            Some(RegValue::Text(s)) if !s.is_empty() => Some(PathBuf::from(s)),
            _ => None,
        }
    }
    fn official(&self) -> Official {
        let chosen = self.folder(user(OFFICIAL_USER_KEY), "RimeUserDir");
        Official {
            user_dir: chosen.unwrap_or_else(|| self.at.official_user_dir.clone()),
            program: self.folder(machine(OFFICIAL_MACHINE_KEY), "WeaselRoot"),
        }
    }
    /// Where our programs look, too.
    fn user_dir(&self) -> PathBuf {
        self.folder(user(REG_KEY), "RimeUserDir").unwrap_or_else(|| self.at.default_user_dir.clone())
    }

    /// `/migrate`: also merges what the official version has learnt since the first time.
    fn migrate_again(&self, silent: bool) -> i32 {
        let lang = self.at.lang;
        let busy = (!silent).then(|| self.host.busy(text::MIGRATING.get(lang)));
        let off = self.host.keep_server_off();
        self.sys.borrow_mut().stop_server();
        let data = self.host.take_over(&self.official(), &self.user_dir(), true);
        drop(off);
        let deployer = self.at.program.join(DEPLOYER_EXE);
        if matches!(data, Outcome::Done(_)) && self.sys.borrow().is_file(&deployer) {
            self.host.start(&deployer, "/deploy", true); // schemas may have come along
        }
        self.start_server();
        drop(busy);
        if !silent {
            let icon = if all_data(&data) { Icon::Information } else { Icon::Warning };
            let message = self.about_data(&data).unwrap_or_else(|| text::NOTHING_TO_MIGRATE.get(lang).into());
            self.host.message(&message, DISPLAY_NAME.get(lang), icon);
        }
        match data {
            Outcome::Done(_) if all_data(&data) => DONE,
            Outcome::Done(_) => DONE_WITHOUT_ALL_DATA,
            _ => FAILED,
        }
    }

    /// What the user should know about it.
    fn about_data(&self, data: &Outcome) -> Option<String> {
        let lang = self.at.lang;
        let report = match data {
            Outcome::NothingThere | Outcome::HasData => return None,
            Outcome::Failed(why) => return Some(format!("{}\n{why}", text::MIGRATION_FAILED.get(lang))),
            Outcome::Done(report) => report,
        };
        let records: usize = report.dictionaries.iter().map(|d| d.theirs).sum();
        let filled = |text: Label| {
            text.get(lang)
                .replace("{files}", &report.files.to_string())
                .replace("{dictionaries}", &report.dictionaries.len().to_string())
                .replace("{records}", &records.to_string())
                .replace("{kept}", &report.kept.len().to_string())
        };
        let mut parts = vec![filled(text::MIGRATED)];
        if !report.kept.is_empty() {
            parts.push(filled(text::MIGRATION_KEPT));
        }
        if report.recent_may_be_missing {
            parts.push(filled(text::RECENT_MAY_BE_MISSING));
        }
        if !report.damaged.is_empty() {
            parts.push(format!("{} {}", text::DAMAGED_DICTIONARIES.get(lang), report.damaged.join(", ")));
        }
        Some(parts.join("\n"))
    }

    fn start_server(&self) {
        let server = self.at.program.join(SERVER_EXE);
        if self.sys.borrow().is_file(&server) {
            self.host.start(&server, "", false);
        }
    }

    fn apply(&self, plan: &[Action]) -> Result<(), String> {
        check(plan, &self.at)?;
        let mut sys = self.sys.borrow_mut();
        execute(plan, &mut *sys)?.commit(&mut *sys);
        Ok(())
    }

    fn modify(&self, profile: &Profile, user_dir: &str) -> i32 {
        let settings = install_user(&*self.sys.borrow(), &self.at, profile, Some(user_dir));
        if let Err(e) = self.apply(&settings) {
            return self.fail(false, text::INSTALL_FAILED, &e);
        }
        // Everything is built anew in the new folder, then the server opens it.
        self.sys.borrow_mut().stop_server();
        self.host.start(&self.at.program.join(DEPLOYER_EXE), "/deploy", true);
        self.start_server();
        self.done(text::MODIFIED_INFO, text::MODIFIED, DONE, None);
        DONE
    }

    fn uninstall(&self, silent: bool) -> i32 {
        let busy = (!silent).then(|| self.host.busy(text::UNINSTALLING.get(self.at.lang)));
        let off = self.host.keep_server_off();
        // The keyboard goes first, while Windows still knows what it is.
        let plan = remove_keyboards(&*self.sys.borrow());
        let mut problem = None;
        let removed = check(&plan, &self.at).and_then(|_| execute(&plan, &mut *self.sys.borrow_mut()));
        // An entry that stays in his list can be removed by the user; all the rest cannot.
        let keyboards = removed.unwrap_or_else(|e| {
            problem = Some(e);
            Journal::default()
        });
        let code = if self.host.is_elevated() {
            self.machine_uninstall(silent)
        } else {
            match self.run_elevated(MACHINE_UNINSTALL, silent) {
                Some(code) => code,
                None => {
                    // declined: as if nothing had happened
                    keyboards.undo(&mut *self.sys.borrow_mut());
                    drop(off);
                    self.start_server();
                    return FAILED;
                }
            }
        };
        // As long as the user can try again, his settings stay.
        let failed = code != DONE && code != DONE_AFTER_RESTART;
        if failed && self.sys.borrow().key_exists(&machine(UNINSTALL_KEY)) {
            return FAILED;
        }
        let traces = uninstall_user(&self.at);
        if check(&traces, &self.at).is_ok() {
            // leftovers in the user's own keys are harmless
            execute_all(&traces, &mut *self.sys.borrow_mut());
        }
        drop(busy);
        if failed {
            return FAILED;
        }
        if let Some(e) = problem {
            return self.fail(silent, text::UNINSTALL_FAILED, &e);
        }
        if !silent {
            self.done(text::UNINSTALLED_INFO, text::UNINSTALLED, code, None);
        }
        DONE
    }

    fn run_elevated(&self, args: &str, silent: bool) -> Option<i32> {
        let args = if silent { format!("{args} {QUIET}") } else { args.to_string() };
        let code = self.host.run_elevated(&args);
        if code.is_none() {
            self.host.log("administrator rights were not given");
        }
        code
    }

    // ---- the elevated instance ----

    fn machine_install(&self, profile: &'static Profile, silent: bool) -> i32 {
        let plan = install_machine(&*self.sys.borrow(), &self.at, profile);
        let done = plan.and_then(|plan| {
            check(&plan, &self.at)?;
            let mut sys = self.sys.borrow_mut();
            let gone = execute(&plan, &mut *sys)?.commit(&mut *sys);
            let old = remove_earlier_menus(&*sys, &self.at);
            check(&old, &self.at)?;
            execute_all(&old, &mut *sys).0.iter().for_each(|f| self.host.log(f));
            Ok(gone)
        });
        match done {
            Ok(Gone::Now) => DONE,
            Ok(Gone::AfterRestart) => {
                self.host.log(OLD_FILES_IN_USE);
                DONE_AFTER_RESTART
            }
            Err(e) => self.fail(silent, text::INSTALL_FAILED, &e),
        }
    }

    fn machine_uninstall(&self, silent: bool) -> i32 {
        let plan = uninstall_machine(&*self.sys.borrow(), &self.at);
        let mut later = false;
        // the second part one by one: it ends with the first failure
        for (i, part) in [&plan.installation[..]].into_iter().chain(plan.uninstaller.chunks(1)).enumerate() {
            if let Err(e) = check(part, &self.at) {
                return self.fail(silent, text::UNINSTALL_FAILED, &e);
            }
            let (failures, gone) = execute_all(part, &mut *self.sys.borrow_mut());
            if !failures.is_empty() {
                return self.fail(silent, text::UNINSTALL_FAILED, &failures.join("\n"));
            }
            // That this program itself is in use, which is in the second part, needs no telling.
            later |= i == 0 && gone == Gone::AfterRestart;
        }
        if !later {
            return DONE;
        }
        self.host.log(OLD_FILES_IN_USE);
        DONE_AFTER_RESTART
    }

    // ---- single settings and --dry-run ----

    fn set_user_value(&self, dry_run: bool, key: &str, name: &'static str, value: &str) -> i32 {
        let plan = [Action::SetValue { key: user(key), name, value: RegValue::Text(value.to_string()) }];
        if dry_run {
            self.print_plan("as the user", &plan);
            return DONE;
        }
        self.apply(&plan).map_or(FAILED, |_| DONE)
    }

    fn print_plan(&self, title: &str, plan: &[Action]) {
        let mut out = format!("{title}:\n");
        for action in plan {
            out += &format!("  {action}\n");
        }
        if let Err(e) = check(plan, &self.at) {
            out += &format!("REFUSED: {e}\n");
        }
        self.host.print(&out);
    }

    fn print_install(&self, profile: &'static Profile, user_dir: Option<&str>) -> i32 {
        let sys = self.sys.borrow();
        let plan = match install_machine(&*sys, &self.at, profile) {
            Ok(plan) => plan,
            Err(missing) => {
                self.host.print(&format!("{}\n{missing}\n", text::MISSING_FILE.get(self.at.lang)));
                return FAILED;
            }
        };
        self.print_plan("with administrator rights", &plan);
        let mut plan = install_user(&*sys, &self.at, profile, user_dir);
        let keyboard = add_keyboard(&*sys, profile);
        plan.extend(keyboard.iter().flatten().cloned());
        self.print_plan("as the user", &plan);
        self.print_migration(false);
        self.host.print(&format!("then start {DEPLOYER_EXE} and {SERVER_EXE}\n"));
        if keyboard.is_none() {
            self.host.print(&format!("{}\n", text::LANGUAGE_NOT_FOUND.get(self.at.lang)));
        }
        DONE
    }

    fn print_migration(&self, again: bool) {
        let how = if again { "merging it into" } else { "unless there are files already in" };
        let Official { user_dir, program } = self.official();
        let mut line = format!("  take over data    {}  {how} {}\n", user_dir.display(), self.user_dir().display());
        if let Some(program) = program {
            line += &format!("  meanwhile without {}\n", program.join(OFFICIAL_SERVER_EXE).display());
        }
        self.host.print(&line);
    }

    fn print_uninstall(&self) -> i32 {
        let sys = self.sys.borrow();
        self.print_plan("as the user", &remove_keyboards(&*sys));
        let machine = uninstall_machine(&*sys, &self.at);
        self.print_plan("with administrator rights", &machine.installation);
        self.print_plan("with administrator rights, if nothing is left", &machine.uninstaller);
        self.print_plan("as the user", &uninstall_user(&self.at));
        DONE
    }
}
