// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Deployment tasks on small made-up folders, beginning with the cases of librime/test/deployment_tasks_test.cc.
use rime_config::{Config, DistributionInfo};
use rime_levers::{Deployer, SwitcherSettings, Traits, UserDictManager};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

struct Folders {
    root: PathBuf,
    log: Arc<Mutex<Vec<String>>>,
}

impl Folders {
    fn new(name: &str) -> Folders {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tasks").join(name);
        let _ = fs::remove_dir_all(&root);
        for dir in ["shared", "user"] {
            fs::create_dir_all(root.join(dir)).expect("creates the folder");
        }
        Folders { root, log: Default::default() }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().expect("a file in a folder")).expect("creates the folder");
        let old = fs::metadata(&path).and_then(|m| m.modified());
        fs::write(path, text).expect("writes");
        if let Ok(old) = old {
            self.touch(name, old + Duration::from_secs(2));
        }
    }

    /// Like librime we compare times in whole seconds: a file that is written twice in one second looks the same.
    fn touch(&self, name: &str, time: SystemTime) {
        let file = fs::OpenOptions::new().write(true).open(self.path(name)).expect("opens");
        file.set_modified(time).expect("sets the time");
    }

    fn exists(&self, name: &str) -> bool {
        self.path(name).exists()
    }

    fn config(&self, name: &str) -> Config {
        Config::load(&self.path(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn deployer(&self, version: &str) -> Deployer {
        let log = self.log.clone();
        let distribution =
            DistributionInfo { name: "test".into(), code_name: "rime-test".into(), version: version.into() };
        Deployer::new(Traits {
            shared_data_dir: self.path("shared"),
            user_data_dir: self.path("user"),
            distribution,
            app_name: "rime.test".to_string(),
            log_dir: Some(self.path("log")),
            ..Default::default()
        })
        .with_logger(move |m| log.lock().expect("not poisoned").push(m.to_string()))
    }

    fn logged(&self, part: &str) -> bool {
        self.log.lock().expect("not poisoned").iter().any(|l| l.contains(part))
    }

    /// Two small dictionaries and the schemas that use them.
    fn with_schemas(self) -> Folders {
        self.write(
            "shared/default.yaml",
            "config_version: '1'\nschema_list:\n  - schema: one\n  - schema: two\n  - {other: x}\n  - schema: plain\nmenu:\n  page_size: 5\n",
        );
        let schema = |id: &str, more: &str| {
            self.write(
                &format!("shared/{id}.schema.yaml"),
                &format!("schema:\n  schema_id: {id}\n  name: The {id}\n  version: '1'\n{more}"),
            );
        };
        schema("one", "  dependencies: [three, one, missing]\ntranslator:\n  dictionary: words\nspeller:\n  algebra:\n    - abbrev/^(.).+$/$1/\n");
        schema("two", "translator:\n  dictionary: words\n  prism: two\n");
        schema("three", "  dependencies: [never]\ntranslator:\n  dictionary: other\n");
        schema("plain", "");
        self.write("shared/words.dict.yaml", "---\nname: words\nversion: '1'\nsort: by_weight\n...\na\tba\t3\nb\tbo\t2\nab\tba bo\t1\n");
        self.write("shared/other.dict.yaml", "---\nname: other\nversion: '1'\n...\nx\txi\n");
        self
    }
}

#[test]
fn installation_is_created_updated_and_kept() {
    let f = Folders::new("installation");
    let user = f.path("user");
    fs::remove_dir(&user).expect("removes the folder"); // it is created as well
    let keys = |c: &Config| c.get_map("").expect("a map").keys().map(str::to_string).collect::<Vec<_>>();
    let all = [
        "backup_config_files",
        "distribution_code_name",
        "distribution_name",
        "distribution_version",
        "install_time",
        "installation_id",
        "rime_version",
        "sync_dir",
    ];
    let mut d = f.deployer("1.0.0");
    assert!(d.run_task("installation_update"));
    let first = f.config("user/installation.yaml");
    assert_eq!(keys(&first), all);
    assert_eq!(first.get_string("distribution_version").as_deref(), Some("1.0.0"));
    assert_eq!(first.get_string("installation_id"), Some(d.user_id.clone()));
    assert_eq!(first.get_string("sync_dir").map(PathBuf::from), Some(user.join("sync")));
    assert_eq!(d.user_data_sync_dir(), user.join("sync").join(&d.user_id));

    // an update of the program
    let mut d = f.deployer("2.0.0");
    assert!(d.installation_update());
    let second = f.config("user/installation.yaml");
    assert_eq!(keys(&second).len(), all.len() + 1);
    assert!(second.get_string("update_time").is_some_and(|t| t.len() == 24));
    assert_eq!(second.get_string("installation_id"), first.get_string("installation_id"));

    // the same program again: not a byte changes
    let before = fs::read(user.join("installation.yaml")).expect("reads");
    let mut d = f.deployer("2.0.0");
    assert!(d.installation_update());
    assert_eq!(fs::read(user.join("installation.yaml")).expect("reads"), before);

    // what the user has set is respected, by the thread and by whoever asks later
    f.write("user/installation.yaml", "installation_id: my-pc\nsync_dir: /elsewhere/sync\nbackup_config_files: false\n");
    let mut d = f.deployer("2.0.0");
    d.schedule(|d| d.installation_update());
    assert!(d.start_work(true, |_, _| {}) && d.join_maintenance_thread());
    assert_eq!((d.user_id.as_str(), d.sync_dir.as_path()), ("my-pc", Path::new("/elsewhere/sync")));
    assert!(!d.backup_enabled && d.backup_config_files());
    assert_eq!(f.config("user/installation.yaml").get_bool("backup_config_files"), Some(false));
}

#[test]
fn a_damaged_installation_counts_as_new() {
    let f = Folders::new("damaged");
    for bad in ["|\n  abc", "- a\n- b\n", "a: [\n", ""] {
        f.write("user/installation.yaml", bad);
        assert!(f.deployer("2.0.0").installation_update());
        let c = f.config("user/installation.yaml");
        assert!(c.get_string("installation_id").is_some_and(|id| id.len() == 36), "{bad:?}");
        assert!(c.get_string("install_time").is_some() && c.get_string("update_time").is_none());
    }
}

#[test]
fn deploys_schemas_dependencies_and_dictionaries() {
    let f = Folders::new("deploy").with_schemas();
    let d = f.deployer("1");
    assert!(d.workspace_update(), "{:?}", f.log);
    assert!(f.logged("skipped unsatisfied dependency: missing"));
    assert!(!f.logged("never"), "dependencies of dependencies are not compiled");
    let mut files: Vec<String> = fs::read_dir(f.path("user/build"))
        .expect("the build folder")
        .map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "default.yaml", "one.schema.yaml", "other.prism.bin", "other.reverse.bin", "other.table.bin",
            "plain.schema.yaml", "three.schema.yaml", "two.prism.bin", "two.schema.yaml", "words.prism.bin",
            "words.reverse.bin", "words.table.bin"
        ]
    );
    let table = rime_dict::table::Table::open(&f.path("user/build/words.table.bin")).expect("the table opens");
    assert_eq!((table.len(), table.syllables().collect::<Vec<_>>()), (3, vec!["ba", "bo"]));
    let prism = |name: &str| rime_dict::prism::Prism::open(&f.path(&format!("user/build/{name}.prism.bin"))).expect("opens");
    assert!(prism("words").find("b").is_some(), "with the algebra of schema `one`");
    assert!(prism("two").find("b").is_none(), "without");
    let built = f.config("user/user.yaml").get_int("var/last_build_time").expect("the time of the build");
    assert!((SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).expect("after 1970").as_secs() as i64 - i64::from(built)).abs() < 60);

    // a second run changes nothing
    let state = |f: &Folders| -> Vec<(String, SystemTime)> {
        files.iter().map(|n| (n.clone(), fs::metadata(f.path("user/build").join(n)).and_then(|m| m.modified()).expect("a time"))).collect()
    };
    let before = state(&f);
    assert!(d.workspace_update());
    assert_eq!(state(&f), before);

    // a word more: the dictionary and both of its indexes are made anew, the other one stays
    f.write("shared/words.dict.yaml", "---\nname: words\nversion: '1'\n...\na\tba\t3\nb\tbo\t2\nab\tba bo\t1\nc\tbu\n");
    assert!(d.workspace_update());
    let changed = |before: &[(String, SystemTime)]| -> Vec<String> {
        state(&f).into_iter().zip(before).filter(|(a, b)| a != *b).map(|(a, _)| a.0).collect()
    };
    assert_eq!(changed(&before), ["two.prism.bin", "words.prism.bin", "words.reverse.bin", "words.table.bin"]);

    // other rules in one schema: only its index is made anew
    let before = state(&f);
    f.write("user/one.custom.yaml", "patch: {speller/algebra: ['derive/^b/p/']}\n");
    assert!(d.workspace_update());
    assert_eq!(changed(&before), ["one.schema.yaml", "words.prism.bin"]);
    assert!(prism("words").find("pa").is_some() && prism("words").find("b").is_none());

    // a damaged file is repaired
    let path = f.path("user/build/other.table.bin");
    let good = fs::read(&path).expect("reads");
    fs::write(&path, &good[..good.len() / 2]).expect("writes");
    assert!(d.workspace_update());
    assert!(fs::read(&path).expect("reads") == good);
}

#[test]
fn deploy_reports_failures_but_goes_on() {
    let f = Folders::new("failures").with_schemas();
    f.write("user/default.custom.yaml", "patch:\n  schema_list/+: [{schema: gone}, {schema: broken}, {schema: unnamed}, {schema: empty}]\n");
    f.write("user/broken.schema.yaml", "schema: {schema_id: broken}\ntranslator: {dictionary: no_such_file}\n");
    f.write("user/unnamed.schema.yaml", "schema: {schema_id: unnamed}\ntranslator: {dictionary: ''}\n");
    f.write("user/empty.schema.yaml", "schema: {schema_id: empty}\ntranslator: {dictionary: empty}\n");
    f.write("user/empty.dict.yaml", "name: empty\nversion: 1\n...\n");
    assert!(!f.deployer("1").workspace_update());
    for message in ["missing input schema: gone", "no_such_file", "'unnamed'", "'empty'", "4 success, 4 failure"] {
        assert!(f.logged(message), "{message}: {:?}", f.log);
    }
    assert!(f.exists("user/build/words.table.bin") && f.exists("user/build/other.table.bin"));
    assert!(f.config("user/user.yaml").get_int("var/last_build_time").is_some());

    f.write("user/default.custom.yaml", "patch: {schema_list: none}\n");
    assert!(!f.deployer("1").workspace_update());
    assert!(f.logged("schema list not defined"));
}

#[test]
fn the_last_schema_decides_about_a_shared_index() {
    let f = Folders::new("shared index").with_schemas();
    // both write words.prism.bin; librime builds it twice, and the second one stays
    f.write("user/default.custom.yaml", "patch: {schema_list: [{schema: one}, {schema: late}]}\n");
    f.write("user/late.schema.yaml", "schema: {schema_id: late}\ntranslator: {dictionary: words}\nspeller: {algebra: ['xform/^b/p/']}\n");
    assert!(f.deployer("1").workspace_update());
    let prism = rime_dict::prism::Prism::open(&f.path("user/build/words.prism.bin")).expect("opens");
    assert!(prism.find("pa").is_some() && prism.find("b").is_none());
}

#[test]
fn packs_add_words_with_known_syllables() {
    let f = Folders::new("packs").with_schemas();
    f.write("user/default.custom.yaml", "patch: {schema_list: [{schema: packed}]}\n");
    f.write("user/packed.schema.yaml", "schema: {schema_id: packed}\ntranslator: {dictionary: words, packs: [more, absent, words]}\n");
    f.write("user/more.dict.yaml", "name: more\nversion: 1\n...\nbb\tbo bo\nxx\txi xi\n");
    assert!(f.deployer("1").workspace_update(), "a pack that is missing is no failure");
    assert!(f.logged("absent"));
    let table = |n: &str| rime_dict::table::Table::open(&f.path(&format!("user/build/{n}.table.bin"))).expect("opens");
    assert_eq!((table("more").len(), table("words").len()), (1, 3));
}

#[test]
fn schema_update_and_prebuild() {
    let f = Folders::new("prebuild").with_schemas();
    let d = f.deployer("1");
    assert!(d.schema_update(&f.path("shared/two.schema.yaml")));
    assert!(f.exists("user/build/two.prism.bin") && !f.exists("user/build/three.schema.yaml"));
    assert!(!d.schema_update(&f.path("shared/gone.schema.yaml")));
    assert!(d.prebuild_all_schemas());
    assert!(f.exists("user/build/three.schema.yaml") && f.exists("user/build/other.table.bin"));
    f.write("shared/bad.schema.yaml", "schema: {name: nameless}\n");
    assert!(!d.prebuild_all_schemas());
}

#[test]
fn maintenance_starts_when_something_has_changed() {
    let f = Folders::new("maintenance").with_schemas();
    let mut d = f.deployer("1");
    assert!(d.start_maintenance(false, |_, _| {}), "nothing has been built yet");
    assert!(d.join_maintenance_thread());
    // a deployment a while ago; the folders themselves are new
    let later = SystemTime::now() + Duration::from_secs(100);
    let mut user = Config::open(&f.path("user/user.yaml"));
    user.set_int("var/last_build_time", (later.duration_since(SystemTime::UNIX_EPOCH).expect("after 1970").as_secs()) as i32);
    assert!(user.save());
    assert!(!d.detect_modifications());
    assert!(!d.start_maintenance(false, |_, _| panic!("there is nothing to do")));
    f.touch("user/user.yaml", later + Duration::from_secs(9));
    assert!(!d.detect_modifications(), "user.yaml does not count");
    f.touch("shared/words.dict.yaml", later + Duration::from_secs(9));
    assert!(d.detect_modifications());
    fs::remove_dir_all(f.path("shared")).expect("removes the folder");
    assert!(d.detect_modifications(), "a folder that cannot be read");
}

#[test]
fn an_old_copy_of_a_shared_file_is_moved_away() {
    let f = Folders::new("old copy").with_schemas();
    f.write("user/default.yaml", "config_version: '0.9'\n");
    f.write("user/one.schema.yaml", "schema: {schema_id: one, version: '2'}\n");
    f.deployer("1").workspace_update();
    assert!(f.exists("user/trash/default.yaml") && !f.exists("user/default.yaml"));
    assert!(f.exists("user/one.schema.yaml"), "the user has a newer one");
    assert_eq!(f.config("user/build/one.schema.yaml").get_string("schema/version").as_deref(), Some("2"));
}

#[test]
fn trash_backup_and_logs() {
    let f = Folders::new("housekeeping");
    for name in ["rime.log", "a.table.bin", "a.reverse.kct", "a.userdb.kct.old", "a.userdb.kct.snapshot", "a.userdb.kct", "b.yaml"] {
        f.write(&format!("user/{name}"), name);
    }
    let mut d = f.deployer("1");
    d.user_id = "me".to_string();
    assert!(d.cleanup_trash());
    let trash = |n: &str| f.exists(&format!("user/trash/{n}"));
    assert!(["rime.log", "a.table.bin", "a.reverse.kct", "a.userdb.kct.old", "a.userdb.kct.snapshot"].iter().all(|n| trash(n)));
    assert!(f.exists("user/a.userdb.kct") && f.exists("user/b.yaml") && d.cleanup_trash());

    f.write("user/c.txt", "text");
    f.write("user/d.md", "no");
    f.write("user/old.yaml", "customization: 123\n");
    f.write("user/new.custom.yaml", "customization: 123\n");
    f.write("user/sync/me/b.yaml", "an older one");
    assert!(d.backup_config_files());
    let saved = |n: &str| fs::read_to_string(f.path(&format!("user/sync/me/{n}"))).ok();
    assert_eq!((saved("b.yaml").as_deref(), saved("c.txt").as_deref()), (Some("b.yaml"), Some("text")));
    assert!(saved("new.custom.yaml").is_some() && saved("old.yaml").is_none() && saved("d.md").is_none());

    assert!(d.clean_old_log_files(), "no folder for logs yet");
    for name in ["rime.test.20200101-1.log", "rime.test.INFO", "other.20200101.log"] {
        f.write(&format!("log/{name}"), "");
    }
    let date = log_name_of_today(&f);
    f.write(&format!("log/{date}"), "");
    assert!(d.clean_old_log_files());
    let mut left: Vec<String> =
        fs::read_dir(f.path("log")).expect("reads").map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, ["other.20200101.log".to_string(), date, "rime.test.INFO".to_string()]);
}

/// installation.yaml has today's date in local time: "Thu Jan  1 12:00:00 2026".
fn log_name_of_today(f: &Folders) -> String {
    assert!(f.deployer("1").installation_update());
    let time = f.config("user/installation.yaml").get_string("install_time").expect("a time");
    let part: Vec<&str> = time.split_whitespace().collect();
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = 1 + months.iter().position(|m| *m == part[1]).expect("a month");
    format!("rime.test.{}{month:02}{:0>2}-120000.log", part[4], part[2])
}

#[test]
fn sync_runs_all_three_tasks() {
    let f = Folders::new("sync").with_schemas();
    f.write("user/installation.yaml", "installation_id: me\n");
    f.write("user/notes.txt", "text");
    f.write("user/t.habits", "habits");
    f.write("other.userdb.txt", "#@/db_name\tt\n#@/db_type\tuserdb\n#@/tick\t9\nba \ta\tc=3 d=1 t=9\n");
    let mut d = f.deployer("1");
    assert!(UserDictManager::new(&d).restore(&f.path("other.userdb.txt")));
    let messages = Arc::new(Mutex::new(Vec::new()));
    let seen = messages.clone();
    assert!(d.sync_user_data(move |a, b| seen.lock().expect("not poisoned").push(format!("{a}={b}"))));
    assert!(d.join_maintenance_thread());
    assert_eq!(*messages.lock().expect("not poisoned"), ["deploy=start", "deploy=success"]);
    assert_eq!(d.user_id, "me");
    assert!(f.exists("user/sync/me/notes.txt") && f.exists("user/sync/me/t.habits"));
    let snapshot = rime_userdb_io::read_text(&f.path("user/sync/me/t.userdb.txt")).expect("reads");
    assert_eq!((snapshot.entries.len(), snapshot.tick(), snapshot.meta_value("/user_id")), (1, 9, Some("me")));
    assert!(d.user_dict_upgrade());
}

#[test]
fn unknown_tasks_are_refused() {
    let f = Folders::new("unknown");
    let mut d = f.deployer("1");
    assert!(!d.run_task("make_coffee") && !d.run_task("schema_update"));
    assert!(d.run_task("clean_old_log_files") && d.run_task("cleanup_trash"));
}

#[test]
fn switcher_settings() {
    let f = Folders::new("switcher").with_schemas();
    f.write("user/default.custom.yaml", "patch:\n  switcher/hotkeys: [F4, '', Control+grave]\n");
    f.write("user/one.schema.yaml", "schema: {schema_id: one, name: hidden by the shared one}\n");
    f.write(
        "user/mine.schema.yaml",
        "schema:\n  schema_id: mine\n  name: Mine\n  version: 3\n  author: [me, '', you]\n  description: |\n    words\n",
    );
    f.write("user/nameless.schema.yaml", "schema: {schema_id: nameless}\n");
    let mut d = f.deployer("1");
    assert!(d.deploy_workspace());
    let mut s = SwitcherSettings::new(&d);
    assert!(s.load());
    let mut ids: Vec<(&str, &str)> = s.available().iter().map(|i| (i.schema_id.as_str(), i.name.as_str())).collect();
    ids.sort();
    assert_eq!(ids, [("mine", "Mine"), ("one", "The one"), ("plain", "The plain"), ("three", "The three"), ("two", "The two")]);
    let mine = s.available().iter().find(|i| i.schema_id == "mine").expect("just seen");
    assert_eq!((mine.version.as_str(), mine.author.as_str(), mine.description.as_str()), ("3", "me\nyou", "words\n"));
    assert_eq!(mine.file_path, f.path("user/mine.schema.yaml"));
    assert_eq!((s.selection(), s.hotkeys()), (&["one", "two", "plain"].map(String::from)[..], "F4, Control+grave"));
    assert!(s.is_first_run() && !s.modified() && !s.save() && !s.set_hotkeys("F5"));

    assert!(s.select(vec!["mine".to_string(), "one".to_string()]) && s.modified() && s.save());
    f.touch("user/default.custom.yaml", SystemTime::now() + Duration::from_secs(5));
    assert!(d.deploy_workspace());
    let mut s = SwitcherSettings::new(&d);
    assert!(s.load() && !s.is_first_run());
    assert_eq!((s.selection(), s.hotkeys()), (&["mine", "one"].map(String::from)[..], "F4, Control+grave"));
}

#[test]
fn a_new_schema_begins_with_the_old_words() {
    let f = Folders::new("adopts").with_schemas();
    f.write("shared/default.yaml", "config_version: '1'\nschema_list:\n  - schema: one\n  - schema: new\n");
    f.write("shared/opencc/t2s.json", r#"{"conversion_chain": [{"dict": {"type": "text", "file": "t2s.txt"}}]}"#);
    f.write("shared/opencc/t2s.txt", "\u{9f8d}\t\u{9f99}\n\u{9f94}\t\u{9f9a}\n");
    f.write(
        "shared/new.schema.yaml",
        "schema:\n  schema_id: new\n  name: New\n  version: '1'\ntranslator:\n  dictionary: simple\n  packs: [found]\n\
         adopt:\n  user_dict: words\n  opencc_config: t2s.json\n  pack: found\n",
    );
    // 龙 is written in simplified characters here
    f.write("shared/simple.dict.yaml", "---\nname: simple\nversion: '1'\n...\n\u{9f99}\tba\t3\n\u{9f9a}\tbo\t2\n\u{9f99}\u{9f9a}\tba bo\t1\n");
    let mut d = f.deployer("1");
    assert!(d.deploy_workspace(), "{:?}", f.log);
    assert!(!f.exists("user/simple.userdb"), "there was nothing to adopt");

    // a word, the same one in simplified characters, one with a syllable that the new dictionary does not have,
    // and three with word and code in each other's place: one of them is in the dictionary, one has no such reading
    let words = [
        ("ba ", "\u{9f8d}", 3),
        ("ba ", "\u{9f99}", 2),
        ("bu ", "\u{9f94}", 1),
        ("\u{9f8d}\u{9f94}", "babo", 0),
        ("\u{9f8d}\u{9f8d}", "baba", 0),
        ("\u{9f8d}\u{9f94}", "xixi", 0),
    ];
    let mut text = String::from("# Rime user dictionary\n#@/db_name\twords\n#@/db_type\tuserdb\n#@/rime_version\t1.13.1\n#@/tick\t9\n#@/user_id\tme\n");
    for (code, word, commits) in words {
        text += &format!("{code}\t{word}\tc={commits} d=1 t=5\n");
    }
    f.write("user/words.userdb.txt", &text);
    let m = UserDictManager::new(&d);
    assert!(m.restore(&f.path("user/words.userdb.txt")), "{:?}", f.log);
    assert!(d.deploy_workspace(), "{:?}", f.log);
    let export = |name: &str| {
        assert!(m.export(name, &f.path("list.txt")).is_some());
        let text = fs::read_to_string(f.path("list.txt")).expect("reads");
        text.lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect::<Vec<_>>()
    };
    assert_eq!(export("simple"), ["\u{9f99}\tba\t5"]);
    let table = rime_dict::table::Table::open(&f.path("user/build/found.table.bin")).expect("the pack is compiled");
    assert_eq!(table.len(), 1);
    assert!(f.logged("words: 1, converted: 1, foreign: 1, repaired: 1, known: 1, unreadable: 1"), "{:?}", f.log);
    let old = export("words").len();
    assert_eq!(old, words.len(), "the old dictionary stays as it was");

    // only once
    let before = fs::read(f.path("user/found.dict.yaml")).expect("reads");
    f.write("user/words.userdb.txt", &text.replace("c=3", "c=8"));
    assert!(m.restore(&f.path("user/words.userdb.txt")) && d.deploy_workspace());
    assert_eq!(export("simple"), ["\u{9f99}\tba\t5"]);
    assert_eq!(fs::read(f.path("user/found.dict.yaml")).expect("reads"), before);
}
