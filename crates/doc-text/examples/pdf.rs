// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Reads a PDF through the crate and prints what it cost and what it found.
//!
//!   cargo run --release -p doc-text --example pdf -- <file> [--all]
//!
//! Milliseconds, pages, characters and Chinese characters are printed on one
//! line; `--all` then prints the text. Speed is what this is for: run it with
//! the release profile on the machine being measured.
use doc_text::{Error, Progress, extract};
use std::path::Path;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(file) = args.next() else {
        eprintln!("usage: pdf <file> [--all]");
        return;
    };
    let all = args.next().as_deref() == Some("--all");
    let progress = Progress::default();
    let started = Instant::now();
    match extract(Path::new(&file), &progress) {
        Ok(text) => {
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let chars = text.text.chars().count();
            let han = text.text.chars().filter(|c| is_han(*c)).count();
            println!(
                "{ms:.1} ms\t{} pages\t{chars} chars\t{han} han\t{} pictures",
                text.pages, text.pictures
            );
            if all {
                print!("{}", text.text);
            }
        }
        Err(error) => {
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let what = match error {
                Error::Unknown => "unknown format".to_string(),
                Error::Locked => "wants a password".to_string(),
                Error::Scanned(pages) => format!("scanned: {pages} pages of pictures"),
                Error::Damaged(why) => format!("damaged: {why}"),
                Error::TooLarge => "too large".to_string(),
                Error::Io(why) => format!("io: {why}"),
                Error::Stopped => "stopped".to_string(),
            };
            println!("{ms:.1} ms\t{what}");
        }
    }
}

fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3134F
    )
}
