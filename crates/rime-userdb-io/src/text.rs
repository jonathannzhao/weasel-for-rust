// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! `*.userdb.txt` snapshots and the import/export table. librime reads and
//! writes both through C++ text streams: CRLF lines on Windows, Ctrl-Z ends a
//! file when reading.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::merge::{Run, merge_runs};
use crate::{Error, Snapshot, Value, value};

const EOL: &[u8] = if cfg!(windows) { b"\r\n" } else { b"\n" };
const NO_COMMENT: &[u8] = b"# no comment";

fn load(path: &Path) -> io::Result<Vec<u8>> {
    let mut data = fs::read(path)?;
    if cfg!(windows)
        && let Some(end) = data
            .par_chunks(1 << 16)
            .enumerate()
            .find_map_first(|(i, c)| {
                c.contains(&0x1a).then(|| {
                    c.iter()
                        .position(|&b| b == 0x1a)
                        .map_or(0, |p| (i << 16) + p)
                })
            })
    {
        data.truncate(end);
    }
    Ok(data)
}

/// `boost::trim_right` in the C locale.
fn trim_right(mut line: &[u8]) -> &[u8] {
    while let [rest @ .., b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c] = line {
        line = rest;
    }
    line
}

fn trim(mut s: &[u8]) -> &[u8] {
    while let [b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c, rest @ ..] = s {
        s = rest;
    }
    trim_right(s)
}

/// Calls `visit(offset, line)` with each right-trimmed, non-empty line.
fn for_each_line<'a, E>(
    data: &'a [u8],
    base: usize,
    mut visit: impl FnMut(usize, &'a [u8]) -> Result<(), E>,
) -> Result<(), E> {
    let mut at = base;
    for raw in data.split_inclusive(|&b| b == b'\n') {
        let line = trim_right(raw);
        if !line.is_empty() {
            visit(at, line)?;
        }
        at += raw.len();
    }
    Ok(())
}

/// Offset of the first "# no comment" line, after which `#` is ordinary data.
fn comment_end(data: &[u8]) -> usize {
    chunks(data, rayon::current_num_threads() * 4)
        .into_par_iter()
        .find_map_first(|(base, chunk)| {
            let mut at = base;
            for raw in chunk.split_inclusive(|&b| b == b'\n') {
                if raw.first() == Some(&b'#') && trim_right(raw) == NO_COMMENT {
                    return Some(at);
                }
                at += raw.len();
            }
            None
        })
        .unwrap_or(usize::MAX)
}

/// The first three tab-separated fields.
fn fields(line: &[u8]) -> (&[u8], Option<&[u8]>, Option<&[u8]>) {
    let mut it = line.split(|&b| b == b'\t');
    (it.next().unwrap_or_default(), it.next(), it.next())
}

/// Cuts `data` into about `n` pieces at line ends, with their offsets.
fn chunks(data: &[u8], n: usize) -> Vec<(usize, &[u8])> {
    let size = (data.len() / n).max(1 << 14);
    let mut out = Vec::new();
    let mut start = 0;
    while start < data.len() {
        let probe = (start + size).min(data.len());
        let end = data[probe..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(data.len(), |p| probe + p + 1);
        out.push((start, &data[start..end]));
        start = end;
    }
    out
}

type Meta<'a> = Vec<(&'a [u8], &'a [u8])>;

/// Reads a `*.userdb.txt` snapshot. A repeated key keeps its last line.
pub fn read_text(path: &Path) -> Result<Snapshot, Error> {
    let data = load(path)?;
    let comments_until = comment_end(&data);
    let parsed: Vec<(Run, Meta)> = chunks(&data, rayon::current_num_threads() * 4)
        .into_par_iter()
        .map(|(base, chunk)| {
            let mut run = Run::with_capacity(chunk.len() / 2, chunk.len() / 40);
            let mut meta = Meta::new();
            for_each_line(chunk, base, |at, line| {
                if line[0] == b'#' && at <= comments_until {
                    if let Some(rest) = line.strip_prefix(b"#@") {
                        let mut it = rest.split(|&b| b == b'\t');
                        if let (Some(k), Some(v), None) = (it.next(), it.next(), it.next()) {
                            meta.push((k, v));
                        }
                    }
                    return Ok(());
                }
                let (code, Some(text), packed) = fields(line) else {
                    return Ok(());
                };
                if code.is_empty() || text.is_empty() {
                    return Ok(());
                }
                // a buggy old version wrote keys without the trailing space
                let glue: &[u8] = if code.ends_with(b" ") { b"\t" } else { b" \t" };
                let mut v = Value::default();
                v.unpack(packed.unwrap_or_default());
                run.push(&[code, glue, text], (at as u64) << 8 | 1, v)
            })?;
            run.ensure_sorted();
            Ok((run, meta))
        })
        .collect::<Result<_, Error>>()?;
    let mut meta = BTreeMap::new();
    let mut runs = Vec::with_capacity(parsed.len());
    for (run, m) in parsed {
        runs.push(run);
        meta.extend(m);
    }
    let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Ok(Snapshot {
        meta: meta
            .into_iter()
            .map(|(k, v)| (lossy(k), lossy(v)))
            .collect(),
        entries: merge_runs(runs)?,
    })
}

/// Reads an import table (`text <tab> code [<tab> commits]`), in file order and
/// with repeats, because librime imports line by line: apply
/// [`import_value`](crate::import_value) to each in turn. Keys are `"code \ttext"`.
pub fn read_table_export(path: &Path) -> Result<Vec<(Vec<u8>, Value)>, Error> {
    let data = load(path)?;
    let comments_until = comment_end(&data);
    let mut out = Vec::new();
    for_each_line(&data, 0, |at, line| {
        if line[0] == b'#' && at <= comments_until {
            return Ok::<(), Error>(());
        }
        let (text, Some(code), commits) = fields(line) else {
            return Ok(());
        };
        if text.is_empty() || code.is_empty() {
            return Ok(());
        }
        let mut v = Value::default();
        if let Some(c) = commits.filter(|c| !c.is_empty()).and_then(value::stoi) {
            v.commits = c;
            v.dee = f64::from(c.wrapping_add(1)) / 1e8;
        }
        out.push(([trim(code), b" \t", text].concat(), v.as_stored()));
        Ok(())
    })?;
    Ok(out)
}

/// `key` as `(code, text)` if it has the shape librime writes out.
fn split_key(key: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut it = key.split(|&b| b == b'\t');
    match (it.next(), it.next(), it.next()) {
        (Some(code), Some(text), None) if !code.is_empty() && !text.is_empty() => {
            Some((code, text))
        }
        _ => None,
    }
}

/// Writes next to `path` and renames over it, so a crash never leaves half a file.
fn replace_file(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    let mut temp: OsString = path.into();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let result = (|| {
        let mut out = BufWriter::with_capacity(1 << 20, File::create(&temp)?);
        write(&mut out)?;
        let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        // best effort: the original error is the one worth reporting
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_header(
    out: &mut impl Write,
    description: &str,
    meta: &[(String, String)],
) -> io::Result<()> {
    out.write_all(description.as_bytes())?;
    out.write_all(EOL)?;
    for (k, v) in meta {
        out.write_all(&[b"#@", k.as_bytes(), b"\t", v.as_bytes()].concat())?;
        out.write_all(EOL)?;
    }
    Ok(())
}

/// Writes a snapshot exactly as librime's backup does. Pass entries in key
/// order; keys that are not `code <tab> text` are left out.
pub fn write_text<'a>(
    path: &Path,
    meta: &[(String, String)],
    it: impl Iterator<Item = (&'a [u8], Value)>,
) -> io::Result<()> {
    replace_file(path, |out| {
        write_header(out, "# Rime user dictionary", meta)?;
        let mut line = Vec::with_capacity(128);
        for (key, v) in it {
            if split_key(key).is_none() {
                continue;
            }
            line.clear();
            line.extend_from_slice(key);
            line.push(b'\t');
            v.format_into(&mut line);
            line.extend_from_slice(EOL);
            out.write_all(&line)?;
        }
        Ok(())
    })
}

/// Writes the export table (`text <tab> code <tab> commits`) without deleted
/// entries. librime puts the dictionary's metadata lines on top; pass them to
/// match it. Returns the number of entries written.
pub fn write_table_export<'a>(
    path: &Path,
    meta: &[(String, String)],
    it: impl Iterator<Item = (&'a [u8], Value)>,
) -> io::Result<usize> {
    let mut count = 0;
    replace_file(path, |out| {
        write_header(out, "# Rime user dictionary export", meta)?;
        for (key, v) in it {
            let Some((code, text)) = split_key(key) else {
                continue;
            };
            if v.commits < 0 {
                continue;
            }
            out.write_all(&[text, b"\t", trim(code), b"\t"].concat())?;
            write!(out, "{}", v.commits)?;
            out.write_all(EOL)?;
            count += 1;
        }
        Ok(())
    })?;
    Ok(count)
}
