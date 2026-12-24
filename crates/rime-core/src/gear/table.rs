// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/table_translator and gear/unity_table_encoder: schemas whose words have one
//! code each (Cangjie, Wubi, strokes, custom phrases).
use super::commons::TranslatorOptions;
use super::filters::charset::{self, CharsetFilterTranslation};
use super::memory::*;
use super::poet::*;
use crate::candidate::*;
use crate::composition::*;
use crate::engine::*;
use crate::sym;
use crate::translation::*;
use rime_dict::DictEntry;
use rime_dict::dictionary::{Dictionary, WordIter};
use rime_dict::encoder::TableEncoder;
use rime_dict::table::ReverseDb;
use rime_dict::user::UserDictionary;
use smallvec::SmallVec;
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

mod sentence;

/// Marks phrases made by the encoder and sentences.
const UNITY_SYMBOL: &str = " \u{262f} ";
/// Begins the codes of phrases that the encoder has made and nobody has selected yet.
const ENCODED_PREFIX: &str = "\x7fenc\x1f";
const INITIAL_SEARCH_LIMIT: usize = 10;
const EXPANDING_FACTOR: usize = 10;

pub struct TableTranslator {
    memory: Memory,
    options: TranslatorOptions,
    encoder: Option<UnityTableEncoder>,
    poet: Option<Poet>,
    enable_charset_filter: bool,
    enable_sentence: bool,
    sentence_over_completion: bool,
    encode_commit_history: bool,
    max_phrase_length: i32,
    /// Words with the same code that a sentence may choose from. (A negative number has no limit in the C++.)
    max_homographs: usize,
    /// What the last sentence was made of; the next one is usually longer by a letter.
    progress: RefCell<sentence::Progress>,
}

struct Handle {
    translator: Rc<TableTranslator>,
    _learner: Rc<dyn Listener>,
}

pub fn create(t: &Ticket) -> Option<Rc<dyn Translator>> {
    let translator = Rc::new(TableTranslator::new(t));
    let learner = connect(t.engine, &translator);
    Some(Rc::new(Handle { translator, _learner: learner }))
}


fn is_constructed(e: &DictEntry) -> bool {
    e.custom_code.starts_with(ENCODED_PREFIX)
}

/// Makes phrases out of characters that were typed one after another, by the rules in the
/// header of the dictionary.
struct UnityTableEncoder {
    codes: Rc<ReverseDb>,
    rules: TableEncoder,
}
impl UnityTableEncoder {
    fn load(t: &Ticket) -> Option<UnityTableEncoder> {
        let env = &t.engine.env;
        let dictionary = t.schema.config.get_string(&t.path("dictionary"));
        let Some(codes) = dictionary.and_then(|d| env.reverse_db(&d)) else {
            env.log("error loading dictionary for unity table encoder.");
            return None;
        };
        let Some(settings) = codes.encoder_settings() else {
            env.log("unity table encoder is not enabled in dict settings.");
            return None;
        };
        Some(UnityTableEncoder { rules: TableEncoder::new(&settings)?, codes })
    }
    /// `commits` is 0 for phrases that were only guessed from the history.
    fn encode_phrase(&self, user_dict: &UserDictionary, phrase: &str, commits: i32) {
        let translate = |word: &str| -> Vec<&str> {
            let codes = self.codes.lookup_stems(word).or_else(|| self.codes.lookup(word));
            codes.map(|c| c.split(' ').collect()).unwrap_or_default()
        };
        self.rules.encode_phrase(phrase, &translate, &mut |code| {
            let mut custom_code = Str::from(code);
            custom_code.push(' ');
            let entry = DictEntry { text: phrase.into(), custom_code, ..Default::default() };
            user_dict.update_entry_with_prefix(&entry, commits, ENCODED_PREFIX);
        });
    }
}

/// UserDictEntryIterator
#[derive(Clone, Default)]
struct UserWords {
    list: Vec<DictEntry>,
    at: usize,
}
impl UserWords {
    fn exhausted(&self) -> bool {
        self.at >= self.list.len()
    }
    fn peek(&self) -> Option<&DictEntry> {
        self.list.get(self.at)
    }
    fn next(&mut self) -> bool {
        self.at += 1;
        !self.exhausted()
    }
}

/// Works out what is shown of a candidate only when somebody asks: of a whole page just one
/// candidate shows its preedit, and candidates on later pages may never show anything.
struct Display {
    translator: Rc<TableTranslator>,
    input: Str,
    /// Preedit for all of `input`.
    whole: OnceCell<Str>,
}
impl Display {
    fn new(translator: &Rc<TableTranslator>, input: &str) -> Rc<Display> {
        Rc::new(Display { translator: translator.clone(), input: input.into(), whole: OnceCell::new() })
    }
    fn format(&self, text: &str) -> Str {
        self.translator.options.preedit_format.apply(text).map_or_else(|| text.into(), Str::from)
    }
    /// SentenceTranslation::PrepareSentence: words separated by spaces.
    fn split(&self, s: &Sentence) -> Str {
        let mut p = self.input.to_string();
        let mut pos = 0;
        for &len in &s.word_lengths {
            if pos > 0
                && p.is_char_boundary(pos)
                && p.as_bytes().get(pos - 1).is_some_and(|b| !self.translator.options.delimiters.as_bytes().contains(b))
            {
                p.insert(pos, ' ');
                pos += 1;
            }
            pos += len;
        }
        self.format(&p)
    }
    /// The part of the code that has not been typed yet, before formatting.
    fn raw_comment(&self, e: &DictEntry) -> Str {
        if is_constructed(e) {
            return UNITY_SYMBOL.into();
        }
        let dict = self.translator.memory.dict.as_ref();
        let code = match (e.custom_code.is_empty(), e.code.first(), dict) {
            (false, ..) => e.custom_code.trim_end(),
            (true, Some(&c), Some(d)) => u32::try_from(c).map_or("", |c| d.primary().syllable(c)),
            _ => "",
        };
        let mut s = Str::from("~");
        s.push_str(code.get(code.len().saturating_sub(e.remaining_code_length as usize)..).unwrap_or(""));
        s
    }
}
impl PhraseSyllabifier for Display {
    fn syllabify(&self, start: usize, _: usize, phrase: &Phrase) -> Spans {
        // words of a table have no syllables to move by; sentences have their words
        let Some(s) = &phrase.sentence else { return Spans::default() };
        let mut stop = start;
        let ends = s.word_lengths.iter().map(|len| {
            stop += len;
            stop
        });
        Spans::from_vertices(std::iter::once(start).chain(ends).collect())
    }
    fn preedit(&self, start: usize, end: usize, phrase: &Phrase) -> Str {
        if let Some(s) = &phrase.sentence {
            return self.split(s);
        }
        let len = end.saturating_sub(start);
        if len >= self.input.len() {
            return self.whole.get_or_init(|| self.format(&self.input)).clone();
        }
        self.format(self.input.get(..len).unwrap_or(""))
    }
    fn comment(&self, _: usize, _: usize, phrase: &Phrase) -> Str {
        let raw = self.raw_comment(&phrase.entry);
        self.translator.options.comment_format.apply(&raw).map_or(raw, Str::from)
    }
}

/// TableTranslation, and with `lazy` LazyTableTranslation, which also finds longer codes.
/// Keeps the current candidate like the CacheTranslation around them in the C++.
struct TableTranslation {
    display: Rc<Display>,
    code: Str,
    start: usize,
    end: usize,
    table: WordIter,
    /// The current word of `table`, once it has been looked at.
    head: Option<DictEntry>,
    user: UserWords,
    use_user_dict: bool,
    /// Codes to look for in the next round; 0 when all have been found.
    limit: usize,
    user_limit: usize,
    user_resume: Vec<u8>,
    current: Option<CandRef>,
}

impl TableTranslation {
    fn new(translator: &Rc<TableTranslator>, code: &str, start: usize, input: &str, use_user_dict: bool, lazy: bool) -> Self {
        let mut t = TableTranslation {
            display: Display::new(translator, input),
            code: code.into(),
            start,
            end: start + input.len(),
            table: WordIter::default(),
            head: None,
            user: UserWords::default(),
            use_user_dict,
            limit: if lazy { INITIAL_SEARCH_LIMIT } else { 0 },
            user_limit: if lazy { INITIAL_SEARCH_LIMIT } else { 0 },
            user_resume: Vec::new(),
            current: None,
        };
        t.fetch_exact_user_phrases();
        if lazy {
            if t.user.exhausted() {
                t.fetch_more_user_phrases();
            }
            t.fetch_more_table_entries();
        } else if let Some(d) = &translator.memory.dict {
            t.table = d.lookup_words(&t.code, false, 0, Some(&translator.options.blacklist)).0;
        }
        t
    }
    fn fetch_exact_user_phrases(&mut self) {
        let display = self.display.clone();
        let Some(u) = display.translator.memory.user_dict.as_ref().filter(|_| self.use_user_dict) else { return };
        u.lookup_words(&mut self.user.list, &self.code, false, 0, Some(&mut self.user_resume));
        if display.translator.encoder.is_some() {
            u.lookup_words(&mut self.user.list, &encoded(&self.code), false, 0, None);
        }
    }
    fn fetch_more_user_phrases(&mut self) {
        if self.user_limit == 0 {
            return;
        }
        let display = self.display.clone();
        let Some(u) = display.translator.memory.user_dict.as_ref().filter(|_| self.use_user_dict) else { return };
        let count = u.lookup_words(&mut self.user.list, &self.code, true, self.user_limit, Some(&mut self.user_resume));
        self.user_limit = if count < self.user_limit { 0 } else { self.user_limit * EXPANDING_FACTOR };
    }
    fn fetch_more_table_entries(&mut self) {
        let t = &self.display.translator;
        let Some(d) = t.memory.dict.as_ref().filter(|_| self.limit != 0) else { return };
        let previous = self.table.entry_count();
        let (mut more, keys) = d.lookup_words(&self.code, true, self.limit, Some(&t.options.blacklist));
        self.limit = if keys < self.limit { 0 } else { self.limit * EXPANDING_FACTOR };
        if more.entry_count() > previous {
            more.skip(previous);
            self.table = more;
            self.head = None;
        }
    }
    fn prefer_user_phrase(&mut self) -> bool {
        let Some(u) = self.user.peek() else { return false };
        if self.head.is_none() {
            self.head = self.table.peek();
        }
        let Some(h) = &self.head else { return true };
        // a complete code goes before phrases that need more letters or were only guessed
        !(h.remaining_code_length == 0 && (u.remaining_code_length != 0 || is_constructed(u)))
    }
}

/// The candidate for one word of a table or user dictionary.
fn word_candidate(display: &Rc<Display>, start: usize, end: usize, mut e: DictEntry, is_user_phrase: bool) -> Candidate {
    let options = &display.translator.options;
    let incomplete = e.remaining_code_length != 0;
    let ty = match (incomplete, is_user_phrase) {
        (true, _) => sym!("completion"),
        (_, true) => sym!("user_table"),
        _ => sym!("table"),
    };
    let quality = e.weight.exp()
        + options.initial_quality
        + if incomplete { -1.0 } else { 0.0 }
        + if is_user_phrase { 0.5 } else { 0.0 };
    let mut comment = OnceCell::new();
    if is_constructed(&e) {
        e.comment = UNITY_SYMBOL.into();
    }
    if e.comment.is_empty() || options.comment_format.is_empty() {
        comment = OnceCell::from(std::mem::take(&mut e.comment));
    }
    e.comment.clear(); // `Display` formats it on demand
    let mut p = Phrase::new(display.translator.memory.language, e);
    p.comment = comment;
    p.syllabifier = Some(display.clone());
    Candidate::with_body(ty, start, end, quality, Body::Phrase(p))
}

impl Translation for TableTranslation {
    fn next(&mut self) -> bool {
        if self.exhausted() {
            return false;
        }
        self.current = None;
        if self.prefer_user_phrase() {
            if !self.user.next() {
                self.fetch_more_user_phrases();
            }
        } else {
            self.head = None;
            self.table.next();
            if self.table.exhausted() {
                self.fetch_more_table_entries();
            }
        }
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        if self.current.is_none() && !self.exhausted() {
            let is_user_phrase = self.prefer_user_phrase();
            let e = match is_user_phrase {
                true => self.user.peek().cloned(),
                false => self.head.clone().or_else(|| self.table.peek()),
            }?;
            self.current = Some(Rc::new(word_candidate(&self.display, self.start, self.end, e, is_user_phrase)));
        }
        self.current.clone()
    }
    fn exhausted(&self) -> bool {
        self.table.exhausted() && self.user.exhausted()
    }
}

fn encoded(code: &str) -> Str {
    let mut s = Str::from(ENCODED_PREFIX);
    s.push_str(code);
    s
}

impl TableTranslator {
    fn new(t: &Ticket) -> TableTranslator {
        let c = &t.schema.config;
        let flag = |key: &str, default: bool| c.get_bool(&t.path(key)).unwrap_or(default);
        let memory = Memory::new(t);
        let options = TranslatorOptions::new(t);
        let (enable_sentence, over_completion) = (flag("enable_sentence", true), flag("sentence_over_completion", false));
        TableTranslator {
            encoder: (flag("enable_encoder", false) && memory.user_dict.is_some()).then(|| UnityTableEncoder::load(t)).flatten(),
            poet: (enable_sentence || over_completion || options.contextual_suggestions)
                .then(|| Poet::new(memory.language, Some(create_grammar(t)), Preference::LeftAssociate)),
            enable_charset_filter: flag("enable_charset_filter", false),
            enable_sentence,
            sentence_over_completion: over_completion,
            encode_commit_history: flag("encode_commit_history", true),
            max_phrase_length: c.get_int(&t.path("max_phrase_length")).unwrap_or(5),
            max_homographs: usize::try_from(c.get_int(&t.path("max_homographs")).unwrap_or(1)).unwrap_or(usize::MAX),
            progress: RefCell::default(),
            memory,
            options,
        }
    }
    fn dict(&self) -> Option<&Rc<Dictionary>> {
        self.memory.dict.as_ref()
    }
    fn is_delimiter(&self, b: u8) -> bool {
        self.options.delimiters.as_bytes().contains(&b)
    }
    /// GetPrecedingText, for translators that make contextual suggestions.
    fn preceding_text(&self, engine: &Engine, start: usize) -> Str {
        match start {
            _ if !self.options.contextual_suggestions => Str::default(),
            0 => engine.commit_history.borrow().latest_text(),
            _ => engine.composition.borrow().text_before(start),
        }
    }
    fn filters_by_charset(&self, engine: &Engine) -> bool {
        self.enable_charset_filter && !engine.get_option(sym!("extended_charset"))
    }
}

impl Translator for Handle {
    fn query(&self, engine: &Engine, input: &str, segment: &Segment) -> Option<BoxTranslation> {
        self.translator.find(engine, input, segment)
    }
}

impl TableTranslator {
    /// TableTranslator::Query
    fn find(self: &Rc<Self>, engine: &Engine, input: &str, segment: &Segment) -> Option<BoxTranslation> {
        let t = self;
        if !segment.has_any_tag_in(&t.options.tags) {
            return None;
        }
        if t.memory.dict.is_none() && t.memory.user_dict.is_none() {
            return None; // such as custom_phrase without a file
        }
        t.memory.finish_session();
        let use_user_dict = t.memory.user_dict.is_some() && !t.options.is_user_dict_disabled_for(input);
        let code = input.trim_end_matches(|c: char| c.is_ascii() && t.is_delimiter(c as u8));
        let words = TableTranslation::new(t, code, segment.start, input, use_user_dict, t.options.enable_completion);
        let mut translation: Option<BoxTranslation> = (!words.exhausted()).then(|| Box::new(words) as BoxTranslation);
        if t.filters_by_charset(engine) {
            translation = translation.map(|t| Box::new(CharsetFilterTranslation::new(t)) as BoxTranslation).filter(|t| !t.exhausted());
        }
        match &mut translation {
            None if t.enable_sentence => translation = t.make_sentence(engine, input, segment.start, true),
            Some(words) if t.sentence_over_completion => {
                if words.peek().is_some_and(|c| c.ty.get() == sym!("completion"))
                    && let Some(sentence) = t.make_sentence(engine, input, segment.start, false)
                {
                    let mut both = UnionTranslation::default();
                    both.add(sentence);
                    both.add(translation.take()?);
                    translation = Some(Box::new(both));
                }
            }
            _ => {}
        }
        let distinct: BoxTranslation = Box::new(DistinctTranslation::new(translation.filter(|t| !t.exhausted())?));
        if t.options.contextual_suggestions
            && let Some(poet) = &t.poet
        {
            return Some(poet.contextual_weighted(distinct, input.len(), t.preceding_text(engine, segment.start)));
        }
        Some(distinct)
    }
}

impl Memorize for TableTranslator {
    fn memory(&self) -> &Memory {
        &self.memory
    }
    fn memorize(&self, engine: &Engine, entry: &CommitEntry) -> bool {
        let Some(user_dict) = &self.memory.user_dict else { return false };
        for e in &entry.elements {
            match e.custom_code.strip_prefix(ENCODED_PREFIX) {
                // once selected it is a word like any other
                Some(code) => user_dict.update_entry(&DictEntry { custom_code: code.into(), ..e.clone() }, 1),
                None => user_dict.update_entry(e, 1),
            };
        }
        let Some(encoder) = &self.encoder else { return true };
        if entry.elements.len() > 1 {
            encoder.encode_phrase(user_dict, &entry.text, 1);
        }
        if self.encode_commit_history {
            for phrase in self.recent_phrases(&engine.commit_history.borrow()) {
                encoder.encode_phrase(user_dict, &phrase, 0);
            }
        }
        true
    }
}
impl TableTranslator {
    /// Texts of the last 2, 3, ... commits together, if they are words.
    fn recent_phrases(&self, history: &CommitHistory) -> SmallVec<[String; 4]> {
        let mut out = SmallVec::new();
        let mut phrase = String::new();
        let skip = history.0.back().is_some_and(|r| r.ty == sym!("punct")) as usize;
        let kinds = [sym!("table"), sym!("user_table"), sym!("sentence"), sym!("uniquified")];
        for r in history.0.iter().rev().skip(skip) {
            if !kinds.contains(&r.ty) {
                break;
            }
            if phrase.is_empty() {
                phrase.push_str(&r.text); // last word
                continue;
            }
            phrase.insert_str(0, &r.text);
            if phrase.chars().count() as i64 > self.max_phrase_length as i64 {
                break;
            }
            out.push(phrase.clone());
        }
        out
    }
}

/// Keeps only what everybody's fonts can show, unless `extended_charset` is on.
fn is_common(e: &DictEntry) -> bool {
    charset::is_common_text(&e.text)
}

#[cfg(test)]
pub mod fixture;
#[cfg(test)]
mod tests;
