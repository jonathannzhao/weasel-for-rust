// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of dict/dict_compiler: turns `<name>.dict.yaml` into table, reverse and prism files,
//! and only when their sources have changed.
use crate::algebra::{Projection, Script};
use crate::blob::replace_file;
use crate::hash::fingerprint;
use crate::prism::Prism;
use crate::source::{self, HeaderParser, SourceTexts, Vocabulary};
use crate::table::{ReverseDb, Table};
use compact_str::CompactString;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where files are, and how to read what other parts of the system own.
pub struct CompileEnv<'a> {
    /// Finds a source file by name.
    pub source: &'a (dyn Fn(&str) -> Option<PathBuf> + Sync),
    /// Finds an existing compiled file by name.
    pub deployed: &'a (dyn Fn(&str) -> Option<PathBuf> + Sync),
    pub target_dir: &'a Path,
    pub parse_header: HeaderParser<'a>,
    pub log: &'a (dyn Fn(String) + Sync),
}
pub struct CompileRequest<'a> {
    pub dict: &'a str,
    pub prism: &'a str,
    pub packs: &'a [String],
    /// `speller/algebra` of the schema.
    pub algebra: &'a [String],
    pub force: bool,
}

fn read_text(path: &Path) -> Result<String, String> {
    let b = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

struct Loaded {
    header: source::DictHeader,
    texts: SourceTexts,
    fingerprint: u64,
}

fn load_sources(env: &CompileEnv, name: &str, seed: u64) -> Result<Option<Loaded>, String> {
    let Some(path) = (env.source)(&format!("{name}.dict.yaml")) else { return Ok(None) };
    let main = read_text(&path)?;
    let (header, _) = (env.parse_header)(&main)
        .filter(|(h, _)| !h.name.is_empty() && !h.version.is_empty())
        .ok_or_else(|| format!("failed to load settings from '{}'.", path.display()))?;
    let mut dicts = Vec::new();
    // the list of tables starts with the dictionary's own name as given in its header
    if header.name == name {
        dicts.push(main);
    } else {
        let p = (env.source)(&format!("{}.dict.yaml", header.name))
            .ok_or_else(|| format!("source file '{}.dict.yaml' does not exist.", header.name))?;
        dicts.push(read_text(&p)?);
    }
    for t in header.import_tables.iter().filter(|t| **t != header.name) {
        let p = (env.source)(&format!("{t}.dict.yaml"))
            .ok_or_else(|| format!("source file '{t}.dict.yaml' does not exist."))?;
        dicts.push(read_text(&p)?);
    }
    let vocabulary = match header.use_preset_vocabulary {
        true => (env.source)(&format!("{}.txt", header.vocabulary_name())).map(|p| read_text(&p)).transpose()?,
        false => None,
    };
    let print = dicts.iter().chain(&vocabulary).fold(seed ^ 0x5752_0001, |h, t| fingerprint(h, t.as_bytes()));
    let texts = SourceTexts { dicts: dicts.into_iter().map(Arc::new).collect(), vocabulary: vocabulary.map(|v| Arc::new(Vocabulary::new(v))) };
    Ok(Some(Loaded { header, texts, fingerprint: print }))
}

/// Returns whether anything had to be rebuilt.
pub fn compile(env: &CompileEnv, req: &CompileRequest) -> Result<bool, String> {
    let deployed_table = |name: &str| (env.deployed)(&format!("{name}.table.bin")).and_then(|p| Table::open(&p));
    let deployed_reverse = |name: &str| (env.deployed)(&format!("{name}.reverse.bin")).and_then(|p| ReverseDb::open(&p));
    let sources = load_sources(env, req.dict, 0)?;
    let mut table = deployed_table(req.dict);
    let mut syllables: Option<Vec<CompactString>> = None;
    let mut changed = false;
    let print = match (&sources, &table) {
        (Some(s), _) => s.fingerprint,
        (None, Some(t)) => t.fingerprint(),
        (None, None) => return Err(format!("neither {0}.dict.yaml nor {0}.table.bin exists.", req.dict)),
    };
    if let Some(s) = &sources {
        let fresh = !req.force
            && table.as_ref().is_some_and(|t| t.fingerprint() == print)
            && deployed_reverse(req.dict).is_some_and(|r| r.fingerprint() == print);
        if !fresh {
            table = None; // unmap the old file before it is replaced
            let c = source::collect(&s.header, &s.texts, env.parse_header, None, &|_| (), env.log);
            let (t, r) = rayon::join(
                || replace_file(&env.target_dir.join(format!("{}.table.bin", req.dict)), &Table::build(&c, s.header.sort == "original", print)),
                || replace_file(&env.target_dir.join(format!("{}.reverse.bin", req.dict)), &ReverseDb::build(&c, s.header.encoder.as_ref(), print)),
            );
            t.and(r).map_err(|e| format!("error writing dictionary '{}': {e}", req.dict))?;
            syllables = Some(c.syllables.to_vec());
            changed = true;
        }
    }
    let syllables = match (syllables, &table) {
        (Some(s), _) => s,
        (None, Some(t)) => t.syllables().map(CompactString::from).collect(),
        (None, None) => unreachable!("either rebuilt or reused"),
    };

    let algebra_print = req.algebra.iter().fold(1, |h, f| fingerprint(h, f.as_bytes()));
    let prism_print = [print, algebra_print];
    let old = (env.deployed)(&format!("{}.prism.bin", req.prism)).and_then(|p| Prism::open(&p));
    if req.force || old.is_none_or(|p| p.fingerprints() != prism_print) {
        let mut script = Script::from_syllables(syllables.iter().map(|s| s.as_str()));
        if !req.algebra.is_empty() {
            match Projection::load(req.algebra.iter().map(|s| s.as_str())) {
                Ok(p) => _ = p.apply_script(&mut script),
                Err(e) => (env.log)(e),
            }
        }
        replace_file(&env.target_dir.join(format!("{}.prism.bin", req.prism)), &Prism::build(&script, prism_print))
            .map_err(|e| format!("error writing prism '{}': {e}", req.prism))?;
        changed = true;
    }

    let packs: Vec<Result<bool, String>> = req
        .packs
        .par_iter()
        .map(|pack| {
            let Some(s) = load_sources(env, pack, print)? else {
                if deployed_table(pack).is_none() {
                    (env.log)(format!("neither pack source file '{pack}.dict.yaml' nor a prebuilt table exists"));
                }
                return Ok(false);
            };
            if !req.force && deployed_table(pack).is_some_and(|t| t.fingerprint() == s.fingerprint) {
                return Ok(false);
            }
            let c = source::collect(&s.header, &s.texts, env.parse_header, Some(&syllables), &|_| (), env.log);
            let b = Table::build(&c, s.header.sort == "original", s.fingerprint);
            replace_file(&env.target_dir.join(format!("{pack}.table.bin")), &b).map_err(|e| e.to_string())?;
            Ok(true)
        })
        .collect();
    for p in packs {
        match p {
            Ok(c) => changed |= c,
            // packs are optional
            Err(e) => (env.log)(e),
        }
    }
    Ok(changed)
}
