// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! An invented machine with an official Weasel on it, and a user who answers questions.
#![allow(dead_code)]
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use weasel_deployer::dialog::Icon;
use weasel_setup::migrate::{Official, Outcome};
use weasel_setup::plan::*;
use weasel_setup::product::*;
use weasel_setup::setup::*;
use weasel_setup::system::*;
use weasel_style::UiLang;

pub const HANS: u16 = 0x0804;
pub const ENGLISH: u16 = 0x0409;
pub const PINYIN: &str = "{81D4E9C9-1D3B-41BC-9E6C-4B40BF79E35E}{FA550B04-5AD7-411F-A5AC-CA038EC515D7}";
pub const OFFICIAL: &str = "{A3F4CDED-B1E9-41EE-9CA6-7B4D0DE6CB0A}{3D02CAB6-2B8E-4781-BA20-1C9267529467}";
pub const OURS: &str = "ours";

/// Everything installing could change.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct State {
    pub dirs: BTreeSet<PathBuf>,
    pub files: BTreeMap<PathBuf, String>,
    pub registry: BTreeMap<RegKey, BTreeMap<String, String>>,
    pub classes: BTreeSet<PathBuf>,
    pub profiles: BTreeSet<u16>,
    pub categories: bool,
    pub languages: Vec<u16>,
    pub keyboards: Vec<(u16, String)>,
}

/// Compares and shows only what differs.
pub fn assert_same(now: &State, expected: &State, when: &str) {
    let lines = |s: &State| -> BTreeSet<String> {
        let mut all: BTreeSet<String> = s.dirs.iter().map(|d| format!("folder {}", d.display())).collect();
        all.extend(s.files.iter().map(|(f, text)| format!("file {} {text:?}", f.display())));
        all.extend(s.registry.iter().flat_map(|(k, values)| {
            let values = values.iter().map(move |(n, v)| format!("{k} {n} = {v}"));
            [format!("key {k}")].into_iter().chain(values)
        }));
        all.extend(s.classes.iter().map(|c| format!("class {}", c.display())));
        all.insert(format!("profiles {:?} categories {}", s.profiles, s.categories));
        all.insert(format!("languages {:?} keyboards {:?}", s.languages, s.keyboards));
        all
    };
    let (now_, expected_) = (lines(now), lines(expected));
    let more: Vec<_> = now_.difference(&expected_).collect();
    let less: Vec<_> = expected_.difference(&now_).collect();
    assert!(now == expected, "{when}\nunexpected: {more:#?}\nmissing: {less:#?}");
}

pub struct Fake {
    pub state: State,
    /// Can be moved, but neither deleted nor overwritten.
    pub in_use: BTreeSet<PathBuf>,
    pub elevated: bool,
    /// Whether programs would find a server.
    pub server: bool,
    /// The n-th change fails.
    pub fail_at: Option<usize>,
    pub changes: usize,
    pub violations: Vec<String>,
}

pub fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}
pub const PROGRAM: &str = r"C:\Program Files\WeaselRS";
pub const PACKAGE: &str = r"D:\Downloads\weasel-rs";
pub const LOGS: &str = r"C:\Users\me\AppData\Local\Temp\rime.weasel-rs";

pub fn layout(source: &str) -> Layout {
    Layout {
        source: p(source),
        program: p(PROGRAM),
        start_menu: p(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs"),
        logs: p(LOGS),
        default_user_dir: p(r"C:\Users\me\AppData\Roaming\RimeRS"),
        official_user_dir: p(r"C:\Users\me\AppData\Roaming\Rime"),
        system: p(r"C:\Windows\System32"),
        lang: UiLang::Hans,
    }
}

impl Fake {
    pub fn new() -> Fake {
        let mut f = Fake {
            state: State::default(),
            in_use: BTreeSet::new(),
            elevated: false,
            server: false,
            fail_at: None,
            changes: 0,
            violations: vec![],
        };
        // what belongs to others
        f.put(r"C:\Windows\System32\weasel.dll", "official");
        f.put(r"C:\Program Files\Rime\weasel-0.18.0\WeaselServer.exe", "official");
        f.put(r"C:\Users\me\AppData\Roaming\Rime\luna_pinyin.userdb", "official");
        f.put(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\小狼毫输入法\【小狼毫】重新部署.lnk", "official");
        f.value(machine(OFFICIAL_MACHINE_KEY), "WeaselRoot", r"C:\Program Files\Rime\weasel-0.18.0");
        f.value(machine(&format!(r"SOFTWARE\Classes\CLSID\{}", &OFFICIAL[..38])), "", "official");
        f.value(machine(RUN_KEY), "WeaselServer", "official");
        f.value(user(r"SOFTWARE\Rime\Weasel"), "Profile", "hant");
        f.value(user(r"SOFTWARE\Microsoft\CTF\TIP\official"), "Enable", "1");
        // what every Windows has
        f.value(machine(r"SOFTWARE\Microsoft\CTF\TIP\another"), "", "x");
        f.value(machine(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\another"), "DisplayName", "x");
        f.value(machine(r"SOFTWARE\Microsoft\Windows\Windows Error Reporting"), "x", "x");
        f.put(r"C:\Users\me\AppData\Local\Temp\x.tmp", "x");
        f.state.languages = vec![ENGLISH, HANS];
        f.state.keyboards =
            vec![(ENGLISH, "00000409".into()), (HANS, PINYIN.into()), (HANS, OFFICIAL.into())];
        // a package to install
        for file in REQUIRED.iter().chain(&["README.txt", r"data\opencc\t2s.json", r"data\opencc\TSCharacters.ocd2"]) {
            f.put(&format!(r"{PACKAGE}\{file}"), "v1");
        }
        f.put(&format!(r"{PACKAGE}\data\notes.docx"), "not ours to install");
        f
    }
    pub fn put(&mut self, path: &str, text: &str) {
        let path = p(path);
        for dir in path.ancestors().skip(1) {
            self.state.dirs.insert(dir.to_path_buf());
        }
        self.state.files.insert(path, text.into());
    }
    fn create_key(&mut self, key: &RegKey) {
        let mut path = key.path.as_str();
        loop {
            self.state.registry.entry(RegKey { root: key.root, path: path.into() }).or_default();
            match path.rsplit_once('\\') {
                Some((parent, _)) => path = parent,
                None => break,
            }
        }
    }
    pub fn value(&mut self, key: RegKey, name: &str, value: &str) {
        self.create_key(&key);
        self.state.registry.get_mut(&key).unwrap().insert(name.into(), value.into());
    }
    /// Counts a change and tells whether this one shall fail.
    fn change(&mut self, needs_admin: bool, what: String) -> Result {
        self.changes += 1;
        if needs_admin && !self.elevated {
            self.violations.push(format!("without rights: {what}"));
            return Err("access denied".into());
        }
        if self.fail_at == Some(self.changes) {
            return Err("made to fail".into());
        }
        Ok(())
    }
    fn file_change(&mut self, path: &Path, what: &str) -> Result {
        self.change(!path.starts_with(r"C:\Users"), format!("{what} {}", path.display()))
    }
    fn key_change(&mut self, key: &RegKey, what: &str) -> Result {
        if key.root == Root::User && self.elevated && key.path != TIP {
            // with somebody else's password this would be the wrong person's registry
            self.violations.push(format!("elevated: {what} {key}"));
        }
        self.change(key.root == Root::Machine, format!("{what} {key}"))
    }
    pub fn our_files(&self) -> Vec<String> {
        let program = self.state.files.keys().filter_map(|f| f.strip_prefix(PROGRAM).ok());
        program.map(|f| f.display().to_string()).collect()
    }
}

const TIP: &str = r"SOFTWARE\Microsoft\CTF\TIP\{6B1E0C52-3F0D-4C7E-9B0B-5A1F6D0E7A31}";

impl System for Fake {
    fn is_file(&self, path: &Path) -> bool {
        self.state.files.contains_key(path)
    }
    fn is_dir(&self, path: &Path) -> bool {
        self.state.dirs.contains(path)
    }
    fn same_file(&self, a: &Path, b: &Path) -> bool {
        a == b && self.is_file(a)
    }
    fn files_in(&self, dir: &Path) -> Vec<String> {
        let inside = self.state.files.keys().filter(|f| f.parent() == Some(dir));
        inside.map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }
    fn read_file(&self, path: &Path) -> Option<String> {
        self.state.files.get(path).cloned()
    }
    fn create_dir(&mut self, path: &Path) -> Result {
        self.file_change(path, "create")?;
        assert!(self.is_dir(path.parent().unwrap()), "no parent of {}", path.display());
        assert!(self.state.dirs.insert(path.to_path_buf()));
        Ok(())
    }
    fn remove_dir(&mut self, path: &Path) -> Result<bool> {
        self.file_change(path, "remove")?;
        let (files, dirs) = (&self.state.files, &self.state.dirs);
        if files.keys().chain(dirs).any(|f| f != path && f.starts_with(path)) {
            return Ok(false);
        }
        Ok(self.state.dirs.remove(path))
    }
    fn copy_file(&mut self, from: &Path, to: &Path) -> Result {
        let done = self.file_change(to, "copy");
        assert!(!self.in_use.contains(to), "overwriting {}", to.display());
        let text = self.read_file(from).ok_or("no such file")?;
        // a copy that breaks off leaves a piece behind
        self.state.files.insert(to.to_path_buf(), if done.is_ok() { text } else { "broken".into() });
        done
    }
    fn write_file(&mut self, path: &Path, text: &str) -> Result {
        self.file_change(path, "write")?;
        self.state.files.insert(path.to_path_buf(), text.into());
        Ok(())
    }
    fn rename(&mut self, from: &Path, to: &Path) -> Result {
        self.file_change(from, "rename")?;
        let text = self.state.files.remove(from).ok_or("no such file")?;
        self.state.files.insert(to.to_path_buf(), text);
        if self.in_use.remove(from) {
            self.in_use.insert(to.to_path_buf());
        }
        Ok(())
    }
    fn delete_file(&mut self, path: &Path) -> Result<Gone> {
        self.file_change(path, "delete")?;
        assert!(self.state.files.remove(path).is_some(), "{} does not exist", path.display());
        Ok(if self.in_use.remove(path) { Gone::AfterRestart } else { Gone::Now })
    }
    fn delete_tree(&mut self, path: &Path) -> Result {
        self.file_change(path, "delete tree")?;
        self.state.files.retain(|f, _| !f.starts_with(path));
        self.state.dirs.retain(|d| !d.starts_with(path));
        Ok(())
    }
    fn create_shortcut(&mut self, s: &Shortcut) -> Result {
        self.write_file(&s.link, &format!("{} {}", s.target.display(), s.args))
    }

    fn key_exists(&self, key: &RegKey) -> bool {
        self.state.registry.contains_key(key)
    }
    fn get_value(&self, key: &RegKey, name: &str) -> Option<RegValue> {
        let v = self.state.registry.get(key)?.get(name)?;
        Some(match v.strip_prefix("number ") {
            Some(n) => RegValue::Number(n.parse().unwrap()),
            None => RegValue::Text(v.clone()),
        })
    }
    fn set_value(&mut self, key: &RegKey, name: &str, value: &RegValue) -> Result {
        self.key_change(key, "set")?;
        let value = match value {
            RegValue::Text(s) | RegValue::Expand(s) => s.clone(),
            RegValue::Number(n) => format!("number {n}"),
        };
        self.value(key.clone(), name, &value);
        Ok(())
    }
    fn delete_value(&mut self, key: &RegKey, name: &str) -> Result {
        self.key_change(key, "delete value")?;
        if let Some(values) = self.state.registry.get_mut(key) {
            values.remove(name);
        }
        Ok(())
    }
    fn delete_key(&mut self, key: &RegKey) -> Result {
        self.key_change(key, "delete key")?;
        let below = format!(r"{}\", key.path);
        self.state.registry.retain(|k, _| k.root != key.root || (k.path != key.path && !k.path.starts_with(&below)));
        Ok(())
    }
    fn delete_empty_key(&mut self, key: &RegKey) -> Result<bool> {
        self.key_change(key, "delete empty key")?;
        let below = format!(r"{}\", key.path);
        let empty = self.state.registry.get(key).is_none_or(|v| v.is_empty())
            && !self.state.registry.keys().any(|k| k.root == key.root && k.path.starts_with(&below));
        if empty {
            self.state.registry.remove(key);
        }
        Ok(empty)
    }

    fn user_languages(&self) -> Vec<u16> {
        self.state.languages.clone()
    }
    fn has_keyboard(&self, lang: u16) -> bool {
        self.state.keyboards.iter().any(|(l, k)| *l == lang && k == OURS)
    }
    fn service_registered(&self) -> bool {
        !self.state.classes.is_empty()
    }
    fn text_service(&mut self, action: &Action) -> Result {
        let admin = !matches!(action, Action::AddKeyboard(_) | Action::RemoveKeyboard(_));
        self.change(admin, action.to_string())?;
        match action {
            Action::RegisterClass(dll) => {
                assert!(self.is_file(dll), "registering a missing file");
                self.state.classes.insert(dll.clone());
            }
            Action::RegisterProfiles { .. } => {
                self.state.profiles = PROFILES.iter().map(|p| p.lang).collect();
                self.value(machine(TIP), "LanguageProfile", "x");
            }
            Action::RegisterCategories => self.state.categories = true,
            // Windows notes this for the user who runs it
            Action::EnableProfiles(_) => self.value(user(TIP), "Enable", "1"),
            Action::UnregisterClasses => {
                self.state.classes.clear();
                self.state.registry.remove(&machine(TIP));
            }
            Action::UnregisterProfiles => self.state.profiles.clear(),
            Action::UnregisterCategories => self.state.categories = false,
            // Windows needs the profile for both
            Action::AddKeyboard(l) if self.state.profiles.contains(l) => {
                assert!(self.state.languages.contains(l), "Windows would install a language");
                self.state.keyboards.push((*l, OURS.into()));
            }
            Action::RemoveKeyboard(l) if self.state.profiles.contains(l) => {
                assert!(self.has_keyboard(*l), "Windows would install a language");
                self.state.keyboards.retain(|(lang, k)| lang != l || k != OURS);
            }
            _ => return Err("profile not registered".into()),
        }
        Ok(())
    }
    fn stop_server(&mut self) {
        self.server = false;
    }
}

/// The user in front of the machine.
pub struct User<'a> {
    pub fake: &'a RefCell<Fake>,
    pub at: Layout,
    pub accepts_uac: bool,
    pub confirms: bool,
    /// The options dialog: `None` cancels.
    pub choice: Option<(&'static str, &'static str)>,
    pub presses_remove: bool,
    pub prompts: Cell<usize>,
    /// How many changes had been made when the elevated part was through.
    pub machine_changes: Cell<usize>,
    pub log: Rc<RefCell<Vec<String>>>,
    pub busy: Rc<Cell<bool>>,
    /// How taking over the data of the official version ends.
    pub outcome: Outcome,
    pub log_file: RefCell<Vec<String>>,
    /// Whether our keyboard was in the user's list when the deployer was started last.
    pub keyboard_while_deploying: Cell<bool>,
    /// Programs must not start the server now.
    pub server_off: Rc<Cell<bool>>,
}
pub fn some_user<'a>(fake: &'a RefCell<Fake>, source: &str) -> User<'a> {
    User {
        fake,
        at: layout(source),
        accepts_uac: true,
        confirms: true,
        choice: Some(("hans", "")),
        presses_remove: false,
        prompts: Cell::new(0),
        machine_changes: Cell::new(0),
        log: Rc::default(),
        busy: Rc::default(),
        outcome: Outcome::NothingThere,
        log_file: RefCell::default(),
        keyboard_while_deploying: Cell::default(),
        server_off: Rc::default(),
    }
}
struct Busy(Rc<Cell<bool>>);
impl Drop for Busy {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
impl User<'_> {
    pub fn run(&self, args: &str) -> i32 {
        let args: Vec<String> = args.split_whitespace().map(str::to_string).collect();
        Setup { sys: self.fake, host: self, at: self.at.clone() }.run(&args)
    }
    pub fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut())
    }
    fn note(&self, line: String) {
        self.log.borrow_mut().push(line);
    }
}
impl Host for User<'_> {
    fn is_elevated(&self) -> bool {
        self.fake.borrow().elevated
    }
    fn run_elevated(&self, args: &str) -> Option<i32> {
        self.prompts.set(self.prompts.get() + 1);
        assert!(self.server_off.get(), "a program could start the server while its files are replaced");
        if !self.accepts_uac {
            return None;
        }
        self.fake.borrow_mut().elevated = true;
        let code = self.run(args);
        self.fake.borrow_mut().elevated = false;
        self.machine_changes.set(self.fake.borrow().changes);
        Some(code)
    }
    fn start(&self, program: &Path, args: &str, wait: bool) {
        assert!(self.fake.borrow().is_file(program), "{} does not exist", program.display());
        assert!(!self.server_off.get(), "nothing of ours could run now");
        if program.ends_with(SERVER_EXE) {
            self.fake.borrow_mut().server = true;
        } else if !args.starts_with("/show") {
            assert!(!self.fake.borrow().server, "the server must not open what is being built");
            let ours = |k: &(u16, String)| k.1 == OURS;
            self.keyboard_while_deploying.set(self.fake.borrow().state.keyboards.iter().any(ours));
        }
        let name = program.file_name().unwrap().to_string_lossy();
        self.note(format!("start {name} {args}{}", if wait { " and wait" } else { "" }));
    }
    fn message(&self, text: &str, caption: &str, icon: Icon) {
        assert!(!self.busy.get() || icon == Icon::Error, "'please wait' behind a result");
        self.note(format!("{icon:?} {caption}: {text}"));
    }
    fn confirm(&self, _: &str, _: &str) -> bool {
        self.confirms
    }
    fn choose(&self, initial: Choice, remove: &dyn Fn() -> Removed) -> Answer {
        self.note(format!(
            "dialog {} [{}] modify={} remove={}",
            initial.profile.value, initial.user_dir, initial.modify, initial.can_remove
        ));
        if self.presses_remove {
            let removed = remove();
            self.note(format!("removed: {removed:?}"));
            if removed == Removed::Finished {
                return Answer::Cancel;
            }
        }
        match self.choice {
            Some((profile, dir)) => Answer::Ok(Chosen { profile: find_profile(profile), user_dir: dir.into() }),
            None => Answer::Cancel,
        }
    }
    fn busy(&self, _: &str) -> Box<dyn Any> {
        self.busy.set(true);
        Box::new(Busy(self.busy.clone()))
    }
    fn keep_server_off(&self) -> Box<dyn Any> {
        self.server_off.set(true);
        Box::new(Busy(self.server_off.clone()))
    }
    fn take_over(&self, official: &Official, target: &Path, again: bool) -> Outcome {
        assert!(self.server_off.get() && !self.fake.borrow().server, "ours must not have files open");
        let Official { user_dir, program } = official;
        let program = program.as_deref().unwrap_or(Path::new("-")).display();
        self.note(format!("take over {} -> {} again={again} program={program}", user_dir.display(), target.display()));
        self.outcome.clone()
    }
    fn print(&self, text: &str) {
        self.note(text.into());
    }
    fn log(&self, line: &str) {
        self.log_file.borrow_mut().push(line.into());
    }
}
