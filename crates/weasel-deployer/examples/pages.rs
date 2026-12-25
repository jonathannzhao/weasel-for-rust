// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Draws every page of the settings window into files, without a window.
//!   pages <shared data> <user data> <folder for the pictures> [scale] [language: chs cht eng]
use rime_config::{DataDirs, DistributionInfo};
use std::path::PathBuf;
use std::time::Instant;
use weasel_deployer::app::{App, Page, Stats};
use weasel_deployer::context::Context;
use weasel_style::UiLang;
use weasel_ui::kit::{Input, Still};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [shared, user, out] = [0, 1, 2].map(|i| PathBuf::from(args.get(i).expect("pages <shared> <user> <out> [scale] [language]")));
    let scale: f32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let lang = match args.get(4).map(String::as_str) {
        Some("cht") => UiLang::Hant,
        Some("eng") => UiLang::English,
        _ => UiLang::Hans,
    };
    weasel_deployer::windows_setup::prepare_thread(0x0804);
    let ctx = Context {
        dirs: DataDirs { prebuilt: shared.clone(), staging: user.join("build"), shared, user },
        info: DistributionInfo { name: "小狼毫".into(), code_name: "Weasel".into(), version: "0.2.0".into() },
        pipe: std::env::var("PAGES_PIPE").unwrap_or(r"\\.\pipe\weasel-rs-nobody".into()),
        deployer_mutex: format!("weasel-rs-pages-{}", std::process::id()),
        window: "none".into(),
        exclusive_mutex: "none".into(),
    };
    std::fs::create_dir_all(&out).unwrap();
    for dark in [false, true] {
        let began = Instant::now();
        let mut app = App::new(&ctx, lang, Page::Look);
        app.dark = Some(dark);
        // as if somebody had typed
        app.stats = Some(Stats { keys: 1000, microseconds: 270_000, chosen: 900, lifted: 386, today: 3264, all: 41_870, week: [5210, 1804, 6733, 7421, 2950, 4488, 3264] });
        let mut still = Still::new("zh-cn");
        still.draw(&mut app, &Input::default(), scale, 0.0);
        let first = began.elapsed();
        for page in Page::ALL {
            app.open_page(page);
            still.wait(&mut app, &Input::default(), scale, 3.4);
            let t = Instant::now();
            for _ in 0..20 {
                still.draw(&mut app, &Input::default(), scale, 0.016);
            }
            let name = format!("{}-{}.png", page.name(), if dark { "dark" } else { "light" });
            println!("{name}: {} characters to read, {:.1} ms a picture", still.said, t.elapsed().as_secs_f32() * 1e3 / 20.0);
            std::fs::write(out.join(name), still.png()).unwrap();
        }
        for (name, x, y) in [("schemes", 859.0, 484.0), ("fonts", 881.0, 608.0)] {
            app.open_page(Page::Look);
            still.click(&mut app, x, y, scale);
            still.wait(&mut app, &Input::default(), scale, 0.6);
            std::fs::write(out.join(format!("{name}-{}.png", if dark { "dark" } else { "light" })), still.png()).unwrap();
        }
        for (name, page, x, y) in [("hint-look", Page::Look, 761.0, 318.0), ("hint-type", Page::Type, 175.0, 160.0), ("hint-ai", Page::Mind, 660.0, 600.0), ("hint-day", Page::Mind, 315.0, 640.0)] {
            app.open_page(page);
            still.hint(&mut app, x, y, scale);
            std::fs::write(out.join(format!("{name}-{}.png", if dark { "dark" } else { "light" })), still.png()).unwrap();
        }
        println!("first picture after {:.1} ms", first.as_secs_f32() * 1e3);
    }
}
