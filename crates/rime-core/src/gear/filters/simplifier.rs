// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/simplifier: converts candidates with OpenCC and tells what they were before.
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::env::Env;
use crate::gear::commons::{TagMatching, strings};
use crate::sym;
use crate::sym::Sym;
use crate::translation::*;
use rime_dict::algebra::Projection;
use rime_opencc::Opencc;
use std::cell::{Cell, OnceCell};
use std::collections::VecDeque;
use std::rc::Rc;

/// For which conversions the other form is shown in the comment.
#[derive(Clone, Copy, PartialEq)]
enum Tips {
    Never,
    /// Single characters.
    Char,
    All,
}

/// OpenCC, or a substitute for tests.
trait Converter {
    /// Hands all forms of a word to `f`; false if there are none.
    fn word(&self, text: &str, f: &mut dyn FnMut(&str)) -> bool;
    fn text(&self, text: &str) -> Option<String>;
    /// All forms of a word or, if it is not known as one, what the text becomes; false if that is
    /// the same.
    fn any(&self, text: &str, f: &mut dyn FnMut(&str)) -> bool {
        self.word(text, f) || self.text(text).is_some_and(|s| {
            f(&s);
            true
        })
    }
    fn random(&self, text: &str, pick: &mut dyn FnMut(usize) -> usize) -> Option<String>;
}
impl Converter for Opencc {
    fn word(&self, text: &str, f: &mut dyn FnMut(&str)) -> bool {
        self.each_form(text, f)
    }
    fn text(&self, text: &str) -> Option<String> {
        self.convert_text(text)
    }
    fn any(&self, text: &str, f: &mut dyn FnMut(&str)) -> bool {
        self.each_result(text, f)
    }
    fn random(&self, text: &str, pick: &mut dyn FnMut(usize) -> usize) -> Option<String> {
        self.random_convert_text(text, pick)
    }
}

struct Conversion {
    config: String,
    option: Sym,
    opencc: OnceCell<Option<Rc<Opencc>>>,
    tips: Tips,
    excluded_types: Vec<Sym>,
    show_in_comment: bool,
    inherit_comment: bool,
    comment_format: Projection,
    random: bool,
    seed: Cell<u64>,
}

pub struct Simplifier {
    tags: TagMatching,
    conversion: Rc<Conversion>,
}

pub fn create(t: &Ticket) -> Option<Rc<dyn Filter>> {
    let name_space = if t.name_space == "filter" { "simplifier" } else { &t.name_space };
    let path = |key: &str| format!("{name_space}/{key}");
    let c = &t.schema.config;
    let config = c.get_string(&path("opencc_config")).filter(|s| !s.is_empty()).unwrap_or_else(|| "t2s.json".into());
    if config.ends_with(".ini") {
        t.engine.env.log("please upgrade opencc_config to an opencc 1.0 config file.");
        return None;
    }
    let comment_format = Projection::load(strings(c.get_list(&path("comment_format"))).iter().map(|s| s.as_str()));
    let tips = c.get_string(&path("tips")).or_else(|| c.get_string(&path("tip")));
    let conversion = Rc::new(Conversion {
        config,
        option: Sym::new(&c.get_string(&path("option_name")).filter(|s| !s.is_empty()).unwrap_or_else(|| "simplification".into())),
        opencc: OnceCell::new(),
        tips: match tips.as_deref() {
            Some("all") => Tips::All,
            Some("char") => Tips::Char,
            _ => Tips::Never,
        },
        excluded_types: strings(c.get_list(&path("excluded_types"))).iter().map(|s| Sym::new(s)).collect(),
        show_in_comment: c.get_bool(&path("show_in_comment")).unwrap_or(false),
        inherit_comment: c.get_bool(&path("inherit_comment")).unwrap_or(true),
        comment_format: comment_format.unwrap_or_else(|e| {
            t.engine.env.log(&e);
            Projection::default()
        }),
        random: c.get_bool(&path("random")).unwrap_or(false),
        seed: Cell::new(std::time::UNIX_EPOCH.elapsed().map_or(1, |d| d.as_nanos() as u64 | 1)),
    });
    // The dictionaries are loaded when they are needed for the first time, as in the C++, but
    // at the moment the option is switched on instead of during the next key press.
    conversion.prepare(t.engine);
    t.engine.subscribe(EventKind::OptionUpdate, Rc::downgrade(&conversion) as _);
    Some(Rc::new(Simplifier { tags: TagMatching::new(t), conversion }))
}

impl Listener for Conversion {
    fn on_event(&self, engine: &Engine, event: Event) {
        if matches!(event, Event::OptionUpdate(name) if name == self.option.as_str()) {
            self.prepare(engine);
        }
    }
}

impl Conversion {
    fn prepare(&self, engine: &Engine) {
        if engine.get_option(self.option) {
            self.opencc(&engine.env);
        }
    }
    fn opencc(&self, env: &Env) -> Option<&Rc<Opencc>> {
        let load = || {
            let o = env.opencc(&self.config);
            if o.is_none() {
                env.log(&format!("opencc config not found: {}", self.config));
            }
            o
        };
        self.opencc.get_or_init(load).as_ref()
    }
    fn pick(&self, n: usize) -> usize {
        // xorshift: the choice only has to look arbitrary
        let mut x = self.seed.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.seed.set(x);
        ((x >> 32) as usize).checked_rem(n).unwrap_or(0)
    }
    /// Simplifier::PushBack
    fn shadow(&self, original: &CandRef, converted: &str) -> CandRef {
        let text = original.text_str();
        let show_tips = match self.tips {
            Tips::Never => false,
            Tips::All => true,
            Tips::Char => text.chars().count() == 1,
        };
        let tips = match (show_tips, self.show_in_comment) {
            (false, _) => Str::default(),
            (true, true) => self.comment_format.apply(converted).map_or_else(|| converted.into(), Str::from),
            (true, false) => self.comment_format.apply(text).map_or_else(|| ["\u{3014}", text, "\u{3015}"].concat().into(), Str::from),
        };
        let shown = if self.show_in_comment { text } else { converted };
        Rc::new(Candidate::shadow(original.clone(), sym!("simplified"), shown, tips, self.inherit_comment))
    }
    /// What `original` becomes. If that is more than one candidate, the others go to `more`.
    fn convert(&self, opencc: &dyn Converter, original: CandRef, more: &mut VecDeque<CandRef>) -> CandRef {
        if self.excluded_types.contains(&original.ty.get()) {
            return original;
        }
        let text = original.text_str();
        if self.random {
            let s = opencc.random(text, &mut |n| self.pick(n));
            return s.map_or_else(|| original.clone(), |s| self.shadow(&original, &s));
        }
        let mut first = None;
        opencc.any(text, &mut |form| {
            let c = if form == text { original.clone() } else { self.shadow(&original, form) };
            if first.is_none() { first = Some(c) } else { more.push_back(c) }
        });
        first.unwrap_or(original)
    }
}

impl Filter for Simplifier {
    fn apply(&self, engine: &Engine, t: BoxTranslation, _: &CandidateList) -> BoxTranslation {
        if !engine.get_option(self.conversion.option) {
            return t;
        }
        let Some(opencc) = self.conversion.opencc(&engine.env).cloned() else { return t };
        Box::new(SimplifiedTranslation { inner: t, conversion: self.conversion.clone(), opencc, ready: VecDeque::new() })
    }
    fn applies_to_segment(&self, segment: &Segment) -> bool {
        self.tags.matches(segment)
    }
}

struct SimplifiedTranslation {
    inner: BoxTranslation,
    conversion: Rc<Conversion>,
    opencc: Rc<Opencc>,
    /// One candidate may become several.
    ready: VecDeque<CandRef>,
}
impl Translation for SimplifiedTranslation {
    fn next(&mut self) -> bool {
        self.take().is_some()
    }
    fn peek(&mut self) -> Option<CandRef> {
        if self.ready.is_empty() {
            let c = self.take()?;
            self.ready.push_front(c);
        }
        self.ready.front().cloned()
    }
    fn exhausted(&self) -> bool {
        self.ready.is_empty() && self.inner.exhausted()
    }
    fn take(&mut self) -> Option<CandRef> {
        if let Some(c) = self.ready.pop_front() {
            return Some(c);
        }
        let c = self.inner.take()?;
        self.inner.catch_up(); // sic: moves on before the menu has got this one
        Some(self.conversion.convert(&*self.opencc, c, &mut self.ready))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        words: Vec<String>,
        text: Option<String>,
    }
    impl Converter for Fake {
        fn word(&self, _: &str, f: &mut dyn FnMut(&str)) -> bool {
            self.words.iter().for_each(|w| f(w));
            !self.words.is_empty()
        }
        fn text(&self, _: &str) -> Option<String> {
            self.text.clone()
        }
        fn random(&self, text: &str, pick: &mut dyn FnMut(usize) -> usize) -> Option<String> {
            Some(format!("{text}{}", pick(1)))
        }
    }
    fn conversion() -> Conversion {
        Conversion {
            config: String::new(),
            option: Sym::new("simplification"),
            opencc: OnceCell::new(),
            tips: Tips::Never,
            excluded_types: Vec::new(),
            show_in_comment: false,
            inherit_comment: true,
            comment_format: Projection::default(),
            random: false,
            seed: Cell::new(1),
        }
    }
    fn convert(c: &Conversion, fake: &Fake, text: &str) -> Option<Vec<(&'static str, String, String)>> {
        let original = Rc::new(Candidate::simple_full(Sym::new("word"), 0, 1, text, "old", ""));
        let mut out = VecDeque::new();
        let first = c.convert(fake, original.clone(), &mut out);
        let same = Rc::ptr_eq(&first, &original) && out.is_empty();
        out.push_front(first);
        (!same).then(|| out.iter().map(|c| (c.ty.get().as_str(), c.text().into(), c.comment().into())).collect())
    }
    fn row(ty: &'static str, text: &str, comment: &str) -> (&'static str, String, String) {
        (ty, text.into(), comment.into())
    }
    // the cases of librime/test/simplifier_test.cc, SimplifierConvertTest
    #[test]
    fn words_and_texts() {
        let c = conversion();
        let words = |w: &[&str]| Fake { words: w.iter().map(|s| s.to_string()).collect(), text: None };
        assert_eq!(convert(&c, &words(&["里"]), "裡").unwrap(), [row("simplified", "里", "old")]);
        assert_eq!(convert(&c, &words(&["裡", "里"]), "裡").unwrap(), [row("word", "裡", "old"), row("simplified", "里", "old")]);
        let text = Fake { words: Vec::new(), text: Some("里".into()) };
        assert_eq!(convert(&c, &text, "裡").unwrap(), [row("simplified", "里", "old")]);
        assert!(convert(&c, &Fake::default(), "裡").is_none());
    }
    #[test]
    fn tips_and_comments() {
        let fake = Fake { words: Vec::new(), text: Some("里".into()) };
        let one = |c: &Conversion, text| convert(c, &fake, text).unwrap().remove(0);
        let mut c = Conversion { tips: Tips::All, ..conversion() };
        assert_eq!(one(&c, "裡裡"), row("simplified", "里", "〔裡裡〕"));
        c.tips = Tips::Char;
        assert_eq!(one(&c, "裡裡"), row("simplified", "里", "old"));
        c.inherit_comment = false;
        assert_eq!(one(&c, "裡裡"), row("simplified", "里", ""));
        assert_eq!(one(&c, "裡"), row("simplified", "里", "〔裡〕"));
        c.comment_format = Projection::load(["xform/^(.+)$/($1)/"]).unwrap();
        assert_eq!(one(&c, "裡"), row("simplified", "里", "(裡)"));
        c.show_in_comment = true;
        assert_eq!(one(&c, "裡"), row("simplified", "裡", "(里)"));
        c.random = true;
        assert_eq!(one(&c, "裡"), row("simplified", "裡", "(裡0)"));
        c.excluded_types.push(Sym::new("word"));
        assert!(convert(&c, &fake, "裡").is_none());
    }
}
