// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/script_translator: phonetic input (Pinyin and the like).
//! The searching is done by `rime_dict::script::ScriptLookup`; this file decides in which order
//! its findings are shown, and what is learned from a commit.
use super::filters::text_key;
use super::commons::{TranslatorOptions, strings};
use super::memory::*;
use super::poet::{Lattice, Poet, Preference, create_grammar};
use crate::candidate::*;
use crate::composition::*;
use crate::engine::*;
use crate::sym;
use crate::translation::*;
use rime_dict::DictEntry;
use rime_dict::algebra::Projection;
use rime_dict::dictionary::Dictionary;
use rime_dict::hash::FxHashSet;
use rime_dict::script::*;
use smallvec::SmallVec;
use std::cell::{OnceCell, RefCell};
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::time::Instant;
use word_choice::Repair;

mod smart;
pub use smart::{Chooser, Reason, Tally, Tolerance, Weighing};
use smart::{Group, Smart, SmartTranslation, Spoken};

const MAX_CORRECTIONS: usize = 4;
/// Lookups kept for later; more are needed only while several segments have menus.
const SPARE_LOOKUPS: usize = 3;

type Lookup = Rc<RefCell<Kept>>;
/// What is kept from one key to the next.
struct Kept {
    words: ScriptLookup,
    /// Used only where `ScriptLookup::sentence` does not suffice.
    lattice: Lattice,
}
impl Deref for Kept {
    type Target = ScriptLookup;
    fn deref(&self) -> &ScriptLookup {
        &self.words
    }
}
impl DerefMut for Kept {
    fn deref_mut(&mut self) -> &mut ScriptLookup {
        &mut self.words
    }
}
fn kept(words: ScriptLookup) -> Lookup {
    Rc::new(RefCell::new(Kept { words, lattice: Lattice::default() }))
}

struct Shared {
    options: TranslatorOptions,
    memory: Memory,
    spelling_hints: usize,
    always_show_comments: bool,
    enable_correction: bool,
    enable_word_completion: bool,
    poet: Poet,
    /// Words with the same reading that a sentence may choose from. (A negative number has no limit in the C++.)
    max_homophones: usize,
    max_sentences: usize,
    /// Every word costs the same, and there is nothing to choose: that has a faster way of its own.
    simple_sentences: bool,
    /// Preedits that were asked for lately: see `Syllabifier::preedit`.
    preedits: RefCell<Vec<(u64, Str)>>,
    /// Lookups for other letters than those that were typed.
    others: RefCell<Vec<Lookup>>,
}
/// A power of two.
const PREEDITS: usize = 2048;

pub struct ScriptTranslator {
    shared: Rc<Shared>,
    /// Puts candidates in order by context, if the schema wants that.
    chooser: Option<Rc<RefCell<Chooser>>>,
    max_word_length: i32,
    core_word_length: i32,
    /// Shared with other sessions; `lookups` are siblings of it.
    first: OnceCell<Rc<ScriptLookup>>,
    name_space: String,
    /// They keep their state from one key to the next.
    lookups: RefCell<Vec<Lookup>>,
    /// Phrases selected one after another in the commit that is being processed.
    queue: RefCell<Vec<CandRef>>,
    learner: OnceCell<Rc<dyn Listener>>,
}

pub fn create(t: &Ticket) -> Option<Rc<dyn Translator>> {
    let c = &t.schema.config;
    let options = TranslatorOptions::new(t);
    let int = |key: &str, default: i32| c.get_int(&t.path(key)).unwrap_or(default);
    let flag = |key: &str, default: bool| c.get_bool(&t.path(key)).unwrap_or(default);
    let (max_word_length, core) = (int("max_word_length", 0), int("core_word_length", 0));
    let memory = Memory::new(t);
    let poet = Poet::new(memory.language, Some(create_grammar(t)), Preference::Weight);
    let max_homophones = usize::try_from(int("max_homophones", 1)).unwrap_or(usize::MAX);
    let max_sentences = options.max_sentences as usize;
    let s = Rc::new(ScriptTranslator {
        chooser: memory.dict.as_ref().and_then(|d| t.engine.env.chooser(t, d)),
        first: OnceCell::new(),
        name_space: t.name_space.clone(),
        max_word_length,
        core_word_length: if max_word_length <= 0 { core } else { core.min(max_word_length) },
        lookups: Default::default(),
        queue: Default::default(),
        learner: OnceCell::new(),
        shared: Rc::new(Shared {
            memory,
            simple_sentences: (poet.constant(), max_homophones, max_sentences) == (Some(WORD_PENALTY), 1, 1),
            poet,
            max_homophones,
            max_sentences,
            spelling_hints: int("spelling_hints", 0).max(0) as usize,
            always_show_comments: flag("always_show_comments", false),
            enable_correction: flag("enable_correction", false),
            enable_word_completion: flag("enable_word_completion", options.enable_completion),
            preedits: Default::default(),
            others: Default::default(),
            options,
        }),
    });
    let _ = s.learner.set(connect(t.engine, &s));
    if let Some(d) = &s.shared.memory.dict {
        // takes 10 ms with a big dictionary: not while somebody waits for his first letter
        s.first.get_or_init(|| s.first_lookup(t.engine, d));
    }
    Some(s)
}

impl ScriptTranslator {
    fn first_lookup(&self, engine: &Engine, dict: &Rc<Dictionary>) -> Rc<ScriptLookup> {
        let t = Ticket::new(engine, &self.name_space, "script_translator");
        engine.env.lookup(&t, || {
            let o = &self.shared.options;
            let rules = strings(t.schema.config.get_list(&t.path("canonicalize")));
            let canonicalizer = Projection::load(rules.iter().map(|s| s.as_str())).ok();
            // the chooser has a way of its own to find out which keys were meant
            let corrects = self.shared.enable_correction && self.chooser.is_none();
            let make = if corrects { ScriptLookup::correcting } else { ScriptLookup::new };
            make(
                dict.clone(),
                self.shared.memory.user_dict.as_ref(),
                ScriptOptions {
                    delimiters: o.delimiters.clone(),
                    enable_completion: o.enable_completion,
                    strict_spelling: o.strict_spelling,
                    canonicalizer: canonicalizer.filter(|p| !p.is_empty()),
                    exclude: o.blacklist.clone(),
                },
            )
        })
    }
}
/// A lookup that no menu depends on, preferably one that has seen most of this input.
fn from_pool(pool: &RefCell<Vec<Lookup>>, most: usize, input: &str, make: impl FnOnce() -> Lookup) -> Lookup {
    let mut all = pool.borrow_mut();
    let common = |l: &Lookup| l.borrow().common(input);
    let best = match &all[..] {
        [l] if Rc::strong_count(l) == 1 => Some(l),
        all => all.iter().filter(|l| Rc::strong_count(l) == 1).max_by_key(|l| common(l)),
    };
    if let Some(l) = best {
        return l.clone();
    }
    let l = make();
    if all.len() >= most {
        all.remove(0);
    }
    all.push(l.clone());
    l
}

impl Translator for ScriptTranslator {
    fn query(&self, engine: &Engine, input: &str, segment: &Segment) -> Option<BoxTranslation> {
        let memory = &self.shared.memory;
        let dict = memory.dict.as_ref()?;
        if !segment.has_any_tag_in(&self.shared.options.tags) {
            return None;
        }
        memory.finish_session();
        let use_user = memory.user_dict.is_some() && !self.shared.options.is_user_dict_disabled_for(input);
        let lookup =
            from_pool(&self.lookups, SPARE_LOOKUPS, input, || kept(self.first.get_or_init(|| self.first_lookup(engine, dict)).sibling()));
        lookup.borrow_mut().set_input(input, use_user);
        if let Some(c) = &self.chooser {
            c.borrow_mut().follow(engine);
            let s = Smart::new(&self.shared, c, lookup, segment.start, use_user, engine)?;
            return Some(Box::new(SmartTranslation::new(s)));
        }
        let options = &self.shared.options;
        // GetPrecedingText
        let preceding_text = match segment.start {
            _ if !options.contextual_suggestions => Str::default(),
            0 => engine.commit_history.borrow().latest_text(),
            start => engine.composition.borrow().text_before(start),
        };
        let t = Search::new(self.shared.clone(), lookup, segment.start, engine.input_len(), &preceding_text)?;
        let t: BoxTranslation = Box::new(ScriptTranslation(RefCell::new(t)));
        if options.contextual_suggestions {
            return Some(self.shared.poet.contextual_weighted(t, input.len(), preceding_text));
        }
        Some(t)
    }
    fn prepare(&self, engine: &Engine) -> bool {
        self.chooser.as_ref().is_some_and(|c| c.borrow_mut().prepare(engine))
    }
}

/// Remembers how the input was split into syllables, for the caret, preedit and hints.
struct Syllabifier {
    shared: Rc<Shared>,
    lookup: Lookup,
    start: usize,
    /// Length of the input from `start`.
    full: usize,
    chooser: Option<Rc<RefCell<Chooser>>>,
    groups: RefCell<Vec<Group>>,
    /// If other letters were meant than those that were typed: `lookup` is for the former.
    repair: Option<Repaired>,
}
struct Repaired {
    typed: String,
    repair: Repair,
}
impl Syllabifier {
    /// Where a position in the letters that were looked up is in what was typed.
    fn typed(&self, at: usize) -> usize {
        self.repair.as_ref().and_then(|r| r.repair.typed.get(at)).map_or(at, |&t| t as usize)
    }
    /// The other way round.
    fn looked_up(&self, at: usize) -> usize {
        self.repair.as_ref().map_or(at, |r| r.repair.typed.iter().rposition(|&t| t as usize <= at).unwrap_or(0))
    }
    /// The syllables of a phrase that were typed, and where each one ends in the letters that were looked up.
    fn syllables(&self, lookup: &ScriptLookup, end: usize, phrase: &Phrase) -> Option<(rime_dict::Code, SmallVec<[u32; 8]>)> {
        let code = phrase.entry.word().map_or_else(|| phrase.matching_code().iter().copied().collect(), |w| lookup.typed_code(w));
        let ends = lookup.syllabify(&code, self.looked_up(end - self.start))?;
        Some((code, ends))
    }
    /// The input up to `end` with its syllables apart, formatted. `corrected`: as it was meant if letters went wrong.
    fn divide(&self, lookup: &ScriptLookup, end: usize, phrase: &Phrase, corrected: bool) -> Str {
        let Some((_, ends)) = self.syllables(lookup, end, phrase) else { return Str::default() };
        let input = self.repair.as_ref().filter(|_| !corrected).map_or(lookup.input(), |r| &r.typed);
        let delimiters = &self.shared.options.delimiters;
        let mut out = Str::with_capacity(input.len() + ends.len());
        let mut at = 0;
        for e in ends {
            let e = if corrected { e as usize } else { self.typed(e as usize) };
            if e == at {
                continue;
            }
            if out.chars().next_back().is_some_and(|c| !delimiters.contains(c)) {
                out.extend(delimiters.chars().next());
            }
            out.push_str(input.get(at..e).unwrap_or(""));
            at = e;
        }
        match self.shared.options.preedit_format.apply(&out) {
            Some(f) => f.into(),
            None => out,
        }
    }
}
impl PhraseSyllabifier for Syllabifier {
    fn syllabify(&self, _: usize, end: usize, phrase: &Phrase) -> Spans {
        match self.lookup.borrow().syllabify(&phrase.entry.code, self.looked_up(end - self.start)) {
            Some(ends) => {
                let mut v = vec![self.start];
                v.extend(ends.iter().map(|&e| self.start + self.typed(e as usize)));
                v.dedup();
                Spans::from_vertices(v)
            }
            None => Spans::default(),
        }
    }
    fn preedit(&self, _: usize, end: usize, phrase: &Phrase) -> Str {
        let lookup = self.lookup.borrow();
        let word = phrase.entry.word();
        // what a word looks like depends on its reading and on nothing else if it fills the input
        let whole = self.repair.is_none() && end - self.start == lookup.input_len();
        let reading = word.filter(|_| whole).and_then(|w| lookup.reading(w));
        let Some(reading) = reading else { return self.divide(&lookup, end, phrase, false) };
        let mut known = self.shared.preedits.borrow_mut();
        if known.is_empty() {
            known.resize(PREEDITS, (u64::MAX, Str::default()));
        }
        let slot = &mut known[(reading.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) as usize & (PREEDITS - 1)];
        if slot.0 != reading {
            *slot = (reading, self.divide(&lookup, end, phrase, false));
        }
        slot.1.clone()
    }
    fn chosen(&self, end: usize, text: &str) {
        self.learn(end, text);
    }
    fn spoken(&self, end: usize, phrase: &Phrase, index: usize) {
        let Some(chooser) = &self.chooser else { return };
        let Some((code, ends)) = self.syllables(&self.lookup.borrow(), end, phrase) else { return };
        let mut at = 0;
        for (&syllable, &e) in code.iter().zip(&ends) {
            let letters = self.start + self.typed(at)..self.start + self.typed(e as usize);
            chooser.borrow_mut().spoken.push(Spoken { letters, syllable: syllable as u32, index });
            at = e as usize;
        }
    }
    fn make(&self, word: &Found) -> DictEntry {
        self.lookup.borrow().entry(word)
    }
    fn comment(&self, start: usize, end: usize, phrase: &Phrase) -> Str {
        if self.shared.spelling_hints == 0 {
            return Str::default();
        }
        let code = &phrase.entry.code;
        if code.len() > self.shared.spelling_hints {
            return Str::default();
        }
        let lookup = self.lookup.borrow();
        let Some(syllables) = lookup.dictionary().decode(code).filter(|s| !s.is_empty()) else { return Str::default() };
        let delimiter = self.shared.options.delimiters.chars().next().unwrap_or(' ');
        let mut spelling = syllables.join(delimiter.encode_utf8(&mut [0; 4]));
        drop(syllables);
        drop(lookup);
        self.shared.options.comment_format.apply_in_place(&mut spelling);
        // no need to repeat what has been typed
        if !self.shared.always_show_comments && phrase.preedit.get_or_init(|| self.preedit(start, end, phrase)) == spelling.as_str() {
            return Str::default();
        }
        spelling.into()
    }
    fn quality(&self, phrase: &Phrase) -> f64 {
        let e = &phrase.entry;
        e.weight.exp() + self.shared.options.initial_quality + e.quality_len / self.full as f64
    }
}

/// Texts that were given out already. Usually one page is all that is ever asked for, so the
/// first ones are compared one by one.
#[derive(Default)]
struct Given {
    short: SmallVec<[u64; 8]>,
    long: Vec<(u64, Str)>,
    many: Option<Box<FxHashSet<Str>>>,
}
impl Given {
    /// False if it was there.
    #[inline]
    fn add(&mut self, text: &str) -> bool {
        let key = text_key(text);
        if text.len() >= 8 || self.short.len() >= 64 {
            return self.add_long(key, text);
        }
        let new = !self.short.contains(&key);
        if new {
            self.short.push(key);
        }
        new
    }
    #[cold]
    fn add_long(&mut self, key: u64, text: &str) -> bool {
        if text.len() < 8 && self.short.contains(&key) || self.long.iter().any(|l| l.0 == key && l.1 == *text) {
            return false;
        }
        if let Some(m) = &mut self.many {
            return m.insert(text.into());
        }
        if self.long.len() < 64 && text.len() >= 8 {
            self.long.push((key, text.into()));
        } else {
            self.many = Some(Box::new(FxHashSet::from_iter([text.into()])));
        }
        true
    }
}

/// Finds one candidate after the other, each text once.
struct Search {
    shared: Rc<Shared>,
    lookup: Lookup,
    syllabifier: Rc<Syllabifier>,
    /// Last one first.
    sentences: SmallVec<[CandRef; 1]>,
    /// The next candidate, if it was looked for.
    next: Option<CandRef>,
    looked: bool,
    /// Number of words and sentences that came before, whether new or not.
    index: usize,
    corrections: usize,
    given: Given,
}

impl Search {
    fn new(shared: Rc<Shared>, lookup: Lookup, start: usize, end_of_input: usize, preceding_text: &str) -> Option<Search> {
        let mut l = lookup.borrow_mut();
        let consumed = l.interpreted();
        l.begin(shared.enable_word_completion && start + consumed == end_of_input);
        let (user, system) = (l.user(), l.system());
        if user.is_none() && system.is_none() {
            return None;
        }
        // is there a word for the whole input, spelled as it should be?
        let reliable = |f: Option<(usize, Found)>| {
            f.is_some_and(|(end, f)| {
                end == consumed && !f.is_prediction() && !(l.has_corrections(end) && l.is_correction(&l.typed_code(&f), end))
            })
        };
        let make_sentence = l.joints() >= 2 && !reliable(system) && !reliable(user);
        let full = end_of_input - start;
        let syllabifier = Rc::new(Syllabifier {
            shared: shared.clone(),
            lookup: lookup.clone(),
            start,
            full,
            chooser: None,
            groups: Default::default(),
            repair: None,
        });
        let mut sentences = SmallVec::new();
        if make_sentence && shared.simple_sentences {
            sentences.extend(l.sentence().map(|s| Self::sentence(&shared, &syllabifier, s)));
        } else if make_sentence {
            let Kept { words, lattice } = &mut *l;
            let (graph, lines) = lattice.update(words, shared.max_homophones);
            let (poet, n) = (&shared.poet, shared.max_sentences);
            let found = match n {
                1 => Vec::from_iter(poet.continue_sentence(graph, lines, consumed, preceding_text)),
                _ => poet.continue_sentences(graph, lines, consumed, preceding_text, n, shared.options.sentence_cutoff_threshold),
            };
            sentences.extend(found.into_iter().rev().map(|p| Self::sentence_candidate(&syllabifier, consumed, p)));
        }
        drop(l);
        Some(Search {
            sentences,
            shared,
            lookup,
            syllabifier,
            next: None,
            looked: false,
            index: 0,
            corrections: 0,
            given: Given::default(),
        })
    }
    fn sentence(shared: &Shared, syllabifier: &Rc<Syllabifier>, s: SentenceFound) -> CandRef {
        let mut whole = DictEntry { weight: s.weight, ..Default::default() };
        let mut parts = Sentence::default();
        let mut at = 0;
        for (e, end) in s.words {
            whole.text.push_str(&e.text);
            whole.code.extend(e.code.iter().copied());
            parts.word_lengths.push(end - at);
            parts.components.push(e);
            at = end;
        }
        let mut p = Phrase::new(shared.memory.language, whole);
        p.sentence = Some(Box::new(parts));
        Self::sentence_candidate(syllabifier, at, p)
    }
    fn sentence_candidate(syllabifier: &Rc<Syllabifier>, length: usize, mut p: Phrase) -> CandRef {
        p.syllabifier = Some(syllabifier.clone());
        let start = syllabifier.start;
        Rc::new(Candidate::with_body(sym!("sentence"), start, start + length, 0.0, Body::Phrase(p)))
    }
    fn look(&mut self) {
        if !self.looked {
            self.next = self.find();
            self.looked = true;
        }
    }
    fn find(&mut self) -> Option<CandRef> {
        let mut l = self.lookup.borrow_mut();
        while let Some(s) = self.sentences.pop() {
            let end = s.end.get() - s.start.get();
            // corrections are counted from the second candidate on
            if self.shared.enable_correction
                && self.index > 0
                && l.has_corrections(end)
                && s.as_phrase().is_some_and(|p| l.is_correction(&p.entry.code, end))
            {
                self.corrections += 1;
                if self.corrections > MAX_CORRECTIONS {
                    continue;
                }
            }
            self.index += 1;
            if self.given.add(s.text_str()) {
                return Some(s);
            }
        }
        loop {
            let (user, system) = (l.user(), l.system());
            let prefer_user = match (&user, &system) {
                (Some((u, uf)), Some((s, sf))) if u == s => {
                    if l.has_corrections(*s) && l.is_correction(&l.code(uf), *s) {
                        // a corrected word has no precedence; weights decide
                        l.weight(uf) >= l.weight(sf)
                    } else {
                        // before a longer word is predicted, there has to be one exact match
                        let exact = |f: &Found| *u == self.syllabifier.full && !f.is_prediction();
                        // sic: with corrections two of them, since the second candidate is chosen before the first is counted
                        self.index > self.shared.enable_correction as usize || exact(uf) >= exact(sf)
                    }
                }
                (Some((u, _)), Some((s, _))) => u > s,
                (Some(_), None) => true,
                _ => false,
            };
            let (end, f) = if prefer_user { user } else { system }?;
            // show only so many corrections
            let mut rejected = false;
            if self.shared.enable_correction && self.index > 0 && l.has_corrections(end) && l.is_correction(&l.code(&f), end) {
                self.corrections += 1;
                rejected = self.corrections > MAX_CORRECTIONS;
            }
            // the text stays where it is if it comes from a dictionary file: the lookup, which the
            // syllabifier holds, keeps the dictionaries open
            let entry = l.with_text(&f, |text, lasting| {
                (!rejected && self.given.add(text)).then(|| {
                    let maker: Rc<dyn PhraseSyllabifier> = self.syllabifier.clone();
                    if lasting { unsafe { LazyEntry::lasting(text, maker, f) } } else { LazyEntry::new(text.into(), maker, f) }
                })
            });
            if prefer_user { l.next_user() } else { l.next_system() }
            if rejected {
                continue;
            }
            self.index += 1;
            let Some(entry) = entry else { continue };
            let ty = match prefer_user {
                _ if f.is_prediction() => sym!("completion"),
                true => sym!("user_phrase"),
                false => sym!("phrase"),
            };
            let start = self.syllabifier.start;
            let mut p = Phrase::new(self.shared.memory.language, entry);
            if self.shared.spelling_hints == 0 {
                p.comment = OnceCell::from(Str::default()); // what `Syllabifier::comment` would say
            }
            return Some(Rc::new(Candidate::with_body(ty, start, start + end, f64::NAN, Body::Phrase(p))));
        }
    }
}

struct ScriptTranslation(RefCell<Search>);
impl Translation for ScriptTranslation {
    fn next(&mut self) -> bool {
        self.take().is_some()
    }
    fn peek(&mut self) -> Option<CandRef> {
        let s = self.0.get_mut();
        s.look();
        s.next.clone()
    }
    fn exhausted(&self) -> bool {
        let mut s = self.0.borrow_mut();
        s.look();
        s.next.is_none()
    }
    fn take(&mut self) -> Option<CandRef> {
        let s = self.0.get_mut();
        s.look();
        s.looked = s.next.is_none();
        s.next.take()
    }
    fn catch_up(&mut self) {
        // does not depend on anything that changes
    }
}

// ---- learning ----
impl ScriptTranslator {
    /// Chinese with other words in it: each part goes where it belongs.
    fn learn_mixed(&self, engine: &Engine, c: &Candidate) {
        let Some(p) = c.as_phrase() else { return };
        if let Some(s) = p.syllabifier() {
            s.chosen(c.end.get(), c.text_str());
        }
        let Some(parts) = &p.sentence else { return };
        let mut at = c.start.get();
        for (e, &len) in parts.components.iter().zip(&parts.word_lengths) {
            let letters = at..at + len;
            at += len;
            if e.code.is_empty() {
                if let (Some(c), Some(letters)) = (&self.chooser, engine.input().get(letters)) {
                    c.borrow_mut().say(e.text.trim(), letters);
                }
            } else if let Some(u) = self.shared.memory.user_dict.as_ref().filter(|_| e.code.len() == e.text.chars().count()) {
                u.update_entry(e, 1);
            }
        }
    }
    fn update_elements(&self, entry: &CommitEntry) {
        // single characters are not counted if the phrase consists of nothing else
        if entry.elements.len() > 1
            && entry.elements.iter().any(|e| e.code.len() > 1)
            && let Some(u) = &self.shared.memory.user_dict
        {
            for e in &entry.elements {
                u.update_entry(e, 0);
            }
        }
    }
    fn save_commit_entry(&self, engine: &Engine, entry: &CommitEntry) {
        if self.max_word_length > 0 && entry.length() as i32 > self.max_word_length {
            self.update_elements(entry);
        } else {
            self.save(engine, entry);
        }
    }
    /// Learns the phrases as one word, and in between the shorter combinations up to
    /// `core_word_length`.
    fn concatenate_phrases(&self, engine: &Engine, entry: &mut CommitEntry, phrases: &[CandRef]) {
        let core = self.core_word_length;
        let phrases: Vec<&Phrase> = phrases.iter().filter_map(|p| p.as_phrase()).collect();
        for i in 0..phrases.len() {
            let mut length = 0;
            let mut single = true;
            for (j, p) in phrases.iter().enumerate().skip(i) {
                entry.append_phrase(p);
                length += p.entry.code.len() as i32;
                single = j == i;
                if core <= 0 || length > core {
                    break;
                }
                self.save_commit_entry(engine, entry);
                single = false;
            }
            if core > 0 {
                if single {
                    self.save_commit_entry(engine, entry);
                }
                entry.clear();
            }
        }
        self.save_commit_entry(engine, entry);
        entry.clear();
    }
}
impl Memorize for ScriptTranslator {
    fn memory(&self) -> &Memory {
        &self.shared.memory
    }
    fn begin(&self) {
        if let Some(c) = &self.chooser {
            c.borrow_mut().begin();
        }
    }
    fn end(&self, engine: &Engine) {
        if let Some(c) = &self.chooser {
            let mut c = c.borrow_mut();
            let input = engine.input();
            c.end(&input, Instant::now());
            // the letters themselves were wanted
            if engine.commit_text() == *input {
                c.say(&input, &input);
            }
        }
    }
    fn reject(&self, candidate: &Candidate) {
        if let Some(c) = &self.chooser {
            c.borrow_mut().habits.reject(word_choice::hash_text(candidate.text_str()));
        }
    }
    fn forget(&self) {
        if let Some(c) = &self.chooser {
            c.borrow_mut().undo();
        }
    }
    fn memorize(&self, _: &Engine, entry: &CommitEntry) -> bool {
        self.update_elements(entry);
        if let Some(u) = &self.shared.memory.user_dict {
            u.update_entry(&entry.to_entry(), 1);
        }
        true
    }
    fn process_segment_on_commit(&self, engine: &Engine, entry: &mut CommitEntry, seg: &Segment) {
        let genuine = seg.selected_candidate().map(|c| Candidate::genuine(&c));
        if let Some(c) = genuine.as_ref().filter(|c| c.ty.get() == sym!("mixed")) {
            self.learn_mixed(engine, c);
        }
        let phrase = genuine.filter(|c| self.memory().recognizes(c));
        let recognized = phrase.is_some();
        if let Some(c) = &phrase
            && let Some(p) = c.as_phrase()
            && let Some(s) = p.syllabifier()
        {
            s.chosen(c.end.get(), c.text_str());
            s.spoken(c.end.get(), p, seg.selected_index);
        }
        self.queue.borrow_mut().extend(phrase);
        if !recognized || seg.status >= Status::Confirmed {
            let queue = std::mem::take(&mut *self.queue.borrow_mut());
            // next time the whole should be offered at once
            if let [first, .., last] = &queue[..]
                && let Some(s) = first.as_phrase().and_then(|p| p.syllabifier())
            {
                let whole: String = queue.iter().map(|c| c.text_str()).collect();
                s.chosen(last.end.get(), &whole);
            }
            self.concatenate_phrases(engine, entry, &queue);
        }
    }
}
