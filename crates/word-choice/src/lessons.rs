// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What stands in texts that the user has given: which token follows which characters, and how often.
//!
//! The network has read a lot, but not the thesis that somebody is writing. In that, the same terms and turns come again and
//! again. So the network's opinion about the next token is mixed with what the texts have after the same characters: the
//! longer the characters are that have been seen before, and the more often, the more the texts have to say. That is an
//! n-gram model with the network below it instead of shorter and shorter contexts. Nothing has to be trained: the texts are
//! counted, which takes a moment, and they can be taken away again.
//!
//! Only the few tokens that the texts know in a place are touched, so this costs next to nothing beside the network.
//!
//! The counting is done once, when the texts are learned, and kept in a file beside the compiled dictionaries
//! (`<pack>.counts`, see `Measured::store`). At the start of the engine the file is mapped, not read: a million
//! characters cost a few milliseconds and no private memory. A file that was made for another model, another
//! dictionary or other texts, or that is damaged, is not trusted; the texts are then counted as before.
use crate::LanguageModel;
use ime_lm::Adviser;
use memmap2::Mmap;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// So many characters before a token are looked at, at most.
pub const ORDER: usize = 6;
/// Of what follows a context, only so many tokens are kept, the most frequent ones.
const FOLLOWERS: usize = 64;
/// Beyond this many tokens of texts, what has been seen only once is not worth its place.
const LONG: usize = 300_000;
/// Tokens that belong to the subject: at least so often there, that much more often than elsewhere, and not more of them.
const THEME: f32 = 3.0;
const MORE: f32 = 3.0;
const THEMES: usize = 256;

/// How much the texts have to say.
#[derive(Clone, Copy, Debug)]
pub struct Trust {
    /// If the last so many characters have been seen before, and very often: the part that comes from the texts. The first one
    /// is for a place that they do not know: then it is how often the tokens of the subject are there at all.
    pub parts: [f32; ORDER + 1],
    /// What has been seen so many times counts for half of that.
    pub half: f32,
    /// Contexts of this length at most.
    pub order: usize,
    /// How much all of that counts depends on whether somebody is writing the same kind of text now. Each word before the
    /// caret says something about that: this is the logarithm of the odds before anything is known, by how much a word
    /// that speaks for it or against it moves them, and how far they can get.
    pub before: f32,
    pub evidence: f32,
    pub sure: f32,
    /// Words that the texts would have in common with any others, for the estimate of how often each of them is there.
    pub smooth: f32,
}
impl Default for Trust {
    fn default() -> Trust {
        Trust { parts: [0.05, 0.15, 0.3, 0.45, 0.55, 0.6, 0.65], half: 1.0, order: ORDER, before: 0.0, evidence: 0.2, sure: 4.0, smooth: 2000.0 }
    }
}

/// Where the followers of a context are, how many different ones there were, and how often it has been seen.
#[derive(Clone, Copy, Debug)]
struct Span {
    from: u32,
    len: u32,
    kinds: f32,
    total: f32,
}

/// A context is known by its characters, the last one first, and by how many they are.
#[derive(Clone, Copy, Default)]
struct Key {
    hash: u64,
    len: u64,
}
impl Key {
    fn before(self, c: char) -> Key {
        let h = (self.hash ^ c as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        Key { hash: h ^ h >> 29, len: self.len + 1 }
    }
    fn number(self) -> u64 {
        let h = self.hash.wrapping_mul(0xd6e8_feb8_6659_fd93);
        (h ^ h >> 32) & !7 | self.len
    }
    /// For the last character, the last two, and so on.
    fn all(last: &[char]) -> impl Iterator<Item = u64> {
        last.iter().scan(Key::default(), |k, &c| {
            *k = k.before(c);
            Some(k.number())
        })
    }
}

/// What is kept of what has been counted. The longer the texts, the more is given up: what has been seen only once
/// first, and of that the longest contexts, so that a shelf of books still fits into a few dozen megabytes.
fn kept(key: u64, total: u32, tokens: usize) -> bool {
    /// In which order kinds of contexts are given up: by how often they are there first, then by how long they are.
    fn rank(order: usize, total: u32) -> u32 {
        (total.max(1) - 1) * ORDER as u32 + (ORDER - order) as u32 + 1
    }
    // Two steps for each doubling beyond the length where all contexts still fit, and one more at the beginning of
    // each, so that a shelf of books stays within a few dozen megabytes.
    let step = if tokens <= LONG { 0 } else { 2 * ((tokens / LONG).ilog2() + 1) + 1 };
    rank((key & 7) as usize, total) > step
}

/// What has been counted of some texts, before what the model itself expects is mixed in.
pub struct Measured {
    /// The contexts by number, the smallest first.
    keys: Vec<u64>,
    spans: Vec<Span>,
    followers: Vec<(u32, f32)>,
    /// The characters of each token, the last one first, as many as are needed.
    ends: Vec<Box<[char]>>,
    /// How often each token stands in the texts, by token.
    often: Vec<u32>,
    tokens: usize,
}

/// How much more often each token is in these texts than in others, as a logarithm, and the tokens of the subject with
/// the part that each of them has in all of the texts.
fn subject(often: &[u32], usual: &[f32], tokens: usize, smooth: f32) -> (Vec<f32>, Vec<(u32, f32)>) {
    let everywhere: f32 = usual.iter().sum();
    let known: f32 = often.iter().zip(usual).filter(|(_, u)| **u > 0.0).map(|(c, _)| *c as f32).sum();
    let mut typical = vec![0.0; often.len()];
    for ((t, &c), &u) in typical.iter_mut().zip(often).zip(usual) {
        let usual = u / everywhere;
        if usual > 0.0 {
            *t = ((c as f32 + smooth * usual) / ((known + smooth) * usual)).ln();
        }
    }
    let mut themes: Vec<(u32, f32)> = (0..often.len() as u32)
        .map(|t| (t, often[t as usize] as f32))
        .filter(|&(t, c)| c >= THEME && typical[t as usize] > MORE.ln())
        .collect();
    themes.sort_by(|a, b| (b.1 * typical[b.0 as usize]).total_cmp(&(a.1 * typical[a.0 as usize])));
    themes.truncate(THEMES);
    themes.iter_mut().for_each(|t| t.1 /= (tokens as f32).max(1.0));
    (typical, themes)
}

// ---- the file of counts ----

/// What a file of counts begins with, and how large that beginning is.
const MAGIC: &[u8; 8] = b"RIMECNTS";
const VERSION: u32 = 1;
const HEADER: usize = 128;

/// A part of a mapped file: where it begins and how many numbers it holds.
#[derive(Clone, Copy)]
struct Part {
    at: usize,
    len: usize,
}

/// A file of counts that is mapped. Everything is checked when it is opened, so that the numbers can be read where
/// they lie, without copying them: a million characters take no private memory then.
#[derive(Clone)]
struct Stored {
    map: Arc<Mmap>,
    often: Part,
    end_at: Part,
    end_chars: Part,
    keys: Part,
    from: Part,
    len: Part,
    kinds: Part,
    total: Part,
    tokens: Part,
    counts: Part,
}
impl Stored {
    /// The numbers of a part. Every part was checked when the file was opened: it lies inside the file, at an address
    /// that is a multiple of eight, and holds as many numbers as the header says.
    fn slice<T: Copy>(&self, part: Part) -> &[T] {
        debug_assert!(part.at + part.len * size_of::<T>() <= self.map.len());
        unsafe { std::slice::from_raw_parts(self.map.as_ptr().add(part.at).cast::<T>(), part.len) }
    }
    fn keys(&self) -> &[u64] {
        self.slice(self.keys)
    }
    fn token_counts(&self) -> (Part, Part) {
        (self.tokens, self.counts)
    }
    /// The characters of a token, the last one first.
    fn end(&self, t: u32) -> &[char] {
        let at = self.slice::<u32>(self.end_at);
        let (Some(&from), Some(&to)) = (at.get(t as usize), at.get(t as usize + 1)) else { return &[] };
        // The characters were checked when the file was opened, and the part is a multiple of eight from the start.
        let chars = self.slice::<u32>(self.end_chars);
        let (from, to) = (from as usize, to as usize);
        if from >= to || to > chars.len() {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(chars.as_ptr().add(from).cast::<char>(), to - from) }
    }
}

/// Where the numbers of a file of counts lie, one after the other, each part at a multiple of eight.
struct Layout {
    often: Part,
    end_at: Part,
    end_chars: Part,
    keys: Part,
    from: Part,
    len: Part,
    kinds: Part,
    total: Part,
    tokens: Part,
    counts: Part,
    len_all: usize,
}
impl Layout {
    fn of(n: usize, chars: usize, contexts: usize, followers: usize) -> Layout {
        let mut at = HEADER;
        let mut part = |count: usize, size: usize| {
            let p = Part { at, len: count };
            at = (at + count * size).next_multiple_of(8);
            p
        };
        Layout {
            often: part(n, 4),
            end_at: part(n + 1, 4),
            end_chars: part(chars, 4),
            keys: part(contexts, 8),
            from: part(contexts, 4),
            len: part(contexts, 2),
            kinds: part(contexts, 4),
            total: part(contexts, 4),
            tokens: part(followers, 4),
            counts: part(followers, 4),
            len_all: at,
        }
    }
}

fn put32(out: &mut [u8], at: usize, v: u32) {
    if let Some(to) = out.get_mut(at..at + 4) {
        to.copy_from_slice(&v.to_le_bytes());
    }
}
fn put64(out: &mut [u8], at: usize, v: u64) {
    if let Some(to) = out.get_mut(at..at + 8) {
        to.copy_from_slice(&v.to_le_bytes());
    }
}
fn get32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn get64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}
/// Writes numbers where they lie, as `ime-lm` writes its sections: the machines this runs on are little endian.
fn put<T: Copy>(out: &mut [u8], part: Part, values: &[T]) {
    if part.len == values.len() && part.at + part.len * size_of::<T>() <= out.len() {
        let bytes = unsafe { std::slice::from_raw_parts(values.as_ptr().cast::<u8>(), size_of_val(values)) };
        out[part.at..part.at + bytes.len()].copy_from_slice(bytes);
    }
}
/// A check over everything, so that a file that was damaged or cut short is noticed before anything is read from it.
/// The checksum itself is left out, so that it can be written into the same bytes that it covers.
fn checksum(head: &[u8], body: &[u8]) -> u64 {
    const P: [u64; 4] = [0x9e37_79b9_7f4a_7c15, 0xc2b2_ae3d_27d4_eb4f, 0x1656_67b1_9e37_79f9, 0x85eb_ca77_c2b2_ae63];
    let mut lanes = [0x243f_6a88_85a3_08d3u64, 0x1319_8a2e_0370_7344, 0xa409_3822_299f_31d0, 0x082e_fa98_ec4e_6c89];
    let mut eat = |b: &[u8]| {
        let mut chunks = b.chunks_exact(32);
        for c in &mut chunks {
            for (i, lane) in lanes.iter_mut().enumerate() {
                let v = u64::from_le_bytes(c[i * 8..i * 8 + 8].try_into().unwrap_or_default());
                *lane = (*lane ^ v).wrapping_mul(P[i]).rotate_left(29);
            }
        }
        for &x in chunks.remainder() {
            lanes[0] = (lanes[0] ^ x as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
        }
    };
    eat(head);
    eat(body);
    let mut h = lanes.iter().fold(0u64, |h, l| (h ^ l).wrapping_mul(0x1656_67b1_9e37_79f9).rotate_left(31));
    h = (h ^ (head.len() + body.len()) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h ^ h >> 29
}

/// Where the contexts of a text are, how often they were seen, and what followed them.
#[derive(Clone)]
enum Contexts {
    /// Counted just now, in memory.
    Here { keys: Vec<u64>, spans: Vec<Span>, followers: Vec<(u32, f32)> },
    /// Counted when the texts were learned, in a file that is mapped.
    There(Stored),
}

/// The tokens that follow a context: in memory side by side, in a file in two parts.
enum List<'a> {
    Pairs(&'a [(u32, f32)]),
    Apart(&'a [u32], &'a [u32]),
}
impl<'a> List<'a> {
    fn iter(&self) -> ListIter<'a> {
        match *self {
            List::Pairs(pairs) => ListIter::Pairs(pairs.iter()),
            List::Apart(tokens, counts) => ListIter::Apart(tokens.iter().zip(counts.iter())),
        }
    }
}
enum ListIter<'a> {
    Pairs(std::slice::Iter<'a, (u32, f32)>),
    Apart(std::iter::Zip<std::slice::Iter<'a, u32>, std::slice::Iter<'a, u32>>),
}
impl Iterator for ListIter<'_> {
    type Item = (u32, f32);
    fn next(&mut self) -> Option<(u32, f32)> {
        match self {
            ListIter::Pairs(pairs) => pairs.next().copied(),
            ListIter::Apart(pairs) => pairs.next().map(|(&t, &c)| (t, c as f32)),
        }
    }
}

/// A context that the texts know, and what follows it.
struct Found<'a> {
    kinds: f32,
    total: f32,
    list: List<'a>,
}
impl Contexts {
    fn find(&self, key: u64) -> Option<Found<'_>> {
        match self {
            Contexts::Here { keys, spans, followers } => {
                let i = keys.binary_search(&key).ok()?;
                let span = spans.get(i)?;
                let from = span.from as usize;
                let list = followers.get(from..from + span.len as usize)?;
                Some(Found { kinds: span.kinds, total: span.total, list: List::Pairs(list) })
            }
            Contexts::There(s) => {
                let i = s.keys().binary_search(&key).ok()?;
                let from = *s.slice::<u32>(s.from).get(i)? as usize;
                let len = *s.slice::<u16>(s.len).get(i)? as usize;
                let kinds = *s.slice::<u32>(s.kinds).get(i)? as f32;
                let total = *s.slice::<u32>(s.total).get(i)? as f32;
                let (tokens, counts) = s.token_counts();
                let (tokens, counts) = (s.slice::<u32>(tokens), s.slice::<u32>(counts));
                let list = List::Apart(tokens.get(from..from + len)?, counts.get(from..from + len)?);
                Some(Found { kinds, total, list })
            }
        }
    }
}

/// The characters that each token ends with.
#[derive(Clone)]
enum Ends {
    Here(Vec<Box<[char]>>),
    There(Stored),
}

/// What has been counted.
#[derive(Clone)]
pub struct Counts {
    contexts: Contexts,
    ends: Ends,
    /// Tokens that belong to the subject, and the part that each of them has in all of the texts.
    themes: Vec<(u32, f32)>,
    /// How much more often each token is in these texts than in others, as a logarithm; 0 if nobody knows.
    typical: Vec<f32>,
    tokens: usize,
}

impl Measured {
    /// Counts what stands in the texts.
    pub fn of<'t>(model: &dyn LanguageModel, texts: impl Iterator<Item = &'t str>) -> Measured {
        let n = model.num_tokens();
        let ends: Vec<Box<[char]>> = (0..n as u32).map(|t| model.piece(t).chars().rev().take(ORDER).collect()).collect();
        let mut pairs: Vec<(u64, u32)> = Vec::new();
        let mut often = vec![0u32; n];
        let (mut spelled, mut last) = (Vec::new(), Vec::new());
        let mut tokens = 0usize;
        for text in texts {
            last.clear();
            // line breaks are read as spaces, see `ime_lm::Scorer::set_context`
            for (i, line) in text.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
                spelled.clear();
                if i == 0 { model.encode(line, &mut spelled) } else { model.encode(&[" ", line].concat(), &mut spelled) }
                for &t in &spelled {
                    if ends[t as usize].is_empty() {
                        last.clear(); // spelled in bytes
                        continue;
                    }
                    tokens += 1;
                    often[t as usize] += 1;
                    pairs.extend(Key::all(&last).map(|k| (k, t)));
                    let mut now: Vec<char> = ends[t as usize].to_vec();
                    now.extend(last.iter().take(ORDER.saturating_sub(now.len())));
                    last = now;
                }
            }
        }
        rayon::slice::ParallelSliceMut::par_sort_unstable(&mut pairs[..]);
        let mut keys = Vec::new();
        let mut spans = Vec::new();
        let mut followers: Vec<(u32, f32)> = Vec::new();
        for same in pairs.chunk_by(|a, b| a.0 == b.0) {
            let (key, total) = (same[0].0, same.len() as u32);
            if !kept(key, total, tokens) {
                continue;
            }
            let mut list: Vec<(u32, f32)> = same.chunk_by(|a, b| a.1 == b.1).map(|s| (s[0].1, s.len() as f32)).collect();
            let kinds = list.len() as f32;
            if list.len() > FOLLOWERS {
                list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
                list.truncate(FOLLOWERS);
            }
            spans.push(Span { from: followers.len() as u32, len: list.len() as u32, kinds, total: total as f32 });
            followers.extend_from_slice(&list);
            keys.push(key);
        }
        Measured { keys, spans, followers, ends, often, tokens }
    }

    /// The same, and what the model's own habits make of it. `usual`: how often each token is used elsewhere, on any
    /// scale; 0 if nobody knows.
    pub fn with(self, usual: &[f32], smooth: f32) -> Counts {
        let (typical, themes) = subject(&self.often, usual, self.tokens, smooth);
        Counts {
            contexts: Contexts::Here { keys: self.keys, spans: self.spans, followers: self.followers },
            ends: Ends::Here(self.ends),
            themes,
            typical,
            tokens: self.tokens,
        }
    }

    /// The counts as a file that `Counts::open` takes. `model` and `texts` are the fingerprints of what they were made
    /// from; `smooth` is part of how often each token is in the texts, so a file made with another is not used either.
    pub fn store(&self, model: u64, texts: u64, smooth: f32) -> Vec<u8> {
        let n = self.ends.len();
        let chars: usize = self.ends.iter().map(|e| e.len()).sum();
        let lay = Layout::of(n, chars, self.keys.len(), self.followers.len());
        let mut out = vec![0u8; lay.len_all];
        out.get_mut(..8).unwrap_or_default().copy_from_slice(MAGIC);
        put32(&mut out, 8, VERSION);
        put32(&mut out, 12, ORDER as u32);
        put32(&mut out, 16, FOLLOWERS as u32);
        put32(&mut out, 20, smooth.to_bits());
        put64(&mut out, 24, model);
        put64(&mut out, 32, texts);
        put64(&mut out, 40, self.tokens as u64);
        put64(&mut out, 48, n as u64);
        put64(&mut out, 56, self.keys.len() as u64);
        put64(&mut out, 64, self.followers.len() as u64);
        put64(&mut out, 72, chars as u64);
        put(&mut out, lay.often, &self.often);
        let mut end_at = Vec::with_capacity(n + 1);
        end_at.push(0);
        let mut end_chars: Vec<u32> = Vec::with_capacity(chars);
        for e in &self.ends {
            end_chars.extend(e.iter().map(|&c| c as u32));
            end_at.push(end_chars.len() as u32);
        }
        put(&mut out, lay.end_at, &end_at);
        put(&mut out, lay.end_chars, &end_chars);
        put(&mut out, lay.keys, &self.keys);
        let from: Vec<u32> = self.spans.iter().map(|s| s.from).collect();
        let len: Vec<u16> = self.spans.iter().map(|s| s.len as u16).collect();
        let kinds: Vec<u32> = self.spans.iter().map(|s| s.kinds as u32).collect();
        let total: Vec<u32> = self.spans.iter().map(|s| s.total as u32).collect();
        let (tokens, counts): (Vec<u32>, Vec<u32>) =
            self.followers.iter().map(|&(t, c)| (t, c as u32)).unzip();
        put(&mut out, lay.from, &from);
        put(&mut out, lay.len, &len);
        put(&mut out, lay.kinds, &kinds);
        put(&mut out, lay.total, &total);
        put(&mut out, lay.tokens, &tokens);
        put(&mut out, lay.counts, &counts);
        let sum = checksum(&out[..80], &out[88..]);
        put64(&mut out, 80, sum);
        out
    }
}

impl Counts {
    /// Counts what stands in the texts. `usual`: how often each token is used elsewhere, on any scale; 0 if nobody knows.
    pub fn new<'t>(model: &dyn LanguageModel, texts: impl Iterator<Item = &'t str>, usual: &[f32], smooth: f32) -> Counts {
        Measured::of(model, texts).with(usual, smooth)
    }

    /// Reads a file that `Measured::store` wrote. `None` if it was made for another model, another dictionary
    /// (`usual`) or other texts, or if anything about it does not fit, however it came to be damaged.
    pub fn open(file: Arc<Mmap>, model: u64, n: usize, usual: &[f32], smooth: f32, texts: u64) -> Option<Counts> {
        let b: &[u8] = &file;
        if b.get(..8)? != MAGIC || get32(b, 8)? != VERSION || get32(b, 12)? as usize != ORDER || get32(b, 16)? as usize != FOLLOWERS {
            return None;
        }
        if get32(b, 20)? != smooth.to_bits() || get64(b, 24)? != model || get64(b, 32)? != texts {
            return None;
        }
        let tokens = usize::try_from(get64(b, 40)?).ok()?;
        let stored_n = usize::try_from(get64(b, 48)?).ok()?;
        let contexts = usize::try_from(get64(b, 56)?).ok()?;
        let followers = usize::try_from(get64(b, 64)?).ok()?;
        let chars = usize::try_from(get64(b, 72)?).ok()?;
        if stored_n != n || n == 0 || usual.len() != n || contexts > followers {
            return None;
        }
        let lay = Layout::of(n, chars, contexts, followers);
        if lay.len_all != b.len() || get64(b, 80)? != checksum(&b[..80], &b[88..]) {
            return None;
        }
        let stored = Stored {
            map: file,
            often: lay.often,
            end_at: lay.end_at,
            end_chars: lay.end_chars,
            keys: lay.keys,
            from: lay.from,
            len: lay.len,
            kinds: lay.kinds,
            total: lay.total,
            tokens: lay.tokens,
            counts: lay.counts,
        };
        // The checksum says that nothing was changed; this says that the numbers mean something.
        let often = stored.slice::<u32>(stored.often).to_vec();
        let end_at = stored.slice::<u32>(stored.end_at);
        if end_at.len() != n + 1 || end_at.last() != Some(&(chars as u32)) || end_at.windows(2).any(|w| w[0] > w[1]) {
            return None;
        }
        if stored.slice::<u32>(stored.end_chars).iter().any(|&c| char::from_u32(c).is_none()) {
            return None;
        }
        // Everything that is read is looked up with a check, so a file that the checksum lets through can at worst say
        // something wrong, not reach outside itself. The characters are the one thing that has to be checked here,
        // because they are read as characters.
        let keys = stored.keys();
        if keys.iter().any(|k| (k & 7) as usize > ORDER) {
            return None;
        }
        let (typical, themes) = subject(&often, usual, tokens, smooth);
        drop(often);
        Some(Counts { contexts: Contexts::There(stored.clone()), ends: Ends::There(stored), themes, typical, tokens })
    }

    /// Tokens of the texts.
    pub fn len(&self) -> usize {
        self.tokens
    }
    /// How many contexts and followers there are.
    pub fn sizes(&self) -> (usize, usize) {
        match &self.contexts {
            Contexts::Here { keys, followers, .. } => (keys.len(), followers.len()),
            Contexts::There(s) => (s.keys.len, s.tokens.len),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.tokens == 0
    }
    /// How often something followed these characters; of a long text only the end is looked at.
    pub fn seen(&self, text: &[char]) -> f32 {
        let last: Vec<char> = text.iter().rev().take(ORDER).copied().collect();
        Key::all(&last).last().and_then(|k| self.contexts.find(k)).map_or(0.0, |s| s.total)
    }
    /// The characters of a token, the last one first.
    fn end(&self, t: u32) -> &[char] {
        match &self.ends {
            Ends::Here(ends) => ends.get(t as usize).map_or(&[][..], |e| e),
            Ends::There(stored) => stored.end(t),
        }
    }
    /// How likely it is that a text with these tokens is of the same kind.
    fn resemble(&self, context: &[u32], t: &Trust) -> f32 {
        // a word that comes again and again says it once
        let mut words = context.to_vec();
        words.sort_unstable();
        words.dedup();
        let sum: f32 = words.iter().filter_map(|&t| self.typical.get(t as usize)).sum();
        let odds = (t.before + t.evidence * sum).clamp(-t.sure, t.sure);
        1.0 / (1.0 + (-odds).exp())
    }
}


/// Tells what the texts have to say about what is being written.
pub struct Lessons {
    counts: Rc<Counts>,
    /// How likely it is that such a text is being written now.
    same: Rc<Cell<f32>>,
    pub trust: Trust,
    /// Room for one row, all 0 between two calls, and the tokens that are not.
    mixed: Vec<f32>,
    touched: Vec<u32>,
}
impl Lessons {
    /// Counts what stands in the texts. `usual`: how often each token is used elsewhere, on any scale; 0 if nobody knows.
    pub fn new<'t>(model: &dyn LanguageModel, texts: impl Iterator<Item = &'t str>, usual: &[f32], trust: Trust) -> Lessons {
        let counts = Counts::new(model, texts, usual, trust.smooth);
        Lessons::with(counts, trust, model.num_tokens())
    }
    /// The same from a file that `Measured::store` wrote for these texts, this model and this dictionary; counted again
    /// instead if it does not fit, see `Counts::open`.
    pub fn stored(model: &dyn LanguageModel, usual: &[f32], trust: Trust, texts: u64, file: Arc<Mmap>) -> Option<Lessons> {
        let counts = Counts::open(file, model.fingerprint(), model.num_tokens(), usual, trust.smooth, texts)?;
        Some(Lessons::with(counts, trust, model.num_tokens()))
    }
    fn with(counts: Counts, trust: Trust, n: usize) -> Lessons {
        let same = 1.0 / (1.0 + (-trust.before).exp());
        Lessons { counts: Rc::new(counts), same: Rc::new(Cell::new(same)), trust, mixed: vec![0.0; n], touched: Vec::new() }
    }
    pub fn counts(&self) -> &Rc<Counts> {
        &self.counts
    }
    /// How likely it is that such a text is being written, now and whenever it is asked.
    pub fn same(&self) -> &Rc<Cell<f32>> {
        &self.same
    }
    /// Changes the logarithms of probabilities after a text that ends with these characters, the last one first.
    pub fn mix(&mut self, last: &[char], row: &mut [f32]) {
        let c = &*self.counts;
        // From short contexts to long ones: each says how much it leaves to the shorter one, the more kinds of followers it has
        // the more (Witten and Bell). What the shortest one leaves goes to the subject, and from there to the network.
        let (mut left, mut part) = (1.0, self.trust.parts[0]);
        for (i, k) in Key::all(last).take(self.trust.order.min(ORDER)).enumerate() {
            let Some(s) = c.contexts.find(k) else { break };
            let pass = s.kinds / (s.total + s.kinds);
            for &t in &self.touched {
                self.mixed[t as usize] *= pass;
            }
            left *= pass;
            for (t, count) in s.list.iter() {
                let m = &mut self.mixed[t as usize];
                if *m == 0.0 {
                    self.touched.push(t);
                }
                *m += count / (s.total + s.kinds);
            }
            part = self.trust.parts[i + 1] * s.total / (s.total + self.trust.half);
        }
        for &(t, share) in &c.themes {
            let m = &mut self.mixed[t as usize];
            if *m == 0.0 {
                self.touched.push(t);
            }
            *m += left * share;
        }
        let given: f32 = self.touched.iter().map(|&t| self.mixed[t as usize]).sum();
        let part = part * self.same.get();
        let less = (1.0 - part * given.min(1.0)).max(1e-6).ln();
        row.iter_mut().for_each(|x| *x += less);
        for &t in &self.touched {
            let more = std::mem::take(&mut self.mixed[t as usize]) * part;
            let x = &mut row[t as usize];
            *x = (x.exp() + more).ln();
        }
        self.touched.clear();
    }
}
impl Adviser for Lessons {
    fn begin(&mut self, context: &[u32]) {
        self.same.set(self.counts.resemble(context, &self.trust));
    }
    fn advise(&mut self, before: &mut dyn Iterator<Item = u32>, row: &mut [f32]) {
        let mut last: Vec<char> = Vec::with_capacity(ORDER * 2);
        for t in before {
            let end = self.counts.end(t);
            if end.is_empty() || last.len() >= ORDER {
                break;
            }
            last.extend_from_slice(end);
        }
        last.truncate(ORDER);
        self.mix(&last, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::State;

    /// Each character is a token.
    struct Letters(Vec<char>);
    impl LanguageModel for Letters {
        fn num_tokens(&self) -> usize {
            self.0.len()
        }
        fn piece(&self, token: u32) -> &str {
            const ALL: &str = "甲乙丙丁戊己庚辛 ";
            let from = ALL.char_indices().nth(token as usize).map_or(0, |c| c.0);
            &ALL[from..from + ALL[from..].chars().next().map_or(0, char::len_utf8)]
        }
        fn encode(&self, text: &str, out: &mut Vec<u32>) {
            out.extend(text.chars().filter_map(|c| self.0.iter().position(|x| *x == c)).map(|i| i as u32));
        }
        fn set_context(&mut self, _: &str) {}
        fn context_state(&self) -> State {
            State(0)
        }
        fn context_tail(&self, _: usize, _: &mut Vec<(State, u32)>) {}
        fn child(&self, _: State, _: u32) -> Option<State> {
            None
        }
        fn log_probs(&self, _: State) -> &[f32] {
            &[]
        }
        fn extend(&mut self, _: &[(State, u32)], _: &mut Vec<State>) -> bool {
            false
        }
    }
    fn model() -> Letters {
        Letters("甲乙丙丁戊己庚辛 ".chars().collect())
    }
    fn lessons(text: &str) -> Lessons {
        let trust = Trust { before: 30.0, sure: 30.0, ..Default::default() };
        Lessons::new(&model(), [text].into_iter(), &[1.0; 9], trust)
    }
    /// The probabilities after these characters if the network knows nothing.
    fn after(l: &mut Lessons, text: &str) -> Vec<f32> {
        let last: Vec<char> = text.chars().rev().collect();
        let mut row = vec![(1.0f32 / 9.0).ln(); 9];
        l.mix(&last, &mut row);
        row.iter().map(|x| x.exp()).collect()
    }

    #[test]
    fn what_the_texts_have_there_becomes_likely() {
        let mut l = lessons("甲乙丙\n甲乙丙\n甲乙丙\n甲乙丁\n戊乙己");
        let p = after(&mut l, "辛甲乙");
        assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-3, "{p:?}");
        assert!(p[2] > p[3] && p[3] > p[5] && p[5] > p[6], "{p:?}");
        // the longer the characters are that are known, the more it says
        assert!(after(&mut l, "甲乙")[2] > after(&mut l, "辛乙")[2]);
        // nothing is known about this place
        let p = after(&mut l, "辛");
        assert!(p.iter().all(|x| (x - 1.0 / 9.0).abs() < 0.02), "{p:?}");
    }
    #[test]
    fn another_kind_of_text_is_left_alone() {
        let mut l = lessons("甲乙丙\n甲乙丙\n甲乙丙\n甲乙丁");
        let more = |l: &mut Lessons| after(l, "甲乙")[2] - 1.0 / 9.0;
        let much = more(&mut l);
        l.same.set(0.1);
        assert!(much > 0.1 && more(&mut l) < much / 5.0);
    }
    #[test]
    fn words_of_the_subject_tell_what_is_being_written() {
        let text = "甲乙".repeat(300);
        let trust = Trust { evidence: 1.0, ..Default::default() };
        let mut l = Lessons::new(&model(), [text.as_str()].into_iter(), &[1.0; 9], trust);
        l.begin(&[0, 1]);
        let same = l.same.get();
        l.begin(&[5, 6]);
        assert!(same > 0.5 && l.same.get() < 0.5, "{same} {}", l.same.get());
    }
    #[test]
    fn a_line_break_is_a_space() {
        let l = lessons("甲乙\n丙丁");
        assert_eq!((l.counts().seen(&['乙', ' ']), l.counts().seen(&['乙', '丙'])), (1.0, 0.0));
        assert_eq!(l.counts().len(), 5);
    }

    /// A file that is mapped, as the engine maps it.
    fn mapped(bytes: &[u8]) -> Arc<Mmap> {
        use std::io::Write;
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("word-choice-counts-{}-{n}.bin", std::process::id()));
        let mut file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).expect("a file for the counts");
        file.write_all(bytes).expect("the counts in it");
        file.sync_all().ok();
        let map = Arc::new(unsafe { Mmap::map(&file) }.expect("the counts mapped"));
        drop(file);
        // Windows keeps a mapped file until the mapping is gone, and a test may run again
        let _ = std::fs::remove_file(&path);
        map
    }
    fn usual() -> Vec<f32> {
        (0..9).map(|i| (i * i + 1) as f32).collect()
    }
    /// Some texts long enough to have contexts of every length, and to bring a subject forward.
    fn many_lines() -> String {
        let mut text = String::new();
        for i in 0..40 {
            text.push_str(&["甲乙丙丁戊", "乙丙丁戊己", "丙丁戊己庚", "甲乙丙戊辛"][i % 4]);
            text.push('\n');
        }
        text.push_str("乙丙丁戊己庚辛甲乙丙丁\n");
        text
    }

    #[test]
    fn stored_counts_are_the_counts_made_now() {
        let text = many_lines();
        let trust = Trust::default();
        let measured = Measured::of(&model(), [text.as_str()].into_iter());
        let bytes = measured.store(0, 4321, trust.smooth);
        let counts = Counts::open(mapped(&bytes), 0, 9, &usual(), trust.smooth, 4321).expect("a file that fits");
        let direct = Lessons::new(&model(), [text.as_str()].into_iter(), &usual(), trust);
        let stored = Lessons::with(counts, trust, 9);
        assert_eq!(direct.counts().len(), stored.counts().len());
        assert_eq!(direct.counts().themes, stored.counts().themes);
        assert_eq!(direct.counts().typical, stored.counts().typical);
        for tail in ["甲乙丙丁", "乙丙丁戊", "丁戊己庚", "辛甲乙丙", "戊辛", "癸"] {
            let last: Vec<char> = tail.chars().rev().collect();
            let seen: Vec<char> = tail.chars().collect();
            assert_eq!(direct.counts().seen(&seen), stored.counts().seen(&seen), "{tail}");
            let (mut a, mut b) = (vec![(1.0f32 / 9.0).ln(); 9], vec![(1.0f32 / 9.0).ln(); 9]);
            direct.clone_mix(&last, &mut a);
            stored.clone_mix(&last, &mut b);
            assert_eq!(a.iter().map(|x| x.to_bits()).collect::<Vec<_>>(), b.iter().map(|x| x.to_bits()).collect::<Vec<_>>(), "{tail}");
        }
    }
    #[test]
    fn a_file_for_other_texts_or_another_model_is_not_used() {
        let trust = Trust::default();
        let bytes = Measured::of(&model(), [many_lines().as_str()].into_iter()).store(7, 11, trust.smooth);
        let fits = |model, texts, smooth| Counts::open(mapped(&bytes), model, 9, &usual(), smooth, texts).is_some();
        assert!(fits(7, 11, trust.smooth));
        // another model, other texts, another dictionary, another smoothing
        assert!(!fits(8, 11, trust.smooth));
        assert!(!fits(7, 12, trust.smooth));
        assert!(!fits(7, 11, trust.smooth + 1.0));
        assert!(Counts::open(mapped(&bytes), 7, 8, &usual()[..8], trust.smooth, 11).is_none());
        assert!(Counts::open(mapped(&bytes), 7, 9, &[1.0; 9], trust.smooth, 11).is_some());
        // cut short
        assert!(Counts::open(mapped(&bytes[..bytes.len() - 1]), 7, 9, &usual(), trust.smooth, 11).is_none());
    }
    #[test]
    fn a_damaged_file_is_never_trusted() {
        let trust = Trust::default();
        let bytes = Measured::of(&model(), [many_lines().as_str()].into_iter()).store(7, 11, trust.smooth);
        let mut state = 0x243f_6a88u64;
        for _ in 0..500 {
            let mut damaged = bytes.clone();
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let at = (state >> 33) as usize % damaged.len();
            damaged[at] ^= 1 << (state >> 60 & 7);
            assert!(Counts::open(mapped(&damaged), 7, 9, &usual(), trust.smooth, 11).is_none(), "byte {at}");
        }
    }
    /// Mixes without needing the lessons to be changed: the row is the same as `Lessons::mix` takes.
    impl Lessons {
        fn clone_mix(&self, last: &[char], row: &mut [f32]) {
            // the same as `mix`, but on a copy, so that `self` can stay as it is
            let mut copy = Lessons::with((*self.counts).clone(), self.trust, self.mixed.len());
            copy.same.set(self.same.get());
            copy.mix(last, row);
        }
    }

    /// How long counting the texts takes at the start of the engine, and how much room it takes:
    ///   MODEL=<file.ime> TEXT=<file> cargo test --release -p word-choice --lib bench_counting -- --ignored --nocapture
    #[test]
    #[ignore = "measures; give MODEL and TEXT"]
    fn bench_counting() {
        use std::time::Instant;
        let (Ok(model), Ok(text)) = (std::env::var("MODEL"), std::env::var("TEXT")) else { return };
        let t = Instant::now();
        let model = crate::open_model(std::path::Path::new(&model)).expect("the model");
        println!("open the model: {:?}, {} tokens", t.elapsed(), model.num_tokens());
        let bytes = std::fs::read(text).expect("the text");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let usual = vec![1.0f32; model.num_tokens()];
        let trust = Trust::default();
        let t = Instant::now();
        let lessons = Lessons::new(&*model, [text.as_str()].into_iter(), &usual, trust);
        println!("count {:?} characters: {:?} -> {} tokens", text.chars().count(), t.elapsed(), lessons.counts().len());
        let (contexts, followers) = lessons.counts().sizes();
        println!("  {contexts} contexts, {followers} followers, {} themes", lessons.counts().themes.len());
        let t = Instant::now();
        let measured = Measured::of(&*model, [text.as_str()].into_iter());
        let bytes = measured.store(model.fingerprint(), 1, trust.smooth);
        println!("store {} bytes: {:?}", bytes.len(), t.elapsed());
        let t = Instant::now();
        let file = mapped(&bytes);
        println!("map it: {:?}", t.elapsed());
        let t = Instant::now();
        let opened = Counts::open(file, model.fingerprint(), model.num_tokens(), &usual, trust.smooth, 1).expect("a file that fits");
        println!("open it: {:?}, {} tokens", t.elapsed(), opened.len());
        // What one key costs when the texts say something about the place: the last characters that were read.
        let mut lessons = Lessons::with(opened, trust, model.num_tokens());
        let last: Vec<char> = text.chars().rev().take(ORDER).collect();
        let mut row = vec![0.0f32; model.num_tokens()];
        let mut times: Vec<f64> = (0..2000)
            .map(|_| {
                row.fill(0.0);
                let t = Instant::now();
                lessons.mix(&last, &mut row);
                t.elapsed().as_secs_f64() * 1e6
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("mix: p50 {:.1} us, p99 {:.1} us, max {:.1} us", times[times.len() / 2], times[times.len() * 99 / 100], times[times.len() - 1]);
    }
}
