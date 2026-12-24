// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Taking over the data of the official version, with real folders but without its programs.
//! Nothing outside the temporary folder is touched.
#[path = "common/official.rs"]
mod official;
use official::*;
use rime_config::Config;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use weasel_setup::migrate::{Dictionary, Outcome, Pause, workshop};

const LUNA: [(&str, i32); 5] = [("di \t地", 3), ("tian \t天", 7), ("tian di \t天地", 1), ("xin \t新", -2), ("xing xing \t星星", 2)];

fn dictionary(name: &str, theirs: usize, before: usize, after: usize) -> Dictionary {
    Dictionary { name: name.into(), theirs, before, after }
}
fn write_protect(folder: &Path, on: bool) {
    for file in tree(folder).keys() {
        let file = folder.join(file);
        let mut rights = std::fs::metadata(&file).unwrap().permissions();
        rights.set_readonly(on);
        std::fs::set_permissions(&file, rights).unwrap();
    }
}

#[test]
fn the_first_time_everything_comes_along() {
    let site = Site::new("first");
    let (source, target) = (site.source(), site.target());
    fill(&source);
    write_protect(&source, true);
    let before = tree(&source);
    let (outcome, log) = site.migrate(false);
    let report = done(outcome);
    assert!(report.is_complete() && report.kept.is_empty());
    assert_eq!(report.dictionaries, [dictionary("luna", 5, 0, 5), dictionary("双拼 flypy", 2, 0, 2)]);
    assert!(log.contains("dictionary 'luna': 5 records in the official folder; ours had 0, has 5"), "{log}");
    assert!(!log.contains('地'), "no words in the log");
    assert_eq!(tree(&source), before, "the official folder is only read");
    site.assert_tidy();

    let ours = tree(&target);
    for (file, (bytes, time)) in &before {
        let name = file.to_string_lossy().replace('\\', "/");
        let stays = ["build/", "log/"].iter().any(|f| name.starts_with(f))
            || ["LOCK", "LOG", "installation.yaml", "rime.weasel.INFO.log", "something.lock"].iter().any(|f| name.ends_with(f));
        assert_eq!(ours.contains_key(file), !stays || name == "installation.yaml", "{name}");
        if !stays {
            assert_eq!(ours[file], (bytes.clone(), *time), "{name}");
        }
    }
    for file in ours.keys() {
        assert!(!std::fs::metadata(target.join(file)).unwrap().permissions().readonly(), "{}", file.display());
    }
    assert_eq!(words(&target, "luna"), sorted(&LUNA));
    assert_eq!(words(&target, "双拼 flypy"), sorted(&LUNA[..2]).into_iter().collect::<Vec<_>>());

    // an identity of its own
    let installation = Config::load(&target.join("installation.yaml")).unwrap();
    let id = installation.get_string("installation_id").unwrap();
    assert!(id.len() > 20 && id != "the-old-one", "{id}");
    assert_eq!(installation.get_string("sync_dir").map(PathBuf::from), Some(target.join("sync")));

    // again: nothing happens unless it is asked for
    let ours = contents(&target);
    assert_eq!(site.migrate(false).0, Outcome::HasData);
    assert_eq!(contents(&target), ours);
    write_protect(&source, false);
}

/// librime notes even the default folder, and ours must not write into the official one.
#[test]
fn the_folder_for_synchronization() {
    let site = Site::new("sync");
    let elsewhere = site.0.join("云盘 cloud").display().to_string().replace('\\', "\\\\");
    let inside = site.source().join("sync").display().to_string().to_uppercase().replace('\\', "/");
    for (theirs, expected) in [(elsewhere, site.0.join("云盘 cloud")), (inside, site.target().join("sync"))] {
        fill(&site.source());
        let more = format!("{INSTALLATION}sync_dir: \"{theirs}\"\nbackup_config_files: false\nmine: 1\n");
        write(&site.source().join("installation.yaml"), more);
        done(site.migrate(false).0);
        let ours = Config::load(&site.target().join("installation.yaml")).unwrap();
        assert_eq!(ours.get_string("sync_dir").map(PathBuf::from), Some(expected));
        assert_eq!(ours.get_bool("backup_config_files"), Some(false));
        assert_eq!(ours.get_string("mine").as_deref(), Some("1"));
        assert_ne!(ours.get_string("installation_id").as_deref(), Some("the-old-one"));
        std::fs::remove_dir_all(site.target()).unwrap();
    }
}

#[test]
fn nothing_to_take_over() {
    let site = Site::new("nothing");
    assert_eq!(site.migrate(false).0, Outcome::NothingThere);
    assert_eq!(site.migrate(true).0, Outcome::NothingThere);
    std::fs::create_dir_all(site.source().join("build")).unwrap();
    assert_eq!(site.migrate(true).0, Outcome::NothingThere, "folders without a file");
    assert!(!site.target().exists());
    // a folder that is there but empty counts as new
    fill(&site.source());
    std::fs::create_dir_all(site.target().join("build")).unwrap();
    done(site.migrate(false).0);
    assert_eq!(words(&site.target(), "luna").len(), 5);
}

#[test]
fn folders_that_are_not_apart() {
    let site = Site::new("same");
    fill(&site.source());
    let before = tree(&site.source());
    for target in [site.source(), site.source().join("inside"), site.0.clone()] {
        let official = site.official();
        let job = weasel_setup::migrate::Job {
            official: &official,
            target: &target,
            again: true,
            info: Default::default(),
            own_schema: None,
            pause: &|_| None,
            log: std::sync::Arc::new(|_: &str| {}),
        };
        assert!(matches!(job.run(), Outcome::Failed(why) if why.contains("not apart")), "{}", target.display());
        assert_eq!(tree(&site.source()), before);
    }
}

const OUR_HABITS: &[u8] = b"WRhabi01\x00\x1a\r\n\xff ours";
/// Some weeks later: both have been used since.
fn both_in_use(name: &str) -> Site {
    let site = Site::new(name);
    fill(&site.source());
    done(site.migrate(false).0);
    let (source, target) = (site.source(), site.target());
    // ours: a word more, one known better, other settings, a dictionary the official one lacks
    {
        use rime_dict::user::{DbClass, UserDb};
        let put = |name: &str, code: &str, word: &str, commits: i32, tick: u64| {
            let db = UserDb::open(&target, name, DbClass::User, false, &|_| {}).unwrap();
            db.put(code, word, rime_userdb_io::Value { commits, dee: 1.0, tick });
        };
        put("luna", "di ", "地", 9, 22);
        put("luna", "wo men ", "我们", 1, 23);
        put("ours only", "a ", "啊", 4, 1);
    }
    write(&target.join("default.custom.yaml"), "patch: {menu/page_size: 9}\n");
    // theirs: one known better, a new one, new files, a new dictionary
    let mut now = WORDS.to_vec();
    now[1].1 = "c=30 d=9.5 t=40";
    now.push(("yue liang \t月亮", "c=5 d=3 t=41"));
    database(&source.join("luna.userdb"), 41, &now);
    database(&source.join("new.userdb"), 3, &WORDS[3..]);
    write(&source.join("default.custom.yaml"), "patch: {menu/page_size: 5}\n");
    // what the engine has learnt from the user's choices: ours, and one from who knows where that
    // was written later
    write(&target.join("luna.habits"), OUR_HABITS);
    write(&source.join("luna.habits"), b"WRhabi01\x01\x02");
    write(&source.join("new.habits"), b"WRhabi01\xff\x00\x1a");
    write(&source.join("lua/new.lua"), "return 3");
    write(&source.join("more/deep/x.yaml"), "x: 1");
    site
}
const MERGED: [(&str, i32); 7] = [
    ("di \t地", 9),
    ("tian \t天", 30),
    ("tian di \t天地", 1),
    ("wo men \t我们", 1),
    ("xin \t新", -2),
    ("xing xing \t星星", 2),
    ("yue liang \t月亮", 5),
];

#[test]
fn once_more_adds_and_merges_but_replaces_nothing() {
    let site = both_in_use("again");
    let (source, target) = (site.source(), site.target());
    let theirs = tree(&source);
    let id = std::fs::read(target.join("installation.yaml")).unwrap();
    for round in 1..=3 {
        let (outcome, log) = site.migrate(true);
        let report = done(outcome);
        assert!(report.is_complete(), "{log}");
        let before = if round == 1 { 6 } else { 7 };
        let expected = [
            dictionary("luna", 6, before, 7),
            dictionary("new", 2, if round == 1 { 0 } else { 2 }, 2),
            dictionary("双拼 flypy", 2, 2, 2),
        ];
        assert_eq!(report.dictionaries, expected, "round {round}");
        assert_eq!(report.kept, ["default.custom.yaml", "luna.habits"].map(PathBuf::from));
        assert_eq!(std::fs::read(target.join("luna.habits")).unwrap(), OUR_HABITS);
        assert_eq!(std::fs::read(target.join("new.habits")).unwrap(), b"WRhabi01\xff\x00\x1a");
        assert!(log.contains("default.custom.yaml is different in both: kept ours"), "{log}");
        assert_eq!(words(&target, "luna"), sorted(&MERGED), "round {round}");
        assert_eq!(words(&target, "ours only"), sorted(&[("a \t啊", 4)]));
        assert_eq!(std::fs::read_to_string(target.join("default.custom.yaml")).unwrap(), "patch: {menu/page_size: 9}\n");
        assert_eq!(std::fs::read(target.join("lua/new.lua")).unwrap(), b"return 3");
        assert_eq!(std::fs::read(target.join("more/deep/x.yaml")).unwrap(), b"x: 1");
        assert_eq!(std::fs::read(target.join("installation.yaml")).unwrap(), id, "it stays the same device");
        assert_eq!(tree(&source), theirs, "the official folder is only read");
        site.assert_tidy();
    }
}

/// The official version does not know our schema. What is copied from there gets it at the top,
/// and what the user makes of that later is his business.
#[test]
fn our_own_schema_comes_first() {
    let site = Site::new("own schema");
    let (source, target) = (site.source(), site.target());
    let take_over = |again| site.migrate_to(again, Some("smart_pinyin"), &|_| None);
    let (list, state) = (target.join("default.custom.yaml"), target.join("user.yaml"));
    let read = |file: &Path| std::fs::read_to_string(file).unwrap();
    let theirs = "# 我的次序\npatch:\n  schema_list:\n    - schema: 双拼   # 最常用\n    - schema: luna_pinyin_simp\n  menu/page_size: 7\n";
    let with_ours = theirs.replace("    - schema: 双拼", "    - schema: smart_pinyin\n    - schema: 双拼");
    fill(&source);
    write(&source.join("default.custom.yaml"), theirs);
    write(&source.join("user.yaml"), "var:\n  last_build_time: 5\n  option:\n    full_shape: true\n  previously_selected_schema: luna_pinyin_simp\n");
    let before = tree(&source);
    let (outcome, log) = take_over(false);
    done(outcome);
    assert!(log.contains("'smart_pinyin' is the first") && log.contains("instead of 'luna_pinyin_simp'"), "{log}");
    assert_eq!(read(&list), with_ours);
    let c = Config::load(&state).unwrap();
    assert_eq!(c.get_str("var/previously_selected_schema"), Some("smart_pinyin"));
    assert_eq!((c.get_int("var/last_build_time"), c.get_bool("var/option/full_shape")), (Some(5), Some(true)));

    // merging later finds nothing worth telling
    let report = done(take_over(true).0);
    assert!(report.kept.is_empty(), "{:?}", report.kept);
    assert_eq!(read(&list), with_ours);

    // he goes back to what he knows, and removes ours from the list
    let his = "patch:\n  schema_list:\n    - schema: luna_pinyin_simp\n";
    write(&list, his);
    write(&state, "var:\n  previously_selected_schema: luna_pinyin_simp\n");
    let ours = (read(&list), read(&state));
    assert_eq!(take_over(false).0, Outcome::HasData);
    assert_eq!(done(take_over(true).0).kept, [PathBuf::from("default.custom.yaml")]);
    assert_eq!((read(&list), read(&state)), ours);

    // he has no list here, so the program's counts, and that has ours: copying one must not take it away
    std::fs::remove_file(&list).unwrap();
    done(take_over(true).0);
    assert_eq!(read(&list), with_ours);
    assert_eq!(Config::load(&state).unwrap().get_str("var/previously_selected_schema"), Some("luna_pinyin_simp"));
    assert_eq!(tree(&source), before, "the official folder is only read");

    // no list of his own and nothing chosen yet: the list of the program says it all
    std::fs::remove_dir_all(&target).unwrap();
    write(&source.join("default.custom.yaml"), "patch: {menu/page_size: 7}\n");
    write(&source.join("user.yaml"), "var: {last_build_time: 5}\n");
    done(take_over(false).0);
    assert_eq!((read(&list).as_str(), read(&state).as_str()), ("patch: {menu/page_size: 7}\n", "var: {last_build_time: 5}\n"));
}

/// Nobody may read this file now.
fn lock(file: &Path) -> std::fs::File {
    std::fs::File::options().read(true).write(true).share_mode(0).open(file).unwrap()
}

#[test]
fn a_failure_leaves_everything_as_it_was() {
    // the first time: a file in the middle cannot be read
    let site = Site::new("failure");
    fill(&site.source());
    let locked = lock(&site.source().join("lua/date.lua"));
    let (outcome, log) = site.migrate(false);
    assert!(matches!(&outcome, Outcome::Failed(why) if why.contains("date.lua")), "{outcome:?}");
    assert!(log.contains("FAILED"));
    assert!(!site.target().exists());
    site.assert_tidy();
    drop(locked);
    done(site.migrate(false).0);

    // merging: the last dictionary is in use, others have been merged by then
    let site = both_in_use("failure again");
    let target = site.target();
    words(&target, "双拼 flypy"); // which makes its lock file
    let before = contents(&target);
    let locked = lock(&target.join("双拼 flypy.userdb/LOCK.rs"));
    let (outcome, _) = site.migrate(true);
    assert!(matches!(&outcome, Outcome::Failed(why) if why.starts_with("dictionary '双拼 flypy'")), "{outcome:?}");
    drop(locked);
    assert_eq!(names(&contents(&target)), names(&before));
    assert_eq!(contents(&target), before);
    site.assert_tidy();
    done(site.migrate(true).0);
    assert_eq!(words(&target, "luna"), sorted(&MERGED));

    // a file that cannot be read, before anything was changed
    let site = both_in_use("failure copying");
    let before = contents(&site.target());
    let locked = lock(&site.source().join("more/deep/x.yaml"));
    assert!(matches!(site.migrate(true).0, Outcome::Failed(why) if why.contains("x.yaml")));
    drop(locked);
    assert_eq!(contents(&site.target()), before);
    site.assert_tidy();
}
fn names(files: &std::collections::BTreeMap<PathBuf, Vec<u8>>) -> Vec<&PathBuf> {
    files.keys().collect()
}

/// What different moments of a power cut leave on the disk.
#[test]
fn after_a_power_cut() {
    // while copying the first time
    let site = Site::new("cut");
    fill(&site.source());
    let work = workshop(&site.target()).unwrap();
    write(&work.join("user/lua/date.lua"), "retu");
    write(&work.join("user/luna.userdb/CURRENT"), "");
    let (outcome, log) = site.migrate(false);
    done(outcome);
    assert!(log.contains("an earlier attempt was interrupted"), "{log}");
    assert_eq!(std::fs::read(site.target().join("lua/date.lua")).unwrap(), b"return 1");
    assert_eq!(words(&site.target(), "luna"), sorted(&LUNA));
    site.assert_tidy();

    // while merging: one dictionary merged, the copies still there
    let site = both_in_use("cut merging");
    let (target, work) = (site.target(), workshop(&site.target()).unwrap());
    copy_tree(&target.join("luna.userdb"), &work.join("undo/luna.userdb"));
    write(&work.join("saving/双拼 flypy.userdb/words-1.bin"), "half");
    write(&work.join("new/lua/new.lua"), "ret");
    done(site.migrate(true).0);
    assert_eq!(words(&target, "luna"), sorted(&MERGED));
    assert_eq!(words(&target, "双拼 flypy").len(), 2);
    site.assert_tidy();

    // the same, and then somebody has removed our folder: the copy is all there is of our words
    let site = both_in_use("cut and removed");
    let (target, work) = (site.target(), workshop(&site.target()).unwrap());
    copy_tree(&target.join("luna.userdb"), &work.join("undo/luna.userdb"));
    std::fs::remove_dir_all(&target).unwrap();
    done(site.migrate(true).0);
    assert_eq!(words(&target, "luna"), sorted(&MERGED));
    assert_eq!(words(&target, "双拼 flypy").len(), 2);
    assert!(target.join("lua/new.lua").is_file() && target.join("installation.yaml").is_file());
    site.assert_tidy();

    // through, but the copies were still being deleted when it was cut: half of one is no
    // dictionary
    let site = both_in_use("cut at the end");
    let (target, work) = (site.target(), workshop(&site.target()).unwrap());
    write(&work.join("over/luna.userdb/words-1.bin"), "half");
    std::fs::remove_dir_all(&target).unwrap();
    done(site.migrate(false).0);
    assert_eq!(words(&target, "luna").iter().find(|w| w.0 == "tian \t天").unwrap().1, 30);
    site.assert_tidy();

    // while a dictionary was being put back: only the copy is there. Even an attempt that is
    // not asked to merge does not forget it.
    for again in [false, true] {
        let site = both_in_use("cut putting back");
        let (target, work) = (site.target(), workshop(&site.target()).unwrap());
        std::fs::create_dir_all(work.join("undo")).unwrap();
        std::fs::rename(target.join("luna.userdb"), work.join("undo/luna.userdb")).unwrap();
        let (outcome, log) = site.migrate(again);
        assert!(log.contains("putting back"), "{log}");
        if again {
            done(outcome);
        } else {
            assert_eq!(outcome, Outcome::HasData);
        }
        assert_eq!(words(&target, "luna").iter().find(|w| w.0 == "wo men \t我们").unwrap().1, 1);
        site.assert_tidy();
    }
}
fn copy_tree(from: &Path, to: &Path) {
    for (file, (bytes, _)) in tree(from) {
        write(&to.join(file), bytes);
    }
}

/// LevelDB lets nobody read its log as long as its program runs.
#[test]
fn a_server_that_does_not_end() {
    let resumed = std::rc::Rc::new(std::cell::Cell::new(0));
    struct Resume(std::rc::Rc<std::cell::Cell<i32>>);
    impl Drop for Resume {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let pause = |ended: bool| {
        let resumed = resumed.clone();
        move |_: Option<&Path>| Some(Pause { ended, resume: Box::new(Resume(resumed.clone())) })
    };
    for again in [false, true] {
        let site = if again { both_in_use("stubborn again") } else { Site::new("stubborn") };
        fill(&site.source());
        let luna = site.source().join("luna.userdb");
        write(&luna.join("000005.log"), log_file(50, &[("ri \t日", "c=1 d=1 t=50")]));
        let locked = lock(&luna.join("000005.log"));
        let (outcome, log) = site.migrate_with(again, &pause(false));
        let report = done(outcome);
        assert!(report.recent_may_be_missing && !report.is_complete(), "{log}");
        assert!(log.contains("000005.log is in use: left out") && log.contains("INCOMPLETE"), "{log}");
        assert!(!words(&site.target(), "luna").iter().any(|w| w.0.starts_with("ri ")), "nobody could read it");
        assert!(words(&site.target(), "luna").len() >= 5 && words(&site.target(), "双拼 flypy").len() == 2);
        // it has ended now
        drop(locked);
        let report = done(site.migrate_with(true, &pause(true)).0);
        assert!(report.is_complete());
        assert!(words(&site.target(), "luna").iter().any(|w| w.0.starts_with("ri ")));
        site.assert_tidy();
    }
    assert_eq!(resumed.get(), 4, "started again each time");

    // also when something fails
    let site = Site::new("stubborn failure");
    fill(&site.source());
    let _locked = lock(&site.source().join("user.yaml"));
    assert!(matches!(site.migrate_with(false, &pause(true)).0, Outcome::Failed(_)));
    assert_eq!(resumed.get(), 5);
}

/// One broken dictionary must not keep the others from coming along, but it is not hushed up.
#[test]
fn a_damaged_dictionary() {
    let site = Site::new("damaged");
    fill(&site.source());
    let broken = site.source().join("broken.userdb");
    write(&broken.join("CURRENT"), "MANIFEST-000002\n");
    write(&broken.join("000004.ldb"), vec![7u8; 5000]);
    std::fs::create_dir_all(site.source().join("empty.userdb")).unwrap();
    let (outcome, log) = site.migrate(false);
    let report = done(outcome);
    assert_eq!(report.damaged, ["broken"], "{log}");
    assert!(!report.is_complete() && log.contains("INCOMPLETE"));
    assert_eq!(words(&site.target(), "luna"), sorted(&LUNA));
}

/// `WEASEL_REAL_USER=<copy of an official user folder> cargo test --test migrate -- --ignored
/// real_data --nocapture`. It prints numbers and nothing else: the words are somebody's own.
#[test]
#[ignore = "needs a copy of a real user folder"]
fn real_data() {
    let source = PathBuf::from(std::env::var_os("WEASEL_REAL_USER").expect("WEASEL_REAL_USER names the folder"));
    let site = Site::new("real");
    copy_tree(&source, &site.source());
    let before = tree(&site.source());
    for again in [false, true] {
        let begin = std::time::Instant::now();
        let (outcome, log) = site.migrate(again);
        let time = begin.elapsed();
        let report = done(outcome);
        assert!(report.is_complete(), "{log}");
        for (i, d) in report.dictionaries.iter().enumerate() {
            println!("dictionary {}: {} records there, ours had {}, has {}", i + 1, d.theirs, d.before, d.after);
            assert_eq!(d.theirs, d.after);
        }
        let how = if again { "once more" } else { "the first time" };
        println!("{how}: {} files, {} bytes, {:.0} ms", report.files, report.bytes, time.as_secs_f64() * 1e3);
        assert!(tree(&site.source()) == before, "the copy of the official folder was changed");
        site.assert_tidy();
    }
}
