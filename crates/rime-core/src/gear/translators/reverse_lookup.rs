// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/reverse_lookup_translator: finds words by their code in one dictionary, such as
//! Pinyin, and shows their codes in another.
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::gear::commons::TranslatorOptions;
use crate::sym;
use crate::sym::Sym;
use crate::translation::*;
use rime_dict::DictEntry;
use rime_dict::dictionary::{Dictionary, WordIter};
use rime_dict::script::{ScriptLookup, ScriptOptions};
use rime_dict::table::ReverseDb;
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

type Lookup = Rc<RefCell<ScriptLookup>>;

pub struct ReverseLookupTranslator {
    tag: Sym,
    prefix: String,
    suffix: String,
    tips: Str,
    enable_completion: bool,
    options: Rc<TranslatorOptions>,
    /// The name space and the schema, until the dictionaries are needed for the first time.
    name_space: String,
    target: String,
    dictionaries: OnceCell<Option<Dictionaries>>,
}
struct Dictionaries {
    dict: Rc<Dictionary>,
    /// Codes by word, for the comments.
    codes: Option<Rc<ReverseDb>>,
    /// They keep their state from one key to the next. More than one is needed only while
    /// several segments have menus.
    lookups: RefCell<Vec<Lookup>>,
    /// Shared with other sessions; `lookups` are siblings of it.
    first: Rc<ScriptLookup>,
}

impl ReverseLookupTranslator {
    pub fn new(t: &Ticket) -> ReverseLookupTranslator {
        let name_space = if t.name_space == "translator" { "reverse_lookup" } else { &t.name_space };
        let own = ticket(t.engine, name_space);
        let c = &t.schema.config;
        let text = |key: &str| c.get_string(&own.path(key)).unwrap_or_default();
        ReverseLookupTranslator {
            tag: Sym::new(c.get_str(&own.path("tag")).unwrap_or("reverse_lookup")),
            prefix: text("prefix"),
            suffix: text("suffix"),
            tips: text("tips").into(),
            // off by default, unlike in other translators
            enable_completion: c.get_bool(&own.path("enable_completion")).unwrap_or(false),
            options: Rc::new(TranslatorOptions::new(&own)),
            target: c.get_string(&own.path("target")).unwrap_or_else(|| "translator".into()),
            name_space: name_space.into(),
            dictionaries: OnceCell::new(),
        }
    }
    fn load(&self, engine: &Engine) -> Option<Dictionaries> {
        let own = ticket(engine, &self.name_space);
        let dict = engine.env.dictionary(&own)?;
        let target = engine.schema().config.get_string(&format!("{}/dictionary", self.target));
        let codes = target.and_then(|d| engine.env.reverse_db(&d));
        let first = engine.env.lookup(&own, || {
            let options = ScriptOptions {
                delimiters: self.options.delimiters.clone(),
                enable_completion: true,
                strict_spelling: self.options.strict_spelling,
                canonicalizer: None,
                exclude: Default::default(),
            };
            ScriptLookup::new(dict.clone(), None, options)
        });
        Some(Dictionaries { dict, codes, lookups: RefCell::default(), first })
    }
    /// Words of any number of syllables that `code` spells in full.
    fn spelled(&self, d: &Dictionaries, code: &str) -> Option<Words> {
        if code.is_empty() {
            return None;
        }
        let mut lookups = d.lookups.borrow_mut();
        let lookup = match lookups.iter().find(|l| Rc::strong_count(l) == 1) {
            Some(l) => l.clone(),
            None => {
                let l = Rc::new(RefCell::new(d.first.sibling()));
                if lookups.len() < 2 {
                    lookups.push(l.clone());
                }
                l
            }
        };
        let mut l = lookup.borrow_mut();
        l.set_input(code, false);
        if l.interpreted() != code.len() {
            return None;
        }
        l.begin(false);
        drop(l);
        Some(Words::Spelled { lookup, len: code.len() })
    }
}
fn ticket<'a>(engine: &'a Engine, name_space: &str) -> Ticket<'a> {
    Ticket::new(engine, name_space, "reverse_lookup_translator")
}

impl Translator for ReverseLookupTranslator {
    fn query(&self, engine: &Engine, input: &str, segment: &Segment) -> Option<BoxTranslation> {
        if !segment.has_tag(self.tag) {
            return None;
        }
        let d = self.dictionaries.get_or_init(|| self.load(engine)).as_ref()?;
        let mut code = input;
        if !self.prefix.is_empty()
            && let Some(rest) = input.strip_prefix(&*self.prefix)
        {
            code = rest;
            // usually translators do not modify the segment; prompt text is best set by a
            // processor or a segmentor
            let mut composition = engine.composition.borrow_mut();
            if let Some(s) = composition.iter_mut().find(|s| s.start == segment.start && s.end == segment.end) {
                s.prompt = self.tips.clone();
            }
        }
        if code.is_empty() {
            return None;
        }
        if !self.suffix.is_empty() {
            code = code.strip_suffix(&*self.suffix).unwrap_or(code);
        }
        let mut words = if self.enable_completion {
            Words::Table(d.dict.lookup_words(code, true, 100, None).0)
        } else {
            self.spelled(d, code)?
        };
        let entry = Some(words.peek()?);
        Some(Box::new(ReverseLookupTranslation {
            words,
            entry,
            codes: d.codes.clone(),
            options: self.options.clone(),
            start: segment.start,
            end: segment.end,
            input: input.into(),
            preedit: None,
            current: None,
        }))
    }
}

enum Words {
    Table(WordIter),
    /// The words that end where the input ends come first in the list.
    Spelled { lookup: Lookup, len: usize },
}
impl Words {
    fn peek(&mut self) -> Option<DictEntry> {
        match self {
            Words::Table(words) => words.peek(),
            Words::Spelled { lookup, len } => {
                let l = lookup.borrow();
                let (_, found) = l.system().filter(|f| f.0 == *len)?;
                Some(l.entry(&found))
            }
        }
    }
    fn next(&mut self) {
        match self {
            Words::Table(words) => _ = words.next(),
            Words::Spelled { lookup, .. } => lookup.borrow_mut().next_system(),
        }
    }
}

/// ReverseLookupTranslation. In the C++ it has a rule of its own for how it competes with other
/// translations, but a CacheTranslation around it hides that, so it has no effect.
struct ReverseLookupTranslation {
    words: Words,
    /// The current word; `None` at the end.
    entry: Option<DictEntry>,
    codes: Option<Rc<ReverseDb>>,
    options: Rc<TranslatorOptions>,
    start: usize,
    end: usize,
    input: Str,
    preedit: Option<Str>,
    current: Option<CandRef>,
}
impl Translation for ReverseLookupTranslation {
    fn next(&mut self) -> bool {
        if self.entry.is_none() {
            return false;
        }
        self.current = None;
        self.words.next();
        self.entry = self.words.peek();
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        if self.current.is_none() {
            let e = self.entry.as_ref()?;
            let codes = self.codes.as_ref().and_then(|c| c.lookup(&e.text)).unwrap_or("");
            let mut comment: Str = self.options.comment_format.apply(codes).map_or_else(|| codes.into(), Str::from);
            if comment.is_empty() {
                comment = e.comment.clone();
            }
            let format = || self.options.preedit_format.apply(&self.input).map_or_else(|| self.input.clone(), Str::from);
            let preedit = self.preedit.get_or_insert_with(format).clone();
            let ty = sym!("reverse_lookup");
            self.current = Some(Rc::new(Candidate::simple_full(ty, self.start, self.end, e.text.clone(), comment, preedit)));
        }
        self.current.clone()
    }
    fn exhausted(&self) -> bool {
        self.entry.is_none()
    }
}
