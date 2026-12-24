// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The same calls on config objects of the official engine and of this crate.

#![cfg(windows)]

#[path = "official/mod.rs"]
mod official;

use official::{Official, OfficialConfig, fresh_dir, generate::Rng};
use rime_config::{
    Config, CustomSettings, DataDirs, DistributionInfo, Item, Map, deploy_config_file, update_signature,
};
use std::path::{Path, PathBuf};

/// One test, because the official engine has global state.
#[test]
fn same_behaviour_as_the_official_engine() {
    let dir = fresh_dir("official-api");
    let [shared, user, staging] = ["shared", "user", "user/build"].map(|d| dir.join(d));
    for d in [&shared, &staging] {
        std::fs::create_dir_all(d).unwrap();
    }
    let Some(official) = Official::load(&shared, &user, &staging) else {
        eprintln!("skipped: the official rime.dll is not there");
        return;
    };
    numbers(&official);
    paths(&official);
    signature(&official);
    custom_settings(&official, &shared, &user);
    deployment(&official, &shared, &user);
}

fn numbers(official: &Official) {
    const PIECES: &[&str] = &[
        "0",
        "1",
        "7",
        "9",
        "00",
        "12",
        "255",
        "2147483647",
        "2147483648",
        "4294967295",
        "99999999999999999999",
        "0x",
        "0X",
        "a",
        "F",
        "fF",
        "g",
        ".",
        "5",
        ".5",
        "e",
        "E",
        "e5",
        "e-5",
        "e+",
        "e400",
        "e-400",
        "e-310",
        "e-322",
        "e308",
        "p3",
        "p-2",
        "p-1060",
        "p1023",
        "+",
        "-",
        " ",
        "\t",
        "inf",
        "INFINITY",
        "nan",
        "true",
        "TRUE",
        "False",
        "yes",
        "px",
        "%",
        "中",
        "_",
        ",",
        "/",
    ];
    let mut rng = Rng(77);
    let mut theirs = official.config();
    let mut ours = Config::new();
    for i in 0..60_000 {
        let text: String = (0..1 + rng.below(5)).map(|_| rng.pick(PIECES)).collect();
        assert!(theirs.set_string("x", &text) && ours.set_string("x", &text));
        assert_eq!(theirs.get_int("x"), ours.get_int("x"), "{text:?}");
        assert_eq!(theirs.get_bool("x"), ours.get_bool("x"), "{text:?}");
        let (a, b) = (theirs.get_double("x"), ours.get_double("x"));
        let same = match (a, b) {
            (Some(a), Some(b)) => a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan(),
            (a, b) => a.is_none() && b.is_none(),
        };
        assert!(same, "{text:?}: official {a:?}, ours {b:?}");
        // and the other way round
        let value = match i % 4 {
            0 => f64::from_bits(rng.below(usize::MAX) as u64 | (rng.below(usize::MAX) as u64) << 31),
            1 => rng.below(1 << 30) as f64 / 128.0,
            2 => rng.below(1 << 30) as f64 * 1e-7,
            _ => b.unwrap_or(0.0),
        };
        if value.is_finite() {
            assert!(theirs.set_double("y", value) && ours.set_double("y", value));
            assert_eq!(theirs.get_string("y"), ours.get_string("y"), "{value:e}");
        }
    }
}

fn random_path(rng: &mut Rng) -> String {
    let mut path = if rng.chance(20) { "/".to_string() } else { String::new() };
    for i in 0..rng.below(5) {
        if i > 0 {
            path.push('/');
        }
        path += rng.pick(&[
            "a",
            "b",
            "c",
            "a",
            "b",
            "@0",
            "@1",
            "@last",
            "@next",
            "@before 0",
            "@after 0",
            "@before last",
            "@after last",
            "@3",
            "@next last",
            "@before 2",
            "@x",
            "@",
            "",
            "@0x1",
            "@last 1",
            "@after",
            "@before  1",
        ]);
    }
    path
}

fn paths(official: &Official) {
    const TREES: &[&str] = &[
        "a: {b: [1, 2, {c: 3}], c: x}\nb: [[1, [2]], {a: {a: 1}}]",
        "[1, [a, b], {a: [1]}]",
        "x",
        "",
        "{a: [], b: {}, c: ~}",
        "a: [~, 1, ~]",
        "{'@0': 1, '@last': {a: 2}, '': 3}",
    ];
    let mut rng = Rng(5);
    for round in 0..3_000 {
        let mut theirs = official.config();
        let mut ours = Config::new();
        let mut log = vec![format!("round {round}")];
        for _ in 0..1 + rng.below(12) {
            let path = random_path(&mut rng);
            let operation = rng.below(10);
            log.push(format!("operation {operation} at {path:?}"));
            let (a, b) = match operation {
                0 => {
                    let tree = rng.pick(TREES);
                    ours = Config::from_yaml(tree).unwrap();
                    (theirs.load_string(tree), true)
                }
                1 | 2 => (theirs.set_int(&path, 7), ours.set_int(&path, 7)),
                3 => (theirs.set_string(&path, "text"), ours.set_string(&path, "text")),
                4 => (theirs.set_bool(&path, true), ours.set_bool(&path, true)),
                5 => (theirs.clear(&path), ours.set_item(&path, Item::NULL)),
                6 => (theirs.create_list(&path), ours.set_item(&path, Vec::new().into())),
                7 => (theirs.create_map(&path), ours.set_item(&path, Map::new().into())),
                8 => {
                    let tree = rng.pick(TREES);
                    let mut value = official.config();
                    value.load_string(tree);
                    (
                        theirs.set_item(&path, &mut value),
                        ours.set_item(&path, Config::from_yaml(tree).unwrap().root()),
                    )
                }
                _ => {
                    // Copies share nodes; a change to one of them must not show in the other.
                    let from = random_path(&mut rng);
                    let mut value = theirs.get_item(&from);
                    let mut copy = Config::from_item(ours.get_item(&from));
                    let done = (theirs.set_item(&path, &mut value), ours.set_item(&path, copy.root()));
                    assert_eq!(value.set_int("a", 1), copy.set_int("a", 1), "{log:?}");
                    same_tree(&mut value, &copy, &mut rng, &log);
                    done
                }
            };
            assert_eq!(a, b, "{log:?}");
            same_tree(&mut theirs, &ours, &mut rng, &log);
        }
    }
}

fn same_tree(theirs: &mut OfficialConfig, ours: &Config, rng: &mut Rng, log: &[String]) {
    for _ in 0..12 {
        let path = random_path(rng);
        assert_eq!(theirs.get_string(&path), ours.get_string(&path), "{path:?} after {log:?}");
        assert_eq!(theirs.list_size(&path), ours.list_size(&path), "{path:?} after {log:?}");
    }
    // Everything there is.
    fn visit(theirs: &mut OfficialConfig, item: &Item, path: &str, log: &[String]) {
        assert_eq!(theirs.get_string(path).as_deref(), item.as_str(), "{path:?} after {log:?}");
        assert_eq!(theirs.list_size(path), item.list_len(), "{path:?} after {log:?}");
        for (i, element) in item.as_list().unwrap_or_default().iter().enumerate() {
            visit(theirs, element, &format!("{path}/@{i}"), log);
        }
        for (key, value) in
            item.as_map().into_iter().flatten().filter(|(key, _)| !key.is_empty() && !key.starts_with('@'))
        {
            visit(theirs, value, &format!("{path}/{key}"), log);
        }
    }
    visit(theirs, &ours.root(), "", log);
}

fn info() -> DistributionInfo {
    // As in Official::load.
    DistributionInfo { name: "Test".to_string(), code_name: "Test".to_string(), version: "0".to_string() }
}

/// The clock may have ticked in between.
fn assert_same_time(a: &str, b: &str) {
    assert_eq!(a.len(), 24, "{a:?}");
    assert_eq!((&a[..11], &a[20..]), (&b[..11], &b[20..]));
    let seconds =
        |t: &str| -> i32 { t[11..19].split(':').map(|n| n.parse::<i32>().unwrap()).fold(0, |sum, n| sum * 60 + n) };
    assert!((0..=2).contains(&(seconds(b) - seconds(a))), "{a:?} {b:?}");
}

fn signature(official: &Official) {
    let mut theirs = official.config();
    let mut ours = Config::new();
    assert!(theirs.update_signature("Test::signer"));
    update_signature(&mut ours, "Test::signer", &info());
    let signature = ours.get_map("signature").unwrap();
    assert_eq!(signature.len(), 5);
    for (key, value) in &signature {
        let (a, b) = (theirs.get_string(&format!("signature/{key}")).unwrap(), value.as_str().unwrap());
        if key == "modified_time" {
            assert_same_time(&a, b);
        } else {
            assert_eq!(a, b, "{key}");
        }
    }
}

/// Files in a folder with their contents.
fn files(dir: &Path) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| {
            let text = std::fs::read(e.path()).unwrap();
            (e.file_name().to_string_lossy().into_owned(), String::from_utf8_lossy(&text).into_owned())
        })
        .collect();
    files.sort();
    files
}

fn copy_files(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for (name, _) in files(from) {
        std::fs::copy(from.join(&name), to.join(&name)).unwrap();
    }
}

fn our_dirs(shared: &Path, user: &Path, name: &str) -> DataDirs {
    let ours: PathBuf = user.with_file_name(name);
    let _ = std::fs::remove_dir_all(&ours);
    copy_files(user, &ours);
    copy_files(&user.join("build"), &ours.join("build"));
    DataDirs {
        shared: shared.to_path_buf(),
        user: ours.clone(),
        prebuilt: shared.join("build"),
        staging: ours.join("build"),
    }
}

fn custom_settings(official: &Official, shared: &Path, user: &Path) {
    let initial = [
        None,
        Some("patch:\n  a/b: 1\n"),
        Some("# comment\npatch: {'x/+': [1, {y: 2}], z: ~}\nother: [~, 1]\n"),
        Some("patch: not a map\n"),
        Some("customization: {generator: old, more: 1}\npatch:\n  schema_list: [{schema: a}]\n"),
        Some("broken: [\n"),
    ];
    std::fs::write(user.join("build/test.schema.yaml"), "a: {b: 5}\n").unwrap();
    for (i, text) in initial.iter().enumerate() {
        let file = user.join("test.custom.yaml");
        let _ = std::fs::remove_file(&file);
        if let Some(text) = text {
            std::fs::write(&file, text).unwrap();
        }
        let dirs = our_dirs(shared, user, "ours");
        let mut theirs = official.custom_settings("test.schema", "Test::Settings");
        let mut ours = CustomSettings::new(&dirs, &info(), "test.schema", "Test::Settings");
        assert_eq!(theirs.is_first_run(), ours.is_first_run(), "{text:?}");
        assert_eq!(theirs.load(), ours.load(), "{text:?}");
        assert_eq!(theirs.save(), ours.save(), "{text:?}");
        assert_eq!(ours.config().get_int("a/b"), Some(5));

        assert!(theirs.customize_int("menu/page_size", 7) && ours.customize("menu/page_size", 7.into()));
        assert!(theirs.customize_bool("a/@next", true) && ours.customize("a/@next", true.into()));
        assert!(theirs.customize_double("d", 0.25) && ours.customize("d", 0.25.into()));
        assert!(theirs.customize_string("s t", "多\n行") && ours.customize("s t", "多\n行".into()));
        let tree = "- schema: luna_pinyin\n- {schema: b, list: [1, [2, {c: 'd e'}]]}\n";
        let mut value = official.config();
        assert!(value.load_string(tree));
        assert!(theirs.customize_item("schema_list", &mut value));
        assert!(ours.customize("schema_list", Config::from_yaml(tree).unwrap().root()));
        assert!(ours.modified());
        assert_eq!((theirs.save(), theirs.save()), (true, false));
        assert_eq!((ours.save(), ours.save()), (true, false));
        assert!(!theirs.is_first_run() && !ours.is_first_run());

        let (a, b) = (files(user), files(&dirs.user));
        assert_eq!(a.len(), b.len());
        for ((name, a), (_, b)) in a.iter().zip(&b) {
            let time = |text: &str| {
                let line = text.lines().find(|l| l.starts_with("  modified_time: ")).unwrap_or_default().to_string();
                (text.replace(&line, ""), line)
            };
            let ((a, time_a), (b, time_b)) = (time(a), time(b));
            assert_eq!(a, b, "{name}, start {i}");
            let quoted = |line: &str| line.split('"').nth(1).unwrap_or_default().to_string();
            assert_same_time(&quoted(&time_a), &quoted(&time_b));
        }
    }
    std::fs::remove_file(user.join("test.custom.yaml")).unwrap();
}

/// What happens to files of the user that shadow or patch shared ones.
fn deployment(official: &Official, shared: &Path, user: &Path) {
    let versions = [
        "'1.0'",
        "'1.1'",
        "'0.9'",
        "1.0.minimal",
        "1.0.custom.123",
        "0.9.custom.123",
        "2.custom.9",
        "''",
        "~",
        "[1]",
        "1.10",
        "'1..2'",
        "a.b",
        "1.0.0",
        "中",
        "2025.12.1",
    ];
    for (i, shared_version) in versions.iter().enumerate() {
        for (j, user_version) in versions.iter().enumerate() {
            let id = format!("v{i}_{j}");
            let file = format!("{id}.yaml");
            std::fs::write(shared.join(&file), format!("version: {shared_version}\nfrom: shared\n")).unwrap();
            std::fs::write(user.join(&file), format!("version: {user_version}\nfrom: user\n")).unwrap();
        }
    }
    std::fs::write(user.join("v0_0.custom.yaml"), "patch: {from: custom}\n").unwrap();
    std::fs::write(user.join("v1_1.custom.yaml"), "patch: {from/a: custom}\n").unwrap();
    std::fs::write(user.join("broken.yaml"), "a: [\n").unwrap();
    let odd: [(&str, &[u8]); 7] = [
        ("zeros", &[0; 4096]),
        ("zeros-at-the-end", b"a: 1\nb: 2\n\0\0\0\0\0\0"),
        ("one-zero-at-the-end", b"a: 1\nb: 2\n\0"),
        ("zero-as-escape", b"x: 1\ny: a\0tb\n"),
        ("gb18030", b"a: \xD6\xD0\xCE\xC4\nb: 1\n"),
        ("not-allowed", b"- \xED\xA0\x80\n- \xF4\x90\x80\x80\n- \xF8\x80\n- \xEF\xBF\xBE\n- \xE4\xB8\n"),
        ("escapes", b"a: \"x\\_y\\Nz\\L\\P\\e\"\n"),
    ];
    for (name, bytes) in odd {
        std::fs::write(user.join(format!("{name}.yaml")), bytes).unwrap();
    }
    let dirs = our_dirs(shared, user, "ours");
    let mut ids: Vec<String> = files(user).into_iter().map(|(name, _)| name).collect();
    ids.push("missing.yaml".to_string());
    for file in &ids {
        assert_eq!(
            official.deploy_config_file(file, "version"),
            deploy_config_file(&dirs, file, "version"),
            "{file}"
        );
    }
    let compare = |what: &str| {
        for folder in ["", "trash", "build"] {
            let strip = |list: Vec<(String, String)>| -> Vec<(String, String)> {
                list.into_iter().map(|(name, text)| (name, official::without_timestamps(&text))).collect()
            };
            let (a, b) = (strip(files(&user.join(folder))), strip(files(&dirs.user.join(folder))));
            assert!(!a.is_empty());
            assert_eq!(
                a.iter().map(|f| &f.0).collect::<Vec<_>>(),
                b.iter().map(|f| &f.0).collect::<Vec<_>>(),
                "{what}: {folder}"
            );
            assert_eq!(a, b, "{what}: {folder}");
        }
    };
    compare("first deployment");
    let built = |file: &str| std::fs::metadata(dirs.staging.join(file)).unwrap().modified().unwrap();

    // Nothing changed, nothing is written.
    let before = built("v0_0.yaml");
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(deploy_config_file(&dirs, "v0_0.yaml", "version"));
    assert_eq!(before, built("v0_0.yaml"));
    // A customization that goes away, one that comes, and a shared file that breaks.
    for user in [user, &dirs.user] {
        std::fs::remove_file(user.join("v0_0.custom.yaml")).unwrap();
        std::fs::write(user.join("v3_3.custom.yaml"), "patch: {from: new}\n").unwrap();
    }
    std::fs::write(shared.join("v5_0.yaml"), "a: {b\n").unwrap();
    std::fs::remove_file(shared.join("v0_5.yaml")).unwrap();
    for file in &ids {
        assert_eq!(
            official.deploy_config_file(file, "version"),
            deploy_config_file(&dirs, file, "version"),
            "{file}"
        );
    }
    compare("second deployment");
    assert_ne!(before, built("v0_0.yaml"));
}
