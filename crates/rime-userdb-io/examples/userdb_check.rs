// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Compares the readers with the official engine's output and measures them.
//! Prints counts only: user dictionaries are private.
//!
//!   userdb_check compare <leveldb dir> <official export> <official backup> <scratch dir>
//!   userdb_check bench <leveldb dir> <snapshot.userdb.txt>

use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::time::Instant;

use rime_userdb_io::*;

/// Data lines of a table or snapshot as `first two fields -> rest`.
fn records(data: &[u8]) -> HashMap<(&[u8], &[u8]), &[u8]> {
    data.split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .filter(|l| !l.is_empty() && l[0] != b'#')
        .filter_map(|l| {
            let mut it = l.splitn(3, |&b| b == b'\t');
            Some(((it.next()?, it.next()?), it.next()?))
        })
        .collect()
}

fn diff(label: &str, official: &[u8], mine: &[u8]) {
    let (a, b) = (records(official), records(mine));
    let same = a.iter().filter(|(k, v)| b.get(*k) == Some(v)).count();
    let differ = a
        .iter()
        .filter(|(k, v)| b.get(*k).is_some_and(|w| w != *v))
        .count();
    let missing = a.keys().filter(|k| !b.contains_key(*k)).count();
    let extra = b.keys().filter(|k| !a.contains_key(*k)).count();
    println!(
        "{label}: official={} mine={} identical={same} different={differ} missing={missing} extra={extra} bytes_equal={}",
        a.len(),
        b.len(),
        official == mine
    );
}

fn compare(db: &Path, export: &Path, backup: &Path, scratch: &Path) -> Result<(), Box<dyn Error>> {
    let (snap, report) = read_leveldb_with_report(db)?;
    let deleted = snap.entries.iter().filter(|(_, v)| v.commits < 0).count();
    println!(
        "read_leveldb: entries={} negative_commits={deleted} meta={} {report:?}",
        snap.entries.len(),
        snap.meta.len()
    );
    fs::create_dir_all(scratch)?;

    let mine = scratch.join("mine.export.txt");
    let n = write_table_export(&mine, &snap.meta, snap.entries.iter())?;
    println!("write_table_export: entries={n}");
    diff("export", &fs::read(export)?, &fs::read(&mine)?);

    let mine = scratch.join("mine.userdb.txt");
    write_text(&mine, &snap.meta, snap.entries.iter())?;
    diff("backup", &fs::read(backup)?, &fs::read(&mine)?);

    let back = read_text(backup)?;
    let same = back
        .entries
        .iter()
        .filter(|(k, v)| snap.entries.get(k) == Some(*v))
        .count();
    println!(
        "read_text(official backup) vs read_leveldb: text={} leveldb={} identical_values={same} meta_equal={}",
        back.entries.len(),
        snap.entries.len(),
        back.meta == snap.meta
    );
    Ok(())
}

fn time<T>(
    label: &str,
    f: impl Fn() -> Result<T, rime_userdb_io::Error>,
    len: impl Fn(&T) -> usize,
) -> Result<(), Box<dyn Error>> {
    let mut ms = Vec::new();
    let mut n = 0;
    for _ in 0..7 {
        let start = Instant::now();
        let out = f()?;
        ms.push(start.elapsed().as_secs_f64() * 1e3);
        n = len(&out);
    }
    let first = ms[0];
    ms.sort_by(f64::total_cmp);
    println!(
        "{label}: entries={n} first={first:.1}ms min={:.1}ms median={:.1}ms max={:.1}ms (7 runs)",
        ms[0], ms[3], ms[6]
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["compare", db, export, backup, scratch] => compare(
            db.as_ref(),
            export.as_ref(),
            backup.as_ref(),
            scratch.as_ref(),
        ),
        ["bench", db, text] => {
            time(
                "read_leveldb",
                || read_leveldb(db.as_ref()),
                |s| s.entries.len(),
            )?;
            time(
                "read_text",
                || read_text(text.as_ref()),
                |s| s.entries.len(),
            )
        }
        _ => Err("usage: compare <db> <export> <backup> <scratch> | bench <db> <text>".into()),
    }
}
