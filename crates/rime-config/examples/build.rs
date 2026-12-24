// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Compiles configs from the command line: build <shared> <user> <staging> <id>...
//! `<id>` is e.g. "default" or "luna_pinyin.schema"; prints what librime would log.

use rime_config::{DataDirs, build_config, compile_config};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [shared, user, staging, ids @ ..] = args.as_slice() else {
        eprintln!("usage: build <shared dir> <user dir> <staging dir> <id>...");
        std::process::exit(2);
    };
    let dirs = DataDirs {
        shared: shared.into(),
        user: user.into(),
        prebuilt: std::path::Path::new(shared).join("build"),
        staging: staging.into(),
    };
    for id in ids {
        let start = std::time::Instant::now();
        let result = build_config(&dirs, id);
        let elapsed = start.elapsed();
        match result {
            Ok(_) => println!("{id}: ok, {elapsed:?}"),
            Err(e) => println!("{id}: {e}"),
        }
        let report = compile_config(&dirs, id, true);
        for message in report.errors.iter().chain(&report.warnings) {
            println!("  {message}");
        }
    }
}
