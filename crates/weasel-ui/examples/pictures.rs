// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Draws the window with given contents, as it looks with the settings that come with the program: the pictures of the README.
//!   pictures <file> <folder> [dpi]
//! Each line of the file is a name, what has been typed, and the candidates, with tabs in between. A candidate may be followed by
//! its comment in brackets. `<name>.png` has the corners of the window transparent.
mod support;

use support::*;
use weasel_ipc::types::*;
use weasel_ui::offscreen::{Offscreen, View};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (lines, folder) = (std::fs::read_to_string(&a[0]).expect("the file"), std::path::Path::new(&a[1]));
    std::fs::create_dir_all(folder).expect("the folder");
    let yaml = Yaml::load(&project_file("testdata/shared19/weasel.yaml"));
    let style = with_layout(style(&yaml, "aqua"), LayoutType::Vertical);
    let view = View { dpi: a.get(2).map_or(192, |d| d.parse().expect("dpi")), ..View::default() };
    let mut off = Offscreen::new();
    for line in lines.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut f = line.split('\t');
        let (name, typed) = (f.next().unwrap(), f.next().expect("what has been typed"));
        let words: Vec<(&str, &str)> = f.map(|c| c.strip_suffix(')').and_then(|c| c.split_once('(')).unwrap_or((c, ""))).collect();
        let mut ctx = page(&words, 0);
        ctx.preedit = hilited(typed, 0, typed.encode_utf16().count());
        let p = off.render(&style, &ctx, &composing(), &view);
        // the picture is premultiplied, a PNG is not
        let bytes: Vec<u8> = p
            .pixels
            .iter()
            .flat_map(|p| {
                let alpha = p >> 24;
                let part = |shift: u32| (((p >> shift & 0xff) * 255 + alpha / 2).checked_div(alpha).unwrap_or(0)).min(255) as u8;
                [part(16), part(8), part(0), alpha as u8]
            })
            .collect();
        std::fs::write(folder.join(format!("{name}.png")), png(p.width, p.height, &bytes)).expect("a picture");
        println!("{name} {}x{}", p.width, p.height);
    }
}
