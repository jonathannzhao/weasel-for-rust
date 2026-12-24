// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Time per operation on the shared data: bench [testdata/shared19] [testdata/user19/build]

use rime_config::{Config, DataDirs, compile_config};
use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

/// Fastest and median of many runs, in microseconds, not counting the time to free the result.
fn measure<T>(name: &str, mut f: impl FnMut() -> T) {
    let mut times: Vec<f64> = (0..400)
        .map(|_| {
            let start = Instant::now();
            let result = black_box(f());
            let elapsed = start.elapsed();
            drop(result);
            elapsed.as_secs_f64() * 1e6
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!("{name:<44} min {:>8.1} us   median {:>8.1} us", times[0], times[times.len() / 2]);
}

fn main() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let shared = project.join("testdata/shared19");
    let build = project.join("testdata/user19/build");
    let schema = build.join("luna_pinyin_simp.schema.yaml");
    for path in [shared.join("symbols.yaml"), shared.join("weasel.yaml"), build.join("default.yaml"), schema.clone()]
    {
        let text = std::fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        println!("{name}: {} bytes", text.len());
        let config = Config::from_yaml(&text).unwrap();
        measure("  from_yaml", || Config::from_yaml(&text).unwrap());
        measure("  load", || Config::load(&path).unwrap());
        measure("  to_yaml", || config.to_yaml());
    }
    let dirs =
        DataDirs { shared, user: project.join("testdata/user19"), prebuilt: "none".into(), staging: "none".into() };
    for id in ["default", "weasel", "luna_pinyin_simp.schema"] {
        measure(&format!("compile {id}"), || compile_config(&dirs, id, true));
    }
    let config = Config::load(&schema).unwrap();
    let mut n = 0;
    let start = Instant::now();
    for _ in 0..100_000 {
        n += config.get_int(black_box("menu/page_size")).unwrap_or(0);
        n += config.get_item(black_box("speller/algebra/@last")).is_value() as i32;
    }
    println!("path lookup: {:.0} ns ({n})", start.elapsed().as_secs_f64() * 1e9 / 200_000.0);
}
