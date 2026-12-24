// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of dict/dict_settings, dict/entry_collector and dict/preset_vocabulary: reads
//! `*.dict.yaml` files, gives codes to phrases that have none, adds the preset vocabulary.
//!
//! The files are cut into pieces that threads work on side by side; what has to happen in the order of the
//! lines (which of two equal entries counts) is a short pass over numbers in between.
use crate::encoder::{DFS_LIMIT, EncoderSettings, MAX_PHRASE_LENGTH, TableEncoder};
use crate::hash::{FxHashMap, FxHashSet, hash_bytes};
use crate::parallel::{sort_parts, starts};
use compact_str::CompactString;
use rayon::prelude::*;
use smallvec::SmallVec;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::thread::Scope;

/// The YAML header of a dictionary file.
#[derive(Clone, Debug, Default)]
pub struct DictHeader {
    pub name: String,
    pub version: String,
    pub sort: String,
    /// `use_preset_vocabulary: true` or a `vocabulary` name was given.
    pub use_preset_vocabulary: bool,
    pub vocabulary: String,
    pub max_phrase_length: i32,
    pub min_phrase_weight: f64,
    pub import_tables: Vec<String>,
    /// `None` means the default: text, code, weight.
    pub columns: Option<Vec<String>>,
    /// Present when `encoder/rules` is a list.
    pub encoder: Option<EncoderSettings>,
}
impl DictHeader {
    fn column(&self, label: &str) -> Option<usize> {
        match &self.columns {
            None => ["text", "code", "weight"].iter().position(|c| *c == label),
            Some(c) => c.iter().position(|c| c == label),
        }
    }
    pub fn vocabulary_name(&self) -> &str {
        if self.vocabulary.is_empty() { "essay" } else { &self.vocabulary }
    }
}
/// Parses the header of a dictionary file; also returns where the table begins.
pub type HeaderParser<'a> = &'a (dyn Fn(&str) -> Option<(DictHeader, usize)> + Sync);

pub struct Entry<'a> {
    pub text: &'a str,
    /// Its code is in the same [`Part`].
    pub code_at: u32,
    pub code_len: u32,
    pub weight: f64,
    /// Order of collection. Entries from the preset vocabulary come last, sorted by text.
    pub seq: u64,
}
/// Phrases that had to be encoded come after all entries with a code.
const QUEUE: u64 = 1 << 40;
const PRESET: u64 = 1 << 62;
impl Entry<'_> {
    pub fn cmp_seq(&self, o: &Self) -> std::cmp::Ordering {
        if self.seq & o.seq & PRESET != 0 {
            return self.text.cmp(o.text).then(self.seq.cmp(&o.seq));
        }
        self.seq.cmp(&o.seq)
    }
}

/// What one thread has collected.
#[derive(Default)]
pub struct Part<'a> {
    pub codes: Vec<u32>,
    pub entries: Vec<Entry<'a>>,
}
impl<'a> Part<'a> {
    #[inline]
    pub fn code(&self, e: &Entry) -> &[u32] {
        &self.codes[e.code_at as usize..(e.code_at + e.code_len) as usize]
    }
    fn push(&mut self, text: &'a str, code: &[u32], weight: f64, seq: u64) {
        let code_at = self.codes.len() as u32;
        self.codes.extend_from_slice(code);
        self.entries.push(Entry { text, code_at, code_len: code.len() as u32, weight, seq });
    }
}

#[derive(Default)]
pub struct Collected<'a> {
    /// Sorted bytewise; a syllable's id is its position.
    pub syllables: Arc<Vec<CompactString>>,
    pub parts: Vec<Part<'a>>,
    pub stems: Vec<(&'a str, BTreeSet<&'a str>)>,
}
impl Collected<'_> {
    pub fn len(&self) -> usize {
        self.parts.iter().map(|p| p.entries.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// `std::stod`: the longest numeric prefix.
pub fn stod(s: &str) -> Option<f64> {
    let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let b = s.as_bytes();
    if !b.is_empty() && b.len() <= 15 && b.iter().all(|c| c.is_ascii_digit()) {
        return Some(b.iter().fold(0u64, |n, c| n * 10 + (c - b'0') as u64) as f64);
    }
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
        }
        i
    };
    let from = matches!(b.first(), Some(b'+' | b'-')) as usize;
    let int = digits(from);
    let mut end = int;
    if b.get(int) == Some(&b'.') {
        end = digits(int + 1);
        if end == int + 1 && int == from {
            return None;
        }
    } else if int == from {
        return None;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let k = end + 1 + matches!(b.get(end + 1), Some(b'+' | b'-')) as usize;
        let e = digits(k);
        if e > k {
            end = e;
        }
    }
    s[..end].parse().ok()
}

// ---- lines ----
fn trim_right(s: &str) -> &str {
    let b = s.as_bytes();
    let mut n = b.len();
    while n > 0 && matches!(b[n - 1], b' ' | b'\t' | b'\r' | b'\n' | b'\x0b' | b'\x0c') {
        n -= 1;
    }
    &s[..n]
}

/// Cuts at line ends into pieces of similar size, each with its offset.
fn pieces(text: &str) -> Vec<(usize, &str)> {
    let count = rayon::current_num_threads() * 3;
    let (mut out, mut at) = (Vec::with_capacity(count + 1), 0);
    let step = (text.len() / count).max(1 << 16);
    while at < text.len() {
        let want = (at + step).min(text.len());
        let end = memchr::memchr(b'\n', &text.as_bytes()[want..]).map_or(text.len(), |i| want + i + 1);
        out.push((at, &text[at..end]));
        at = end;
    }
    out
}

/// Where the line "# no comment" ends; comments are recognized only before it.
fn comment_limit(text: &str) -> usize {
    let needle = "# no comment";
    for i in memchr::memmem::find_iter(text.as_bytes(), needle) {
        let line_end = text[i..].find('\n').map_or(text.len(), |e| i + e);
        let at_start = i == 0 || text.as_bytes()[i - 1] == b'\n';
        if at_start && trim_right(&text[i..line_end]) == needle {
            return i;
        }
    }
    usize::MAX
}

/// Calls `f` with every line of a piece that is not empty and no comment.
fn for_lines<'a>((mut at, piece): (usize, &'a str), comments_until: usize, mut f: impl FnMut(&'a str)) {
    for raw in piece.split_inclusive('\n') {
        let line = trim_right(raw);
        // the "# no comment" line itself still is a comment
        if !line.is_empty() && !(line.as_bytes()[0] == b'#' && at <= comments_until) {
            f(line);
        }
        at += raw.len();
    }
}

// ---- names of syllables ----
const NONE: u32 = u32::MAX;

/// Names in several lists, and the number of each in the alphabetical order of all.
struct Ranking<'n> {
    names: Vec<&'n str>,
    ids: Vec<AtomicU32>,
    first: Vec<usize>,
}
impl Ranking<'_> {
    #[inline]
    fn id(&self, list: usize, i: u32) -> u32 {
        self.ids[self.first[list] + i as usize].load(Relaxed)
    }
}

/// Makes numbers of names that are ordered like the names. Most dictionaries use few different letters, so that the
/// whole name fits.
struct NameKeys {
    /// The place among the bytes that occur, from 1.
    place: [u8; 256],
    bits: u32,
    count: usize,
}
impl NameKeys {
    fn new(lists: &[Vec<&str>]) -> NameKeys {
        let used = |names: &Vec<&str>| {
            let mut used = [false; 256];
            names.iter().flat_map(|n| n.bytes()).for_each(|b| used[b as usize] = true);
            used
        };
        let used = lists.par_iter().map(used).reduce(|| [false; 256], |a, b| std::array::from_fn(|i| a[i] | b[i]));
        // there are bytes that never occur in UTF-8, so this ends below 256
        let mut count = 0;
        let place = used.map(|used| {
            count += used as u8;
            if used { count } else { 0 }
        });
        let bits = (8 - count.leading_zeros()).max(1);
        NameKeys { place, bits, count: (63 / bits) as usize }
    }
    /// The lowest bit says that the name is longer than what the number tells.
    fn key(&self, name: &str) -> u64 {
        let head = &name.as_bytes()[..name.len().min(self.count)];
        let key = head.iter().fold(0, |k, b| k << self.bits | self.place[*b as usize] as u64);
        key << (self.bits as usize * (self.count - head.len())) << 1 | (name.len() > self.count) as u64
    }
}

/// With `fixed` the numbers are those of its names, and [`NONE`] for others.
fn rank<'n>(lists: &[Vec<&'n str>], fixed: Option<&[CompactString]>) -> Ranking<'n> {
    let (first, total) = starts(lists.iter().map(Vec::len));
    let ids: Vec<AtomicU32> = (0..total).map(|_| AtomicU32::new(NONE)).collect();
    if let Some(fixed) = fixed {
        lists.par_iter().zip(&first).for_each(|(names, first)| {
            for (n, id) in names.iter().zip(&ids[*first..]) {
                if let Ok(i) = fixed.binary_search_by(|f| f.as_str().cmp(n)) {
                    id.store(i as u32, Relaxed);
                }
            }
        });
        return Ranking { names: Vec::new(), ids, first };
    }
    let keys = NameKeys::new(lists);
    // (key, list, position in the list)
    type Item = (u64, u32, u32);
    let name = |x: &Item| lists[x.1 as usize][x.2 as usize];
    let key = |list: usize, i: usize| keys.key(lists[list][i]);
    let item = |list: usize, i: usize| (key(list, i), list as u32, i as u32);
    let mut sorted = sort_parts(lists.iter().map(Vec::len), |list, i| Some(key(list, i)), item, |x| x.0);
    let is_long = |x: &Item| x.0 & 1 != 0;
    sorted.pieces_mut().into_par_iter().for_each(|piece| {
        for same in piece.chunk_by_mut(|a, b| a.0 == b.0).filter(|s| s.len() > 1 && is_long(&s[0])) {
            same.sort_unstable_by(|a, b| name(a).cmp(name(b)));
        }
    });
    let sorted = sorted.pieces();
    let is_new = |piece: &[Item], i: usize| {
        i == 0 || piece[i - 1].0 != piece[i].0 || is_long(&piece[i]) && name(&piece[i - 1]) != name(&piece[i])
    };
    let counts: Vec<usize> = sorted.par_iter().map(|p| (0..p.len()).filter(|&i| is_new(p, i)).count()).collect();
    let (before, _) = starts(counts);
    let names: Vec<Vec<&str>> = sorted
        .par_iter()
        .zip(before)
        .map(|(piece, before)| {
            let mut names: Vec<&str> = Vec::with_capacity(piece.len());
            for (i, item) in piece.iter().enumerate() {
                if is_new(piece, i) {
                    names.push(name(item));
                }
                ids[first[item.1 as usize] + item.2 as usize].store((before + names.len()) as u32 - 1, Relaxed);
            }
            names
        })
        .collect();
    Ranking { names: names.concat(), ids, first }
}

// ---- words of the dictionary ----
/// Words are dealt by their hash to this many tables. Threads fill them side by side, and each fits into the
/// processor's cache.
const SHARDS: usize = 32;
fn shard_of(hash: u64) -> usize {
    (hash >> (64 - SHARDS.ilog2())) as usize
}

#[derive(Default)]
struct Shard<'a> {
    /// (some bits of the hash, number + 1)
    slots: Vec<(u32, u32)>,
    texts: Vec<&'a str>,
    /// By word: the weight in the preset vocabulary as bits, 0 for a word that is not there.
    preset: Vec<AtomicU64>,
    /// By word: the first of its codes of one syllable. They are chained in the order of the lines.
    first: Vec<u32>,
    /// (syllable, weight, next)
    encodings: Vec<(u32, f64, u32)>,
    /// What encoders get to see of these codes, for words of one character and for longer ones.
    readings: Vec<u32>,
    chars: Vec<(char, (u32, u32))>,
    long: Vec<(&'a str, (u32, u32))>,
}
impl<'a> Shard<'a> {
    fn new(capacity: usize) -> Shard<'a> {
        let slots = vec![(0, 0); (capacity * 2).next_power_of_two().max(2)];
        Shard { slots, texts: Vec::with_capacity(capacity), ..Default::default() }
    }
    /// The number, or the free slot.
    #[inline]
    fn probe(&self, hash: u64, text: &str) -> Result<u32, usize> {
        let mask = self.slots.len() - 1;
        let mut s = hash as usize & mask;
        loop {
            let (tag, id) = self.slots[s];
            if id == 0 {
                return Err(s);
            }
            if tag == (hash >> 32) as u32 && self.texts[id as usize - 1] == text {
                return Ok(id - 1);
            }
            s = (s + 1) & mask;
        }
    }
    fn insert(&mut self, hash: u64, text: &'a str) -> u32 {
        self.probe(hash, text).unwrap_or_else(|free| {
            self.texts.push(text);
            self.slots[free] = ((hash >> 32) as u32, self.texts.len() as u32);
            self.texts.len() as u32 - 1
        })
    }
    fn encodings_of(&self, word: u32) -> impl Iterator<Item = (u32, f64)> {
        let mut at = self.first[word as usize];
        std::iter::from_fn(move || {
            let (syllable, weight, next) = *self.encodings.get(at as usize)?;
            at = next;
            Some((syllable, weight))
        })
    }
    /// Single-syllable words are unique: false if the word has this code already.
    fn add_encoding(&mut self, word: u32, syllable: u32, weight: f64) -> bool {
        let (mut at, mut last) = (self.first[word as usize], NONE);
        while let Some(e) = self.encodings.get(at as usize) {
            if e.0 == syllable {
                return false;
            }
            (last, at) = (at, e.2);
        }
        let new = self.encodings.len() as u32;
        self.encodings.push((syllable, weight, NONE));
        match self.encodings.get_mut(last as usize) {
            Some(e) => e.2 = new,
            None => self.first[word as usize] = new,
        }
        true
    }
    /// TranslateWord for every word that may be part of a phrase: codes in alphabetical order, without readings
    /// that make up less than 5% of the word's weight.
    fn select_readings(&mut self) {
        let mut readings: Vec<u32> = Vec::with_capacity(self.encodings.len());
        self.chars.reserve_exact(self.texts.len());
        for w in (0..self.texts.len()).filter(|w| self.first[*w] != NONE) {
            let total: f64 = self.encodings_of(w as u32).map(|e| e.1).sum();
            let from = readings.len();
            #[allow(clippy::neg_cmp_op_on_partial_ord)] // NaN counts as significant, as in the C++
            readings.extend(self.encodings_of(w as u32).filter(|e| !(e.1 < total * 0.05)).map(|e| e.0));
            readings[from..].sort_unstable();
            let range = (from as u32, readings.len() as u32);
            if range.0 < range.1 {
                match single_char(self.texts[w]) {
                    Some(c) => self.chars.push((c, range)),
                    None => self.long.push((self.texts[w], range)),
                }
            }
        }
        self.readings = readings;
    }
}

/// The positions in a list sorted by shard, and where the positions of each shard begin.
#[derive(Default)]
struct Dealt {
    order: Vec<u32>,
    starts: Vec<u32>,
}
impl Dealt {
    fn new<T>(list: &[T], hash: impl Fn(&T) -> u64) -> Dealt {
        let mut starts = vec![0; SHARDS + 2];
        for x in list {
            starts[shard_of(hash(x)) + 2] += 1;
        }
        for i in 2..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut order = vec![0; list.len()];
        for (i, x) in (0..).zip(list) {
            let at = &mut starts[shard_of(hash(x)) + 1];
            order[*at as usize] = i;
            *at += 1;
        }
        Dealt { order, starts }
    }
    fn of(&self, shard: usize) -> &[u32] {
        &self.order[self.starts[shard] as usize..self.starts[shard + 1] as usize]
    }
}

struct Words<'a> {
    shards: Vec<Shard<'a>>,
    longest: usize,
}
impl<'a> Words<'a> {
    /// Numbers the texts of the dictionary itself.
    fn new(rows: &[Piece<'a>]) -> Words<'a> {
        let shards: Vec<Shard> = (0..SHARDS)
            .into_par_iter()
            .map(|s| {
                let mut shard = Shard::new(rows.iter().map(|p| p.of_shard(s).len()).sum());
                for r in rows.iter().flat_map(|p| p.of_shard(s)) {
                    r.word.store(shard.insert(r.hash, r.text), Relaxed);
                }
                shard.preset.resize_with(shard.texts.len(), Default::default);
                shard.first.resize(shard.texts.len(), NONE);
                shard.encodings.reserve_exact(rows.iter().map(|p| p.of_shard(s).len()).sum());
                shard
            })
            .collect();
        Words { shards, longest: rows.iter().map(|p| p.longest).max().unwrap_or(0) }
    }
    #[inline]
    fn find(&self, hash: u64, text: &str) -> Option<(&Shard<'a>, u32)> {
        let shard = &self.shards[shard_of(hash)];
        if text.len() > self.longest { None } else { Some((shard, shard.probe(hash, text).ok()?)) }
    }
}

enum Weight {
    /// That of the preset vocabulary.
    Preset,
    Percent(f64),
    Is(f64),
}
impl Weight {
    fn parse(s: &str) -> Weight {
        match s.strip_suffix('%') {
            Some(percent) => Weight::Percent(stod(percent).unwrap_or(100.0)),
            None if s.is_empty() => Weight::Preset,
            None => Weight::Is(stod(s).unwrap_or(0.0)),
        }
    }
}

struct Row<'a> {
    text: &'a str,
    hash: u64,
    weight: Weight,
    /// Its code in [`Piece::codes`].
    code: (u32, u32),
    /// The number in its shard, [`NONE`] for a row that is dropped.
    word: AtomicU32,
}
/// The rows of one piece of a dictionary file.
#[derive(Default)]
struct Piece<'a> {
    rows: Vec<Row<'a>>,
    by_shard: Dealt,
    longest: usize,
    names: Vec<&'a str>,
    /// Positions in `names` at first, later numbers of syllables.
    codes: Vec<u32>,
    /// Rows without a code.
    queue: Vec<u32>,
    /// Texts with their stems.
    stems: Vec<(&'a str, &'a str)>,
}
impl Row<'_> {
    fn weight(&self) -> f64 {
        match self.weight {
            Weight::Is(w) => w,
            _ => 0.0, // has been replaced
        }
    }
}
impl<'a> Piece<'a> {
    fn of_shard(&self, s: usize) -> impl ExactSizeIterator<Item = &Row<'a>> {
        self.by_shard.of(s).iter().map(|r| &self.rows[*r as usize])
    }
    fn code(&self, r: &Row) -> &[u32] {
        &self.codes[r.code.0 as usize..(r.code.0 + r.code.1) as usize]
    }
}

/// A line of the preset vocabulary. `len` is 0 when the same text comes again further down.
struct Phrase {
    at: usize,
    len: u32,
    chars: u32,
    weight: f64,
    hash: u64,
}
/// A preset vocabulary. It is taken apart when it is needed for the first time, and only once for all dictionaries.
pub struct Vocabulary {
    text: String,
    phrases: OnceLock<Arc<Vec<Vec<Phrase>>>>,
}
impl Vocabulary {
    pub fn new(text: String) -> Vocabulary {
        Vocabulary { text, phrases: OnceLock::new() }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    fn phrases(&self) -> Arc<Vec<Vec<Phrase>>> {
        let make = || Arc::new(read_vocabulary(&self.text));
        match rayon::current_thread_index() {
            None => self.phrases.get_or_init(make).clone(),
            // A thread of the pool must not wait for the list: it may be the one that is making it, further up its stack.
            Some(_) => self.phrases.get().cloned().unwrap_or_else(make),
        }
    }
    #[inline]
    fn phrase(&self, p: &Phrase) -> &str {
        &self.text[p.at..p.at + p.len as usize]
    }
}

pub struct SourceTexts {
    pub dicts: Vec<Arc<String>>,
    pub vocabulary: Option<Arc<Vocabulary>>,
}

/// The contents of a file as text; checking the encoding is work for several threads.
pub fn text_of(bytes: Vec<u8>) -> String {
    let step = (bytes.len() / rayon::current_num_threads()).max(1 << 16);
    // no piece begins in the middle of a character
    let start = |i: usize| (i * step..bytes.len()).find(|at| bytes[*at] & 0xc0 != 0x80).unwrap_or(bytes.len());
    let count = bytes.len().div_ceil(step);
    let valid = (0..count).into_par_iter().all(|i| match i {
        // what comes before the first character is not valid
        0 => std::str::from_utf8(&bytes[..start(1)]).is_ok(),
        _ => std::str::from_utf8(&bytes[start(i)..start(i + 1)]).is_ok(),
    });
    if valid {
        // SAFETY: all pieces are valid, so the whole is.
        unsafe { String::from_utf8_unchecked(bytes) }
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Starts `f` on a thread of its own; the result says how to get at what it returns. In a thread of the pool, `f` only
/// runs when that is asked for: a thread of the pool that waits may be the one that `f` is waiting for.
fn aside<'s, T: Send + 's>(threads: &'s Scope<'s, '_>, f: impl Fn() -> T + Copy + Send + 's) -> impl FnOnce() -> T {
    let spawn = || std::thread::Builder::new().spawn_scoped(threads, f).ok();
    let thread = rayon::current_thread_index().is_none().then(spawn).flatten();
    move || match thread {
        Some(t) => t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        None => f(),
    }
}

/// What [`collect`] calls with the syllables, as soon as they are known.
pub type OnSyllables<'f> = &'f (dyn Fn(&Arc<Vec<CompactString>>) + Sync);

/// `header` belongs to the first of the dictionary files, which imports the others.
/// `fixed` is given for packs: they may only use the syllables of the primary dictionary.
pub fn collect<'a>(
    header: &DictHeader,
    texts: &'a SourceTexts,
    parse_header: HeaderParser,
    fixed: Option<&[CompactString]>,
    on_syllables: OnSyllables,
    log: &(dyn Fn(String) + Sync),
) -> Collected<'a> {
    std::thread::scope(|threads| {
        // taking a vocabulary apart takes as long as reading the dictionary
        let vocabulary = || texts.vocabulary.as_deref().map(Vocabulary::phrases).unwrap_or_default();
        let vocabulary = aside(threads, vocabulary);
        collect_with(header, texts, parse_header, fixed, on_syllables, log, vocabulary)
    })
}

fn collect_with<'a>(
    header: &DictHeader,
    texts: &'a SourceTexts,
    parse_header: HeaderParser,
    fixed: Option<&[CompactString]>,
    on_syllables: OnSyllables,
    log: &(dyn Fn(String) + Sync),
    all_phrases: impl FnOnce() -> Arc<Vec<Vec<Phrase>>>,
) -> Collected<'a> {
    let mut rows: Vec<Piece<'a>> = Vec::new();
    for text in &texts.dicts {
        let Some((h, at)) = parse_header(text).filter(|(h, _)| !h.name.is_empty() && !h.version.is_empty()) else {
            log("missing dict settings.".into());
            continue;
        };
        if h.column("text").is_none() {
            log(format!("missing text column definition in dictionary '{}'.", h.name));
            continue;
        }
        let table = &text[at.min(text.len())..];
        let until = comment_limit(table);
        rows.par_extend(pieces(table).into_par_iter().map(|p| parse_rows(p, until, &h)));
    }
    let table_encoder = header.encoder.as_ref().map(TableEncoder::new);
    // stems belong to words that have a code as well
    let mut stems: FxHashMap<&'a str, BTreeSet<&'a str>> = FxHashMap::default();
    for (text, stem) in rows.iter().flat_map(|p| &p.stems) {
        stems.entry(text).or_default().insert(stem);
    }
    let first_syllable = |stem: &'a str| stem.split(' ').find(|s| !s.is_empty());
    let mut names: Vec<Vec<&'a str>> = rows.iter_mut().map(|p| std::mem::take(&mut p.names)).collect();
    // for a phonetic encoder a stem is a syllable like any other
    let stem_list = names.len();
    if table_encoder.is_none() {
        names.push(stems.values().flatten().filter_map(|s| first_syllable(s)).collect());
    }
    let is_phonetic = table_encoder.is_none();
    let publish = |names: &[&str]| {
        let syllables: Arc<Vec<CompactString>> = Arc::new(match fixed {
            Some(f) => f.to_vec(),
            None => names.par_iter().with_min_len(4096).map(|s| CompactString::from(*s)).collect(),
        });
        on_syllables(&syllables);
        syllables
    };
    let longest = usize::try_from(header.max_phrase_length).ok().filter(|n| *n > 0).unwrap_or(usize::MAX);
    let least = header.min_phrase_weight;
    let (mut words, (phrases, all_phrases), (mut ranking, syllables)) = std::thread::scope(|threads| {
        let ranking = aside(threads, || {
            let ranking = rank(&names, fixed);
            // rules make more of them, so in that case they are not complete yet
            let syllables = is_phonetic.then(|| publish(&ranking.names));
            (ranking, syllables)
        });
        let words = Words::new(&rows);
        let all_phrases = all_phrases();
        // weights for the words of the dictionary, and the phrases that it does not have as positions in the list
        let look_up = |v: &Vocabulary, p: &Phrase| {
            if let Some((shard, word)) = words.find(p.hash, v.phrase(p)) {
                shard.preset[word as usize].store(p.weight.to_bits(), Relaxed);
                return false;
            }
            p.len > 0 && p.chars as usize <= longest && (least <= 0.0 || p.weight >= least)
        };
        let phrases: Vec<Vec<u32>> = match &texts.vocabulary {
            Some(v) => {
                let new = |list: &Vec<Phrase>| {
                    let mut new = Vec::with_capacity(if longest > 1 { list.len() } else { 0 });
                    new.extend((0..).zip(list).filter(|(_, p)| look_up(v, p)).map(|(i, _)| i));
                    new
                };
                all_phrases.par_iter().map(new).collect()
            }
            None => Vec::new(),
        };
        (words, (phrases, all_phrases), ranking())
    });

    // calls something with every one of these phrases and its weight
    let for_phrases = |list: usize, f: &mut dyn FnMut(&'a str, f64)| {
        if let Some(v) = &texts.vocabulary {
            phrases[list].iter().map(|i| &all_phrases[list][*i as usize]).for_each(|p| f(v.phrase(p), p.weight));
        }
    };
    // numbers for names, weights, which of several equal entries counts
    rows.par_iter_mut().enumerate().for_each(|(list, p)| {
        p.codes.iter_mut().for_each(|c| *c = ranking.id(list, *c));
        for r in &mut p.rows {
            let word = *r.word.get_mut();
            let preset = || f64::from_bits(words.shards[shard_of(r.hash)].preset[word as usize].load(Relaxed));
            r.weight = Weight::Is(match r.weight {
                Weight::Preset => preset(),
                Weight::Percent(percent) => preset() * (percent / 100.0),
                Weight::Is(w) => w,
            });
            // a pack may only use syllables that the primary dictionary has
            if fixed.is_some() && p.codes[r.code.0 as usize..(r.code.0 + r.code.1) as usize].contains(&NONE) {
                *r.word.get_mut() = NONE;
            }
        }
    });
    words.shards.par_iter_mut().enumerate().for_each(|(s, shard)| {
        for p in &rows {
            for r in p.of_shard(s) {
                let word = r.word.load(Relaxed);
                if let ([syllable], true) = (p.code(r), word != NONE)
                    && !shard.add_encoding(word, *syllable, r.weight())
                {
                    r.word.store(NONE, Relaxed);
                }
            }
        }
        shard.select_readings();
    });

    // Rows without a code, in order.
    let queue: Vec<&Row<'a>> = rows.iter().flat_map(|p| p.queue.iter().map(|r| &p.rows[*r as usize])).collect();
    let mut parts: Vec<Part<'a>> = Vec::new();
    let mut generated: Vec<Generated<'a>> = Vec::new();
    match table_encoder {
        // rule-based: every phrase gets codes of one syllable
        Some(None) => {}
        Some(Some(encoder)) => {
            let name = |id: u32| fixed.map_or_else(|| ranking.names[id as usize], |f| f[id as usize].as_str());
            let e = RuleEncoder::new(&encoder, &words, &stems, &name);
            generated.par_extend(queue.par_chunks(QUEUE_PIECE).enumerate().map(|(c, queue)| {
                let mut g = Generated::default();
                for (i, r) in queue.iter().enumerate() {
                    e.encode(r.text, r.weight(), QUEUE | ((c * QUEUE_PIECE + i) as u64) << 8, &mut g);
                }
                g
            }));
            drop_known(&mut generated, &words, &name);
            generated.par_extend((0..phrases.len()).into_par_iter().map(|list| {
                let mut g = Generated::default();
                g.entries.reserve(phrases[list].len());
                g.names.reserve(phrases[list].len());
                for_phrases(list, &mut |text, weight| e.encode(text, weight, PRESET, &mut g));
                g
            }));
            // what was made here are names of syllables as well
            let entries: Vec<Vec<Entry>> = generated.iter_mut().map(|g| std::mem::take(&mut g.entries)).collect();
            let mut lists = vec![std::mem::take(&mut ranking.names)];
            lists.par_extend(generated.par_iter().map(|g| g.names.iter().map(|n| n.as_str()).collect()));
            ranking = rank(&lists, fixed);
            if fixed.is_none() {
                rows.par_iter_mut().for_each(|p| p.codes.iter_mut().for_each(|c| *c = ranking.id(0, *c)));
            }
            parts.par_extend(entries.into_par_iter().enumerate().map(|(i, entries)| {
                let codes = (0..generated[i].names.len() as u32).map(|n| ranking.id(i + 1, n)).collect();
                Part { codes, entries }
            }));
            if fixed.is_some() {
                for p in &mut parts {
                    let codes = &p.codes;
                    p.entries.retain(|e| !codes[e.code_at as usize..(e.code_at + e.code_len) as usize].contains(&NONE));
                }
            }
        }
        // phonetic: a phrase is a sequence of words; longer words are tried first
        None => {
            let mut e = ScriptEncoder::new(&words);
            let mut stem_ids = (0..).map(|i| ranking.id(stem_list, i));
            for (text, codes) in &stems {
                let from = e.readings.len() as u32;
                for (code, first) in codes.iter().filter_map(|c| Some((c, first_syllable(c)?))) {
                    // a stem of several syllables cannot be used
                    let id = stem_ids.next().filter(|id| *id != NONE && code.trim_matches(' ') == first);
                    e.readings.extend(id);
                }
                e.set(text, (from, e.readings.len() as u32));
            }
            let mut queued = Part::default();
            for (n, r) in queue.iter().enumerate() {
                e.encode(r.text, r.weight(), QUEUE | (n as u64) << 8, &mut queued);
            }
            let codes = &queued.codes;
            queued.entries.retain(|x| {
                let hash = hash_bytes(x.text.as_bytes());
                let shard = &mut words.shards[shard_of(hash)];
                let word = shard.probe(hash, x.text);
                x.code_len != 1 || word.is_ok_and(|w| shard.add_encoding(w, codes[x.code_at as usize], x.weight))
            });
            parts.push(queued);
            parts.par_extend((0..phrases.len()).into_par_iter().map(|list| {
                let mut p = Part::default();
                p.entries.reserve(phrases[list].len() * 3 / 2);
                p.codes.reserve(phrases[list].len() * 5);
                for_phrases(list, &mut |text, weight| e.encode(text, weight, PRESET, &mut p));
                p
            }));
        }
    }

    // entries with a code of their own
    let (firsts, _) = starts(rows.iter().map(|p| p.rows.len()));
    parts.par_extend(rows.into_par_iter().zip(firsts).map(|(p, first)| {
        let entries = p.rows.iter().zip(first as u64..).filter(|(r, _)| r.code.1 > 0 && r.word.load(Relaxed) != NONE);
        let entries = entries
            .map(|(r, seq)| Entry { text: r.text, code_at: r.code.0, code_len: r.code.1, weight: r.weight(), seq })
            .collect();
        Part { entries, codes: p.codes }
    }));
    let mut stems: Vec<_> = stems.into_iter().collect();
    stems.sort_unstable_by_key(|s| s.0);
    let syllables = syllables.unwrap_or_else(|| publish(&ranking.names));
    Collected { syllables, parts, stems }
}

/// Rows without a code that one task encodes.
const QUEUE_PIECE: usize = 1024;

fn parse_rows<'a>(piece: (usize, &'a str), comments_until: usize, h: &DictHeader) -> Piece<'a> {
    let columns = ["text", "code", "weight", "stem"].map(|c| h.column(c).unwrap_or(usize::MAX));
    let mut p = Piece::default();
    let lines = memchr::memchr_iter(b'\n', piece.1.as_bytes()).count() + 1;
    p.rows.reserve_exact(lines);
    p.codes.reserve(lines + lines / 2);
    p.names.reserve(lines / 4);
    let mut ids: FxHashMap<&'a str, u32> = FxHashMap::with_capacity_and_hasher(lines / 4, Default::default());
    for_lines(piece, comments_until, |line| {
        let mut fields = [""; 4];
        for (i, field) in line.split('\t').enumerate() {
            for (slot, _) in fields.iter_mut().zip(&columns).filter(|(_, column)| i == **column) {
                *slot = field;
            }
        }
        let [text, code, weight, stem] = fields;
        if text.is_empty() {
            return;
        }
        let at = p.codes.len() as u32;
        for s in code.split(' ').filter(|s| !s.is_empty()) {
            let next = p.names.len() as u32;
            let id = *ids.entry(s).or_insert(next);
            if id == next {
                p.names.push(s);
            }
            p.codes.push(id);
        }
        if code.is_empty() {
            p.queue.push(p.rows.len() as u32);
        } else if !stem.is_empty() {
            p.stems.push((text, stem));
        }
        p.longest = p.longest.max(text.len());
        p.rows.push(Row {
            text,
            hash: hash_bytes(text.as_bytes()),
            weight: Weight::parse(weight),
            code: (at, p.codes.len() as u32 - at),
            word: AtomicU32::new(0),
        });
    });
    p.by_shard = Dealt::new(&p.rows, |r| r.hash);
    p
}

/// The lines of a preset vocabulary. It is a map: when a text is repeated, the last line counts.
fn read_vocabulary(text: &str) -> Vec<Vec<Phrase>> {
    let until = comment_limit(text);
    let mut lists: Vec<Vec<Phrase>> = pieces(text)
        .into_par_iter()
        .map(|piece| {
            let mut list = Vec::with_capacity(memchr::memchr_iter(b'\n', piece.1.as_bytes()).count() + 1);
            for_lines(piece, until, |line| {
                let mut fields = line.split('\t');
                let s = fields.next().unwrap_or_default();
                let weight = fields.next().unwrap_or("0");
                if let Some(len) = u32::try_from(s.len()).ok().filter(|n| *n > 0) {
                    list.push(Phrase {
                        at: s.as_ptr() as usize - text.as_ptr() as usize,
                        len,
                        chars: s.chars().count() as u32,
                        weight: stod(weight).unwrap_or(0.0),
                        hash: hash_bytes(s.as_bytes()),
                    });
                }
            });
            list
        })
        .collect();

    // which text comes again further down
    let dealt: Vec<Dealt> = lists.par_iter().map(|l| Dealt::new(l, |p| p.hash)).collect();
    let text_at = |(list, i): (u32, u32)| {
        let p = &lists[list as usize][i as usize];
        &text[p.at..p.at + p.len as usize]
    };
    let repeated: Vec<(u32, u32)> = (0..SHARDS)
        .into_par_iter()
        .flat_map_iter(|s| {
            let size = (dealt.iter().map(|d| d.of(s).len()).sum::<usize>() * 2).next_power_of_two();
            // (some bits of the hash, list, position), and no position is that high
            let mut slots = vec![(0u32, 0u32, NONE); size];
            let mut repeated = Vec::new();
            for (list, d) in (0..).zip(&dealt) {
                for &i in d.of(s) {
                    let hash = lists[list as usize][i as usize].hash;
                    let mut k = hash as usize & (size - 1);
                    while slots[k].2 != NONE {
                        if slots[k].0 == (hash >> 32) as u32 && text_at((slots[k].1, slots[k].2)) == text_at((list, i)) {
                            repeated.push((slots[k].1, slots[k].2));
                            break;
                        }
                        k = (k + 1) & (size - 1);
                    }
                    slots[k] = ((hash >> 32) as u32, list, i);
                }
            }
            repeated
        })
        .collect();
    for (list, i) in repeated {
        lists[list as usize][i as usize].len = 0;
    }
    lists
}

/// Every character there is, with a range of something that belongs to it.
type ByChar = Vec<[u32; 2]>;
fn by_char() -> ByChar {
    vec![[0; 2]; char::MAX as usize + 1]
}
/// For several threads to fill in.
fn shared(table: &mut ByChar) -> &[[AtomicU32; 2]] {
    // SAFETY: an atomic number has size, alignment and values of the plain one, and nobody else has access to the table
    // as long as the result lives.
    unsafe { std::slice::from_raw_parts(table.as_mut_ptr().cast(), table.len()) }
}
fn single_char(s: &str) -> Option<char> {
    let mut c = s.chars();
    c.next().filter(|_| c.next().is_none())
}

struct ScriptEncoder<'w> {
    readings: Vec<u32>,
    /// Readings of characters; [`LONGER`] in the end says that longer words begin with this one.
    by_char: ByChar,
    /// Words of several characters that have one syllable.
    long: FxHashMap<&'w str, (u32, u32)>,
    longest: usize,
}
const LONGER: u32 = 1 << 31;
impl<'w> ScriptEncoder<'w> {
    fn new(words: &Words<'w>) -> ScriptEncoder<'w> {
        let (first, total) = starts(words.shards.iter().map(|s| s.readings.len()));
        let readings = Vec::with_capacity(total);
        let mut e = ScriptEncoder { readings, by_char: by_char(), long: FxHashMap::default(), longest: 0 };
        words.shards.iter().for_each(|s| e.readings.extend_from_slice(&s.readings));
        let by_char = shared(&mut e.by_char);
        words.shards.par_iter().zip(&first).for_each(|(s, first)| {
            for (c, (from, to)) in &s.chars {
                by_char[*c as usize][0].store(*first as u32 + from, Relaxed);
                by_char[*c as usize][1].store(*first as u32 + to, Relaxed);
            }
        });
        for (s, first) in words.shards.iter().zip(first) {
            for (text, (from, to)) in &s.long {
                e.set(text, (first as u32 + from, first as u32 + to));
            }
        }
        e
    }
    fn set(&mut self, text: &'w str, range: (u32, u32)) {
        let Some(first) = text.chars().next() else { return };
        let of_first = &mut self.by_char[first as usize];
        if text.len() == first.len_utf8() {
            *of_first = [range.0, range.1 | of_first[1] & LONGER];
        } else {
            of_first[1] |= LONGER;
            self.long.insert(text, range);
            self.longest = self.longest.max(text.len());
        }
    }
    fn encode<'a>(&self, text: &'a str, weight: f64, seq: u64, out: &mut Part<'a>) {
        if text.len() > MAX_PHRASE_LENGTH && text.chars().count() > MAX_PHRASE_LENGTH {
            return;
        }
        let mut code: SmallVec<[u32; 32]> = SmallVec::new();
        let mut limit = DFS_LIMIT;
        let mut k = 0;
        self.dfs(text, &mut code, &mut limit, &mut |code| {
            out.push(text, code, weight, seq + k);
            k += 1;
        });
    }
    fn dfs(&self, rest: &str, code: &mut SmallVec<[u32; 32]>, limit: &mut i32, emit: &mut dyn FnMut(&[u32])) {
        let Some(c) = rest.chars().next() else {
            *limit -= 1;
            emit(code);
            return;
        };
        let [from, to] = self.by_char[c as usize];
        let first = c.len_utf8();
        if to & LONGER != 0 {
            for end in (first + 1..=rest.len().min(self.longest)).rev().filter(|e| rest.is_char_boundary(*e)) {
                if let Some(&range) = self.long.get(&rest[..end])
                    && self.each(range, &rest[end..], code, limit, emit)
                {
                    return;
                }
            }
        }
        self.each((from, to & !LONGER), &rest[first..], code, limit, emit);
    }
    /// True when there are enough codes.
    fn each(
        &self,
        range: (u32, u32),
        tail: &str,
        code: &mut SmallVec<[u32; 32]>,
        limit: &mut i32,
        emit: &mut dyn FnMut(&[u32]),
    ) -> bool {
        for &r in &self.readings[range.0 as usize..range.1 as usize] {
            code.push(r);
            self.dfs(tail, code, limit, emit);
            code.pop();
            if *limit <= 0 {
                return true;
            }
        }
        false
    }
}

/// Entries whose codes are positions in `names`.
#[derive(Default)]
struct Generated<'a> {
    entries: Vec<Entry<'a>>,
    names: Vec<CompactString>,
}

struct RuleEncoder<'s> {
    encoder: &'s TableEncoder,
    /// Codes of characters that rules may take apart.
    codes: Vec<&'s str>,
    by_char: ByChar,
}
impl<'s> RuleEncoder<'s> {
    fn new(
        encoder: &'s TableEncoder,
        words: &Words<'s>,
        stems: &FxHashMap<&'s str, BTreeSet<&'s str>>,
        name: &(dyn Fn(u32) -> &'s str + Sync),
    ) -> RuleEncoder<'s> {
        // codes by shard that are not excluded
        let usable: Vec<Vec<Option<&str>>> = words
            .shards
            .par_iter()
            .map(|s| s.readings.iter().map(|r| Some(name(*r)).filter(|n| !encoder.is_code_excluded(n))).collect())
            .collect();
        let mut e = RuleEncoder { encoder, codes: Vec::new(), by_char: by_char() };
        for (s, usable) in words.shards.iter().zip(&usable) {
            for (c, (from, to)) in &s.chars {
                e.set(*c, usable[*from as usize..*to as usize].iter().copied().flatten());
            }
        }
        // a character with stems is taken apart by these only
        for (text, codes) in stems {
            if let Some(c) = single_char(text) {
                e.set(c, codes.iter().copied().filter(|s| !encoder.is_code_excluded(s)));
            }
        }
        e
    }
    fn set(&mut self, c: char, codes: impl Iterator<Item = &'s str>) {
        let from = self.codes.len() as u32;
        self.codes.extend(codes);
        self.by_char[c as usize] = [from, self.codes.len() as u32];
    }
    fn encode<'a>(&self, text: &'a str, weight: f64, seq: u64, out: &mut Generated<'a>) {
        let first = out.entries.len();
        let mut k = 0;
        let codes_of = |c: char| {
            let [from, to] = self.by_char[c as usize];
            &self.codes[from as usize..to as usize]
        };
        self.encoder.encode_each(text, &codes_of, &mut |code| {
            let at = out.names.len();
            out.names.extend(code.split(' ').filter(|s| !s.is_empty()).map(CompactString::from));
            let len = out.names.len() - at;
            // a phrase has every code of one syllable once
            let single = out.entries[first..].iter().filter(|e| e.code_len == 1);
            if len == 1 && single.map(|e| &out.names[e.code_at as usize]).any(|name| *name == out.names[at]) {
                out.names.pop();
            } else if len > 0 {
                out.entries.push(Entry { text, code_at: at as u32, code_len: len as u32, weight, seq: seq + k });
            }
            k += 1;
        });
    }
}

/// Removes codes that a word of the dictionary has already, from its own rows or from an earlier one here.
fn drop_known<'s>(made: &mut [Generated], words: &Words, name: &dyn Fn(u32) -> &'s str) {
    let mut seen: FxHashSet<(&str, &str)> = FxHashSet::default();
    for Generated { entries, names } in made {
        let names: &Vec<CompactString> = names;
        entries.retain(|e| {
            let code = names[e.code_at as usize].as_str();
            let Some((shard, word)) = words.find(hash_bytes(e.text.as_bytes()), e.text) else { return true };
            e.code_len != 1 || !shard.encodings_of(word).any(|(s, _)| name(s) == code) && seen.insert((e.text, code))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn show(c: &Collected) -> Vec<String> {
        let mut list: Vec<(&Part, &Entry)> = c.parts.iter().flat_map(|p| p.entries.iter().map(move |e| (p, e))).collect();
        list.sort_by(|a, b| a.1.cmp_seq(b.1));
        list.iter()
            .map(|(p, e)| {
                let code: Vec<&str> = p.code(e).iter().map(|&i| c.syllables[i as usize].as_str()).collect();
                format!("{} {} {}", e.text, code.join("'"), e.weight)
            })
            .collect()
    }
    #[test]
    fn numbers_like_stod() {
        for (s, v) in [("12", Some(12.0)), (" 1.5x", Some(1.5)), ("-3e2", Some(-300.0)), ("1e", Some(1.0)), ("x", None), (".", None), (".5", Some(0.5)), ("", None)] {
            assert_eq!(stod(s), v, "{s}");
        }
    }
    #[test]
    fn text_is_checked_in_pieces() {
        let mut text = "a\u{e9}\u{8bcd}\u{20000}".repeat(100_000);
        assert_eq!(text_of(text.clone().into_bytes()), text);
        text.insert(0, 'x');
        assert_eq!(text_of(text.clone().into_bytes()), text);
        for at in [0, 1, 1 << 16, 300_001, text.len()] {
            let mut bytes = text.clone().into_bytes();
            bytes.insert(at, 0x80);
            assert_eq!(text_of(bytes.clone()), String::from_utf8_lossy(&bytes));
            assert!(text_of(bytes).contains(char::REPLACEMENT_CHARACTER));
        }
        assert_eq!((text_of(vec![]), text_of(vec![0x80; 3])), (String::new(), "\u{fffd}".repeat(3)));
    }
    #[test]
    fn collects_and_encodes() {
        let dict = "name: t\n...\n行\thang\t30%\n行\txing\t70%\n行\txing\t9\n银\tyin\n重\tzhong\t99%\n重\tchong\t1%\n# c\n银行\tyin hang\n重行\n";
        let essay = "行\t100\n重\t50\n重行\t7\n行行\t5\n行行\t6\n银重\t3\n";
        let texts = SourceTexts { dicts: vec![Arc::new(dict.into())], vocabulary: Some(Arc::new(Vocabulary::new(essay.into()))) };
        let h = DictHeader { name: "t".into(), version: "1".into(), use_preset_vocabulary: true, ..Default::default() };
        let parse = |_: &str| Some((h.clone(), 12));
        let c = collect(&h, &texts, &parse, None, &|_| (), &|e| panic!("{e}"));
        assert_eq!(c.syllables[..], ["chong", "hang", "xing", "yin", "zhong"]);
        assert_eq!(
            show(&c),
            [
                "行 hang 30", "行 xing 70", "银 yin 0", "重 zhong 49.5", "重 chong 0.5", "银行 yin'hang 0",
                "重行 zhong'hang 7", "重行 zhong'xing 7",
                "行行 hang'hang 6", "行行 hang'xing 6", "行行 xing'hang 6", "行行 xing'xing 6", "银重 yin'zhong 3"
            ]
        );
        // a pack may only use known syllables
        let fixed = ["hang", "yin"].map(CompactString::from);
        let c = collect(&h, &texts, &parse, Some(&fixed), &|_| (), &|e| panic!("{e}"));
        assert_eq!(show(&c), ["行 hang 30", "银 yin 0", "银行 yin'hang 0", "行行 hang'hang 6"]);
        assert_eq!(c.syllables[..], fixed);
    }
    #[test]
    fn encodes_by_rules() {
        use crate::encoder::RuleSource;
        let dict = "name: t\n...\n甲\tab\n甲\tzz\n乙\tcd\n乙\tce\tx\n丙\tfg\n甲乙\tabcd\n甲乙\n甲丙\n甲丙\n";
        let essay = "乙丙\t5\n丙乙甲\t6\n甲甲\t7\n甲\t3\n";
        let texts = SourceTexts { dicts: vec![Arc::new(dict.into())], vocabulary: Some(Arc::new(Vocabulary::new(essay.into()))) };
        let rule = |formula: &str, n| RuleSource { formula: formula.into(), length_equal: Some(Some(n)), length_in_range: None };
        let h = DictHeader {
            name: "t".into(),
            version: "1".into(),
            use_preset_vocabulary: true,
            max_phrase_length: 2,
            columns: Some(["text", "code", "stem"].map(String::from).to_vec()),
            encoder: Some(EncoderSettings {
                rules: vec![rule("AaAbBaBb", 2)],
                exclude_patterns: vec!["^z.*$".into()],
                tail_anchor: String::new(),
            }),
            ..Default::default()
        };
        let parse = |_: &str| Some((h.clone(), 12));
        let c = collect(&h, &texts, &parse, None, &|_| (), &|e| panic!("{e}"));
        assert_eq!(c.syllables[..], ["ab", "abab", "abcd", "abfg", "abx", "cd", "ce", "fg", "xfg", "zz"]);
        assert_eq!(c.stems.len(), 1);
        assert_eq!(
            show(&c),
            [
                "甲 ab 3", "甲 zz 3", "乙 cd 0", "乙 ce 0", "丙 fg 0", "甲乙 abcd 0", "甲乙 abx 0", "甲丙 abfg 0",
                "乙丙 xfg 5", "甲甲 abab 7"
            ]
        );
    }
}
