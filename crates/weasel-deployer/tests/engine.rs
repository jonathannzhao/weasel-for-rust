// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The whole program with the real engine, on a small input schema made for this test.
mod common;
use common::*;
use std::cell::RefCell;
use std::path::Path;
use weasel_deployer::context::Context;
use weasel_deployer::engine;
use weasel_deployer::program::Program;

fn run(ctx: &Context, args: &[&str]) -> (i32, String) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let levers = RefCell::new(engine::open(ctx, &ctx.dirs.user.join("log")));
    let shell = FakeShell::default();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = Program { ctx, levers: &levers, shell: &shell }.run(&args, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap().replace('\r', ""))
}

fn small_installation(name: &str) -> Context {
    let mut ctx = context(name);
    let shared = ctx.dirs.user.join("shared");
    ctx.dirs.user = ctx.dirs.user.join("user");
    ctx.dirs.staging = ctx.dirs.user.join("build");
    (ctx.dirs.shared, ctx.dirs.prebuilt) = (shared.clone(), shared.clone());
    small_shared_data(&shared);
    std::fs::create_dir_all(&ctx.dirs.user).unwrap();
    ctx
}
fn remove(ctx: &Context) {
    std::fs::remove_dir_all(ctx.dirs.user.parent().unwrap()).unwrap();
}

#[test]
fn deploying_and_managing_dictionaries() {
    let ctx = small_installation("engine");
    let user = &ctx.dirs.user;
    std::fs::write(user.join("weasel.custom.yaml"), "patch:\n  \"style/font_point\": 21\n").unwrap();
    assert_eq!(run(&ctx, &["/deploy"]).0, 0);
    let built = |f: &str| user.join("build").join(f).is_file();
    for file in ["default.yaml", "weasel.yaml", "mini.schema.yaml", "mini.table.bin", "mini.prism.bin"] {
        assert!(built(file), "{file}: {:?}", std::fs::read_dir(user.join("build")).unwrap().flatten().collect::<Vec<_>>());
    }
    let weasel = rime_config::load_deployed(&ctx.dirs, "weasel").unwrap();
    assert_eq!(weasel.get_int("style/font_point"), Some(21));

    // words of the user, in and out again
    assert_eq!(run(&ctx, &["/dict", "list"]), (1, String::new()), "none yet");
    let table = user.join("words.txt");
    std::fs::write(&table, "天天\ttian tian\t3\n地天\tdi tian\t1\n").unwrap();
    let table = table.to_str().unwrap();
    assert_eq!(run(&ctx, &["/dict", "import", "mini", table]), (0, "2\n".into()));
    assert_eq!(run(&ctx, &["/dict", "list"]), (0, "mini\n".into()));
    let exported = user.join("exported.txt");
    assert_eq!(run(&ctx, &["/dict", "export", "mini", exported.to_str().unwrap()]), (0, "2\n".into()));
    let exported = std::fs::read_to_string(&exported).unwrap();
    assert!(exported.contains("天天\ttian tian") && exported.contains("地天\tdi tian"), "{exported}");
    let (code, snapshot) = run(&ctx, &["/dict", "backup", "mini"]);
    let snapshot = snapshot.trim_end();
    assert!(code == 0 && Path::new(snapshot).is_file(), "{snapshot}");
    assert_eq!(run(&ctx, &["/dict", "restore", snapshot]).0, 0);
    assert_eq!(run(&ctx, &["/dict", "backup", "nothing"]), (1, String::new()));

    let installation = rime_config::Config::load(&user.join("installation.yaml")).unwrap();
    assert_eq!(installation.get_string("distribution_code_name").as_deref(), Some("Weasel"));
    let id = installation.get_string("installation_id").unwrap();
    assert_eq!(run(&ctx, &["/sync"]).0, 0);
    assert!(user.join("sync").join(&id).join("mini.userdb.txt").is_file());
    assert!(user.join("sync").join(&id).join("weasel.custom.yaml").is_file(), "settings are saved, too");
    remove(&ctx);
}

/// All schemas of the official package. `cargo test --test engine -- --ignored --nocapture`
#[test]
#[ignore = "takes longer"]
fn deploying_the_official_schemas() {
    let ctx = context("official");
    let all = std::fs::read_dir(&ctx.dirs.shared).unwrap().flatten().map(|f| f.file_name().into_string().unwrap());
    let ids: Vec<String> = all.filter_map(|f| f.strip_suffix(".schema.yaml").map(str::to_string)).collect();
    let list: String = ids.iter().map(|id| format!("    - {{schema: {id}}}\n")).collect();
    std::fs::write(ctx.dirs.user.join("default.custom.yaml"), format!("patch:\n  schema_list:\n{list}")).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(run(&ctx, &["/deploy"]).0, 0);
    let first = start.elapsed();
    let missing: Vec<_> =
        ids.iter().filter(|id| !ctx.dirs.staging.join(format!("{id}.schema.yaml")).is_file()).collect();
    assert!(missing.is_empty(), "{missing:?}");
    let start = std::time::Instant::now();
    assert_eq!(run(&ctx, &["/deploy"]).0, 0);
    println!("{} schemas deployed in {first:?}, again without changes in {:?}", ids.len(), start.elapsed());
    clean_up(&ctx);
}
