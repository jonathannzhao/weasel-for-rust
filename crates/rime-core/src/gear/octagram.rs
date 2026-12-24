// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of the librime-octagram plugin (octagram, gram_db, gram_encoding at 57d18b9): a language
//! model that says how well a word goes with the characters before it.
//!
//! A `.gram` file is a double array trie (Darts-clone). Its keys are a few characters in an encoding
//! of their own, its values are logarithms. For each number of characters at the end of the context
//! the plugin looks for keys that go on with the beginning of the word, and takes the best result.
//! The same context is asked about many words and the other way round, so both are prepared: of a
//! context we keep where its last characters lead to in the trie, of a word its encoded form.
use memmap2::Mmap;
use rime_config::Config;
use smallvec::SmallVec;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread::JoinHandle;

const FORMAT: &[u8] = b"Rime::Grammar/";
/// Of grammar::Metadata: format[32], checksum, number of units, and the place of the array counted
/// from this field.
const ARRAY_POINTER: usize = 40;
const VALUE_SCALE: f64 = 10000.0;
/// grammar::kMaxEncodedUnicode
const MAX_ENCODED: usize = 8;

// Darts::Details::DoubleArrayUnit
const LEAF: u32 = 1 << 8;
const LABEL: u32 = 1 << 31 | 0xff;
fn offset(unit: u32) -> u32 {
    (unit >> 10) << ((unit & (1 << 9)) >> 6)
}

/// A language model file, used in place.
pub struct GramDb {
    map: Mmap,
    /// Where the units of the array begin.
    start: usize,
    _reader: Option<Reader>,
}
/// Reads a file in the background, so that the system has it in its memory. Without that, the first
/// keys after a start of the computer would wait for the disk several hundred times.
struct Reader {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Reader {
    fn start(path: &Path) -> Option<Reader> {
        let mut file = std::fs::File::open(path).ok()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        // not by way of the mapping: that would count as memory of this process
        let read = move || {
            let mut buffer = vec![0u8; 1 << 20];
            while !stopped.load(Relaxed) && matches!(file.read(&mut buffer), Ok(1..)) {}
        };
        let thread = std::thread::Builder::new().name("language model".into()).stack_size(64 << 10).spawn(read);
        // nothing depends on it, so it does not matter if there is no thread to be had
        Some(Reader { stop, thread: Some(thread.ok()?) })
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        // the library with its code might be unloaded next
        self.stop.store(true, Relaxed);
        let _ = self.thread.take().map(JoinHandle::join);
    }
}
impl GramDb {
    pub fn open(path: &Path) -> Result<GramDb, String> {
        let error = |e: std::io::Error| format!("{}: {e}", path.display());
        let f = std::fs::File::open(path).map_err(error)?;
        // SAFETY: the file is only ever replaced as a whole, never written in place.
        let map = unsafe { Mmap::map(&f) }.map_err(error)?;
        if !map.starts_with(FORMAT) {
            return Err(format!("{}: not a grammar database", path.display()));
        }
        let pointer = map.get(ARRAY_POINTER..ARRAY_POINTER + 4).map_or(0, |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let start = usize::try_from(ARRAY_POINTER as i64 + pointer as i64).ok();
        match start.filter(|&s| pointer != 0 && s < map.len()) {
            Some(start) => Ok(GramDb { map, start, _reader: None }),
            None => Err(format!("{}: double array image not found", path.display())),
        }
    }
    /// Opens a file that will be used for typing.
    pub fn open_and_read(path: &Path) -> Result<GramDb, String> {
        Ok(GramDb { _reader: Reader::start(path), ..Self::open(path)? })
    }
    /// Zero for places that do not exist, which is not the label of anything.
    #[inline]
    fn unit(&self, at: u32) -> u32 {
        let at = self.start + at as usize * 4;
        match self.map.get(at..at + 4) {
            Some(b) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            None => 0,
        }
    }
    /// Where the units after the root are: a place to go on from.
    fn root(&self) -> u32 {
        offset(self.unit(0))
    }
    /// Follows all of `key`.
    fn follow(&self, mut from: u32, key: &[u8]) -> Option<u32> {
        for &b in key {
            let at = from ^ b as u32;
            let unit = self.unit(at);
            if unit & LABEL != b as u32 {
                return None;
            }
            from = at ^ offset(unit);
        }
        Some(from)
    }
    /// Reports the keys that go on from there with the beginning of `word`: how many bytes and
    /// characters of it, and the value.
    #[inline]
    fn prefixes(&self, mut from: u32, word: &[u8], mut found: impl FnMut(usize, i32, f64)) {
        let (mut characters, mut next) = (0, 0);
        for (i, &b) in word.iter().enumerate() {
            if i == next {
                characters += 1;
                next += width(b);
            }
            let at = from ^ b as u32;
            let unit = self.unit(at);
            if unit & LABEL != b as u32 {
                return;
            }
            from = at ^ offset(unit);
            if unit & LEAF != 0 {
                found(i + 1, characters, (self.unit(from) & !(1 << 31)) as f64 / VALUE_SCALE);
            }
        }
    }
}

type Encoded = SmallVec<[u8; 24]>;
/// grammar::encode: two bytes for a common Chinese character, no zero bytes.
fn encode(c: char, out: &mut Encoded) {
    let mut u = c as u32;
    if u < 0x80 {
        out.push(if u == 0 { 0xe0 } else { u as u8 });
    } else if (0x4000..0xa000).contains(&u) {
        let high = ((u >> 8) + 0x40) as u8;
        if u & 0xff == 0 {
            out.extend([0xe1, high]);
        } else {
            out.extend([high, u as u8]);
        }
    } else {
        let mut bits = 32;
        while bits > 0 && u & 0xfe00_0000 == 0 {
            bits -= 7;
            u <<= 7;
        }
        let bytes = (bits + 6) / 7;
        out.push(0xe0 | bytes as u8);
        for _ in 0..bytes {
            out.push((u >> 25) as u8 & 0x7f | 0x80);
            u <<= 7;
        }
    }
}
/// Length of an encoded character that begins with `b`.
fn width(b: u8) -> usize {
    match b {
        0..0x80 => 1,
        0xe0..0xf0 => (b & 0x0f) as usize + 1,
        _ => 2,
    }
}

/// The settings below `grammar`.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub collocation_max_length: i32,
    pub collocation_min_length: i32,
    pub collocation_penalty: f64,
    pub non_collocation_penalty: f64,
    pub weak_collocation_penalty: f64,
    pub rear_penalty: f64,
}
impl Default for Settings {
    fn default() -> Settings {
        Settings {
            collocation_max_length: 4,
            collocation_min_length: 3,
            collocation_penalty: -12.0,
            non_collocation_penalty: -12.0,
            weak_collocation_penalty: -24.0,
            rear_penalty: -18.0,
        }
    }
}
impl Settings {
    /// The plugin reads them only if there is a `grammar/language`.
    pub fn new(c: &Config) -> Settings {
        let d = Settings::default();
        let int = |key: &str, default: i32| c.get_int(key).unwrap_or(default);
        let double = |key: &str, default: f64| c.get_double(key).unwrap_or(default);
        Settings {
            collocation_max_length: int("grammar/collocation_max_length", d.collocation_max_length),
            collocation_min_length: int("grammar/collocation_min_length", d.collocation_min_length),
            collocation_penalty: double("grammar/collocation_penalty", d.collocation_penalty),
            non_collocation_penalty: double("grammar/non_collocation_penalty", d.non_collocation_penalty),
            weak_collocation_penalty: double("grammar/weak_collocation_penalty", d.weak_collocation_penalty),
            rear_penalty: double("grammar/rear_penalty", d.rear_penalty),
        }
    }
}

/// The end of a text that words may follow.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// Where its last characters lead to, and how many they are, the greatest number first. Those
    /// that no key begins with are left out.
    ends: SmallVec<[(u32, i32); 4]>,
    /// The number of characters that are looked at.
    characters: i32,
}
/// The beginning of a word.
#[derive(Clone, Debug, Default)]
pub struct Word {
    encoded: Encoded,
    /// Is that all of it?
    whole: bool,
}

pub struct Octagram {
    db: Rc<GramDb>,
    settings: Settings,
    /// So many characters are looked at on each side.
    reach: usize,
}
impl Octagram {
    pub fn new(db: Rc<GramDb>, settings: Settings) -> Octagram {
        let reach = (settings.collocation_max_length.saturating_sub(1)).clamp(0, MAX_ENCODED as i32) as usize;
        Octagram { db, settings, reach }
    }
    /// `parts`: the text in one piece or in several.
    pub fn context(&self, parts: &[&str]) -> Context {
        let mut last: SmallVec<[char; MAX_ENCODED]> = parts.iter().rev().flat_map(|p| p.chars().rev()).take(self.reach).collect();
        last.reverse();
        let mut key = Encoded::new();
        let mut starts: SmallVec<[usize; MAX_ENCODED]> = SmallVec::new();
        for &c in &last {
            starts.push(key.len());
            encode(c, &mut key);
        }
        let root = self.db.root();
        let n = starts.len();
        let end = |(i, &start): (usize, &usize)| Some((self.db.follow(root, &key[start..])?, (n - i) as i32));
        Context { ends: starts.iter().enumerate().filter_map(end).collect(), characters: n as i32 }
    }
    pub fn word(&self, text: &str) -> Word {
        let mut encoded = Encoded::new();
        let mut rest = text.chars();
        rest.by_ref().take(self.reach).for_each(|c| encode(c, &mut encoded));
        Word { encoded, whole: rest.next().is_none() }
    }
    /// Octagram::Query for a word that does not end the sentence.
    #[inline]
    pub fn query(&self, context: &Context, word: &Word) -> f64 {
        let s = &self.settings;
        let mut best = s.non_collocation_penalty;
        for &(from, characters) in &context.ends {
            self.db.prefixes(from, &word.encoded, |bytes, matched, value| {
                let all = characters == context.characters && bytes == word.encoded.len();
                let strong = characters + matched >= s.collocation_min_length || all;
                let new = value + if strong { s.collocation_penalty } else { s.weak_collocation_penalty };
                if new > best {
                    best = new;
                }
            });
        }
        best
    }
    /// The least a word costs at the end of a sentence, unless it is the first one.
    pub fn at_the_end(&self, word: &Word) -> f64 {
        let mut best = f64::NEG_INFINITY;
        if word.whole
            && let Some(from) = self.db.follow(self.db.root(), &word.encoded)
        {
            self.db.prefixes(from, b"$", |_, _, value| best = value + self.settings.rear_penalty);
        }
        best
    }
    /// What the first word costs: nothing is known about it.
    pub fn first(&self) -> f64 {
        self.settings.non_collocation_penalty
    }
}

/// Makes a file in the format of the plugin, for tests: a double array that is built in the simplest way.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::collections::{BTreeMap, HashSet};

    pub fn key(text: &str) -> Vec<u8> {
        let mut e = Encoded::new();
        text.chars().for_each(|c| encode(c, &mut e));
        e.to_vec()
    }
    #[derive(Default)]
    struct Node {
        value: Option<u32>,
        next: BTreeMap<u8, Node>,
    }
    /// No two nodes may have the same `base`: the labels alone tell whose unit it is.
    fn place(units: &mut Vec<Option<u32>>, bases: &mut HashSet<usize>, at: usize, label: u8, node: &Node) {
        // the unit of the value has the label 0
        let labels: Vec<u8> = node.value.map(|_| 0).into_iter().chain(node.next.keys().copied()).collect();
        let free = |units: &[Option<u32>], base: usize| labels.iter().all(|&l| units.get(base ^ l as usize).copied().flatten().is_none());
        let base = (1..).find(|&b| b != at && (at ^ b) < 1 << 21 && !bases.contains(&b) && free(units, b)).unwrap();
        bases.insert(base);
        let top = base | 0xff;
        if units.len() <= top {
            units.resize(top + 1, None);
        }
        for &l in &labels {
            units[base ^ l as usize] = Some(0); // taken
        }
        units[at] = Some(((at ^ base) as u32) << 10 | if node.value.is_some() { LEAF } else { 0 } | label as u32);
        if let Some(v) = node.value {
            units[base] = Some(1 << 31 | v);
        }
        for (&l, n) in &node.next {
            place(units, bases, base ^ l as usize, l, n);
        }
    }
    /// `keys` are in the encoding of the plugin.
    pub fn write(name: &str, keys: &[(Vec<u8>, f64)]) -> std::path::PathBuf {
        let mut root = Node::default();
        for (k, v) in keys {
            let n = k.iter().fold(&mut root, |n, b| n.next.entry(*b).or_default());
            n.value = Some((v * VALUE_SCALE) as u32);
        }
        let mut units = vec![Some(0)];
        place(&mut units, &mut HashSet::new(), 0, 0, &root);
        let mut out = b"Rime::Grammar/1.0".to_vec();
        out.resize(36, 0);
        out.extend((units.len() as u32).to_le_bytes());
        out.extend(4i32.to_le_bytes());
        units.iter().for_each(|u| out.extend(u.unwrap_or(0).to_le_bytes()));
        // tests run side by side, and Windows does not let a file be replaced that is in use
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{name}-{}-{n}.gram", std::process::id()));
        std::fs::write(&path, out).unwrap();
        path
    }
    pub fn model(name: &str, keys: &[(&str, f64)], settings: Settings) -> Octagram {
        let path = write(name, &keys.iter().map(|(k, v)| (key(k), *v)).collect::<Vec<_>>());
        Octagram::new(Rc::new(GramDb::open(&path).unwrap()), settings)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn encoding_is_that_of_the_plugin() {
        assert_eq!(key("a$"), b"a$");
        assert_eq!(key("\0"), [0xe0]);
        assert_eq!(key("中"), [0x8e, 0x2d]);
        assert_eq!(key("一"), [0xe1, 0x8e]); // U+4E00: the second byte would be zero
        assert_eq!(key("。"), [0xe3, 0x86, 0x80, 0x90]); // U+3002 << 14 in three groups of seven bits, from the top
        assert_eq!(key("é"), [0xe2, 0x8e, 0xc8]); // U+00E9 << 21
        assert_eq!(key("𠀀"), [0xe3, 0xc0, 0x80, 0x80]); // U+20000 << 14
        for text in ["a", "中", "一", "。", "é", "𠀀", "\0"] {
            assert_eq!(width(key(text)[0]), key(text).len(), "{text}");
        }
    }
    /// The same thing written the way the plugin does it.
    fn query(m: &Octagram, context: &str, word: &str, rear: bool) -> f64 {
        let w = m.word(word);
        if context.is_empty() {
            return m.first();
        }
        let q = m.query(&m.context(&[context]), &w);
        if rear { q.max(m.at_the_end(&w)) } else { q }
    }
    #[test]
    fn collocations_are_found_across_the_border() {
        let keys = [("你好", 2.0), ("天气好", 5.0), ("今天气好", 7.0), ("好$", 9.0), ("气", 30.0), ("气好的", 1.0), ("天气很好啊", 20.0)];
        let m = model("collocations", &keys, Settings::default());
        // two characters are few, but here they are all there is
        assert_eq!(query(&m, "你", "好", false), 2.0 - 12.0);
        // with something before them they count little: what is not known is better
        assert_eq!(query(&m, "们你", "好", false), -12.0);
        assert_eq!(query(&m, "天气", "好", false), 5.0 - 12.0);
        // the longest context that is looked at is three characters
        assert_eq!(query(&m, "就今天气", "好", false), 7.0 - 12.0);
        assert_eq!(query(&m, "不今天天气", "好", false), 5.0 - 12.0);
        // of a word, too, only the first three characters count
        assert_eq!(query(&m, "天气", "好得很的", false), 5.0 - 12.0);
        assert_eq!(query(&m, "天气", "很好啊", false), 20.0 - 12.0);
        // keys that lie within the context or that nothing follows are no collocations
        assert_eq!(query(&m, "天气", "坏", false), -12.0);
        assert_eq!(query(&m, "", "好", true), -12.0);
        // at the end of the sentence
        assert_eq!(query(&m, "们你", "好", true), 9.0 - 18.0);
        assert_eq!(query(&m, "天气", "好", true), 5.0 - 12.0);
        assert_eq!(query(&m, "们你", "坏", true), -12.0);
    }
    #[test]
    fn a_word_longer_than_the_reach_has_no_end() {
        let s = Settings { collocation_max_length: 3, ..Default::default() };
        let m = model("rear", &[("好人$", 9.0), ("好人", 1.0)], s);
        assert_eq!(query(&m, "你", "好人", true), 9.0 - 18.0);
        assert_eq!(query(&m, "你", "好人们", true), -12.0);
        let none = Octagram::new(m.db.clone(), Settings { collocation_max_length: 1, ..Default::default() });
        assert_eq!(query(&none, "你", "好人", true), -12.0);
    }
    #[test]
    fn damaged_files_are_harmless() {
        let path = write("damaged", &[(key("你好"), 2.0), (key("好人$"), 9.0)]);
        let good = std::fs::read(&path).unwrap();
        let open = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            GramDb::open(&path).map(Rc::new)
        };
        assert!(open(b"Rime::Table/1.0").is_err());
        assert!(open(&good[..30]).is_err());
        assert!(open(&good[..44]).is_err());
        let mut nowhere = good.clone();
        nowhere[40..44].copy_from_slice(&i32::MIN.to_le_bytes());
        assert!(open(&nowhere).is_err());
        let mut seed = 1u64;
        for _ in 0..200 {
            let mut bad = good[..good.len() - (seed >> 40) as usize % 900].to_vec();
            for _ in 0..40 {
                seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                let at = 44 + (seed >> 33) as usize % (bad.len() - 44);
                bad[at] = (seed >> 25) as u8;
            }
            let m = Octagram::new(open(&bad).unwrap(), Settings::default());
            query(&m, "你", "好人", true);
            query(&m, "你好", "好", true);
        }
    }
    #[test]
    fn a_context_may_come_in_pieces() {
        let m = model("pieces", &[("天气好", 5.0)], Settings::default());
        let w = m.word("好");
        assert_eq!(m.query(&m.context(&["今天", "气"]), &w), -7.0);
        assert_eq!(m.query(&m.context(&["", "天气"]), &w), -7.0);
        assert!(m.context(&["", ""]).ends.is_empty());
    }
}
