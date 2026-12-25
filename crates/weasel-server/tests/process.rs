// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The program itself: WeaselRsServer.exe in a sandbox, its end and its successor.
mod common;
use common::*;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use weasel_ipc::*;
use weasel_server::place::{NamedMutex, Place};
use windows::Win32::Foundation::{HANDLE, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::GetProcessHandleCount;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};

fn handles(p: &Process) -> u32 {
    use std::os::windows::io::AsRawHandle;
    let mut n = 0;
    unsafe { GetProcessHandleCount(HANDLE(p.0.as_raw_handle()), &mut n) }.unwrap();
    n
}

fn type_some(t: &mut Typist) {
    assert_eq!(commit(&t.keys("nh ")).as_deref(), Some("你好"));
}

#[test]
fn a_new_instance_takes_over_and_quit_ends_it() {
    let site = Site::new("restart");
    let mut first = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    type_some(&mut t);
    let old_id = t.0.session();
    t.keys("nh"); // in the middle of a word

    let mut second = Process::start(&site.place, &["/restart"]);
    assert!(first.wait().success());
    // the program notices at the next key, which then belongs to the document
    assert!(t.0.process_key_event(KeyEvent { keycode: ' ' as u32, mask: 0 }).is_none());
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    assert_ne!(t.0.session(), old_id, "a number of the old server means nothing here");
    type_some(&mut t);
    assert!(second.is_alive());

    assert!(Process::start(&site.place, &["/quit"]).wait().success());
    assert!(second.wait().success());
    assert!(Process::start(&site.place, &["/q"]).wait().success(), "nobody to quit is fine");
    assert!(!Client::with_pipe_name(&site.place.pipe).connect(None));
}

#[test]
fn several_starts_at_once_leave_one_server() {
    let site = Site::new("crowd");
    let mut all: Vec<Process> = (0..4).map(|_| Process::start(&site.place, &[])).collect();
    let begin = Instant::now();
    while all.iter_mut().map(|p| p.is_alive() as usize).sum::<usize>() > 1 {
        assert!(begin.elapsed() < Duration::from_secs(30), "they do not settle");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    type_some(&mut t);
    assert_eq!(all.iter_mut().map(|p| p.is_alive() as usize).sum::<usize>(), 1);
}

#[test]
fn the_mode_is_set_from_the_command_line() {
    let site = Site::new("ascii");
    let _server = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    type_some(&mut t);
    assert!(Process::start(&site.place, &["/ascii"]).wait().success());
    assert!(status(&t.state()).ascii_mode);
    assert!(Process::start(&site.place, &["/nascii"]).wait().success());
    assert!(!status(&t.state()).ascii_mode);
}

#[test]
fn twenty_programs_type_at_once() {
    let site = Site::new("twenty");
    let mut server = Process::start(&site.place, &[]);
    drop(connect(&site.place.pipe));
    let programs: Vec<_> = (0..20)
        .map(|i| {
            let pipe = site.place.pipe.clone();
            std::thread::spawn(move || {
                let (mut t, _) = Typist::connect(&pipe, &format!("program{i}.exe"));
                for round in 0..100 {
                    // every program in a rhythm of its own
                    match (i + round) % 3 {
                        0 => assert_eq!(commit(&t.keys("nh ")).as_deref(), Some("你好")),
                        1 => assert_eq!(commit(&t.keys("a4")).as_deref(), Some("吖")),
                        _ => {
                            assert_eq!(candidates(&t.keys("n")), ["你", "你好", "拟好"]);
                            assert!(!status(&t.press(ESCAPE)).composing);
                        }
                    }
                }
            })
        })
        .collect();
    for p in programs {
        p.join().unwrap();
    }
    assert!(server.is_alive());
}

/// Not a test of its own: the program that gets killed.
#[test]
#[ignore = "started by a_program_that_dies_is_forgotten"]
fn victim() {
    let Ok(pipe) = std::env::var("VICTIM_PIPE") else { return };
    let (mut t, _) = Typist::connect(&pipe, "victim.exe");
    t.keys("nh");
    std::fs::write(std::env::var("VICTIM_READY").unwrap(), t.0.session().to_string()).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn a_program_that_dies_is_forgotten() {
    let site = Site::new("victim");
    let mut server = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "survivor.exe");
    t.keys("nh");
    let ready = site.place.program_dir.join("ready");
    let mut early = 0;
    for round in 0..6 {
        let _ = std::fs::remove_file(&ready);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "victim", "--ignored"])
            .env("VICTIM_PIPE", &site.place.pipe)
            .env("VICTIM_READY", &ready)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let begin = Instant::now();
        while std::fs::read_to_string(&ready).unwrap_or_default().is_empty() {
            assert!(begin.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        child.kill().unwrap(); // in the middle of a word, without a farewell
        child.wait().unwrap();
        assert_eq!(preedit(&t.state()).as_deref(), Some("nh\u{2038}"));
        std::thread::sleep(Duration::from_millis(50));
        if round == 1 {
            early = handles(&server);
        }
    }
    assert!(handles(&server) <= early + 2, "handles: {early}, then {}", handles(&server));
    assert_eq!(commit(&t.keys(" ")).as_deref(), Some("你好"));
    assert!(server.is_alive());
}

#[test]
fn a_killed_server_does_not_hang_its_clients() {
    let site = Site::new("killed");
    let mut server = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    t.keys("nh");
    server.0.kill().unwrap();
    let begin = Instant::now();
    assert!(t.0.process_key_event(KeyEvent { keycode: 'n' as u32, mask: 0 }).is_none());
    assert!(begin.elapsed() < Duration::from_millis(500), "{:?}", begin.elapsed());
    server.wait();
    let _next = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    type_some(&mut t);
}

#[test]
fn windows_can_end_it() {
    let site = Site::new("end");
    let mut server = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    type_some(&mut t);
    let window = windows_of(&server, "WeaselRsServerWindow")[0];
    unsafe {
        assert_eq!(SendMessageW(window, WM_QUERYENDSESSION, None, None).0, 1);
        // somebody else has refused: life goes on
        SendMessageW(window, WM_ENDSESSION, Some(WPARAM(0)), None);
        type_some(&mut t);
        SendMessageW(window, WM_ENDSESSION, Some(WPARAM(1)), None);
    }
    assert!(server.wait().success());

    let mut server = Process::start(&site.place, &[]);
    drop(connect(&site.place.pipe));
    unsafe { PostMessageW(Some(windows_of(&server, "WeaselRsServerWindow")[0]), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
    assert!(server.wait().success());
}

/// Somebody else has the mutex and does not answer: is it going or coming?
#[test]
fn an_instance_that_does_not_answer_may_be_going_or_coming() {
    let site = Site::new("newcomer");
    let instance = NamedMutex::create(&site.place.instance_mutex).unwrap();
    let mut newcomer = Process::start(&site.place, &[]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(newcomer.is_alive(), "it waits");
    {
        // it was starting and answers now: the newcomer is not needed
        let running = site.start();
        assert!(newcomer.wait().success());
        type_some(&mut running.program("notepad.exe"));
    }

    let mut successor = Process::start(&site.place, &[]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(successor.is_alive());
    drop(instance); // it has saved its files and is gone
    type_some(&mut Typist::connect(&site.place.pipe, "notepad.exe").0);
    assert!(successor.is_alive());
}

/// The words somebody has typed are on the disk whatever ends the server.
#[test]
fn what_was_learned_survives() {
    let site = Site::new("learning");
    let patch = "patch: {translator/enable_user_dict: true}\n";
    std::fs::write(site.place.dirs.user.join("tiny.custom.yaml"), patch).unwrap();
    site.deploy();
    let first = |t: &mut Typist| {
        let words = candidates(&t.keys("nh"));
        t.press(ESCAPE);
        words[0].clone()
    };
    // teaches a word that is not the first one; the next key makes it final
    let teach = |t: &mut Typist, word: &str| {
        for _ in 0..3 {
            let at = candidates(&t.keys("nh")).iter().position(|w| w == word).unwrap();
            assert_eq!(commit(&t.press('1' as u32 + at as u32)).as_deref(), Some(word));
        }
        t.keys("a");
        t.press(ESCAPE);
        assert_eq!(first(t), word);
    };
    let mut server = Process::start(&site.place, &[]);
    let mut t = Typist::connect(&site.place.pipe, "notepad.exe").0;
    assert_eq!(first(&mut t), "你好");
    teach(&mut t, "拟好");
    server.0.kill().unwrap();
    server.wait();

    let mut server = Process::start(&site.place, &[]);
    let mut t = Typist::connect(&site.place.pipe, "notepad.exe").0;
    assert_eq!(first(&mut t), "拟好", "after being killed");
    for _ in 0..3 {
        teach(&mut t, "你好");
    }
    assert!(Process::start(&site.place, &["/quit"]).wait().success());
    assert!(server.wait().success());

    let _server = Process::start(&site.place, &[]);
    let mut t = Typist::connect(&site.place.pipe, "notepad.exe").0;
    assert_eq!(first(&mut t), "你好", "after an orderly end");
}

#[test]
fn the_program_carries_icon_version_and_manifest() {
    let exe = HSTRING::from(server_exe().as_os_str());
    unsafe {
        let flags = LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE;
        let module = LoadLibraryExW(&exe, None, flags).unwrap();
        let find = |kind: usize| FindResourceW(Some(module), PCWSTR(1 as _), PCWSTR(kind as _));
        for (kind, what) in [(14, "icon"), (16, "version"), (24, "manifest")] {
            assert!(!find(kind).is_invalid(), "{what}");
        }
        let manifest = include_bytes!("../res/app.manifest");
        assert_eq!(SizeofResource(Some(module), find(24)) as usize, manifest.len());
    }
}

/// Whether anything has to be deployed at start is told by the dates of files and of the user's
/// folder. Typing, switching schemas and learning words must not look like a change.
#[test]
fn using_it_is_no_reason_to_deploy() {
    let site = Site::new("in-use");
    let patch = "patch: {translator/enable_user_dict: true}\n";
    std::fs::write(site.place.dirs.user.join("tiny.custom.yaml"), patch).unwrap();
    site.deploy();
    let use_it = || {
        let mut server = Process::start(&site.place, &[]);
        let mut t = Typist::connect(&site.place.pipe, "notepad.exe").0;
        for _ in 0..2 {
            assert!(t.keys("nh2").commit.is_some()); // what is second changes, because it learns
        }
        t.press(F4);
        t.press(PAGE_DOWN);
        t.keys("1"); // is remembered in user.yaml
        t.key('t' as u32, CONTROL);
        t.keys("nh ");
        assert!(Process::start(&site.place, &["/quit"]).wait().success());
        assert!(server.wait().success());
    };
    let deployments = || site.log_text().matches("changes detected").count();
    std::thread::sleep(Duration::from_millis(1100)); // dates are compared by the second
    use_it(); // makes the folder of the user dictionary, which is a change
    std::thread::sleep(Duration::from_millis(1100));
    use_it();
    let before = deployments();
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(1100));
        use_it();
    }
    assert_eq!(deployments(), before, "{}", site.log_text());
}

/// Nothing is where it should be: programs work as if there were no input method.
#[test]
fn an_empty_or_damaged_installation_does_no_harm() {
    let root = scratch().join(format!("empty-{}", std::process::id()));
    let place = Place::sandbox(&root);
    for round in ["empty", "damaged"] {
        let mut server = Process::start(&place, &[]);
        for _ in 0..3 {
            let (mut t, welcome) = Typist::connect(&place.pipe, "notepad.exe");
            if welcome.result != 0 {
                let r = t.keys("nh ");
                assert!(r.commit.is_none(), "{round}");
                t.press(F4);
                t.press(ESCAPE);
            }
        }
        assert!(server.is_alive(), "{round}");
        assert!(Process::start(&place, &["/quit"]).wait().success());
        assert!(server.wait().success());
        // the second round: files are there, but full of nonsense
        for dir in [&place.dirs.shared, &place.dirs.user, &place.dirs.staging] {
            std::fs::create_dir_all(dir).unwrap();
            for file in ["default.yaml", "weasel.yaml", "user.yaml", "installation.yaml", "tiny.schema.yaml"] {
                std::fs::write(dir.join(file), b"schema_list: [{schema: tiny}]\n\xff\xfe\0\t: ]{ - &x *y\n").unwrap();
            }
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// In a sandbox, icons and programs go into the log.
#[test]
fn tray_icon_and_menu_commands() {
    // like the bundled weasel.yaml: no icon, and nothing pops up either while files are being rebuilt
    let quiet = Site::with("quiet", &WEASEL.replace("display_tray_icon: true", "display_tray_icon: false"));
    let mut server = Process::start(&quiet.place, &[]);
    let (_t, _) = Typist::connect(&quiet.place.pipe, "notepad.exe");
    let mut settings = connect(&quiet.place.pipe);
    settings.send(Request::StartMaintenance).unwrap();
    settings.send(Request::EndMaintenance).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(server.is_alive() && !quiet.log_text().contains("tray icon"), "{}", quiet.log_text());
    drop(server);

    let site = Site::new("commands");
    let mut server = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    let mut settings = connect(&site.place.pipe);
    settings.send(Request::StartMaintenance).unwrap();
    wait_until("another icon", || site.log_text().contains("tray icon: change (Disabled)"));
    settings.send(Request::EndMaintenance).unwrap();
    assert!(!site.log_text().contains("balloon"));

    let answer = t.0.process_key_event(KeyEvent::default()).expect("the server answers");
    assert!(answer.status.is_none(), "a forgotten session");
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    for (command, expected) in [
        (40002, "WeaselRsDeployer.exe /deploy"),
        (40010, "WeaselRsDeployer.exe /show backup"),
        (40102, "WeaselRsDeployer.exe /show learn"),
        (40103, "WeaselRsDeployer.exe /show mind"),
        (40008, "WeaselRsDeployer.exe /show look"),
        (40009, "open https://rime.im/docs/"),
        (40004, "open https://github.com/jonathannzhao/weasel-for-rust/issues"),
        (40007, "explore "),
        (40101, "打错的字母.txt"),
    ] {
        t.send(Request::TrayCommand(command));
        wait_until(expected, || site.log_text().contains(expected));
    }
    let errors = std::fs::read_to_string(site.place.dirs.user.join("打错的字母.txt")).unwrap();
    assert!(errors.contains("还没有记下什么"), "{errors}");
    let count = || site.log_text().matches("would run").count();
    let before = count();
    // no page for updates is configured, and the last one is no command at all
    t.send(Request::TrayCommand(40003));
    t.send(Request::TrayCommand(99999));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(count(), before);
    t.send(Request::TrayCommand(40001));
    assert!(server.wait().success());
}


/// Something that goes wrong inside is caught and typing goes on. That needs a program which was built for it (`panic = "unwind"`), so
/// it has to be tried with the one that gets installed: `cargo test --profile dist -p weasel-server --test process damaged`. Here the
/// library that reads the dictionaries of OpenCC gives up with a panic.
#[test]
fn a_damaged_file_does_not_end_the_server() {
    let good = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/shared19/opencc/TSCharacters.ocd2");
    let Ok(mut damaged) = std::fs::read(&good) else { return println!("no {}, skipped", good.display()) };
    damaged[1126..1134].fill(0xff);
    let site = Site::new("damaged");
    let shared = &site.place.dirs.shared;
    std::fs::create_dir_all(shared.join("opencc")).unwrap();
    std::fs::write(shared.join("opencc/d.ocd2"), damaged).unwrap();
    std::fs::write(shared.join("opencc/d.json"), r#"{"conversion_chain":[{"dict":{"type":"ocd2","file":"d.ocd2"}}]}"#).unwrap();
    let schema = std::fs::read_to_string(shared.join("tiny.schema.yaml")).unwrap();
    let schema = schema.replace("switches:\n", "switches:\n  - {name: damaged, reset: 1, states: [off, on]}\n");
    let schema = schema.replace("engine:\n", "engine:\n  filters: [simplifier]\n");
    std::fs::write(shared.join("tiny.schema.yaml"), schema + "\nsimplifier: {opencc_config: d.json, option_name: damaged}\n").unwrap();
    site.deploy_anew();

    let mut server = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    type_some(&mut t);
    type_some(&mut t);
    assert!(server.is_alive());
    assert!(site.log_text().contains("damaged OpenCC dictionary"), "nothing went wrong, so nothing was tried:\n{}", site.log_text());
}
