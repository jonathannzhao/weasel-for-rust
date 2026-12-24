// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Does what librime's `rime_dict_manager` does, with the same options, in the current folder.
use rime_config::Config;
use rime_levers::{Deployer, Traits, UserDictManager};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut deployer = Deployer::new(Traits { shared_data_dir: here.clone(), user_data_dir: here, ..Default::default() })
        .with_logger(|m| eprintln!("{m}"));
    let installation = Config::load(Path::new("installation.yaml")).unwrap_or_default();
    if let Some(id) = installation.get_string("installation_id") {
        deployer.user_id = id;
    }
    if let Some(dir) = installation.get_string("sync_dir") {
        deployer.sync_dir = dir.into();
    }
    let manager = UserDictManager::new(&deployer);
    let start = Instant::now();
    let ok = match args[..] {
        ["-l" | "--list"] => {
            manager.list().iter().for_each(|d| println!("{d}"));
            true
        }
        ["-s" | "--sync"] => manager.synchronize_all(),
        ["-b" | "--backup", dict] => manager.backup(dict),
        ["-r" | "--restore", file] => manager.restore(Path::new(file)),
        ["-e" | "--export", dict, file] => {
            let n = manager.export(dict, Path::new(file));
            n.inspect(|n| println!("exported {n} entries.")).is_some()
        }
        ["-i" | "--import", dict, file] => {
            let n = manager.import(dict, Path::new(file));
            n.inspect(|n| println!("imported {n} entries.")).is_some()
        }
        _ => {
            eprintln!("options: -l | -s | -b dict | -r xxx.userdb.txt | -e dict file | -i dict file");
            false
        }
    };
    eprintln!("{:.0} ms", start.elapsed().as_secs_f64() * 1e3);
    ExitCode::from(u8::from(!ok))
}
