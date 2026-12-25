// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Reads each file named on the command line and prints what came out.
//!
//! For speed measurements: build for the host and pass files that are already
//! in the page cache. `--all` prints the whole text instead of its first 200
//! characters.
use doc_text::{extract, Error, Progress, Text};
use std::path::Path;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let all = args.iter().any(|a| a == "--all");
    let files: Vec<&String> = args.iter().filter(|a| a.as_str() != "--all").collect();
    if files.is_empty() {
        eprintln!("usage: read [--all] <file>...");
        return;
    }
    for file in files {
        let progress = Progress::default();
        let path = Path::new(file);
        let start = Instant::now();
        match extract(path, &progress) {
            Ok(text) => report(file, start.elapsed().as_secs_f64() * 1000.0, &text, all),
            Err(e) => println!("{}: error {}", file, name(&e)),
        }
    }
}

fn report(file: &str, ms: f64, text: &Text, all: bool) {
    let chars = text.text.chars().count();
    let chinese = text.text.chars().filter(|c| is_cjk(*c)).count();
    let preview: String = text.text.chars().take(200).collect();
    let preview = preview.replace('\n', " / ");
    println!(
        "{file}: {ms:.1} ms, {chars} chars, {chinese} Chinese, {} pages,{} {preview}",
        text.pages,
        if text.cut { " cut," } else { "" }
    );
    if all {
        println!("{}", text.text);
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

fn name(e: &Error) -> String {
    match e {
        Error::Unknown => "Unknown".into(),
        Error::Locked => "Locked".into(),
        Error::Scanned(n) => format!("Scanned({n})"),
        Error::Damaged(s) => format!("Damaged({s})"),
        Error::TooLarge => "TooLarge".into(),
        Error::Io(s) => format!("Io({s})"),
        Error::Stopped => "Stopped".into(),
    }
}
