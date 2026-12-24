// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What installing and removing means, written down as lists of single steps. Making a plan
//! changes nothing; it can be printed, checked, executed and taken back.
use crate::product::*;
use crate::system::System;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use weasel_style::{Label, UiLang};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Root {
    Machine,
    User,
}
/// A key in the 64-bit view of the registry.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RegKey {
    pub root: Root,
    pub path: String,
}
impl fmt::Display for RegKey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let root = if self.root == Root::Machine { "HKLM" } else { "HKCU" };
        write!(f, r"{root}\{}", self.path)
    }
}
pub fn machine(path: &str) -> RegKey {
    RegKey { root: Root::Machine, path: path.to_string() }
}
pub fn user(path: &str) -> RegKey {
    RegKey { root: Root::User, path: path.to_string() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegValue {
    Text(String),
    /// With %variables% that whoever reads it replaces.
    Expand(String),
    Number(u32),
}
impl fmt::Display for RegValue {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            RegValue::Text(s) | RegValue::Expand(s) => write!(f, "'{s}'"),
            RegValue::Number(n) => write!(f, "{n}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub link: PathBuf,
    pub target: PathBuf,
    pub args: &'static str,
    pub icon: PathBuf,
    pub icon_index: i32,
}

/// One change to the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Asks the running server to quit, so that its files are free.
    StopServer,
    CreateDir(PathBuf),
    CopyFile { from: PathBuf, to: PathBuf },
    WriteFile { to: PathBuf, text: String },
    CreateShortcut(Shortcut),
    SetValue { key: RegKey, name: &'static str, value: RegValue },
    /// COM class entry, in the registry view that fits the DLL.
    RegisterClass(PathBuf),
    /// One keyboard profile per supported language; those in `on` are offered to every user.
    RegisterProfiles { on: Vec<u16>, icon: PathBuf },
    RegisterCategories,
    EnableProfiles(Vec<u16>),
    /// Adds our keyboard to the current user's list; the others stay as they are.
    AddKeyboard(u16),

    DeleteFile(PathBuf),
    /// Only if nothing is left inside: files we did not bring are not ours to delete.
    RemoveDir(PathBuf),
    /// Logs and crash dumps.
    DeleteLogs(PathBuf),
    DeleteValue { key: RegKey, name: &'static str },
    /// With everything below it.
    DeleteKey(RegKey),
    DeleteEmptyKey(RegKey),
    UnregisterProfiles,
    UnregisterCategories,
    UnregisterClasses,
    RemoveKeyboard(u16),
}
use Action::*;

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let langs = |l: &[u16]| l.iter().map(|l| format!("{l:04X}")).collect::<Vec<_>>().join(", ");
        match self {
            StopServer => write!(f, "stop server       if it is running"),
            CreateDir(p) => write!(f, "create folder     {}", p.display()),
            CopyFile { from, to } => write!(f, "copy file         {}  (from {})", to.display(), from.display()),
            WriteFile { to, text } => write!(f, "write file        {}  ({} bytes)", to.display(), text.len()),
            CreateShortcut(s) => {
                write!(f, "create shortcut   {}  -> {} {}", s.link.display(), s.target.display(), s.args)
            }
            SetValue { key, name, value } => write!(f, "set value         {key}  {name} = {value}"),
            RegisterClass(dll) => write!(f, "register class    {}", dll.display()),
            RegisterProfiles { on, .. } => write!(f, "register profiles on by default: {}", langs(on)),
            RegisterCategories => write!(f, "register categories of the text service"),
            EnableProfiles(l) => write!(f, "enable profiles   {}", langs(l)),
            AddKeyboard(l) => write!(f, "add keyboard      {}", weasel_tsf::ids::tip_string(*l)),
            DeleteFile(p) => write!(f, "delete file       {}", p.display()),
            RemoveDir(p) => write!(f, "remove folder     {}  if it is empty", p.display()),
            DeleteLogs(p) => write!(f, "delete logs       {}", p.display()),
            DeleteValue { key, name } => write!(f, "delete value      {key}  {name}"),
            DeleteKey(k) => write!(f, "delete key        {k}"),
            DeleteEmptyKey(k) => write!(f, "delete key        {k}  if it is empty"),
            UnregisterProfiles => write!(f, "unregister profiles"),
            UnregisterCategories => write!(f, "unregister categories of the text service"),
            UnregisterClasses => write!(f, "unregister classes, 64-bit and 32-bit"),
            RemoveKeyboard(l) => write!(f, "remove keyboard   {}", weasel_tsf::ids::tip_string(*l)),
        }
    }
}

/// Where things go on this machine.
#[derive(Clone, Debug)]
pub struct Layout {
    /// The folder of the running setup program.
    pub source: PathBuf,
    pub program: PathBuf,
    /// "Programs" of the start menu of all users.
    pub start_menu: PathBuf,
    pub logs: PathBuf,
    /// The user folder unless another one is chosen.
    pub default_user_dir: PathBuf,
    /// The same of the official version.
    pub official_user_dir: PathBuf,
    pub system: PathBuf,
    pub lang: UiLang,
}
impl Layout {
    /// Started from the program folder itself, e.g. through the start menu.
    pub fn in_place(&self, sys: &dyn System) -> bool {
        sys.same_file(&self.source.join(SETUP_EXE), &self.program.join(SETUP_EXE))
    }
}

/// The parts of a package present in `source`, relative to it. An error names what is missing.
fn package(sys: &dyn System, source: &Path) -> Result<Vec<PathBuf>, String> {
    if let Some(missing) = REQUIRED.iter().find(|f| !sys.is_file(&source.join(f))) {
        return Err(source.join(missing).display().to_string());
    }
    let mut files: Vec<PathBuf> = REQUIRED.iter().map(PathBuf::from).collect();
    files.extend(OPTIONAL.iter().filter(|f| sys.is_file(&source.join(f))).map(PathBuf::from));
    for (folder, types) in DATA_FOLDERS {
        for name in sys.files_in(&source.join(folder)) {
            if types.iter().any(|t| name.to_lowercase().ends_with(t)) {
                files.push(Path::new(folder).join(name));
            }
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

/// Relative and going downwards only, whatever a damaged list may say.
fn is_inside(path: &Path) -> bool {
    path.components().next().is_some() && path.components().all(|c| matches!(c, Component::Normal(_)))
}
/// The files an earlier installation brought and that still exist.
fn read_manifest(sys: &dyn System, program: &Path) -> Vec<PathBuf> {
    let text = sys.read_file(&program.join(MANIFEST)).unwrap_or_default();
    let files = text.lines().map(|l| PathBuf::from(l.trim())).filter(|p| is_inside(p));
    files.filter(|f| sys.is_file(&program.join(f))).collect()
}
fn write_manifest(files: &[PathBuf]) -> String {
    files.iter().map(|f| format!("{}\r\n", f.display())).collect()
}
/// All folders that contain `files`, parents first.
fn folders_of(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> =
        files.iter().flat_map(|f| f.ancestors().skip(1)).filter(|a| is_inside(a)).map(Path::to_path_buf).collect();
    folders.sort();
    folders.dedup();
    folders
}

/// The part that needs administrator rights. `Err` names a missing file.
pub fn install_machine(sys: &dyn System, at: &Layout, profile: &Profile) -> Result<Vec<Action>, String> {
    let mut plan = vec![StopServer];
    let program = &at.program;
    let old = read_manifest(sys, program);
    let mut files = old.clone();
    if !at.in_place(sys) {
        files = package(sys, &at.source)?;
        plan.push(CreateDir(program.clone()));
        plan.extend(folders_of(&files).iter().map(|d| CreateDir(program.join(d))));

        let generated = [
            (PACKAGE_CONFIG, package_installer_config()),
            ("start_service.bat", service_script("start \"\" WeaselRsServer.exe")),
            ("stop_service.bat", service_script("WeaselRsServer.exe /q")),
        ];
        let copied = files.clone();
        files.extend(generated.iter().map(|(name, _)| PathBuf::from(name)));
        files.push(MANIFEST.into());
        // The list comes first and still names the older version's files: should the machine
        // stop half-way, removing finds everything.
        let outdated: Vec<PathBuf> = old.into_iter().filter(|f| !files.contains(f)).collect();
        let all = [files.clone(), outdated.clone()].concat();
        plan.push(WriteFile { to: program.join(MANIFEST), text: write_manifest(&all) });
        plan.extend(copied.iter().map(|f| CopyFile { from: at.source.join(f), to: program.join(f) }));
        plan.extend(generated.map(|(name, text)| WriteFile { to: program.join(name), text }));
        plan.extend(outdated.iter().map(|f| DeleteFile(program.join(f))));
    }

    let mut set = |key: &str, name: &'static str, value: RegValue| {
        plan.push(SetValue { key: machine(key), name, value });
    };
    let text = |s: &str| RegValue::Text(s.to_string());
    let path = |p: &Path| RegValue::Text(p.display().to_string());
    let quoted = |file: &str, args: &str| text(&format!("\"{}\"{args}", program.join(file).display()));
    set(REG_KEY, "WeaselRoot", path(program));
    set(REG_KEY, "ServerExecutable", text(SERVER_EXE));
    set(REG_KEY, "UpdatePage", text(RELEASES));
    if !sys.key_exists(&machine(DUMPS_PARENT)) {
        set(REG_KEY, CREATED_DUMPS_PARENT, RegValue::Number(1));
    }
    // Expanded for whoever's server crashes; the original stores the installing user's folder.
    set(DUMPS_KEY, "DumpFolder", RegValue::Expand(format!(r"%TEMP%\{LOG_FOLDER}")));
    set(DUMPS_KEY, "DumpType", RegValue::Number(0));
    set(DUMPS_KEY, "CustomDumpFlags", RegValue::Number(0));
    set(DUMPS_KEY, "DumpCount", RegValue::Number(10));
    set(RUN_KEY, RUN_VALUE, quoted(SERVER_EXE, ""));
    set(UNINSTALL_KEY, "DisplayName", text(DISPLAY_NAME.get(at.lang)));
    set(UNINSTALL_KEY, "DisplayIcon", quoted(SERVER_EXE, ""));
    set(UNINSTALL_KEY, "DisplayVersion", text(env!("CARGO_PKG_VERSION")));
    set(UNINSTALL_KEY, "InstallLocation", path(program));
    set(UNINSTALL_KEY, "UninstallString", quoted(SETUP_EXE, " /uninstall"));
    set(UNINSTALL_KEY, "QuietUninstallString", quoted(SETUP_EXE, " /u"));
    set(UNINSTALL_KEY, "Publisher", text(PRODUCT));
    set(UNINSTALL_KEY, "NoModify", RegValue::Number(1));
    set(UNINSTALL_KEY, "NoRepair", RegValue::Number(1));

    let folder = at.start_menu.join(DISPLAY_NAME.get(at.lang));
    plan.push(CreateDir(folder.clone()));
    plan.extend(shortcuts(at, &folder, &files).into_iter().map(CreateShortcut));

    // The text service comes last: from here on programs load the DLL.
    plan.push(RegisterClass(program.join(DLL_64)));
    plan.push(RegisterClass(program.join(DLL_32)));
    plan.push(RegisterProfiles { on: vec![profile.lang], icon: program.join(DLL_64) });
    plan.push(RegisterCategories);
    plan.push(EnableProfiles(vec![profile.lang]));
    Ok(plan)
}

/// What an earlier version has left in the start menu, which may have had another name or another language. For the time when
/// the new one is installed.
pub fn remove_earlier_menus(sys: &dyn System, at: &Layout) -> Vec<Action> {
    remove_menus(sys, at, |f| *f != at.start_menu.join(DISPLAY_NAME.get(at.lang)))
}
/// The shortcuts in our folders of the start menu, and the folders.
fn remove_menus(sys: &dyn System, at: &Layout, wanted: impl Fn(&PathBuf) -> bool) -> Vec<Action> {
    let mut plan = Vec::new();
    for folder in MENU_FOLDERS.map(|name| at.start_menu.join(name)).into_iter().filter(|f| wanted(f)) {
        let mut links = sys.files_in(&folder);
        links.sort();
        plan.extend(links.iter().filter(|l| l.to_lowercase().ends_with(".lnk")).map(|l| DeleteFile(folder.join(l))));
        if sys.is_dir(&folder) {
            plan.push(RemoveDir(folder));
        }
    }
    plan
}

/// Also what the official Weasel puts there, except "check for updates": there is no update
/// feed for this product, and the official one would install the official Weasel.
fn shortcuts(at: &Layout, folder: &Path, files: &[PathBuf]) -> Vec<Shortcut> {
    const MANUAL: Label = Label::new("【Rust 小狼毫】说明书", "【Rust 小狼毫】說明書", "Weasel for Rust Manual");
    const SETTINGS: Label = Label::new("【Rust 小狼毫】输入法设定", "【Rust 小狼毫】輸入法設定", "Weasel for Rust Settings");
    const DICT: Label =
        Label::new("【Rust 小狼毫】用户词典管理", "【Rust 小狼毫】用戶詞典管理", "Weasel for Rust Dictionary Manager");
    const LEARN: Label = Label::new("【Rust 小狼毫】从文章里学", "【Rust 小狼毫】從文章裏學", "Weasel for Rust Learn from Texts");
    const SYNC: Label =
        Label::new("【Rust 小狼毫】用户资料同步", "【Rust 小狼毫】用戶資料同步", "Weasel for Rust Sync User Profile");
    const DEPLOY: Label = Label::new("【Rust 小狼毫】重新部署", "【Rust 小狼毫】重新部署", "Weasel for Rust Deploy");
    const SERVER: Label = Label::new("Rust 小狼毫算法服务", "Rust 小狼毫算法服務", "Weasel for Rust Server");
    const USER_DIR: Label =
        Label::new("【Rust 小狼毫】用户文件夹", "【Rust 小狼毫】用戶文件夾", "Weasel for Rust User Folder");
    const PROGRAM_DIR: Label =
        Label::new("【Rust 小狼毫】程序文件夹", "【Rust 小狼毫】程序文件夾", "Weasel for Rust App Folder");
    const SETUP: Label =
        Label::new("【Rust 小狼毫】安装选项", "【Rust 小狼毫】安裝選項", "Weasel for Rust Installation Preference");
    const UNINSTALL: Label = Label::new("卸载 Rust 小狼毫", "卸載 Rust 小狼毫", "Uninstall Weasel for Rust");

    let shell32 = at.system.join("shell32.dll");
    let program = |file: &str| at.program.join(file);
    let entry = |name: Label, file: &str, args: &'static str, icon: (&Path, i32)| Shortcut {
        link: folder.join(format!("{}.lnk", name.get(at.lang))),
        target: program(file),
        args,
        icon: icon.0.to_path_buf(),
        icon_index: icon.1,
    };
    let mut list = Vec::new();
    if files.iter().any(|f| f == Path::new("README.txt")) {
        list.push(entry(MANUAL, "README.txt", "", (&shell32, 70)));
    }
    list.extend([
        entry(SETTINGS, DEPLOYER_EXE, "", (&shell32, 21)),
        entry(DICT, DEPLOYER_EXE, "/dict", (&shell32, 6)),
        entry(LEARN, DEPLOYER_EXE, "/learn", (&shell32, 1)),
        entry(SYNC, DEPLOYER_EXE, "/sync", (&shell32, 26)),
        entry(DEPLOY, DEPLOYER_EXE, "/deploy", (&shell32, 144)),
        entry(SERVER, SERVER_EXE, "", (&program(SERVER_EXE), 0)),
        entry(USER_DIR, SERVER_EXE, "/userdir", (&shell32, 126)),
        entry(PROGRAM_DIR, SERVER_EXE, "/weaseldir", (&shell32, 19)),
        entry(SETUP, SETUP_EXE, "", (&shell32, 162)),
        entry(UNINSTALL, SETUP_EXE, "/uninstall", (&program(SETUP_EXE), 0)),
    ]);
    list
}

fn service_script(command: &str) -> String {
    format!("cd /d \"%~dp0\"\r\n{command}\r\n")
}

/// Without this file the Rime package installer writes into the official Weasel's folder.
fn package_installer_config() -> String {
    let lines = [
        "rem Rime configuration manager and downloaded packages",
        r"set plum_dir=%APPDATA%\plum-WeaselRS",
        "",
        "rem Location of Rime user directory",
        r"set rime_dir=%APPDATA%\RimeRS",
        r"set key=HKEY_CURRENT_USER\SOFTWARE\WeaselRS",
        "set name=RimeUserDir",
        r#"for /f "tokens=2*" %%a in ('reg query "%key%" /v "%name%" 2^>nul') do set rime_dir=%%b"#,
        "",
        "rem set git version as 2.45.1",
        "set git_version=2.45.1",
    ];
    lines.map(|l| format!("{l}\r\n")).concat()
}

/// Settings of the current user. `user_dir` = `None` leaves the folder as it is.
pub fn install_user(sys: &dyn System, at: &Layout, profile: &Profile, user_dir: Option<&str>) -> Vec<Action> {
    let mut plan = Vec::new();
    let mut set = |name: &'static str, value: RegValue| plan.push(SetValue { key: user(REG_KEY), name, value });
    if let Some(dir) = user_dir {
        // The default is written out, too. From then on the dialog shows it as a chosen folder.
        let default = at.default_user_dir.display().to_string();
        set("RimeUserDir", RegValue::Text(if dir.is_empty() { default } else { dir.to_string() }));
    }
    set("Profile", RegValue::Text(profile.value.to_string()));
    set("Hant", RegValue::Number((profile.value == "hant") as u32));
    // The original asks whether to look for updates. There is no update feed for this product, so
    // the answer is no; /eu still switches it on.
    let updates = user(UPDATES_KEY);
    if sys.get_value(&updates, "CheckForUpdates").is_none() {
        plan.push(SetValue { key: updates, name: "CheckForUpdates", value: RegValue::Text("0".into()) });
    }
    plan
}

/// `None` when the user does not have that language: then he has to add it himself, since
/// adding languages to his list is not our business.
pub fn add_keyboard(sys: &dyn System, profile: &Profile) -> Option<Vec<Action>> {
    let known = sys.user_languages().contains(&profile.lang);
    known.then(|| if sys.has_keyboard(profile.lang) { vec![] } else { vec![AddKeyboard(profile.lang)] })
}

/// Before the text service is unregistered: Windows needs to know what it removes.
pub fn remove_keyboards(sys: &dyn System) -> Vec<Action> {
    let ours = PROFILES.iter().map(|p| p.lang).filter(|l| sys.has_keyboard(*l));
    [StopServer].into_iter().chain(ours.map(RemoveKeyboard)).collect()
}

/// The current user's other traces. The folder with his own data stays.
pub fn uninstall_user(at: &Layout) -> Vec<Action> {
    vec![DeleteKey(user(&tip_key())), DeleteKey(user(REG_KEY)), DeleteLogs(at.logs.clone())]
}

/// Per-user state Windows keeps about our text service.
fn tip_key() -> String {
    format!(r"SOFTWARE\Microsoft\CTF\TIP\{}", weasel_tsf::ids::braced(&weasel_tsf::ids::CLSID_TEXT_SERVICE))
}

/// "name.old.7", see `Journal`, or "WeaselRS-1234-0.old", see `Machine::delete_file`.
fn is_set_aside(name: &str) -> bool {
    let numbered = name.rsplit_once(".old.").is_some_and(|(_, n)| n.parse::<u32>().is_ok());
    numbered || (name.starts_with("WeaselRS-") && name.ends_with(".old"))
}

/// Removing in two parts. As long as anything of the first is left, the second stays, so that
/// the user can try again.
pub struct Removal {
    pub installation: Vec<Action>,
    /// This program and its entry in the list of installed programs.
    pub uninstaller: Vec<Action>,
}

pub fn uninstall_machine(sys: &dyn System, at: &Layout) -> Removal {
    // first of all, no program shall load the DLL any more
    let mut plan = vec![StopServer, UnregisterProfiles, UnregisterCategories, UnregisterClasses];
    // Switching the profile on left a trace with whoever gave his password for it.
    plan.push(DeleteKey(user(&tip_key())));
    plan.push(DeleteValue { key: machine(RUN_KEY), name: RUN_VALUE });
    let made_parent = sys.get_value(&machine(REG_KEY), CREATED_DUMPS_PARENT).is_some();
    plan.push(DeleteKey(machine(DUMPS_KEY)));
    if made_parent {
        plan.push(DeleteEmptyKey(machine(DUMPS_PARENT)));
    }
    plan.push(DeleteKey(machine(REG_KEY)));
    // the language may have changed since
    plan.extend(remove_menus(sys, at, |_| true));
    let files = read_manifest(sys, &at.program);
    let (last, others): (Vec<&PathBuf>, Vec<&PathBuf>) =
        files.iter().partition(|f| [SETUP_EXE, MANIFEST].iter().any(|l| f.as_path() == Path::new(l)));
    let delete = |f: &PathBuf| DeleteFile(at.program.join(f));
    plan.extend(others.into_iter().map(delete));
    // copies an update could not delete because programs still used them
    let folders = folders_of(&files);
    for folder in folders.iter().map(|d| at.program.join(d)).chain([at.program.clone()]) {
        let old = sys.files_in(&folder).into_iter().filter(|name| is_set_aside(name));
        plan.extend(old.map(|name| DeleteFile(folder.join(name))));
    }
    plan.extend(folders.iter().rev().map(|d| RemoveDir(at.program.join(d))));

    let mut uninstaller = vec![DeleteKey(machine(UNINSTALL_KEY))];
    uninstaller.extend(last.into_iter().map(delete));
    uninstaller.push(RemoveDir(at.program.clone()));
    Removal { installation: plan, uninstaller }
}

/// Refuses every step outside our own places, before anything is executed. The planner only
/// makes good steps; this is the lock on the door to the official Weasel's things.
pub fn check(plan: &[Action], at: &Layout) -> Result<(), String> {
    let ours = |p: &Path| {
        let below = |root: &Path| p.starts_with(root) && p.components().all(|c| c != Component::ParentDir);
        below(&at.program) || MENU_FOLDERS.iter().any(|m| below(&at.start_menu.join(m)))
    };
    let our_key = |k: &RegKey| match k.root {
        Root::Machine => [REG_KEY, UNINSTALL_KEY, DUMPS_KEY].contains(&k.path.as_str()),
        Root::User => k.path == REG_KEY || k.path == UPDATES_KEY || k.path == tip_key(),
    };
    let run_value = |k: &RegKey, name: &str| *k == machine(RUN_KEY) && name == RUN_VALUE;
    for action in plan {
        let good = match action {
            CreateDir(p) | DeleteFile(p) | RemoveDir(p) | RegisterClass(p) => ours(p),
            CopyFile { to, .. } | WriteFile { to, .. } => ours(to),
            CreateShortcut(s) => ours(&s.link) && ours(&s.target),
            RegisterProfiles { icon, .. } => ours(icon),
            SetValue { key, name, .. } | DeleteValue { key, name } => our_key(key) || run_value(key, name),
            DeleteKey(k) => our_key(k),
            DeleteEmptyKey(k) => *k == machine(DUMPS_PARENT),
            DeleteLogs(p) => *p == at.logs && p.ends_with(LOG_FOLDER),
            // these name nothing but our own text service
            StopServer | RegisterCategories | EnableProfiles(_) | AddKeyboard(_) | RemoveKeyboard(_)
            | UnregisterProfiles | UnregisterCategories | UnregisterClasses => true,
        };
        if !good {
            return Err(action.to_string());
        }
    }
    Ok(())
}
