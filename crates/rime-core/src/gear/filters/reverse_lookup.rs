// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/reverse_lookup_filter: shows the codes of a word in another dictionary.
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::gear::commons::{TagMatching, strings};
use crate::translation::*;
use rime_dict::algebra::Projection;
use rime_dict::table::ReverseDb;
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

struct Settings {
    overwrite_comment: bool,
    append_comment: bool,
    comment_format: Projection,
}
pub struct ReverseLookupFilter {
    tags: TagMatching,
    dictionary: Option<String>,
    db: OnceCell<Option<Rc<ReverseDb>>>,
    settings: Rc<Settings>,
}
impl ReverseLookupFilter {
    pub fn new(t: &Ticket) -> ReverseLookupFilter {
        let name_space = if t.name_space == "filter" { "reverse_lookup" } else { &t.name_space };
        let path = |key: &str| format!("{name_space}/{key}");
        let c = &t.schema.config;
        let format = Projection::load(strings(c.get_list(&path("comment_format"))).iter().map(|s| s.as_str()));
        ReverseLookupFilter {
            tags: TagMatching::new(t),
            dictionary: c.get_string(&path("dictionary")),
            db: OnceCell::new(),
            settings: Rc::new(Settings {
                overwrite_comment: c.get_bool(&path("overwrite_comment")).unwrap_or(false),
                append_comment: c.get_bool(&path("append_comment")).unwrap_or(false),
                comment_format: format.unwrap_or_else(|e| {
                    t.engine.env.log(&e);
                    Projection::default()
                }),
            }),
        }
    }
}
impl Filter for ReverseLookupFilter {
    fn apply(&self, engine: &Engine, t: BoxTranslation, _: &CandidateList) -> BoxTranslation {
        let db = self.db.get_or_init(|| engine.env.reverse_db(self.dictionary.as_ref()?));
        let Some(db) = db.clone() else { return t };
        Box::new(Annotated { inner: CacheTranslation::new(t), db, settings: self.settings.clone(), current: None, last: None })
    }
    fn applies_to_segment(&self, segment: &Segment) -> bool {
        self.tags.matches(segment)
    }
}

struct Annotated {
    inner: CacheTranslation,
    db: Rc<ReverseDb>,
    settings: Rc<Settings>,
    current: Option<CandRef>,
    last: Option<StandIn>,
}
/// The C++ changes the comment of the phrase itself. All forms that a simplifier has made of one
/// phrase share it, so annotating the second form also changes the first one, although that has
/// been handed out before. Here such a phrase is replaced by one whose comment can change.
struct StandIn {
    original: CandRef,
    phrase: CandRef,
    comment: Rc<SharedComment>,
}
struct SharedComment {
    of_original: Option<Rc<dyn PhraseSyllabifier>>,
    comment: RefCell<Str>,
}
impl PhraseSyllabifier for SharedComment {
    fn syllabify(&self, start: usize, end: usize, phrase: &Phrase) -> Spans {
        self.of_original.as_ref().map_or_else(Spans::default, |s| s.syllabify(start, end, phrase))
    }
    fn preedit(&self, start: usize, end: usize, phrase: &Phrase) -> Str {
        self.of_original.as_ref().map_or_else(Str::default, |s| s.preedit(start, end, phrase))
    }
    fn comment(&self, _: usize, _: usize, _: &Phrase) -> Str {
        self.comment.borrow().clone()
    }
}

impl StandIn {
    fn new(original: CandRef, phrase: &Phrase, comment: Str) -> StandIn {
        let comment = Rc::new(SharedComment { of_original: phrase.syllabifier().cloned(), comment: RefCell::new(comment) });
        let mut p = Phrase::new(phrase.language, phrase.entry.clone());
        p.entry.comment.clear();
        p.sentence = phrase.sentence.clone();
        p.preedit = phrase.preedit.clone();
        p.syllabifier = Some(comment.clone());
        StandIn { phrase: Rc::new(same_place(&original, Body::Phrase(p))), original, comment }
    }
}

impl Annotated {
    /// ReverseLookupFilter::Process: the new comment of the phrase inside, if it gets one.
    fn comment(&self, c: &CandRef, genuine: &CandRef) -> Option<Str> {
        let s = &self.settings;
        let old = comment_now(c);
        if !old.is_empty() && !s.overwrite_comment && !s.append_comment {
            return None;
        }
        let codes = self.db.lookup(&genuine.as_phrase()?.entry.text)?;
        let codes = s.comment_format.apply(codes).map_or_else(|| codes.into(), Str::from);
        if codes.is_empty() {
            return None;
        }
        Some(if s.overwrite_comment || old.is_empty() { codes } else { [&old, " ", &codes].concat().into() })
    }
}
impl Translation for Annotated {
    fn next(&mut self) -> bool {
        self.current = None;
        self.inner.next()
    }
    fn peek(&mut self) -> Option<CandRef> {
        // like in the C++, looking at a candidate again processes it again
        let mut c = self.current.take().or_else(|| self.inner.peek())?;
        let mut genuine = Candidate::genuine(&c);
        if let Some(l) = self.last.as_ref().filter(|l| Rc::ptr_eq(&l.original, &genuine)) {
            c = with_phrase(&c, &l.phrase);
            genuine = l.phrase.clone();
        }
        if let Some(comment) = self.comment(&c, &genuine) {
            match &self.last {
                Some(l) if Rc::ptr_eq(&l.phrase, &genuine) => _ = l.comment.comment.replace(comment),
                _ => {
                    if let Some(p) = genuine.as_phrase() {
                        let l = StandIn::new(genuine.clone(), p, comment);
                        c = with_phrase(&c, &l.phrase);
                        self.last = Some(l);
                    }
                }
            }
        }
        self.current = Some(c.clone());
        Some(c)
    }
    fn exhausted(&self) -> bool {
        self.inner.exhausted()
    }
}

/// `Candidate::comment` keeps the comment of a phrase once it has been asked for; this only looks.
fn comment_now(c: &Candidate) -> Str {
    match &c.body {
        Body::Phrase(p) if p.comment.get().is_none() && p.entry.comment.is_empty() => {
            p.syllabifier().map_or_else(Str::default, |s| s.comment(c.start.get(), c.end.get(), p))
        }
        Body::Shadow { item, comment, inherit_comment: true, .. } if comment.is_empty() => comment_now(item),
        _ => c.comment(),
    }
}
/// The same candidate with another phrase at its core.
fn with_phrase(c: &CandRef, phrase: &CandRef) -> CandRef {
    let body = match &c.body {
        Body::Simple { .. } => return c.clone(),
        Body::Phrase(_) => return phrase.clone(),
        Body::Shadow { item, text, comment, inherit_comment } => Body::Shadow {
            item: with_phrase(item, phrase),
            text: text.clone(),
            comment: comment.clone(),
            inherit_comment: *inherit_comment,
        },
        Body::Uniquified { text, comment, first, more } => Body::Uniquified {
            text: text.clone(),
            comment: comment.clone(),
            first: with_phrase(first, phrase),
            more: more.clone(),
        },
    };
    Rc::new(same_place(c, body))
}
fn same_place(c: &Candidate, body: Body) -> Candidate {
    let mut new = Candidate::with_body(c.ty.get(), c.start.get(), c.end.get(), c.quality(), body);
    new.command = c.command.clone();
    new
}
