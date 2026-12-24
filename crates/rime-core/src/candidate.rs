// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of candidate.{h,cc} and of Phrase / Sentence / Spans from gear/translator_commons.
use crate::sym::Sym;
use rime_dict::DictEntry;
use rime_dict::script::Found;
use std::cell::{Cell, OnceCell, RefCell};
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

pub type Str = compact_str::CompactString;
pub type CandRef = Rc<Candidate>;
/// Candidates already shown in the menu; filters and merging look back at them.
pub type CandidateList = Rc<RefCell<Vec<CandRef>>>;

pub struct Candidate {
    /// Recognized by translators in the learning phase ("phrase", "user_phrase", "sentence", ...).
    pub ty: Cell<Sym>,
    /// [start, end) is the range of the input this candidate stands for.
    pub start: Cell<usize>,
    pub end: Cell<usize>,
    /// Not a number until somebody asks `quality()`.
    pub quality: Cell<f64>,
    pub body: Body,
    /// What an entry of the schema menu does.
    pub command: Option<Rc<dyn SwitcherCommand>>,
}

pub enum Body {
    Simple {
        text: Str,
        comment: Str,
        preedit: Str,
    },
    Shadow { item: CandRef, text: Str, comment: Str, inherit_comment: bool },
    /// `more`: the others with the same text.
    Uniquified { text: Str, comment: Str, first: CandRef, more: RefCell<Vec<CandRef>> },
    Phrase(Phrase),
}

/// What happens when an entry of the schema menu is chosen.
pub trait SwitcherCommand {
    fn keyword(&self) -> &str;
    fn apply(&self, switcher: &Rc<crate::gear::switcher::Switcher>);
}

/// The dictionary entry of a phrase. Most phrases are only looked at, so everything but the text
/// can wait until somebody needs it.
#[derive(Default)]
pub struct LazyEntry {
    /// `None` if the entry was there from the beginning.
    text: Option<Text>,
    made: OnceCell<Box<DictEntry>>,
    maker: Option<(Rc<dyn PhraseSyllabifier>, Found)>,
}
enum Text {
    /// In the memory of a dictionary that `maker` keeps open.
    Lasting(&'static str),
    Copy(Str),
}
impl LazyEntry {
    pub fn new(text: Str, maker: Rc<dyn PhraseSyllabifier>, word: Found) -> LazyEntry {
        LazyEntry { text: Some(Text::Copy(text)), made: OnceCell::new(), maker: Some((maker, word)) }
    }
    /// The same without a copy of the text.
    /// # Safety
    /// The text has to stay where it is as long as there is a reference to `maker`.
    #[inline]
    pub unsafe fn lasting(text: &str, maker: Rc<dyn PhraseSyllabifier>, word: Found) -> LazyEntry {
        // SAFETY: `text` is used while `maker` exists only.
        let text = unsafe { std::mem::transmute::<&str, &'static str>(text) };
        LazyEntry { text: Some(Text::Lasting(text)), made: OnceCell::new(), maker: Some((maker, word)) }
    }
    /// What was found in the dictionary, if the entry is made from that.
    pub fn word(&self) -> Option<&Found> {
        self.maker.as_ref().map(|m| &m.1)
    }
    #[inline]
    fn known_text(&self) -> &str {
        match &self.text {
            Some(Text::Lasting(t)) => t,
            Some(Text::Copy(t)) => t,
            None => &(**self).text,
        }
    }
    /// Does it have a comment or a preedit of its own? Cheap for those that do not.
    #[inline]
    fn own(&self, get: impl FnOnce(&DictEntry) -> &Str) -> Option<&Str> {
        if self.text.is_some() { None } else { Some(get(self)).filter(|s| !s.is_empty()) }
    }
}
impl From<DictEntry> for LazyEntry {
    fn from(e: DictEntry) -> LazyEntry {
        LazyEntry { text: None, made: OnceCell::from(Box::new(e)), maker: None }
    }
}
impl Deref for LazyEntry {
    type Target = DictEntry;
    fn deref(&self) -> &DictEntry {
        self.made.get_or_init(|| Box::new(self.maker.as_ref().map(|(m, w)| m.make(w)).unwrap_or_default()))
    }
}
impl DerefMut for LazyEntry {
    fn deref_mut(&mut self) -> &mut DictEntry {
        let _ = &**self;
        self.text = None;
        self.made.get_mut().expect("just made")
    }
}

pub struct Phrase {
    /// Name of the user dictionary that may learn from this phrase.
    pub language: Option<Sym>,
    pub entry: LazyEntry,
    /// Present for sentences: the words they were made of.
    pub sentence: Option<Box<Sentence>>,
    /// Knows how the input splits into syllables; also produces preedit and comment on demand.
    /// If there is none, the maker of the entry takes its place: see `syllabifier()`.
    pub syllabifier: Option<Rc<dyn PhraseSyllabifier>>,
    /// Computed on first use: only the highlighted candidate ever shows its preedit.
    pub preedit: OnceCell<Str>,
    pub comment: OnceCell<Str>,
}

#[derive(Clone, Default)]
pub struct Sentence {
    pub components: Vec<DictEntry>,
    pub word_lengths: Vec<usize>,
}

pub trait PhraseSyllabifier {
    /// Syllable boundaries of the phrase, as absolute input positions.
    fn syllabify(&self, start: usize, end: usize, phrase: &Phrase) -> Spans;
    /// Used when `entry.preedit` / `entry.comment` are empty.
    fn preedit(&self, start: usize, end: usize, phrase: &Phrase) -> Str;
    fn comment(&self, start: usize, end: usize, phrase: &Phrase) -> Str;
    /// For candidates that were made without one.
    fn quality(&self, _phrase: &Phrase) -> f64 {
        0.0
    }
    /// `text`, for the input from the beginning of the segment to `end`, has been committed: a
    /// candidate, or several ones chosen one after another.
    fn chosen(&self, _end: usize, _text: &str) {}
    /// This candidate, which ends there, is a part of what is being committed. It was the one with that number.
    fn spoken(&self, _end: usize, _phrase: &Phrase, _index: usize) {}
    /// The whole entry of a word. Comment and preedit are left to the functions above.
    fn make(&self, _word: &Found) -> DictEntry {
        DictEntry::default()
    }
}

impl Phrase {
    pub fn new(language: Option<Sym>, entry: impl Into<LazyEntry>) -> Phrase {
        Phrase { language, entry: entry.into(), sentence: None, syllabifier: None, preedit: OnceCell::new(), comment: OnceCell::new() }
    }
    #[inline]
    pub fn syllabifier(&self) -> Option<&Rc<dyn PhraseSyllabifier>> {
        self.syllabifier.as_ref().or(self.entry.maker.as_ref().map(|m| &m.0))
    }
    /// The part of the code that was actually typed (predictions have more).
    pub fn matching_code(&self) -> &[i32] {
        let n = self.entry.matching_code_size as usize;
        if n == 0 { &self.entry.code } else { &self.entry.code[..n.min(self.entry.code.len())] }
    }
}

impl Candidate {
    pub fn simple(ty: Sym, start: usize, end: usize, text: impl Into<Str>) -> Candidate {
        Self::simple_full(ty, start, end, text, "", "")
    }
    pub fn simple_full(
        ty: Sym,
        start: usize,
        end: usize,
        text: impl Into<Str>,
        comment: impl Into<Str>,
        preedit: impl Into<Str>,
    ) -> Candidate {
        Self::with_body(ty, start, end, 0.0, Body::Simple {
            text: text.into(),
            comment: comment.into(),
            preedit: preedit.into(),
        })
    }
    pub fn with_body(ty: Sym, start: usize, end: usize, quality: f64, body: Body) -> Candidate {
        Candidate { ty: Cell::new(ty), start: Cell::new(start), end: Cell::new(end), quality: Cell::new(quality), body, command: None }
    }
    /// ShadowCandidate(item, type, text, comment, inherit_comment)
    pub fn shadow(item: CandRef, ty: Sym, text: impl Into<Str>, comment: impl Into<Str>, inherit_comment: bool) -> Candidate {
        Self::with_body(ty, item.start.get(), item.end.get(), item.quality.get(), Body::Shadow {
            text: text.into(),
            comment: comment.into(),
            inherit_comment,
            item,
        })
    }
    /// UniquifiedCandidate(item, type, text, comment)
    pub fn uniquified(item: CandRef, ty: Sym, text: impl Into<Str>, comment: impl Into<Str>) -> Candidate {
        Self::with_body(ty, item.start.get(), item.end.get(), item.quality.get(), Body::Uniquified {
            text: text.into(),
            comment: comment.into(),
            first: item,
            more: RefCell::default(),
        })
    }
    /// UniquifiedCandidate::Append
    pub fn append(&self, item: CandRef) {
        if let Body::Uniquified { more, .. } = &self.body {
            // the best of all; unknown as soon as one is unknown
            let (old, new) = (self.quality.get(), item.quality.get());
            self.quality.set(if old.is_nan() || new.is_nan() { f64::NAN } else { old.max(new) });
            more.borrow_mut().push(item);
        }
    }
    pub fn quality(&self) -> f64 {
        let known = self.quality.get();
        if !known.is_nan() {
            return known;
        }
        let q = match &self.body {
            Body::Phrase(p) => p.syllabifier().map_or(0.0, |s| s.quality(p)),
            Body::Shadow { item, .. } => item.quality(),
            Body::Uniquified { first, more, .. } => more.borrow().iter().map(|i| i.quality()).fold(first.quality(), f64::max),
            Body::Simple { .. } => 0.0,
        };
        self.quality.set(q);
        q
    }

    pub fn text(&self) -> Str {
        self.text_str().into()
    }
    pub fn text_str(&self) -> &str {
        match &self.body {
            Body::Simple { text, .. } => text,
            Body::Shadow { item, text, .. } | Body::Uniquified { first: item, text, .. } => {
                if text.is_empty() { item.text_str() } else { text }
            }
            Body::Phrase(p) => p.entry.known_text(),
        }
    }
    #[inline]
    pub fn with_text<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        f(self.text_str())
    }
    pub fn comment(&self) -> Str {
        self.comment_str().into()
    }
    pub fn comment_str(&self) -> &str {
        match &self.body {
            Body::Simple { comment, .. } | Body::Shadow { comment, inherit_comment: false, .. } => comment,
            Body::Shadow { item, comment, .. } | Body::Uniquified { first: item, comment, .. } => {
                if comment.is_empty() { item.comment_str() } else { comment }
            }
            Body::Phrase(p) => p.comment.get_or_init(|| match (p.entry.own(|e| &e.comment), p.syllabifier()) {
                (Some(c), _) => c.clone(),
                (None, Some(s)) => s.comment(self.start.get(), self.end.get(), p),
                _ => Str::default(),
            }),
        }
    }
    #[inline]
    pub fn with_comment<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        f(self.comment_str())
    }
    pub fn preedit(&self) -> Str {
        self.preedit_str().into()
    }
    pub fn preedit_str(&self) -> &str {
        match &self.body {
            Body::Simple { preedit, .. } => preedit,
            Body::Shadow { item, .. } | Body::Uniquified { first: item, .. } => item.preedit_str(),
            Body::Phrase(p) => p.preedit.get_or_init(|| match (p.entry.own(|e| &e.preedit), p.syllabifier()) {
                (Some(c), _) => c.clone(),
                (None, Some(s)) => s.preedit(self.start.get(), self.end.get(), p),
                _ => Str::default(),
            }),
        }
    }
    pub fn as_phrase(&self) -> Option<&Phrase> {
        if let Body::Phrase(p) = &self.body { Some(p) } else { None }
    }
    /// Phrase::spans()
    pub fn spans(&self) -> Spans {
        match self.as_phrase() {
            Some(p) => match p.syllabifier() {
                Some(s) => s.syllabify(self.start.get(), self.end.get(), p),
                None => Spans::default(),
            },
            None => Spans::default(),
        }
    }

    /// Candidate::GetGenuineCandidate: unwraps uniquified and shadow candidates.
    pub fn genuine(cand: &CandRef) -> CandRef {
        let first = match &cand.body {
            Body::Uniquified { first, .. } => first.clone(),
            _ => cand.clone(),
        };
        Self::unshadow(first)
    }
    /// Candidate::GetGenuineCandidates
    pub fn genuine_all(cand: &CandRef) -> Vec<CandRef> {
        match &cand.body {
            Body::Uniquified { first, more, .. } => {
                std::iter::once(first).chain(more.borrow().iter()).cloned().map(Self::unshadow).collect()
            }
            _ => vec![Self::unshadow(cand.clone())],
        }
    }
    fn unshadow(mut c: CandRef) -> CandRef {
        while let Body::Shadow { item, .. } = &c.body {
            let next = item.clone();
            c = next;
        }
        c
    }

    /// Negative when `self` goes first.
    pub fn compare(&self, other: &Candidate) -> i32 {
        // the one nearer to the beginning of the segment comes first
        let k = self.start.get() as i64 - other.start.get() as i64;
        if k != 0 {
            return if k < 0 { -1 } else { 1 };
        }
        // then the longer comes first
        let k = self.end.get() as i64 - other.end.get() as i64;
        if k != 0 {
            return if k > 0 { -1 } else { 1 };
        }
        let q = self.quality() - other.quality();
        if q != 0.0 {
            return if q > 0.0 { -1 } else { 1 };
        }
        0
    }
}

/// Sorted set of syllable boundaries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spans {
    vertices: Vec<usize>,
}
impl Spans {
    pub fn from_vertices(vertices: Vec<usize>) -> Spans {
        Spans { vertices }
    }
    pub fn vertices(&self) -> &[usize] {
        &self.vertices
    }
    pub fn add_vertex(&mut self, v: usize) {
        if let Err(i) = self.vertices.binary_search(&v) {
            self.vertices.insert(i, v);
        }
    }
    pub fn add_span(&mut self, start: usize, end: usize) {
        self.add_vertex(start);
        self.add_vertex(end);
    }
    pub fn add_spans(&mut self, o: &Spans) {
        for &v in &o.vertices {
            self.add_vertex(v);
        }
    }
    pub fn clear(&mut self) {
        self.vertices.clear();
    }
    /// Moves by syllable; returns `caret_pos` itself when there is nowhere to go.
    pub fn previous_stop(&self, caret_pos: usize) -> usize {
        self.vertices.iter().rev().copied().find(|&v| v < caret_pos).unwrap_or(caret_pos)
    }
    pub fn next_stop(&self, caret_pos: usize) -> usize {
        self.vertices.iter().copied().find(|&v| v > caret_pos).unwrap_or(caret_pos)
    }
    pub fn count_between(&self, start: usize, end: usize) -> usize {
        self.vertices.iter().filter(|&&v| v > start && v <= end).count()
    }
    pub fn count(&self) -> usize {
        self.vertices.len().saturating_sub(1)
    }
    pub fn start(&self) -> usize {
        self.vertices.first().copied().unwrap_or(0)
    }
    pub fn end(&self) -> usize {
        self.vertices.last().copied().unwrap_or(0)
    }
    pub fn has_vertex(&self, v: usize) -> bool {
        self.vertices.binary_search(&v).is_ok()
    }
}
