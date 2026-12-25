// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Reads a PDF whose pages are pictures, as the settings window does: scan <file>
fn main() {
    let file = std::env::args().nth(1).expect("scan <file>");
    let began = std::time::Instant::now();
    match weasel_deployer::pictures::read(file.as_ref(), &Default::default()) {
        Ok(t) => {
            println!("{} pages, {} characters, {:.1} s", t.pages, t.text.chars().count(), began.elapsed().as_secs_f32());
            t.text.lines().take(8).for_each(|l| println!("{l}"));
        }
        Err(e) => println!("{e:?}"),
    }
}
