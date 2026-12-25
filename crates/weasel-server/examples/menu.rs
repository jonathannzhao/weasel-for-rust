// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Draws the menu into files, without showing it: menu <folder> [scale]
use weasel_server::menu::Menu;
use weasel_server::server::MenuState;
use weasel_style::UiLang;
use weasel_ui::kit::{Input, Still};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = std::path::PathBuf::from(args.first().expect("menu <folder> [scale]"));
    let scale = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1.5);
    for (name, dark) in [("light", false), ("dark", true)] {
        let mut menu = Menu::new(UiLang::Hans, dark, MenuState { ascii_mode: dark, ..Default::default() });
        let mut still = Still::new("zh-cn");
        // the mouse is on the second page
        let input = Input { x: 90.0, y: 140.0, inside: true, ..Default::default() };
        still.wait(&mut menu, &input, scale, 0.6);
        // on a background, as on the screen
        for p in &mut still.pixels {
            let back = if dark { 0x30 } else { 0xd8 };
            let rest = 255 - (*p >> 24);
            let one = |shift: u32| ((*p >> shift & 255) + back * rest / 255).min(255) << shift;
            *p = 0xff00_0000 | one(16) | one(8) | one(0);
        }
        println!("{} characters to read", still.said);
        std::fs::write(folder.join(format!("menu-{name}.png")), still.png()).unwrap();
    }
}
