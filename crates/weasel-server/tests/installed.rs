// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The program as it is installed, not in a sandbox: its data beside it, %APPDATA%\RimeRS,
//! the log in %TEMP%, the real names of pipe and mutex, and a tray icon.
mod common;
use common::*;
use std::process::Command;

#[test]
#[ignore = "under Wine only: on a real Windows the names belong to somebody's input method"]
fn the_installed_program() {
    assert!(is_wine(), "not on a real Windows");
    let site = Site::new("installed");
    let home = site.place.program_dir.join("program");
    copy_dir(&site.place.dirs.shared, &home.join("data"));
    std::fs::copy(server_exe(), home.join("WeaselRsServer.exe")).unwrap();
    let (appdata, temp) = (home.join("appdata"), home.join("temp"));
    let user = appdata.join("RimeRS");
    std::fs::create_dir_all(user.join("build")).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    // only the settings program makes this one
    std::fs::copy(site.place.dirs.staging.join("weasel.yaml"), user.join("build").join("weasel.yaml")).unwrap();
    let run = |args: &[&str]| {
        let mut c = Command::new(home.join("WeaselRsServer.exe"));
        c.args(args).env("APPDATA", &appdata).env("TEMP", &temp).env("TMP", &temp);
        Process(c.spawn().unwrap())
    };
    let log = || {
        let files = std::fs::read_dir(temp.join("rime.weasel-rs")).into_iter().flatten().flatten();
        files.map(|f| std::fs::read_to_string(f.path()).unwrap_or_default()).collect::<String>()
    };
    let pipe = weasel_ipc::pipe_name();

    let mut first = run(&[]);
    let (mut t, welcome) = Typist::connect(&pipe, "notepad.exe");
    assert!(welcome.style.unwrap().display_tray_icon);
    assert_eq!(commit(&t.keys("nh ")).as_deref(), Some("你好"));
    assert!(user.join("build").join("tiny.schema.yaml").exists(), "deployed at the first start");
    let installation = std::fs::read_to_string(user.join("installation.yaml")).unwrap();
    assert!(installation.contains("distribution_code_name: Weasel"), "{installation}");
    assert!(log().contains("3 tasks ran: 3 success"), "{}", log());

    assert!(run(&["/ascii"]).wait().success());
    assert!(status(&t.state()).ascii_mode, "the tray icon changes");
    assert!(run(&["/nascii"]).wait().success());
    assert!(!status(&t.state()).ascii_mode);
    // there is no such program here, which is worth a line in the log
    t.send(weasel_ipc::Request::TrayCommand(40002));
    wait_until("a report", || log().contains("WeaselRsDeployer.exe /deploy"));

    // The whole way round, with the real settings program if it has been built: a command in the
    // tray menu starts it, it tells us to let go of the files and to come back.
    let mut word = "你好";
    let deployer = server_exe().with_file_name("WeaselRsDeployer.exe");
    if deployer.exists() {
        std::fs::copy(deployer, home.join("WeaselRsDeployer.exe")).unwrap();
        let dictionary = home.join("data").join("tiny.dict.yaml");
        let text = std::fs::read_to_string(&dictionary).unwrap();
        std::fs::write(&dictionary, text.replace("你好\tnh", "尼好\tnh")).unwrap();
        assert_eq!(candidates(&t.keys("nh"))[0], "你好");
        t.send(weasel_ipc::Request::TrayCommand(40002));
        let begin = std::time::Instant::now();
        wait_until("the session is taken away", || t.state().status.is_none());
        wait_until("the new dictionary", || {
            let mut client = connect(&pipe);
            let welcome = client.start_session("notepad.exe").unwrap();
            welcome.result != 0 && candidates(&Typist(client).keys("nh")).first().is_some_and(|w| w == "尼好")
        });
        assert_eq!(log().matches("changes detected").count(), 1, "only at the first start did we do it ourselves");
        word = "尼好";
        println!("deployed by WeaselRsDeployer.exe in {:.0} ms", begin.elapsed().as_secs_f64() * 1e3);
    } else {
        println!("WeaselRsDeployer.exe has not been built: not tested together");
    }

    let mut second = run(&[]);
    assert!(first.wait().success());
    let (mut t, _) = Typist::connect(&pipe, "notepad.exe");
    assert_eq!(commit(&t.keys("nh ")).as_deref(), Some(word));
    assert!(run(&["/quit"]).wait().success());
    assert!(second.wait().success());
}
