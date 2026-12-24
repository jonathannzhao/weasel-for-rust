// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Deployment by the settings program while programs are typing, and changes found at start.
mod common;
use common::*;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use weasel_ipc::*;
use weasel_server::log::Log;
use weasel_server::maintenance::Maintenance;
use weasel_server::place::{NamedMutex, Place};

fn disabled(server: &Running) -> Vec<bool> {
    let seen = server.seen().into_iter();
    seen.filter_map(|s| if let Seen::Tray(t) = s { Some(t.disabled) } else { None }).collect()
}

#[test]
fn files_are_free_while_the_settings_program_works() {
    let site = Site::new("deploy");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    assert_eq!(candidates(&t.keys("nh")), ["你好", "拟好"]);
    disabled(&server);

    // the protocol of WeaselRsDeployer: mutex, message, work, mutex gone, message
    let mutex = NamedMutex::create(&site.place.deployer_mutex).expect("free");
    let mut settings = connect(&site.place.pipe);
    assert!(settings.send(Request::StartMaintenance).is_some());
    assert_eq!(disabled(&server), [true], "the tray icon shows it");
    for f in std::fs::read_dir(&site.place.dirs.staging).unwrap() {
        let f = f.unwrap().path();
        std::fs::remove_file(&f).unwrap_or_else(|e| panic!("{} is still in use: {e}", f.display()));
    }
    // programs: their session is gone, keys pass, and no new one is to be had
    let r = t.press('n' as u32);
    assert_eq!(r, Response::default());
    assert!(!t.0.echo());
    let (_, refused) = server.program_and_welcome("other.exe");
    assert_eq!(refused.result, 0);
    let dict = site.place.dirs.shared.join("tiny.dict.yaml");
    let text = std::fs::read_to_string(&dict).unwrap().replace("你好\tnh", "尼好\tnh");
    std::fs::write(&dict, text).unwrap();
    site.deploy();

    drop(mutex);
    assert!(settings.send(Request::EndMaintenance).is_some());
    assert_eq!(disabled(&server).last(), Some(&false));
    let mut t = server.program("notepad.exe");
    assert_eq!(candidates(&t.keys("nh")), ["尼好", "拟好"], "the new dictionary");
}

/// Changes a source file so that it counts as newer than the last deployment.
fn edit(site: &Site, file: &str, from: &str, to: &str) {
    let path = site.place.dirs.shared.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(from));
    std::fs::write(&path, text.replace(from, to)).unwrap();
    let later = SystemTime::now() + Duration::from_secs(5);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
}
/// Makes the change old again, as if time had passed.
fn age(site: &Site) {
    let before = SystemTime::now() - Duration::from_secs(60);
    for f in std::fs::read_dir(&site.place.dirs.shared).unwrap() {
        let f = std::fs::File::options().write(true).open(f.unwrap().path()).unwrap();
        f.set_modified(before).unwrap();
    }
}

#[test]
fn changes_are_deployed_at_start() {
    let site = Site::new("changes");
    edit(&site, "tiny.dict.yaml", "你好\tnh", "妳好\tnh");
    let server = site.start();
    age(&site);
    assert!(server.tips().is_empty(), "nobody is there to be told yet");
    let mut t = server.program("notepad.exe");
    assert_eq!(server.tips(), ["部署完成"]);
    assert_eq!(candidates(&t.keys("nh")), ["妳好", "拟好"]);
    assert!(site.log_text().contains("3 tasks ran: 3 success"), "{}", site.log_text());
}

#[test]
fn a_failed_deployment_is_reported_and_typing_goes_on() {
    let site = Site::new("failure");
    edit(&site, "default.yaml", "{schema: other}", "{schema: nowhere}");
    let server = site.start();
    age(&site);
    let mut t = server.program("notepad.exe");
    let tips = server.tips();
    assert!(tips.len() == 1 && tips[0].starts_with("有错误，请查看日志"), "{tips:?}");
    assert_eq!(candidates(&t.keys("nh")), ["你好", "拟好"]);
}

#[test]
fn nothing_is_deployed_while_the_settings_program_works() {
    let site = Site::new("busy-deployer");
    let mutex = NamedMutex::create(&site.place.deployer_mutex).expect("free");
    let server = site.start();
    let (_, r) = server.program_and_welcome("notepad.exe");
    assert_eq!(r, Response::default());
    drop(mutex);
    // no message is needed: the next program finds out
    let mut t = server.program("notepad.exe");
    assert_eq!(commit(&t.keys("nh ")).as_deref(), Some("你好"));
}

/// Our own mistakes must not take the input method away.
#[test]
fn an_internal_error_during_maintenance_does_not_stop_typing() {
    struct Broken;
    impl Maintenance for Broken {
        fn run(&mut self, _: &Place, _: &Arc<Log>, _: &mut dyn FnMut(&str, &str)) -> bool {
            // like `panic!`, but without the stack trace, which takes a test longer to print than a client waits
            std::panic::resume_unwind(Box::new("on purpose"));
        }
    }
    let site = Site::new("internal-error");
    let server = site.start_with(Broken);
    let mut t = server.program("notepad.exe");
    assert_eq!(commit(&t.keys("nh ")).as_deref(), Some("你好"), "with the files of the last deployment");
    assert!(server.tips()[0].starts_with("有错误，请查看日志"));
    assert!(site.log_text().contains("internal error during maintenance"));
}
