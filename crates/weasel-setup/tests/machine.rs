// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The real file operations, in a temporary folder, and reading the registry.
#[path = "common/wine.rs"]
mod wine;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use weasel_setup::plan::*;
use weasel_setup::product::SETUP_EXE;
use weasel_setup::real::{Machine, Registry, language_of_tag};
use weasel_setup::system::{Gone, System};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::core::*;
use wine::inside_wine;

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("weasel-setup-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

static SCHEDULED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Never schedules anything: that would write to the registry.
fn machine_for_tests(waste: Option<PathBuf>) -> Machine {
    let delete_after_restart = |file: &Path| {
        SCHEDULED.lock().unwrap().push(file.to_path_buf());
        Ok(())
    };
    Machine { delete_after_restart, waste, ..Machine::new() }
}

#[test]
fn files() {
    let t = Temp::new("files");
    let mut m = machine_for_tests(None);
    let (a, b, dir) = (t.0.join("a"), t.0.join("b"), t.0.join("d"));
    m.write_file(&a, "text").unwrap();
    // as if it came out of a downloaded archive, and read-only
    // (Wine makes an ordinary file of the mark)
    if !inside_wine() {
        std::fs::write(format!("{}:Zone.Identifier", a.display()), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
    }
    let mut rights = std::fs::metadata(&a).unwrap().permissions();
    rights.set_readonly(true);
    std::fs::set_permissions(&a, rights).unwrap();
    m.copy_file(&a, &b).unwrap();
    assert_eq!(m.read_file(&b).as_deref(), Some("text"));
    assert!(std::fs::read(format!("{}:Zone.Identifier", b.display())).is_err());
    assert!(!std::fs::metadata(&b).unwrap().permissions().readonly());

    m.create_dir(&dir).unwrap();
    assert!(m.create_dir(&dir).is_err());
    m.rename(&b, &dir.join("b")).unwrap();
    assert_eq!(m.files_in(&dir), ["b"]);
    assert_eq!(m.files_in(&t.0), ["a"], "folders are not files");
    assert_eq!(m.remove_dir(&dir), Ok(false), "not empty");
    assert_eq!(m.delete_file(&dir.join("b")), Ok(Gone::Now));
    assert_eq!(m.delete_file(&dir.join("b")), Ok(Gone::Now), "gone is gone");
    assert_eq!(m.remove_dir(&dir), Ok(true));
    // the name on the disk counts; Wine returns the one that was asked for
    let same = t.0.join(".").join(if inside_wine() { "a" } else { "A" });
    assert!(m.same_file(&a, &same) && !m.same_file(&a, &b));
}

#[test]
#[ignore = "needs a real Windows: Wine deletes files that are in use"]
fn a_loaded_dll_can_be_replaced_and_deleted() {
    let t = Temp::new("loaded");
    let waste = t.0.join("waste");
    std::fs::create_dir(&waste).unwrap();
    let mut m = machine_for_tests(Some(waste.clone()));
    let system = std::env::var("SystemRoot").unwrap() + r"\System32\version.dll";
    let dll = t.0.join("loaded.dll");
    m.copy_file(Path::new(&system), &dll).unwrap();
    let name = HSTRING::from(dll.as_os_str());
    let in_use = unsafe { Owned::new(LoadLibraryExW(&name, None, LOAD_LIBRARY_AS_IMAGE_RESOURCE).unwrap()) };
    assert!(std::fs::remove_file(&dll).is_err(), "Windows does not delete a loaded DLL");
    assert_eq!(m.delete_file(&dll), Ok(Gone::AfterRestart));
    assert!(!dll.exists(), "the name is free again");
    m.write_file(&dll, "new version").unwrap();
    let old = m.files_in(&waste);
    assert_eq!(old.len(), 1);
    assert!(SCHEDULED.lock().unwrap().contains(&waste.join(&old[0])));

    // without another place it stays in its folder under another name
    m.waste = None;
    let second = t.0.join("second.dll");
    m.rename(&waste.join(&old[0]), &second).unwrap();
    assert_eq!(m.delete_file(&second), Ok(Gone::AfterRestart));
    assert!(!second.exists());
    drop(in_use);
}

#[test]
fn shortcuts() {
    let t = Temp::new("shortcuts");
    let s = Shortcut {
        link: t.0.join("【Rust 小狼毫】用户词典管理.lnk"),
        target: r"C:\Windows\System32\cmd.exe".into(),
        args: "/dict",
        icon: r"C:\Windows\System32\shell32.dll".into(),
        icon_index: 6,
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
        machine_for_tests(None).create_shortcut(&s).unwrap();
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.cast::<IPersistFile>().unwrap().Load(&HSTRING::from(s.link.as_os_str()), STGM_READ).unwrap();
        let text = |buf: &[u16]| String::from_utf16_lossy(buf.split(|&c| c == 0).next().unwrap());
        let (mut path, mut args, mut icon, mut index) = ([0u16; 260], [0u16; 260], [0u16; 260], 0);
        link.GetPath(&mut path, std::ptr::null_mut(), 0).unwrap();
        link.GetArguments(&mut args).unwrap();
        link.GetIconLocation(&mut icon, &mut index).unwrap();
        assert_eq!(text(&path).to_lowercase(), s.target.to_string_lossy().to_lowercase());
        assert_eq!((text(&args).as_str(), index), ("/dict", 6));
        assert_eq!(text(&icon).to_lowercase(), s.icon.to_string_lossy().to_lowercase());
    }
}

#[test]
fn languages() {
    let tags = [
        ("zh-Hans-CN", Some(0x0804)), ("zh-CN", Some(0x0804)), ("zh-Hant-TW", Some(0x0404)), ("zh-HK", Some(0x0c04)),
        ("zh-Hant-HK", Some(0x0c04)), ("zh-Hant-MO", Some(0x1404)), ("zh-Hans-SG", Some(0x1004)), ("en-US", Some(0x0409)),
        ("ja", Some(0x0011)), ("zh-Hans", None), ("tlh-Piqd-XX-nonsense", None),
    ];
    for (tag, id) in tags {
        assert_eq!(language_of_tag(tag), id, "{tag}");
    }
}

/// Only reads what every Windows has.
#[test]
fn reading_the_registry() {
    let m = machine_for_tests(None);
    let windows = machine(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    assert!(m.key_exists(&windows));
    assert!(matches!(m.get_value(&windows, "CurrentBuild"), Some(RegValue::Text(b)) if b.parse::<u32>().unwrap() >= 7600));
    if let Some(major) = m.get_value(&windows, "CurrentMajorVersionNumber") {
        assert_eq!(major, RegValue::Number(10));
    }
    let environment = machine(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
    assert_eq!(m.get_value(&environment, "windir"), Some(RegValue::Expand("%SystemRoot%".into())));
    assert_eq!(m.get_value(&windows, "no such value"), None);
    assert!(!m.key_exists(&machine(r"SOFTWARE\no such key")));
    // Wine has no such list
    if m.key_exists(&user(r"Control Panel\International\User Profile")) {
        assert!(!m.user_languages().is_empty());
    }
}

/// Writes below a key made for this test, and only inside Wine: nothing is to write to the
/// registry of the machine somebody works on.
#[test]
fn writing_a_registry() {
    if !inside_wine() {
        println!("skipped: this is a real Windows");
        return;
    }
    let scratch = HSTRING::from(format!(r"Software\weasel-setup-test-{}", std::process::id()));
    let mut root = HKEY::default();
    unsafe { RegCreateKeyW(HKEY_CURRENT_USER, &scratch, &mut root).ok().unwrap() };
    let mut m = machine_for_tests(None);
    m.registry = Registry { machine: root, user: root };
    let key = user(r"SOFTWARE\WeaselRS\Updates");
    for value in [RegValue::Text("小狼毫".into()), RegValue::Expand("%TEMP%".into()), RegValue::Number(7)] {
        m.set_value(&key, "x", &value).unwrap();
        assert_eq!(m.get_value(&key, "x"), Some(value));
    }
    m.set_value(&key, "", &RegValue::Text("default".into())).unwrap();
    assert_eq!(m.get_value(&key, ""), Some(RegValue::Text("default".into())));
    m.delete_value(&key, "").unwrap();
    let parent = user(r"SOFTWARE\WeaselRS");
    assert_eq!(m.delete_empty_key(&key), Ok(false), "it has a value");
    assert_eq!(m.delete_empty_key(&parent), Ok(false), "it has a key");
    m.delete_value(&key, "x").unwrap();
    m.delete_value(&key, "x").unwrap();
    assert_eq!(m.get_value(&key, "x"), None);
    assert_eq!(m.delete_empty_key(&key), Ok(true));
    assert_eq!(m.delete_empty_key(&key), Ok(true), "gone is gone");
    m.set_value(&key, "x", &RegValue::Number(1)).unwrap();
    m.delete_key(&parent).unwrap();
    m.delete_key(&parent).unwrap();
    assert!(!m.key_exists(&parent) && m.key_exists(&user("SOFTWARE")));
    assert!(m.delete_key(&user("")).is_err(), "never a whole tree");

    // a plan executed and taken back on real keys
    let plan = [
        Action::SetValue { key: user(r"SOFTWARE\WeaselRS"), name: "Profile", value: RegValue::Text("hans".into()) },
        Action::SetValue { key: user(r"SOFTWARE\WeaselRS\Updates"), name: "CheckForUpdates", value: RegValue::Text("0".into()) },
    ];
    let journal = weasel_setup::system::execute(&plan, &mut m).unwrap();
    assert_eq!(m.get_value(&user(r"SOFTWARE\WeaselRS"), "Profile"), Some(RegValue::Text("hans".into())));
    assert!(journal.undo(&mut m).is_empty());
    assert!(!m.key_exists(&user(r"SOFTWARE\WeaselRS")) && m.key_exists(&user("SOFTWARE")));
    unsafe {
        RegCloseKey(root).ok().unwrap();
        RegDeleteTreeW(HKEY_CURRENT_USER, &scratch).ok().unwrap();
    }
}

/// Starts this package's own program, which opens no window for these options.
#[test]
fn starting_a_program() {
    use weasel_setup::real::Desktop;
    let t = Temp::new("start me");
    let program = t.0.join("a setup.exe");
    let mut built = PathBuf::from(env!("CARGO_BIN_EXE_WeaselRsSetup"));
    if !built.is_file() {
        built = std::env::current_exe().unwrap().with_file_name(SETUP_EXE); // started without cargo
    }
    std::fs::copy(&built, &program).unwrap();
    assert_eq!(Desktop.run(&program, "/le --dry-run"), Some(0));
    assert_eq!(Desktop.run(&program, "/s --dry-run"), Some(1), "nothing to install next to it");
    assert_eq!(Desktop.run(&t.0.join("missing.exe"), ""), None);
}
