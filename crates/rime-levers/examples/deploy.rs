// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Deploys a user folder and says how long it took:
//!   deploy <shared dir> <user dir> [rounds] [schema.yaml]
//! With `rounds` > 1 the build folder is emptied before each round; the last round finds everything up to date.
use rime_levers::{Deployer, Traits};
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [shared, user, rest @ ..] = &args[..] else {
        eprintln!("usage: deploy <shared dir> <user dir> [rounds] [schema.yaml]");
        std::process::exit(2);
    };
    let path = |s: &String| std::path::absolute(s).unwrap_or_else(|_| PathBuf::from(s));
    let rounds: usize = rest.first().and_then(|r| r.parse().ok()).unwrap_or(1);
    let traits = Traits {
        shared_data_dir: path(shared),
        user_data_dir: path(user),
        // as Weasel has it
        prebuilt_data_dir: Some(path(shared)),
        distribution: rime_config::DistributionInfo {
            name: "小狼毫".to_string(),
            code_name: "Weasel".to_string(),
            version: "0.18.0".to_string(),
        },
        ..Default::default()
    };
    let mut times = Vec::new();
    for round in 0..=rounds {
        let is_last = round == rounds;
        let quiet = round > 0;
        let mut d = Deployer::new(traits.clone()).with_logger(move |m| {
            if !quiet {
                eprintln!("  {m}");
            }
        });
        if !is_last {
            let _ = std::fs::remove_dir_all(&d.dirs.staging);
        }
        let start = Instant::now();
        let ok = match rest.get(1) {
            Some(schema) => d.schema_update(&path(schema)),
            None => d.deploy_workspace(),
        };
        let ms = start.elapsed().as_secs_f64() * 1e3;
        if is_last {
            println!("nothing to do: success={ok} {ms:.1} ms");
        } else {
            println!("round {round}: success={ok} {ms:.1} ms");
            times.push(ms);
        }
    }
    times.sort_by(f64::total_cmp);
    if let Some(first) = times.first() {
        println!("full deployment: best {first:.1} ms, median {:.1} ms of {rounds}", times[times.len() / 2]);
    }
}
