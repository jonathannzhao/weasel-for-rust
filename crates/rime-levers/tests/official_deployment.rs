// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Deploys all bundled schemas with librime's `rime_deployer` and with ours and compares the compiled configuration.
//! Then each of them deploys over what the other has left behind. Skipped without the official binaries.
#![cfg(windows)]

use rime_levers::{Deployer, Traits};
use std::collections::BTreeMap;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn find(name: &str) -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().map(|p| p.join(name)).find(|p| p.is_dir())
}

fn librime(dist: &Path, shared: &Path, user: &Path) -> bool {
    let mut path = vec![dist.join("lib")];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    let out = Command::new(dist.join("bin/rime_deployer.exe"))
        .arg("--build")
        .args([user, shared, &user.join("build")])
        .current_dir(user)
        .env("PATH", std::env::join_paths(path).expect("a path"))
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    out.expect("rime_deployer runs").status.success()
}

fn ours(shared: &Path, user: &Path) -> bool {
    let traits = Traits { shared_data_dir: shared.into(), user_data_dir: user.into(), ..Default::default() };
    Deployer::new(traits).workspace_update()
}

/// The compiled configuration files by name, as lines.
fn configs(user: &Path) -> BTreeMap<String, Vec<String>> {
    let files = fs::read_dir(user.join("build")).expect("a build folder").flatten();
    let files = files.filter(|f| f.path().extension().is_some_and(|e| e == "yaml"));
    let read = |f: fs::DirEntry| {
        let text = String::from_utf8(fs::read(f.path()).expect("reads")).expect("is UTF-8");
        (f.file_name().to_string_lossy().into_owned(), text.split('\n').map(str::to_string).collect())
    };
    files.map(read).collect()
}

/// `None` when two lines differ in more than librime's own time stamps do from one run to the next: it takes the
/// difference between two clocks, so that the same file is a second older now and then.
fn is_other_second(a: &str, b: &str) -> Option<bool> {
    if a == b {
        return Some(false);
    }
    let split = |s: &str| s.strip_prefix("    ")?.split_once(": ").map(|(k, v)| Some((k.to_string(), v.trim_end().parse::<i64>().ok()?)))?;
    let ((k, v), (l, w)) = (split(a)?, split(b)?);
    (k == l && (v - w).abs() == 1).then_some(true)
}

/// Returns how many files are the same, how many differ by such seconds, and the number of these lines.
fn compare(a: &BTreeMap<String, Vec<String>>, b: &BTreeMap<String, Vec<String>>) -> (usize, usize, usize) {
    assert!(a.keys().eq(b.keys()), "other files: {:?} {:?}", a.keys(), b.keys());
    let (mut same, mut close, mut seconds) = (0, 0, 0);
    for ((name, a), b) in a.iter().zip(b.values()) {
        assert_eq!(a.len(), b.len(), "{name} has another number of lines");
        let mut n = 0;
        for (i, (a, b)) in a.iter().zip(b).enumerate() {
            n += is_other_second(a, b).unwrap_or_else(|| panic!("{name}: line {} differs", i + 1)) as usize;
        }
        same += (n == 0) as usize;
        close += (n > 0) as usize;
        seconds += n;
    }
    (same, close, seconds)
}

#[test]
fn compiles_the_same_configuration() {
    let (Some(dist), Some(shared)) = (find("oracle/librime-1.19.0-x64/dist"), find("testdata/shared19")) else {
        eprintln!("official binaries or schemas not found; skipped");
        return;
    };
    let mut schemas: Vec<String> = fs::read_dir(&shared)
        .expect("lists")
        .flatten()
        .filter_map(|f| f.file_name().to_string_lossy().strip_suffix(".schema.yaml").map(str::to_string))
        .collect();
    schemas.sort();
    let list: String = schemas.iter().map(|s| format!("    - schema: {s}\n")).collect();
    let custom = format!("patch:\n  schema_list:\n{list}  \"menu/page_size\": 7\n");
    let schema_custom = "patch:\n  \"switches/@0/reset\": 1\n  \"speller/algebra/+\":\n    - derive/^zh/z/\n";

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("deployment");
    let _ = fs::remove_dir_all(&dir);
    let time = SystemTime::now() - Duration::from_secs(100);
    let [official, mine] = ["official", "mine"].map(|name| {
        let user = dir.join(name);
        fs::create_dir_all(&user).expect("creates the folder");
        for (name, text) in [("default.custom.yaml", custom.as_str()), ("luna_pinyin.custom.yaml", schema_custom)] {
            fs::write(user.join(name), text).expect("writes");
            let file = fs::File::options().write(true).open(user.join(name)).expect("opens");
            file.set_modified(time).expect("sets the time");
        }
        user
    });

    assert!(librime(&dist, &shared, &official), "librime deploys");
    assert!(ours(&shared, &mine), "we deploy");
    let (theirs, own) = (configs(&official), configs(&mine));
    assert_eq!(theirs.len(), schemas.len() + 1);
    let (same, close, seconds) = compare(&theirs, &own);
    println!(
        "configuration: {} files of {} schemas; {same} byte-identical, {close} identical except {seconds} time stamps \
         that are one second off, 0 different",
        theirs.len(),
        schemas.len()
    );

    // the other way round: both accept a folder that the other has deployed
    assert!(librime(&dist, &shared, &mine), "librime deploys over ours");
    assert!(ours(&shared, &official), "we deploy over librime's");
    let (same, close, _) = compare(&configs(&mine), &configs(&official));
    println!("deployed over each other: {same} byte-identical, {close} identical except such time stamps, 0 different");
    let _ = fs::remove_dir_all(&dir);
}
