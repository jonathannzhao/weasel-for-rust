// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Command lines, the maintenance protocol with a real server on a private pipe, and the
//! rule that the server may open its files only after the mutex is gone.
mod common;
use common::*;
use std::sync::{Arc, Mutex};
use weasel_deployer::context::Context;
use weasel_deployer::app::Page;
use weasel_deployer::program::{self, NamedMutex, Way, way};
use weasel_ipc::server::{ConnId, Handler, PipeServer, Remote};
use weasel_ipc::{Message, Request, Response};

type Log = Arc<Mutex<Vec<String>>>;
struct Server {
    log: Log,
    mutex: String,
}
impl Handler for Server {
    fn on_message(&mut self, _: ConnId, msg: Message) -> Response {
        let mutex_is_free = NamedMutex::create(&self.mutex).is_some();
        let name = match msg.request {
            Request::StartMaintenance => "start",
            Request::EndMaintenance => "end",
            _ => "other",
        };
        self.log.lock().unwrap().push(format!("{name} {}", if mutex_is_free { "free" } else { "held" }));
        Response::default()
    }
    fn on_disconnect(&mut self, _: ConnId) {}
}

struct Running {
    log: Log,
    remote: Remote<Server>,
    thread: Option<std::thread::JoinHandle<()>>,
}
fn serve(ctx: &Context) -> Running {
    let log = Log::default();
    let mut server = PipeServer::<Server>::new(&ctx.pipe).unwrap();
    let remote = server.remote();
    let mut handler = Server { log: log.clone(), mutex: ctx.deployer_mutex.clone() };
    let thread = std::thread::spawn(move || {
        server.run(&mut handler);
    });
    Running { log, remote, thread: Some(thread) }
}
impl Running {
    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.lock().unwrap())
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.remote.stop();
        self.thread.take().unwrap().join().unwrap();
    }
}

struct Outcome {
    code: i32,
    out: String,
    err: String,
    calls: Vec<String>,
}
fn run(ctx: &Context, levers: &mut FakeLevers, args: &[&str]) -> Outcome {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = program::run(ctx, levers, &args, &mut out, &mut err);
    Outcome {
        code,
        out: String::from_utf8(out).unwrap().replace('\r', ""),
        err: String::from_utf8(err).unwrap(),
        calls: std::mem::take(&mut levers.log),
    }
}

#[test]
fn deploying_suspends_the_server() {
    let ctx = context("deploy");
    let server = serve(&ctx);
    let mut levers = FakeLevers::new(ctx.dirs.user.clone());
    let r = run(&ctx, &mut levers, &["/Deploy"]);
    assert_eq!((r.code, r.calls.as_slice()), (0, &["deploy".to_string(), "deploy_config_file weasel.yaml config_version".into()][..]));
    assert_eq!(server.take_log(), ["start held", "end free"]);
    for file in ["default.custom.yaml", "weasel.custom.yaml"] {
        assert!(ctx.dirs.user.join(file).is_file(), "{file} is created on the way");
    }

    let r = run(&ctx, &mut levers, &["/sync"]);
    assert_eq!((r.code, r.calls), (0, vec!["sync".to_string()]));
    levers.fail = true;
    assert_eq!(run(&ctx, &mut levers, &["/sync"]).code, 1);
    assert_eq!(server.take_log(), ["start held", "end free", "start held", "end free"], "a failure resumes it, too");
    drop(server);

    // without a server everything works the same
    levers.fail = false;
    assert_eq!(run(&ctx, &mut levers, &["/deploy"]).code, 0);
    clean_up(&ctx);
}

#[test]
fn only_one_deployment_at_a_time() {
    let ctx = context("busy");
    let server = serve(&ctx);
    let mut levers = FakeLevers::new(ctx.dirs.user.clone());
    let other = NamedMutex::create(&ctx.deployer_mutex).unwrap();
    assert!(NamedMutex::create(&ctx.deployer_mutex).is_none());
    assert_eq!(run(&ctx, &mut levers, &["/deploy"]).code, 1);
    let r = run(&ctx, &mut levers, &["/sync"]);
    assert_eq!((r.code, r.err.is_empty()), (1, false), "it says why");
    let r = run(&ctx, &mut levers, &["/dict", "list"]);
    assert_eq!((r.code, r.out.as_str()), (1, ""));
    assert!(server.take_log().is_empty() && levers.log.is_empty());
    drop(other);
    assert_eq!(run(&ctx, &mut levers, &["/deploy"]).code, 0);
    clean_up(&ctx);
}

#[test]
fn dictionary_command_line() {
    let ctx = context("cli");
    let mut levers = FakeLevers::new(ctx.dirs.user.clone());
    let file = ctx.dirs.user.join("t.txt").display().to_string();
    let r = run(&ctx, &mut levers, &["/dict", "LIST"]);
    assert_eq!((r.code, r.out.as_str()), (0, "luna_pinyin\nstroke\n"));
    assert_eq!(r.calls, ["installation_update"]);
    let r = run(&ctx, &mut levers, &["/dict", "backup", "stroke"]);
    assert_eq!((r.code, r.out.trim_end()), (0, ctx.dirs.user.join("stroke.userdb.txt").to_str().unwrap()));
    let r = run(&ctx, &mut levers, &["/dict", "restore", &file]);
    assert_eq!((r.code, r.out.as_str()), (0, ""));
    assert_eq!(run(&ctx, &mut levers, &["/dict", "export", "stroke", &file]).out, "12\n");
    let r = run(&ctx, &mut levers, &["/dict", "import", "stroke", &file]);
    assert_eq!((r.code, r.out.as_str()), (0, "34\n"));
    assert_eq!(r.calls[1], format!("import stroke {file}"));

    levers.fail = true;
    for args in [&["backup", "x"][..], &["restore", "x"], &["export", "x", &file], &["import", "x", &file]] {
        let r = run(&ctx, &mut levers, &[&["/dict"], args].concat());
        assert_eq!((r.code, r.out.as_str()), (1, ""), "{args:?}");
    }
    levers.dicts.clear();
    assert_eq!(run(&ctx, &mut levers, &["/dict", "list"]).code, 1);

    for args in [&["list", "x"][..], &["backup"], &["restore", "a", "b"], &["export", "x"], &["import"], &["fly"], &["help", "x"]] {
        let r = run(&ctx, &mut levers, &[&["/dict"], args].concat());
        assert_eq!((r.code, r.out.as_str(), r.calls.len()), (2, "", 0), "{args:?}");
        assert!(r.err.starts_with("Usage: WeaselRsDeployer.exe /dict"));
    }
    assert_eq!(run(&ctx, &mut levers, &["/dict", "help"]).code, 0);
    clean_up(&ctx);
}

#[test]
fn texts_from_the_command_line() {
    let ctx = context("learn");
    let server = serve(&ctx);
    let mut levers = FakeLevers::new(ctx.dirs.user.clone());
    let file = |name: &str, bytes: &[u8]| {
        std::fs::write(ctx.dirs.user.join(name), bytes).unwrap();
        ctx.dirs.user.join(name).display().to_string()
    };
    let (article, picture) = (file("article.txt", "蓝莓压路机".as_bytes()), file("photo.xyz", b"\x89\x00\x01\x02\xff\xfe\x00"));
    // no schema learns from texts
    let r = run(&ctx, &mut levers, &["/learn", &article]);
    assert_eq!((r.code, r.out.as_str(), r.err.is_empty()), (1, "", false));
    levers.texts = Some(ctx.dirs.user.join("texts"));
    let r = run(&ctx, &mut levers, &["/learn", &article]);
    assert_eq!((r.code, r.calls), (0, vec!["learn 1".to_string()]));
    assert!(r.out.contains("5342") && r.out.contains("蓝莓压路机"), "{}", r.out);
    assert_eq!(std::fs::read_to_string(ctx.dirs.user.join("texts/article.txt")).unwrap().trim_end(), "蓝莓压路机");
    assert_eq!(server.take_log().len(), 2, "the server lets go of its files, and takes them up again");
    let r = run(&ctx, &mut levers, &["/learn", &picture]);
    assert_eq!((r.code, r.calls.len()), (1, 0));
    assert!(r.err.contains("photo.xyz"));
    clean_up(&ctx);
}

#[test]
fn settings_from_the_command_line() {
    let ctx = our_context("set");
    let mut levers = FakeLevers::new(ctx.dirs.user.clone());
    assert_eq!(run(&ctx, &mut levers, &["/get", "look.size"]).out, "13\n");
    let r = run(&ctx, &mut levers, &["/set", "look.size", "20", "look.color", "teal"]);
    assert_eq!((r.code, r.calls), (0, vec!["deploy_config_file weasel.yaml config_version".to_string()]), "the look needs nothing else");
    assert_eq!(run(&ctx, &mut levers, &["/GET", "look.size"]).out, "20\n");
    let r = run(&ctx, &mut levers, &["/set", "look.count", "7"]);
    assert_eq!((r.code, r.calls.len()), (0, 2));
    let r = run(&ctx, &mut levers, &["/set", "look.count", "70"]);
    assert!(r.code == 1 && r.err.contains("3 to 9") && r.calls.is_empty(), "{}", r.err);
    let r = run(&ctx, &mut levers, &["/list"]);
    assert!(weasel_deployer::control::SETTINGS.iter().all(|s| r.out.contains(&format!("{} = ", s.name))));
    assert_eq!(run(&ctx, &mut levers, &["/set", "look.count"]).code, 2);
    clean_up(&ctx);
}

/// A menu entry that does nothing is what this program was rebuilt for: whatever is not work without a window opens the window.
#[test]
fn everything_opens_the_window_or_works() {
    let way = |a: &[&str]| way(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(way(&[]), Way::Window(Page::Look));
    assert_eq!(way(&["/dict"]), Way::Window(Page::Backup));
    assert_eq!(way(&["/learn"]), Way::Window(Page::Learn));
    assert_eq!(way(&["/show", "MIND"]), Way::Window(Page::Mind));
    assert_eq!(way(&["/nonsense"]), Way::Window(Page::Look));
    assert_eq!(way(&["/Deploy"]), Way::Work { console: false });
    assert_eq!(way(&["/dict", "list"]), Way::Work { console: true });
    assert_eq!(way(&["/set", "look.size", "20"]), Way::Work { console: true });
}
