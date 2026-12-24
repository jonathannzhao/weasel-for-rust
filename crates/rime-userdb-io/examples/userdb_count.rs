// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! How many words there are in the folder of a LevelDB user dictionary, or in some of its files that were copied into a folder
//! of their own. Prints counts only: user dictionaries are private.
//!
//!   userdb_count <folder>...
use rime_userdb_io::*;
use std::path::Path;

fn main() {
    for dir in std::env::args().skip(1) {
        match read_leveldb_with_report(Path::new(&dir)) {
            Err(e) => println!("{dir}: {e}"),
            Ok((s, report)) => {
                let chosen = s.entries.iter().filter(|(_, v)| v.commits > 0).count();
                let taken_out = s.entries.iter().filter(|(_, v)| v.commits < 0).count();
                println!("{dir}: {} words, chosen {chosen}, taken out {taken_out}, tick {}, {} other records; {report:?}", s.entries.len(), s.tick(), s.meta.len());
            }
        }
    }
}
