// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Compiles the dictionaries of several schemas at once: lever/compile_unit.cc and dict/dict_compiler.cc.
//!
//! librime runs one unit per schema and lines up those that write the same file, so that each of them reads and
//! checks all sources again. Here the work is divided by file: a dictionary shared by several schemas is read and
//! compiled once, then their spelling indexes are built side by side, and a word list shared by several
//! dictionaries is read once. What remains on disk is the same.
use crate::Deployer;
use crate::header::{dict_header, strings};
use compact_str::CompactString;
use rayon::prelude::*;
use rime_config::Config;
use rime_dict::algebra::{Projection, Script};
use rime_dict::blob::replace_file;
use rime_dict::hash::fingerprint;
use rime_dict::prism::Prism;
use rime_dict::source::{self, DictHeader, SourceTexts, Vocabulary, text_of};
use rime_dict::table::{ReverseDb, Table};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// What the `translator` section of a schema asks for.
pub(crate) struct Unit {
    pub schema: String,
    dict: String,
    prism: String,
    packs: Vec<String>,
    algebra: Vec<String>,
}

impl Unit {
    /// `None` when the schema needs no dictionary; an error when it names one without a name.
    pub fn new(schema: &str, config: &Config) -> Result<Option<Unit>, String> {
        let Some(dict) = config.get_string("translator/dictionary") else { return Ok(None) };
        if dict.is_empty() {
            return Err(format!("Error creating dictionary '' of schema '{schema}'."));
        }
        // An entry that is no text disables all of them, which is what an empty formula does as well.
        let algebra = config.get_list("speller/algebra").unwrap_or_default();
        Ok(Some(Unit {
            schema: schema.to_string(),
            prism: config.get_string("translator/prism").unwrap_or_else(|| dict.clone()),
            packs: strings(&config.get_item("translator/packs")),
            algebra: algebra.iter().map(|f| f.as_str().unwrap_or_default().to_string()).collect(),
            dict,
        }))
    }
}

/// Everything that is made from one dictionary.
#[derive(Default)]
struct Work<'u> {
    dict: &'u str,
    /// The spelling indexes, each for the unit with this number.
    prisms: Vec<(usize, &'u Unit)>,
    packs: Vec<&'u str>,
}

type Outcome = Result<(), String>;

/// Brings the dictionaries of all units up to date. The result has one entry per unit.
pub(crate) fn compile(deployer: &Deployer, units: &[Unit]) -> Vec<Outcome> {
    let mut works: Vec<Work> = Vec::new();
    for unit in units {
        if !works.iter().any(|w| w.dict == unit.dict) {
            works.push(Work { dict: &unit.dict, ..Default::default() });
        }
    }
    // When several units write the same file, what the last of them writes remains.
    let mut taken: HashSet<(&str, bool)> = works.iter().map(|w| (w.dict, false)).collect();
    for (i, unit) in units.iter().enumerate().rev() {
        let Some(work) = works.iter_mut().find(|w| w.dict == unit.dict) else { continue };
        if taken.insert((&unit.prism, true)) {
            work.prisms.push((i, unit));
        }
        work.packs.extend(unit.packs.iter().map(String::as_str).filter(|p| taken.insert((p, false))));
    }

    // Threads of their own: a task of rayon's that waits for others may pick up another dictionary meanwhile.
    let compiler = Compiler { deployer, dicts: Default::default(), vocabularies: Default::default() };
    let results: Vec<OnceLock<Outcomes>> = works.iter().map(|_| OnceLock::new()).collect();
    let next = AtomicUsize::new(0);
    let run = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some((work, result)) = works.get(i).zip(results.get(i)) else { return };
            if let Ok(outcome) = catch_unwind(AssertUnwindSafe(|| compiler.run(work))) {
                let _ = result.set(outcome);
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 1..works.len().min(MAX_CONCURRENCY) {
            // without another thread the work is done here
            let _ = std::thread::Builder::new().name("compile".to_string()).spawn_scoped(s, run);
        }
        run();
    });

    let mut outcomes: Vec<Outcome> = units.iter().map(|_| Ok(())).collect();
    for (work, result) in works.iter().zip(results) {
        let (table, prisms) = result.into_inner().unwrap_or_else(|| (Err("the compiler has panicked".into()), vec![]));
        for (i, prism) in prisms {
            outcomes[i] = prism;
        }
        if let Err(e) = table {
            for (_, outcome) in units.iter().zip(&mut outcomes).filter(|(u, _)| u.dict == work.dict) {
                *outcome = Err(e.clone());
            }
        }
    }
    outcomes
}

/// Dictionaries compiled at the same time. Their loops share one pool of threads anyway.
const MAX_CONCURRENCY: usize = 8;

type Shared<T> = Result<Arc<T>, String>;
/// Files that several dictionaries use are read once: the first who needs one reads it, others wait.
///
/// Reading is spread over the thread pool, so a thread of the pool must not ask here: while it waits for its part it
/// may take up a task that asks for the same file.
type Cache<T> = Mutex<HashMap<PathBuf, Arc<OnceLock<Shared<T>>>>>;

struct Compiler<'d> {
    deployer: &'d Deployer,
    dicts: Cache<String>,
    vocabularies: Cache<Vocabulary>,
}

/// The files a table is made from.
struct Sources {
    header: DictHeader,
    texts: SourceTexts,
    fingerprint: u64,
}

type Syllables = Arc<Vec<CompactString>>;

/// What is kept of an existing table. The file itself is closed, so that it can be replaced.
struct OldTable {
    print: u64,
    /// The reverse table belongs to it.
    has_reverse: bool,
    syllables: Syllables,
}

/// The outcome of the table, and those of the spelling indexes by the number of the unit.
type Outcomes = (Outcome, Vec<(usize, Outcome)>);

/// What is known about a spelling index before its dictionary has been read.
struct Spelling {
    file: String,
    algebra: u64,
    /// Fingerprints of the existing file.
    old: Option<[u64; 2]>,
    /// The rules, if the existing file has been made with others.
    projection: Option<Result<Projection, String>>,
}

impl Compiler<'_> {
    /// A source file from the user's folder or the shared one; `None` when there is none.
    fn read<T>(&self, cache: &Cache<T>, name: &str, make: impl Fn(String) -> T) -> Option<Shared<T>> {
        let path = self.deployer.source_file(name)?;
        let slot = cache.lock().unwrap_or_else(PoisonError::into_inner).entry(path.clone()).or_default().clone();
        let read = || match std::fs::read(&path) {
            Ok(bytes) => Ok(Arc::new(make(text_of(bytes)))),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        };
        Some(slot.get_or_init(read).clone())
    }
    fn dict(&self, name: &str) -> Option<Shared<String>> {
        self.read(&self.dicts, &format!("{name}.dict.yaml"), |text| text)
    }

    /// `None` when there is no source file. The fingerprint covers `seed` and the contents of all files.
    fn sources(&self, dict: &str, seed: u64) -> Result<Option<Sources>, String> {
        let Some(main) = self.dict(dict) else { return Ok(None) };
        let main = main?;
        let (header, _) = dict_header(&main)
            .filter(|(h, _)| !h.name.is_empty())
            .ok_or_else(|| format!("failed to load settings from '{dict}.dict.yaml'."))?;
        // The list of tables begins with the name in the header, which need not be that of the file.
        let mut names = vec![&header.name];
        names.extend(header.import_tables.iter().filter(|t| **t != header.name));
        let read = |name: &str| {
            self.dict(name).unwrap_or_else(|| Err(format!("source file '{name}.dict.yaml' does not exist.")))
        };
        let (dicts, vocabulary) = std::thread::scope(|s| {
            let vocabulary = s.spawn(|| {
                let name = header.use_preset_vocabulary.then(|| header.vocabulary_name())?;
                self.read(&self.vocabularies, &format!("{name}.txt"), Vocabulary::new)
            });
            let more: Vec<_> = names[1..].iter().map(|n| s.spawn(move || read(n))).collect();
            let mut dicts = vec![read(names[0])];
            dicts.extend(more.into_iter().map(|t| t.join().unwrap_or_else(|_| Err("reading a dictionary failed.".into()))));
            (dicts, vocabulary.join().unwrap_or_else(|_| Some(Err("reading the vocabulary failed.".into()))))
        });
        let dicts = dicts.into_iter().collect::<Result<Vec<_>, _>>()?;
        let vocabulary = vocabulary.transpose()?;
        let print = dicts.iter().map(|d| d.as_str()).chain(vocabulary.iter().map(|v| v.text()));
        let print = print.fold(seed ^ 0x5752_0001, |h, t| fingerprint(h, t.as_bytes()));
        Ok(Some(Sources { header, texts: SourceTexts { dicts, vocabulary }, fingerprint: print }))
    }

    fn deployed<T>(&self, file: &str, open: impl Fn(&Path) -> Option<T>) -> Option<T> {
        open(&self.deployer.deployed_file(file)?)
    }

    fn write(&self, file: &str, contents: &[u8]) -> Outcome {
        replace_file(&self.deployer.dirs.staging.join(file), contents).map_err(|e| format!("error writing {file}: {e}"))
    }

    fn collect<'t>(
        &self,
        s: &'t Sources,
        fixed: Option<&[CompactString]>,
        on_syllables: source::OnSyllables,
    ) -> source::Collected<'t> {
        source::collect(&s.header, &s.texts, &dict_header, fixed, on_syllables, &|m| self.deployer.log(m))
    }

    fn run(&self, work: &Work) -> Outcomes {
        let (publish, published) = std::sync::mpsc::channel::<(Syllables, u64)>();
        // Threads of their own again, so that whoever makes the table is not held up by the rest.
        std::thread::scope(|s| {
            let rest = s.spawn(move || {
                // compiling the rules takes a while and needs nothing from the dictionary
                let spellings: Vec<_> = work.prisms.par_iter().map(|p| self.spelling(p.1)).collect();
                // nothing comes when there is no dictionary
                let Ok((syllables, print)) = published.recv() else { return Vec::new() };
                let prisms = work.prisms.par_iter().zip(&spellings);
                let prisms: Vec<_> = prisms.map(|((i, unit), p)| (*i, self.prism(p, unit, &syllables, print))).collect();
                for pack in &work.packs {
                    // packs are optional
                    if let Err(e) = self.pack(pack, &syllables, print) {
                        self.deployer.log(e);
                    }
                }
                prisms
            });
            let table = self.table(work.dict, move |syllables, print| _ = publish.send((syllables, print)));
            (table, rest.join().unwrap_or_default())
        })
    }

    /// Brings a table and its reverse table up to date. `publish` gets the syllables as soon as they are known, and the
    /// fingerprint that goes with them.
    fn table(&self, dict: &str, publish: impl Fn(Syllables, u64) + Sync) -> Outcome {
        let (sources, old) = std::thread::scope(|s| {
            let old = s.spawn(|| self.old_table(dict));
            (self.sources(dict, 0), old.join().unwrap_or_default())
        });
        let sources = match (sources?, old) {
            (Some(s), Some(old)) if old.print == s.fingerprint && old.has_reverse => {
                publish(old.syllables, old.print);
                return Ok(());
            }
            (Some(s), _) => s,
            (None, Some(old)) => {
                publish(old.syllables, old.print);
                return Ok(());
            }
            (None, None) => return Err(format!("neither {dict}.dict.yaml nor {dict}.table.bin exists.")),
        };
        let print = sources.fingerprint;
        let c = self.collect(&sources, None, &|syllables| publish(syllables.clone(), print));
        std::thread::scope(|s| {
            let reverse = s.spawn(|| {
                let bytes = ReverseDb::build(&c, sources.header.encoder.as_ref(), print);
                self.write(&format!("{dict}.reverse.bin"), &bytes)
            });
            let bytes = Table::build(&c, sources.header.sort == "original", print);
            let table = self.write(&format!("{dict}.table.bin"), &bytes);
            table.and(reverse.join().unwrap_or_else(|_| Err("the reverse table was not made".to_string())))
        })
    }

    fn old_table(&self, dict: &str) -> Option<OldTable> {
        let (table, reverse) = rayon::join(
            || self.deployed(&format!("{dict}.table.bin"), Table::open),
            || self.deployed(&format!("{dict}.reverse.bin"), ReverseDb::open).map(|r| r.fingerprint()),
        );
        let table = table?;
        Some(OldTable {
            print: table.fingerprint(),
            has_reverse: reverse == Some(table.fingerprint()),
            syllables: Arc::new(table.syllables().map(CompactString::from).collect()),
        })
    }

    fn spelling(&self, unit: &Unit) -> Spelling {
        let file = format!("{}.prism.bin", unit.prism);
        let algebra = unit.algebra.iter().fold(1, |h, f| fingerprint(h, f.as_bytes()));
        let old = self.deployed(&file, Prism::open).map(|p| p.fingerprints());
        let changed = old.is_none_or(|o| o[1] != algebra);
        let projection = (changed && !unit.algebra.is_empty()).then(|| Projection::load(unit.algebra.iter().map(String::as_str)));
        Spelling { file, algebra, old, projection }
    }

    fn prism(&self, p: &Spelling, unit: &Unit, syllables: &[CompactString], print: u64) -> Outcome {
        let prints = [print, p.algebra];
        if p.old == Some(prints) {
            return Ok(());
        }
        if syllables.is_empty() {
            return Err(format!("dictionary '{}' has no codes.", unit.dict));
        }
        let again;
        let projection = match &p.projection {
            None if unit.algebra.is_empty() => {
                let bytes = Prism::of_syllables(syllables, prints);
                let r = self.write(&p.file, &bytes);
                return r;
            }
            None => {
                again = Projection::load(unit.algebra.iter().map(String::as_str));
                &again
            }
            Some(p) => p,
        };
        let mut script = Script::from_syllables(syllables.iter().map(|s| s.as_str()));
        match projection {
            Ok(p) => _ = p.apply_script(&mut script),
            Err(e) => self.deployer.log(e),
        }
        self.write(&p.file, &Prism::build(&script, prints))
    }

    fn pack(&self, pack: &str, syllables: &[CompactString], print: u64) -> Outcome {
        let file = format!("{pack}.table.bin");
        let old = self.deployed(&file, Table::open).map(|t| t.fingerprint());
        let Some(s) = self.sources(pack, print)? else {
            return match old {
                Some(_) => Ok(()),
                None => Err(format!("neither pack source file '{pack}.dict.yaml' nor a prebuilt table exists")),
            };
        };
        if old == Some(s.fingerprint) {
            return Ok(());
        }
        let c = self.collect(&s, Some(syllables), &|_| ());
        self.write(&file, &Table::build(&c, s.header.sort == "original", s.fingerprint))
    }
}

