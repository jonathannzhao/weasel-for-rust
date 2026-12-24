// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Taking over the data with programs running: the original server of the official Weasel, its
//! end, and our setup program being killed in the middle of its work.
//!
//! Only under Wine. On a real Windows this would end somebody's input method.
#[path = "common/official.rs"]
mod official;
#[path = "common/wine.rs"]
mod wine;
use official::*;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use weasel_setup::migrate::Outcome;
use weasel_setup::real::pause_official;
use wine::inside_wine;

/// All of this is about programs with the same name, so one test at a time.
static ALONE: Mutex<()> = Mutex::new(());
fn alone() -> std::sync::MutexGuard<'static, ()> {
    assert!(inside_wine(), "not on a real Windows");
    ALONE.lock().unwrap_or_else(|e| e.into_inner())
}

struct Process(Child);
impl Process {
    fn is_alive(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
    fn wait(&mut self, seconds: u64) -> Option<i32> {
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(seconds) {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the process does not end")
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `oracle\weasel-0.18.0` above the folder of the crate.
fn original() -> PathBuf {
    let here = std::env::current_dir().unwrap();
    here.ancestors().map(|d| d.join(r"oracle\weasel-0.18.0")).find(|d| d.is_dir()).expect("oracle")
}

/// A client of the original server, just enough to type: what, parameter and session as three
/// numbers, then text.
struct Typist {
    pipe: File,
    session: u32,
}
impl Typist {
    const START_SESSION: u32 = 0x8002;
    const PROCESS_KEY_EVENT: u32 = 0x8004;

    fn connect() -> Typist {
        let name = format!(r"\\.\pipe\{}\WeaselNamedPipe", weasel_ipc::user_name());
        let begin = Instant::now();
        let pipe = loop {
            if let Ok(pipe) = File::options().read(true).write(true).open(&name) {
                break pipe;
            }
            assert!(begin.elapsed() < Duration::from_secs(60), "the original does not answer");
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut t = Typist { pipe, session: 0 };
        let hello = "action=session\nsession.client_app=notepad.exe\nsession.client_type=tsf\n.\n";
        t.session = t.ask(Self::START_SESSION, 0, hello).0;
        assert_ne!(t.session, 0, "the original gives no session");
        t
    }
    fn ask(&mut self, what: u32, parameter: u32, body: &str) -> (u32, String) {
        let mut message = Vec::new();
        [what, parameter, self.session].iter().for_each(|v| message.extend(v.to_le_bytes()));
        body.encode_utf16().for_each(|c| message.extend(c.to_le_bytes()));
        self.pipe.write_all(&message).unwrap();
        let mut answer = vec![0; 1 << 17];
        let n = self.pipe.read(&mut answer).unwrap();
        let text: Vec<u16> = answer[4..n].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        (u32::from_le_bytes(answer[..4].try_into().unwrap()), String::from_utf16_lossy(&text))
    }
    /// Returns what the last key committed.
    fn keys(&mut self, text: &str) -> Option<String> {
        let answer = text.chars().map(|c| self.ask(Self::PROCESS_KEY_EVENT, c as u32, "").1).last()?;
        answer.lines().find_map(|l| l.strip_prefix("commit=").map(str::to_string))
    }
}

/// The original with a small schema, in folders of its own.
struct Original {
    home: PathBuf,
}
impl Original {
    fn new(site: &Site) -> Original {
        let home = site.0.join("official program");
        for (file, text) in [
            ("default.yaml", "config_version: '1'\nschema_list:\n  - schema: mini\nmenu: {page_size: 5}\n"),
            ("weasel.yaml", "config_version: '1'\nstyle: {color_scheme: aqua, font_point: 14}\n"),
            (
                "mini.schema.yaml",
                "schema: {schema_id: mini, name: 小, version: '1'}\nengine:\n  processors: [speller, selector, \
                 navigator, express_editor]\n  segmentors: [abc_segmentor, fallback_segmentor]\n  translators: \
                 [script_translator]\nspeller: {alphabet: abcdefghijklmnopqrstuvwxyz, delimiter: \" '\"}\n\
                 translator: {dictionary: mini}\n",
            ),
            ("mini.dict.yaml", "---\nname: mini\nversion: '1'\nsort: by_weight\n...\n天\ttian\n地\tdi\n星\txing\n新\txin\n"),
        ] {
            write(&home.join("data").join(file), text);
        }
        // the settings program makes this one, otherwise the server has no colors
        write(&site.source().join("build/weasel.yaml"), std::fs::read(home.join("data/weasel.yaml")).unwrap());
        for file in ["WeaselServer.exe", "rime.dll", "WinSparkle.dll"] {
            std::fs::copy(original().join(file), home.join(file)).unwrap();
        }
        Original { home }
    }
    /// It finds its user folder through %APPDATA%. One that our program starts does so, too: it
    /// gets our surroundings.
    fn start(&self, args: &[&str]) -> Process {
        Process(Command::new(self.home.join("WeaselServer.exe")).args(args).stdin(Stdio::null()).spawn().unwrap())
    }
}

/// %APPDATA% of this process, in which the original looks for `Rime`.
fn with_appdata(folder: &Path) {
    // SAFETY: `ALONE` is held and no other thread of this program is running.
    unsafe { std::env::set_var("APPDATA", folder) };
}

#[test]
#[ignore = "needs the original server, a display driver, and Wine"]
fn the_original_server_is_ended_and_started_again() {
    let _alone = alone();
    let site = Site::plain("original");
    // its user folder has to be called Rime
    let source = site.0.join("Rime");
    std::fs::create_dir_all(&source).unwrap();
    with_appdata(&site.0);
    let program = Original::new(&site);
    write(&source.join("build/weasel.yaml"), std::fs::read(program.home.join("data/weasel.yaml")).unwrap());
    let mut server = program.start(&[]);
    std::thread::sleep(Duration::from_secs(3));
    println!("the original runs: {}", server.is_alive());
    let mut typist = Typist::connect();
    // words nobody but the running server knows
    for (keys, word) in [("tiandi ", "天地"), ("tiandi ", "天地"), ("xinxing ", "新星")] {
        let got = typist.keys(keys);
        println!("{} keys gave a word of {} characters", keys.len(), got.as_deref().map_or(0, |w| w.chars().count()));
        assert_eq!(got.as_deref(), Some(word));
    }
    let log = std::fs::read_dir(source.join("mini.userdb")).unwrap().flatten().map(|e| e.path());
    let log = log.into_iter().find(|p| p.extension().is_some_and(|e| e == "log")).expect("its log");
    let error = File::open(&log).err().and_then(|e| e.raw_os_error());
    println!("reading its log while it runs: error {error:?}");

    let official = weasel_setup::migrate::Official { user_dir: source.clone(), program: Some(program.home.clone()) };
    let target = site.0.join("RimeRS");
    let lines = std::sync::Arc::new(Mutex::new(String::new()));
    let write_line = {
        let lines = lines.clone();
        move |l: &str| lines.lock().unwrap().extend([l, "\n"])
    };
    let begin = Instant::now();
    let job = weasel_setup::migrate::Job {
        official: &official,
        target: &target,
        again: false,
        info: Default::default(),
        own_schema: None,
        pause: &pause_official,
        log: std::sync::Arc::new(write_line),
    };
    let report = done(job.run());
    let log = lines.lock().unwrap().clone();
    print!("{log}");
    println!("altogether {} ms", begin.elapsed().as_millis());
    assert!(report.is_complete(), "{log}");
    assert!(log.contains("the official server ended within") && log.contains("started again after"), "{log}");
    assert_eq!(server.wait(1), Some(0), "the first one ended by itself");
    let all = words(&target, "mini");
    for (key, commits) in [("tian di \t天地", 2), ("xin xing \t新星", 1)] {
        assert_eq!(all.iter().find(|w| w.0 == key).map(|w| w.1), Some(commits), "{} records", all.len());
    }

    // it is there again and still knows them
    let mut typist = Typist::connect();
    assert_eq!(typist.keys("xinxing ").as_deref(), Some("新星"));
    drop(typist);
    let theirs = {
        let pause = pause_official(Some(&program.home)).expect("it runs");
        assert!(pause.ended);
        std::mem::forget(pause.resume); // not once more
        rime_userdb_io::read_leveldb(&source.join("mini.userdb")).unwrap()
    };
    assert_eq!(theirs.entries.get("xin xing \t新星".as_bytes()).unwrap().commits, 2);
    assert!(pause_official(Some(&program.home)).is_none(), "nobody is running any more");
}

/// A program by that name that does not care about /q.
#[test]
#[ignore = "takes ten seconds, and Wine"]
fn a_stubborn_server() {
    let _alone = alone();
    let site = Site::new("stubborn program");
    fill(&site.source());
    let exe = site.0.join("WeaselServer.exe");
    std::fs::copy(std::env::var("SystemRoot").unwrap() + r"\System32\cmd.exe", &exe).unwrap();
    // waits for input that never comes
    let mut server = Process(Command::new(&exe).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap());
    let luna = site.source().join("luna.userdb");
    write(&luna.join("000005.log"), log_file(50, &[("ri \t日", "c=1 d=1 t=50")]));
    let locked = std::os::windows::fs::OpenOptionsExt::share_mode(File::options().read(true).write(true), 0)
        .open(luna.join("000005.log"))
        .unwrap();
    let begin = Instant::now();
    let (outcome, log) = site.migrate_with(false, &|_| pause_official(Some(&site.0)));
    let report = done(outcome);
    assert!((10..14).contains(&begin.elapsed().as_secs()), "{:?}", begin.elapsed());
    assert!(report.recent_may_be_missing && log.contains("the official server does not end"), "{log}");
    assert!(server.is_alive(), "nobody was forced");
    assert_eq!(words(&site.target(), "luna").len(), 5);
    drop(locked);
}

/// Our setup program is killed at one moment after the other. Until it is through, there is
/// either no user folder or a whole one; afterwards one more run completes the work.
#[test]
#[ignore = "takes a while, and Wine"]
fn killed_at_any_moment() {
    let _alone = alone();
    let site = Site::new("killed");
    let (source, target) = (site.0.join("Rime"), site.0.join("RimeRS"));
    fill(&source);
    // big enough to be hit in the middle
    let many: Vec<(String, String)> = (0..60_000).map(|i| (format!("ma {i:05} \t码{i}"), format!("c={} d=1 t={i}", i % 9))).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    database(&source.join("many.userdb"), 60_000, &many);
    for i in 0..150 {
        write(&source.join(format!("lua/part {i}.lua")), vec![b'x'; 5000]);
    }
    let before = tree(&source);
    let start = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_WeaselRsSetup"));
        Process(c.args(args).env("APPDATA", &site.0).env("TEMP", site.0.join("temp")).env("TMP", site.0.join("temp")).spawn().unwrap())
    };
    std::fs::create_dir_all(site.0.join("temp")).unwrap();
    // how long it takes undisturbed
    let begin = Instant::now();
    assert_eq!(start(&["/migrate", "quiet"]).wait(60), Some(0));
    let whole = begin.elapsed();
    let expected = tree(&target).len();
    std::fs::remove_dir_all(&target).unwrap();

    let work = weasel_setup::migrate::workshop(&target).unwrap();
    let (mut nothing, mut halfway, mut complete) = (0, 0, 0);
    let mut round = 0;
    // until both have happened often enough, however busy the computer is
    while round < 60 || ((halfway <= 10 || complete <= 3) && round < 300) {
        let mut p = start(&["/migrate", "quiet"]);
        // Spread evenly, however many there are. Up to twice as long as undisturbed, because
        // clearing up after the last round takes time, too.
        std::thread::sleep(whole.mul_f64(2.0 * (f64::from(round) * 0.618_034).fract()));
        round += 1;
        drop(p.0.kill());
        let _ = p.0.wait();
        if target.exists() {
            // whole, and from then on merging: what is there stays there
            assert!(tree(&target).len() >= expected - 1, "{} of {expected} files, round {round}", tree(&target).len());
            assert_eq!(words(&target, "many").len(), 60_000);
            assert_eq!(words(&target, "luna").len(), 5);
            complete += 1;
            if complete % 3 != 0 {
                // and once more from the beginning (tests/migrate.rs removes only our folder)
                std::fs::remove_dir_all(&target).unwrap();
                let _ = std::fs::remove_dir_all(&work);
            }
        } else if work.exists() {
            halfway += 1;
        } else {
            nothing += 1;
        }
    }
    println!("undisturbed {whole:?}; killed {round} times: {nothing} before anything, {halfway} half-way, {complete} with a whole folder");
    assert!(halfway > 10 && complete > 3, "the moments were not well chosen");
    let _ = std::fs::remove_dir_all(site.0.join("temp"));
    std::fs::create_dir_all(site.0.join("temp")).unwrap();
    let last = start(&["/migrate", "quiet"]).wait(60);
    let logs = std::fs::read_dir(site.0.join("temp").join("rime.weasel-rs")).into_iter().flatten().flatten();
    let log: String = logs.map(|f| std::fs::read_to_string(f.path()).unwrap()).collect();
    assert_eq!(last, Some(0), "{log}");
    assert_eq!(words(&target, "many").len(), 60_000);
    assert_eq!(words(&target, "luna"), sorted(&[("di \t地", 3), ("tian \t天", 7), ("tian di \t天地", 1), ("xin \t新", -2), ("xing xing \t星星", 2)]));
    assert!(tree(&source) == before, "the official folder was changed");
    assert!(!work.exists());
    assert!(matches!(site.migrate(false).0, Outcome::NothingThere));
}
