// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The finished program as a process of its own, the way setup, scripts and the start menu
//! start it. With these options it shows no window.
mod common;
use common::{built, small_shared_data};
use std::path::PathBuf;
use std::process::Command;
use weasel_deployer::context::{EXCLUSIVE_MUTEX, user_setting};
use weasel_deployer::program::NamedMutex;
use windows::Win32::System::ApplicationInstallationAndServicing::{ACTCTX_SECTION_KEYED_DATA, FindActCtxSectionStringW};
use windows::core::w;

struct Installation(PathBuf);
impl Installation {
    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        let temp = self.0.join("Temp");
        let out = Command::new(self.0.join(r"program\WeaselRsDeployer.exe"))
            .args(args)
            .env("APPDATA", self.0.join("AppData"))
            .env("TEMP", &temp)
            .env("TMP", &temp)
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap().replace('\r', ""))
    }
}

#[test]
fn started_like_an_installed_program() {
    // Where the product is in use the program would work on the user's own files.
    if user_setting("RimeUserDir").is_some() || weasel_ipc::Client::new().connect(None) {
        println!("skipped: the product is installed here");
        return;
    }
    let root = std::env::temp_dir().join(format!("weasel-deployer-process-{}", std::process::id()));
    let here = Installation(root.clone());
    let program = root.join("program");
    small_shared_data(&program.join("data"));
    for folder in ["AppData", "Temp"] {
        std::fs::create_dir(root.join(folder)).unwrap();
    }
    std::fs::copy(built(env!("CARGO_BIN_EXE_WeaselRsDeployer")), program.join("WeaselRsDeployer.exe")).unwrap();
    let user = root.join(r"AppData\RimeRS");

    assert_eq!(here.run(&["/deploy"]), (Some(0), String::new()));
    for file in [r"build\weasel.yaml", r"build\mini.table.bin", "installation.yaml", "weasel.custom.yaml"] {
        assert!(user.join(file).is_file(), "{file}");
    }
    let logs = std::fs::read_dir(root.join(r"Temp\rime.weasel-rs")).unwrap().flatten();
    assert!(logs.filter(|f| f.metadata().unwrap().len() > 0).count() > 0, "a log was written");

    assert_eq!(here.run(&["/dict", "list"]), (Some(1), String::new()), "none yet");
    let words = root.join("字词 words.txt");
    std::fs::write(&words, "天天\ttian tian\t3\n地天\tdi tian\t1\n").unwrap();
    assert_eq!(here.run(&["/dict", "import", "mini", words.to_str().unwrap()]), (Some(0), "2\n".into()));
    assert_eq!(here.run(&["/dict", "list"]), (Some(0), "mini\n".into()));
    let exported = root.join("exported.txt");
    assert_eq!(here.run(&["/dict", "export", "mini", exported.to_str().unwrap()]), (Some(0), "2\n".into()));
    assert!(std::fs::read_to_string(&exported).unwrap().contains("天天\ttian tian"));
    let (code, snapshot) = here.run(&["/dict", "backup", "mini"]);
    let snapshot = PathBuf::from(snapshot.trim_end());
    assert!(code == Some(0) && snapshot.is_file(), "{}", snapshot.display());
    assert_eq!(here.run(&["/dict", "restore", snapshot.to_str().unwrap()]).0, Some(0));
    assert_eq!(here.run(&["/dict", "nonsense"]).0, Some(2));
    assert_eq!(here.run(&["/sync"]).0, Some(0));
    assert!(user.join("sync").is_dir());

    // one at a time: another one is running
    let other = NamedMutex::create(EXCLUSIVE_MUTEX).unwrap();
    assert_eq!(here.run(&["/dict", "list"]), (Some(1), String::new()));
    drop(other);
    assert_eq!(here.run(&["/dict", "list"]), (Some(0), "mini\n".into()));
    std::fs::remove_dir_all(&root).unwrap();
}

/// The manifest is a resource made by our own build script. If the system could not read it,
/// the controls would be those of 1995. This test program carries the same one.
#[test]
fn the_manifest_is_in_effect() {
    const DLL_REDIRECTION: u32 = 2;
    let size = size_of::<ACTCTX_SECTION_KEYED_DATA>() as u32;
    let mut found = ACTCTX_SECTION_KEYED_DATA { cbSize: size, ..Default::default() };
    unsafe { FindActCtxSectionStringW(0, None, DLL_REDIRECTION, w!("comctl32.dll"), &mut found).unwrap() };
}
