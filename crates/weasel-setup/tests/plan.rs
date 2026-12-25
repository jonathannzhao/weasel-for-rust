// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Installing, updating, failing and removing on an invented machine.
mod common;
use common::*;
use std::cell::RefCell;
use std::path::Path;
use weasel_setup::migrate::{Dictionary, Outcome, Report};
use weasel_setup::plan::*;
use weasel_setup::product::*;
use weasel_setup::system::*;

fn machine_with_us() -> RefCell<Fake> {
    let fake = RefCell::new(Fake::new());
    assert_eq!(some_user(&fake, PACKAGE).run("/s"), 0);
    fake.borrow_mut().changes = 0;
    fake
}
fn text(fake: &RefCell<Fake>, key: RegKey, name: &str) -> String {
    fake.borrow().state.registry.get(&key).and_then(|v| v.get(name)).cloned().unwrap_or_default()
}

#[test]
fn installing_and_removing_leaves_only_the_users_data() {
    let fake = RefCell::new(Fake::new());
    let before = fake.borrow().state.clone();
    let user_ = User { choice: Some(("hans", "")), ..some_user(&fake, PACKAGE) };
    assert_eq!(user_.run(""), 0);
    assert_eq!(user_.prompts.get(), 1, "one question for administrator rights");
    assert!(!user_.keyboard_while_deploying.get(), "programs would start the server too early");
    let log = [
        "dialog hans [] modify=false remove=false",
        TAKES_OVER,
        "start WeaselRsDeployer.exe /install and wait",
        "start WeaselRsServer.exe ",
        "start WeaselRsDeployer.exe /show learn",
    ];
    assert_eq!(user_.take_log(), log);

    let files = [
        "WeaselRs.dll", "WeaselRs32.dll", "WeaselRsDeployer.exe", "WeaselRsServer.exe", "WeaselRsSetup.exe",
        r"data\default.yaml", r"data\opencc\TSCharacters.ocd2", r"data\opencc\t2s.json", r"data\weasel.yaml",
        "README.txt", "installed-files.txt", "rime-install-config.bat", "start_service.bat", "stop_service.bat",
    ];
    let mut expected = files.map(str::to_string).to_vec();
    expected.sort_by_key(|f| p(f));
    assert_eq!(fake.borrow().our_files(), expected);
    assert_eq!(text(&fake, machine(REG_KEY), "WeaselRoot"), PROGRAM);
    assert_eq!(text(&fake, machine(REG_KEY), "ServerExecutable"), "WeaselRsServer.exe");
    assert_eq!(text(&fake, machine(RUN_KEY), "WeaselRsServer"), r#""C:\Program Files\WeaselRS\WeaselRsServer.exe""#);
    let command = text(&fake, machine(UNINSTALL_KEY), "UninstallString");
    assert_eq!(command, r#""C:\Program Files\WeaselRS\WeaselRsSetup.exe" /uninstall"#);
    assert_eq!(text(&fake, user(REG_KEY), "RimeUserDir"), r"C:\Users\me\AppData\Roaming\RimeRS");
    assert_eq!(text(&fake, user(REG_KEY), "Profile"), "hans");
    {
        let state = &fake.borrow().state;
        assert_eq!(state.classes, [p(PROGRAM).join(DLL_64), p(PROGRAM).join(DLL_32)].into());
        let mut keyboards = before.keyboards.clone();
        keyboards.push((HANS, OURS.into()));
        assert_eq!(state.keyboards, keyboards, "the user's own keyboards stay in place and order");
    }

    // The user works with it. All of this is what we may leave or must delete.
    let data = [r"C:\Users\me\AppData\Roaming\RimeRS\luna_pinyin.userdb", r"C:\Users\me\AppData\Roaming\RimeRS\weasel.custom.yaml"];
    data.iter().for_each(|f| fake.borrow_mut().put(f, "the user's"));
    fake.borrow_mut().put(&format!(r"{LOGS}\weasel.log"), "log");
    fake.borrow_mut().value(user(REG_KEY), "Language", "cht");

    let user_ = some_user(&fake, PROGRAM);
    // Windows starts the installed program for it, which then cannot delete itself. That is not
    // worth a word about restarting.
    fake.borrow_mut().in_use.insert(p(PROGRAM).join(SETUP_EXE));
    assert_eq!(user_.run("/uninstall"), 0);
    assert_eq!(user_.prompts.get(), 1);
    assert_eq!(user_.take_log(), ["Information 卸载完成: Rust 小狼毫 :)"]);
    assert!(user_.log_file.borrow().is_empty(), "a log would be a leftover");
    let mut expected = RefCell::new(Fake { state: before, ..Fake::new() });
    data.iter().for_each(|f| expected.get_mut().put(f, "the user's"));
    assert_same(&fake.borrow().state, &expected.borrow().state, "after removing");
    assert!(fake.borrow().violations.is_empty(), "{:?}", fake.borrow().violations);
}

/// Whatever step fails, the machine is as before.
#[test]
fn a_failed_installation_is_taken_back() {
    let fake = RefCell::new(Fake::new());
    let good = some_user(&fake, PACKAGE);
    good.run("/s");
    let steps = good.machine_changes.get();
    assert!(steps > 40, "{steps}");
    for step in 1..=steps {
        let fake = RefCell::new(Fake::new());
        let before = fake.borrow().state.clone();
        fake.borrow_mut().fail_at = Some(step);
        let user_ = some_user(&fake, PACKAGE);
        assert_eq!(user_.run("/s"), 1, "step {step}");
        assert_same(&fake.borrow().state, &before, &format!("step {step}"));
        assert!(user_.log_file.borrow().iter().any(|l| l.starts_with("Install Failed: ")), "nobody was told");
    }
}

#[test]
fn a_failed_update_leaves_the_old_version_working() {
    let template = machine_with_us();
    let update = || {
        let fake = RefCell::new(Fake { state: template.borrow().state.clone(), ..Fake::new() });
        fake.borrow_mut().put(&format!(r"{PACKAGE}\{SERVER_EXE}"), "v2");
        fake.borrow_mut().put(&format!(r"{PACKAGE}\{DLL_64}"), "v2");
        fake.borrow_mut().put(&format!(r"{PACKAGE}\data\new.yaml"), "v2");
        fake.borrow_mut().in_use.insert(p(PROGRAM).join(DLL_64));
        fake
    };
    let fake = update();
    let good = some_user(&fake, PACKAGE);
    good.run("/s");
    let steps = good.machine_changes.get();
    assert!(steps > 40, "{steps}");
    for step in 1..=steps {
        let fake = update();
        let before = fake.borrow().state.clone();
        fake.borrow_mut().fail_at = Some(step);
        let user_ = some_user(&fake, PACKAGE);
        let code = user_.run("/s");
        if fake.borrow().is_file(&p(PROGRAM).join(r"data\new.yaml")) {
            // only old copies could not be deleted: that is no failure any more
            assert_eq!(code, 0, "step {step}");
            continue;
        }
        assert_eq!(code, 1, "step {step}");
        assert_same(&fake.borrow().state, &before, &format!("step {step}"));
        assert!(fake.borrow().server, "the old server runs again");
    }
}

#[test]
fn updating_replaces_our_files_and_keeps_the_users() {
    let fake = machine_with_us();
    fake.borrow_mut().put(&format!(r"{PROGRAM}\data\my.schema.yaml"), "the user's");
    {
        let mut f = fake.borrow_mut();
        f.state.files.remove(&p(PACKAGE).join(r"data\opencc\t2s.json")).unwrap();
        for file in [DLL_64, DLL_32, r"data\weasel.yaml"] {
            f.put(&format!(r"{PACKAGE}\{file}"), "v2");
        }
        f.in_use.insert(p(PROGRAM).join(DLL_64));
        f.server = true;
    }
    let registered = fake.borrow().state.classes.clone();
    let user_ = User { choice: Some(("hans", r"E:\my rime")), ..some_user(&fake, PACKAGE) };
    assert_eq!(user_.run(""), 0);
    let log = user_.take_log();
    assert_eq!(log[0], "dialog hans [] modify=false remove=true");
    assert!(log[4].ends_with("/show learn"), "nobody has to do anything about files that are in use: {log:?}");

    let state = fake.borrow().state.clone();
    let read = |f: &str| state.files.get(&p(PROGRAM).join(f)).cloned();
    assert_eq!(read(DLL_64).as_deref(), Some("v2"));
    assert_eq!(read(r"data\my.schema.yaml").as_deref(), Some("the user's"));
    assert_eq!(read(r"data\opencc\t2s.json"), None, "no longer part of the package");
    assert!(!state.files.keys().any(|f| f.to_string_lossy().contains(".old.")));
    assert_eq!(state.classes, registered);
    assert_eq!(state.keyboards.iter().filter(|k| k.1 == OURS).count(), 1, "not added twice");
    assert_eq!(text(&fake, user(REG_KEY), "RimeUserDir"), r"E:\my rime");

    // the schema the user put there keeps its folder, nothing else stays
    fake.borrow_mut().in_use.insert(p(PROGRAM).join(DLL_64));
    let user_ = some_user(&fake, PROGRAM);
    assert_eq!(user_.run("/uninstall"), 0);
    assert!(user_.take_log()[0].ends_with("重新启动电脑后会自动清理。"));
    assert_eq!(fake.borrow().our_files(), [r"data\my.schema.yaml"]);
}

#[test]
fn declining_the_prompt_changes_nothing() {
    let fake = RefCell::new(Fake::new());
    let before = fake.borrow().state.clone();
    let user_ = User { accepts_uac: false, ..some_user(&fake, PACKAGE) };
    assert_eq!(user_.run(""), 1);
    assert_same(&fake.borrow().state, &before, "");
    assert_eq!(user_.take_log().len(), 1, "only the dialog");

    let fake = machine_with_us();
    fake.borrow_mut().server = true;
    let before = fake.borrow().state.clone();
    let user_ = User { accepts_uac: false, ..some_user(&fake, PROGRAM) };
    assert_eq!(user_.run("/uninstall"), 1);
    assert_same(&fake.borrow().state, &before, "");
    assert!(fake.borrow().server, "it goes on running");
    let user_ = User { confirms: false, ..some_user(&fake, PROGRAM) };
    assert_eq!((user_.run("/uninstall"), user_.prompts.get()), (1, 0));
}

#[test]
fn elevated_from_the_start_needs_no_prompt() {
    let fake = RefCell::new(Fake::new());
    let before = fake.borrow().state.clone();
    fake.borrow_mut().elevated = true;
    let user_ = some_user(&fake, PACKAGE);
    assert_eq!((user_.run("/s"), user_.prompts.get()), (0, 0));
    assert!(fake.borrow().service_registered() && fake.borrow().has_keyboard(HANS));
    assert_eq!((some_user(&fake, PROGRAM).run("/u"), user_.prompts.get()), (0, 0));
    assert_same(&fake.borrow().state, &before, "");
}

#[test]
fn a_missing_language_is_left_to_the_user() {
    let fake = RefCell::new(Fake::new());
    let user_ = User { choice: Some(("hant", "")), ..some_user(&fake, PACKAGE) };
    let before = fake.borrow().state.keyboards.clone();
    assert_eq!(user_.run(""), 0);
    let log = user_.take_log();
    assert!(log[4].starts_with("Warning 安装完成: 首选语言中没有所选中文语言。"), "{log:?}");
    assert_eq!(fake.borrow().state.keyboards, before);
    assert_eq!(text(&fake, user(REG_KEY), "Hant"), "number 1");

    // where nobody is spoken to it can at least be read
    let user_ = some_user(&fake, PACKAGE);
    assert_eq!(user_.run("/t"), 0);
    assert!(user_.log_file.borrow().iter().any(|l| l.contains("missing from your preferred languages")));
}

#[test]
fn an_incomplete_package_is_refused_before_any_prompt() {
    let fake = RefCell::new(Fake::new());
    fake.borrow_mut().state.files.remove(&p(PACKAGE).join(DLL_32)).unwrap();
    let before = fake.borrow().state.clone();
    let user_ = some_user(&fake, PACKAGE);
    assert_eq!((user_.run(""), user_.prompts.get()), (1, 0));
    assert_eq!(user_.take_log()[1], "Error 安装失败: 安装包不完整，缺少：\nD:\\Downloads\\weasel-rs\\WeaselRs32.dll");
    assert_same(&fake.borrow().state, &before, "");
}

#[test]
fn options_of_an_installed_version() {
    let fake = machine_with_us();
    let user_ = User { choice: Some(("hant", r"E:\rime")), ..some_user(&fake, PROGRAM) };
    assert_eq!((user_.run(""), user_.prompts.get()), (0, 0), "a folder needs no rights");
    let log = [
        "dialog hans [] modify=true remove=true",
        "start WeaselRsDeployer.exe /deploy and wait",
        "start WeaselRsServer.exe ",
        "Information 修改成功: 修改用户文件夹位置成功:)",
    ];
    assert_eq!(user_.take_log(), log);
    assert_eq!(text(&fake, user(REG_KEY), "RimeUserDir"), r"E:\rime");

    // "delete" in the dialog, from the program folder: nothing is left to install
    let user_ = User { presses_remove: true, ..some_user(&fake, PROGRAM) };
    assert_eq!(user_.run(""), 0);
    assert!(user_.take_log().contains(&"removed: Finished".to_string()));
    assert!(!fake.borrow().service_registered() && fake.borrow().our_files().is_empty());

    // from a package: remove and install again
    let fake = machine_with_us();
    let user_ = User { presses_remove: true, ..some_user(&fake, PACKAGE) };
    assert_eq!(user_.run(""), 0);
    assert!(user_.take_log().contains(&"removed: MayInstall".to_string()));
    assert!(fake.borrow().service_registered());
}

#[test]
fn unattended_and_cancelled() {
    // /i asks once and never again
    let fake = RefCell::new(Fake::new());
    let user_ = User { choice: None, ..some_user(&fake, PACKAGE) };
    assert_eq!(user_.run("/i"), 0, "cancelling /i means the defaults");
    assert_eq!(user_.take_log().len(), 5);
    assert_eq!(user_.run("/i"), 0);
    let log = [TAKES_OVER, "start WeaselRsDeployer.exe /deploy and wait", "start WeaselRsServer.exe "];
    assert_eq!(user_.take_log(), log);
    let fake = RefCell::new(Fake::new());
    let user_ = User { choice: None, ..some_user(&fake, PACKAGE) };
    assert_eq!((user_.run(""), user_.prompts.get()), (1, 0));
    // the folder may be set before
    assert_eq!(user_.run(r"/userdir:D:\my rime"), 0);
    assert_eq!(user_.run("/t"), 0);
    assert_eq!(text(&fake, user(REG_KEY), "RimeUserDir"), r"D:\my rime");
    assert_eq!(text(&fake, user(REG_KEY), "Profile"), "hant");
}

#[test]
fn every_option_of_the_original() {
    let fake = RefCell::new(Fake::new());
    let user_ = some_user(&fake, PACKAGE);
    for (option, key, name, value) in [
        ("/ls", REG_KEY, "Language", "chs"),
        ("/lt", REG_KEY, "Language", "cht"),
        ("/le", REG_KEY, "Language", "eng"),
        ("/eu", UPDATES_KEY, "CheckForUpdates", "1"),
        ("/du", UPDATES_KEY, "CheckForUpdates", "0"),
        ("/toggleime", REG_KEY, "ToggleImeOnOpenClose", "yes"),
        ("/toggleascii", REG_KEY, "ToggleImeOnOpenClose", "no"),
        ("/testing", REG_KEY, "UpdateChannel", "testing"),
        ("/release", REG_KEY, "UpdateChannel", "release"),
    ] {
        assert_eq!(user_.run(option), 0);
        assert_eq!(text(&fake, user(key), name), value, "{option}");
    }
    assert_eq!((user_.run("/?"), user_.run("/help")), (0, 0));
    assert_eq!(user_.take_log().len(), 2);
    assert_eq!(user_.prompts.get(), 0, "none of these needs rights");
    for (option, profile) in [("/s", "hans"), ("/t", "hant"), ("/hk", "hongkong"), ("/mc", "macau"), ("/sg", "singapore")] {
        assert_eq!(user_.run(option), 0);
        assert_eq!(text(&fake, user(REG_KEY), "Profile"), profile);
    }
    // the update setting of the user survives installing
    user_.run("/eu");
    user_.run("/s");
    assert_eq!(text(&fake, user(UPDATES_KEY), "CheckForUpdates"), "1");
}

/// The first versions were called something else in the start menu.
#[test]
fn an_update_takes_the_old_name_along() {
    let fake = machine_with_us();
    let menu = layout(PACKAGE).start_menu;
    let old = [("小狼毫 RS 输入法", "【小狼毫 RS】重新部署.lnk"), ("智能小狼毫输入法", "【智能小狼毫】重新部署.lnk")];
    let old = old.map(|(folder, link)| menu.join(folder).join(link));
    for o in &old {
        fake.borrow_mut().put(&o.to_string_lossy(), "a link");
    }
    let unwanted = menu.join("Rust 小狼毫输入法").join("【Rust 小狼毫】重新部署.lnk");
    fake.borrow_mut().put(&unwanted.to_string_lossy(), "a link");
    assert_eq!(some_user(&fake, PACKAGE).run("/s"), 0);
    let fake = fake.borrow();
    for o in &old {
        assert!(!fake.is_dir(o.parent().unwrap()), "{}", o.display());
    }
    assert!(fake.files_in(&menu.join("Rust 小狼毫输入法")).iter().any(|f| f == "导入文章.lnk"));
    assert!(!fake.files_in(&menu.join("Rust 小狼毫输入法")).iter().any(|f| f == "【Rust 小狼毫】重新部署.lnk"), "not wanted any more");
}

#[test]
fn dry_run_changes_nothing() {
    let fake = machine_with_us();
    let user_ = some_user(&fake, PROGRAM);
    assert_eq!(user_.run("--dry-run"), 0);
    let out = user_.take_log().concat();
    assert!(out.starts_with("as the user:\n  set value         HKCU") && !out.contains("HKLM"), "{out}");

    for (options, expected) in [
        (&["--dry-run"][..], "copy file"),
        (&["/i", "--dry-run"], "register class"),
        (&["--dry-run", "/hk"], "on by default: 0C04"),
        (&["/s", "--dry-run"], "CheckForUpdates = '0'"),
        (&["/u", "--dry-run"], "delete key"),
        (&["/uninstall", "--dry-run"], "remove folder"),
        // also what the program only says to itself
        (&["/machine-install", "hant", "cht", "--dry-run"], "on by default: 0404"),
        (&["--dry-run", "/machine-install", "hans", "chs", "quiet"], "copy file"),
        (&["/machine-uninstall", "--dry-run"], "unregister classes"),
        (&["/machine-uninstall", "quiet", "--dry-run"], "unregister profiles"),
        (&["/migrate", "--dry-run"], "take over data"),
        (&["/s", "--dry-run"], r"Rime  unless there are files already in C:\Users\me"),
        (&["/le", "--dry-run"], "Language = 'eng'"),
        (&[r"/userdir:D:\x", "--dry-run"], r"RimeUserDir = 'D:\x'"),
    ] {
        let fake = machine_with_us();
        fake.borrow_mut().state.registry.remove(&user(UPDATES_KEY));
        let before = fake.borrow().state.clone();
        let user_ = some_user(&fake, PACKAGE);
        assert_eq!(user_.run(&options.join(" ")), 0);
        let out = user_.take_log().concat();
        assert!(out.contains(expected), "{options:?}: {out}");
        assert!(!out.contains("REFUSED"), "{out}");
        assert_eq!((fake.borrow().changes, user_.prompts.get()), (0, 0));
        assert_same(&fake.borrow().state, &before, "");
    }
}

#[test]
fn the_guard_refuses_what_is_not_ours() {
    let at = layout(PACKAGE);
    let official = r"C:\Program Files\Rime\weasel-0.18.0\rime.dll";
    let foreign = [
        Action::DeleteFile(p(official)),
        Action::DeleteFile(p(r"C:\Windows\System32\weasel.dll")),
        Action::DeleteFile(p(r"C:\Program Files\WeaselRS\..\Rime\x")),
        Action::CopyFile { from: p(official), to: p(r"C:\Windows\System32\weasel.dll") },
        Action::WriteFile { to: p(r"C:\Windows\win.ini"), text: String::new() },
        Action::RemoveDir(p(r"C:\Program Files")),
        Action::RemoveDir(at.start_menu.clone()),
        Action::DeleteLogs(p(r"C:\Users\me\AppData\Local\Temp")),
        Action::DeleteLogs(p(r"C:\Users\me\AppData\Local\Temp\rime.weasel")),
        Action::RegisterClass(p(r"D:\elsewhere\WeaselRs.dll")),
        Action::DeleteKey(machine(r"SOFTWARE\Rime")),
        Action::DeleteKey(machine(r"SOFTWARE\Rime\Weasel")),
        Action::DeleteKey(machine(RUN_KEY)),
        Action::DeleteKey(user(r"SOFTWARE\Rime\Weasel")),
        Action::DeleteKey(user("")),
        Action::DeleteValue { key: machine(RUN_KEY), name: "WeaselServer" },
        Action::SetValue { key: machine(RUN_KEY), name: "WeaselServer", value: RegValue::Number(0) },
        Action::SetValue { key: user(r"Control Panel\International\User Profile"), name: "x", value: RegValue::Number(0) },
    ];
    for action in foreign {
        assert!(check(std::slice::from_ref(&action), &at).is_err(), "{action}");
    }
    let fake = machine_with_us();
    let sys = fake.borrow();
    for lang in [weasel_style::UiLang::Hans, weasel_style::UiLang::Hant, weasel_style::UiLang::English] {
        let at = Layout { lang, ..at.clone() };
        check(&install_machine(&*sys, &at, find_profile("macau")).unwrap(), &at).unwrap();
        check(&install_user(&*sys, &at, find_profile("hant"), Some("")), &at).unwrap();
        let removal = uninstall_machine(&*sys, &at);
        check(&removal.installation, &at).unwrap();
        check(&removal.uninstaller, &at).unwrap();
        check(&uninstall_user(&at), &at).unwrap();
        check(&remove_keyboards(&*sys), &at).unwrap();
    }
}

#[test]
fn a_damaged_file_list_cannot_point_outside() {
    let fake = machine_with_us();
    fake.borrow_mut().put(r"C:\Windows\notepad.exe", "system");
    let list = "..\\..\\Windows\\notepad.exe\r\nC:\\Windows\\notepad.exe\r\n\\Windows\\notepad.exe\r\n\r\n.\r\nREADME.txt\r\n";
    fake.borrow_mut().put(&format!(r"{PROGRAM}\installed-files.txt"), list);
    let plan = uninstall_machine(&*fake.borrow(), &layout(PROGRAM));
    let plan = [plan.installation, plan.uninstaller].concat();
    let deleted: Vec<_> = plan.iter().filter(|a| matches!(a, Action::DeleteFile(f) if f.starts_with(PROGRAM))).collect();
    assert_eq!(deleted, [&Action::DeleteFile(Path::new(PROGRAM).join("README.txt"))]);
    assert_eq!(some_user(&fake, PROGRAM).run("/u"), 0);
    assert!(fake.borrow().state.files.contains_key(Path::new(r"C:\Windows\notepad.exe")));
}

#[test]
fn removing_goes_on_after_an_obstacle_and_can_be_repeated() {
    let template = machine_with_us();
    let mut last = 0;
    for step in 1.. {
        let fake = RefCell::new(Fake { state: template.borrow().state.clone(), ..Fake::new() });
        fake.borrow_mut().fail_at = Some(step);
        let user_ = some_user(&fake, PROGRAM);
        let silent = step % 2 == 0;
        let code = user_.run(if silent { "/u" } else { "/uninstall" });
        let changes = fake.borrow().changes;
        if step > changes {
            break;
        }
        last = step;
        fake.borrow_mut().fail_at = None;
        let told = user_.take_log().iter().any(|l| l.starts_with("Error 卸载失败"));
        assert_eq!(told, code != 0 && !silent, "step {step}: /u says nothing, /uninstall says why");
        if fake.borrow().key_exists(&machine(UNINSTALL_KEY)) {
            assert_eq!(code, 1, "step {step}");
            assert!(fake.borrow().is_file(&p(PROGRAM).join(SETUP_EXE)), "step {step}: an entry without a program");
            assert!(fake.borrow().key_exists(&user(REG_KEY)), "step {step}: still installed, so are the settings");
            assert_eq!(some_user(&fake, PROGRAM).run("/u"), 0, "step {step}");
            assert!(!fake.borrow().key_exists(&user(REG_KEY)), "step {step}");
        }
        let f = fake.borrow();
        // the first step is the one that takes our keyboard off the list
        assert_eq!(f.has_keyboard(HANS), step == 1, "step {step}");
        assert_eq!(f.state.keyboards.iter().filter(|k| k.1 != OURS).count(), 3);
        assert!(!f.service_registered() && !f.key_exists(&machine(UNINSTALL_KEY)), "step {step}");
    }
    assert!(last > 25, "{last}");
}

/// Crash dumps of all programs are switched on by the parent key alone.
#[test]
fn the_key_for_crash_dumps_goes_only_if_it_was_ours() {
    let parent = machine(DUMPS_PARENT);
    let fake = machine_with_us();
    assert!(fake.borrow().key_exists(&parent));
    some_user(&fake, PACKAGE).run("/s"); // an update still knows who made it
    some_user(&fake, PROGRAM).run("/u");
    assert!(!fake.borrow().key_exists(&parent));

    let fake = RefCell::new(Fake::new());
    fake.borrow_mut().value(parent.clone(), "", "");
    some_user(&fake, PACKAGE).run("/s");
    some_user(&fake, PROGRAM).run("/u");
    assert!(fake.borrow().key_exists(&parent), "it was there before");

    let fake = machine_with_us();
    fake.borrow_mut().value(machine(&format!(r"{DUMPS_PARENT}\WeaselServer.exe")), "DumpCount", "10");
    some_user(&fake, PROGRAM).run("/u");
    assert!(fake.borrow().key_exists(&parent), "the official one uses it");
}

const TAKES_OVER: &str = r"take over C:\Users\me\AppData\Roaming\Rime -> C:\Users\me\AppData\Roaming\RimeRS again=false program=C:\Program Files\Rime\weasel-0.18.0";

/// The data of the official version come before anything of ours makes files.
#[test]
fn data_of_the_official_version_come_along() {
    let fake = RefCell::new(Fake::new());
    let user_ = some_user(&fake, PACKAGE);
    assert_eq!(user_.run("/s"), 0);
    let log = [TAKES_OVER, "start WeaselRsDeployer.exe /deploy and wait", "start WeaselRsServer.exe "];
    assert_eq!(user_.take_log(), log);

    // folders chosen by the user, on both sides
    let fake = RefCell::new(Fake::new());
    fake.borrow_mut().value(user(OFFICIAL_USER_KEY), "RimeUserDir", r"D:\我的 Rime");
    let user_ = User { choice: Some(("hans", r"E:\新的 folder")), ..some_user(&fake, PACKAGE) };
    assert_eq!(user_.run(""), 0);
    let log = user_.take_log();
    assert!(log[1].starts_with(r"take over D:\我的 Rime -> E:\新的 folder again=false"), "{log:?}");
}

#[test]
fn how_taking_over_went_is_told() {
    let report = Report {
        files: 12,
        dictionaries: vec![Dictionary { name: "luna".into(), theirs: 345, before: 0, after: 345 }],
        ..Default::default()
    };
    let recent = Report { recent_may_be_missing: true, ..report.clone() };
    let damaged = Report { damaged: vec!["stroke".into()], kept: vec!["a".into(), "b".into()], ..report.clone() };
    for (outcome, code, said) in [
        (Outcome::NothingThere, 0, vec![]),
        (Outcome::HasData, 0, vec![]),
        (Outcome::Done(report), 0, vec!["12 个文件，1 部用户词典，345 条记录"]),
        (Outcome::Done(recent), 2, vec!["345 条记录", "可能缺最近的记录", "/migrate"]),
        (Outcome::Done(damaged), 2, vec!["2 个文件两边内容不同", "不完整的用户词典： stroke"]),
        (Outcome::Failed("the disk is full".into()), 2, vec!["保持原样。原因：\nthe disk is full"]),
    ] {
        // the installation itself is complete in any case
        let fake = RefCell::new(Fake::new());
        let user_ = User { outcome: outcome.clone(), ..some_user(&fake, PACKAGE) };
        assert_eq!(user_.run(""), code, "{outcome:?}");
        let mut log = user_.take_log();
        assert_eq!(log.pop().unwrap(), "start WeaselRsDeployer.exe /show learn", "the window comes last");
        if said.is_empty() {
            assert!(!log.iter().any(|l| l.starts_with("Information")), "nothing to tell: {log:?}");
        } else {
            let last = log.pop().unwrap();
        assert!(last.starts_with("Information 安装完成: 可以使【Rust 小狼毫】写字了"), "{last}");
        assert!(said.iter().all(|s| last.contains(s)), "{last}");
        }
        assert!(fake.borrow().service_registered());

        // without a word
        let user_ = User { outcome: outcome.clone(), ..some_user(&fake, PACKAGE) };
        assert_eq!(user_.run("/s"), code);
        assert!(user_.take_log().iter().all(|l| l.starts_with("take over") || l.starts_with("start")));

        // once more, on request
        let user_ = User { outcome: outcome.clone(), ..some_user(&fake, PROGRAM) };
        let nothing = matches!(outcome, Outcome::NothingThere | Outcome::HasData | Outcome::Failed(_));
        assert_eq!(user_.run("/migrate"), if nothing { 1 } else { code });
        let log = user_.take_log();
        assert_eq!(log[0], TAKES_OVER.replace("again=false", "again=true"));
        let deployed = log.contains(&"start WeaselRsDeployer.exe /deploy and wait".to_string());
        assert_eq!(deployed, matches!(outcome, Outcome::Done(_)), "new schemas have to be built");
        assert!(log.contains(&"start WeaselRsServer.exe ".to_string()));
        assert!(log.last().unwrap().starts_with(if code == 0 { "Information" } else { "Warning" }), "{log:?}");
        assert!(said.iter().all(|s| log.last().unwrap().contains(s)), "{log:?}");
        assert_eq!(user_.prompts.get(), 0, "no administrator rights for this");
        user_.run("/migrate quiet");
        assert!(user_.take_log().iter().all(|l| l.starts_with("take over") || l.starts_with("start")));
        assert!(fake.borrow().violations.is_empty());
    }
}
