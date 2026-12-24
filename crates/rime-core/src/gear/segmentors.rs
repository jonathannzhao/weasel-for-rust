// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of the segmentors: gear/{abc,affix,ascii,fallback}_segmentor.{h,cc} and gear/matcher.{h,cc}.
//! Each looks at the input from the start of the last segment on and proposes a tagged segment.
use crate::candidate::Str;
use crate::composition::*;
use crate::engine::*;
use crate::gear::commons::strings;
use crate::gear::processors::Spelling;
use crate::gear::processors::recognizer::Patterns;
use crate::gear::punct;
use crate::sym;
use crate::sym::Sym;
use std::cell::RefCell;
use std::rc::Rc;

#[cfg(test)]
mod tests;

pub fn create(t: &Ticket) -> Option<Rc<dyn Segmentor>> {
    match t.klass.as_str() {
        "abc_segmentor" => Some(Rc::new(AbcSegmentor::new(t))),
        "affix_segmentor" => Some(Rc::new(AffixSegmentor::new(t))),
        "ascii_segmentor" => Some(Rc::new(AsciiSegmentor)),
        "matcher" => {
            let name_space = if t.name_space == "segmentor" { "recognizer" } else { &t.name_space };
            Some(Rc::new(Matcher(Patterns::load(t, name_space))))
        }
        "punct_segmentor" => punct::create_segmentor(t),
        "fallback_segmentor" => Some(Rc::new(FallbackSegmentor)),
        _ => None,
    }
}

/// Composition::add_segment for a segment that has nothing but tags. While a word is typed, the segment of
/// the previous key gives way to a longer one; doing that in place saves building another.
fn add(segmentation: &mut Composition, start: usize, end: usize, tags: &[Sym]) {
    if let Some(last) = segmentation.last_mut().filter(|s| s.start == start && s.end < end) {
        last.clear();
        last.end = end;
        last.length = end - start;
        tags.iter().for_each(|t| last.tags.insert(*t));
        return;
    }
    let mut segment = Segment::new(start, end);
    tags.iter().for_each(|t| segment.tags.insert(*t));
    segmentation.add_segment(segment);
}

/// `extra_tags`, sorted and without duplicates as in the C++ set.
fn extra_tags(t: &Ticket, key: &str) -> Vec<Sym> {
    let mut tags = strings(t.schema.config.get_list(key));
    tags.sort();
    tags.dedup();
    tags.iter().map(|s| Sym::new(s)).collect()
}

/// Letters of the alphabet, in an order that `initials` and `finals` allow.
struct AbcSegmentor {
    spelling: Spelling,
    tags: Vec<Sym>,
    /// How far the last look at the input went, so that a longer one can go on from there.
    last: RefCell<Progress>,
}
#[derive(Default)]
struct Progress {
    start: usize,
    /// All of the input up to where the segment ended; it ended there because the input did.
    input: Vec<u8>,
    expecting_an_initial: bool,
}
impl AbcSegmentor {
    fn new(t: &Ticket) -> AbcSegmentor {
        let mut tags = vec![sym!("abc")];
        tags.extend(extra_tags(t, "abc_segmentor/extra_tags"));
        AbcSegmentor { spelling: Spelling::load(&t.schema.config), tags, last: Default::default() }
    }
    fn end_of_segment(&self, input: &[u8], start: usize) -> usize {
        let mut last = self.last.borrow_mut();
        let known = last.start == start && !last.input.is_empty() && input.starts_with(&last.input);
        let (mut end, mut expecting_an_initial) = if known { (last.input.len(), last.expecting_an_initial) } else { (start, true) };
        while let Some(&b) = input.get(end) {
            let class = self.spelling.of(b);
            // input does not begin with a delimiter
            let is_delimiter = end != 0 && class & Spelling::DELIMITER != 0;
            if class & Spelling::LETTER == 0 && !is_delimiter
                || expecting_an_initial && class & Spelling::INITIAL == 0 && !is_delimiter
            {
                return end; // not a valid spelling
            }
            expecting_an_initial = is_delimiter || class & Spelling::FINAL != 0;
            end += 1;
        }
        last.start = start;
        last.expecting_an_initial = expecting_an_initial;
        if known {
            let n = last.input.len();
            last.input.extend_from_slice(&input[n..]);
        } else {
            last.input.clear();
            last.input.extend_from_slice(input);
        }
        end
    }
}
impl Segmentor for AbcSegmentor {
    fn proceed(&self, _: &Engine, segmentation: &mut Composition) -> bool {
        let start = segmentation.current_start();
        let end = self.end_of_segment(segmentation.input().as_bytes(), start);
        if start < end {
            add(segmentation, start, end, &self.tags);
        }
        true
    }
}

/// Splits a tagged segment into prefix, code and suffix.
struct AffixSegmentor {
    tag: Sym,
    prefix_tag: Sym,
    suffix_tag: Sym,
    prefix: String,
    suffix: String,
    tips: Str,
    closing_tips: Str,
    extra_tags: Vec<Sym>,
}
impl AffixSegmentor {
    fn new(t: &Ticket) -> AffixSegmentor {
        let text = |key: &str| t.schema.config.get_string(&t.path(key));
        let tag = text("tag").unwrap_or_else(|| "abc".into());
        let tips = Str::from(text("tips").unwrap_or_default());
        AffixSegmentor {
            prefix_tag: Sym::new(&format!("{tag}_prefix")),
            suffix_tag: Sym::new(&format!("{tag}_suffix")),
            tag: Sym::new(&tag),
            prefix: text("prefix").unwrap_or_default(),
            suffix: text("suffix").unwrap_or_default(),
            closing_tips: text("closing_tips").filter(|s| !s.is_empty()).map_or_else(|| tips.clone(), Str::from),
            tips,
            extra_tags: extra_tags(t, &t.path("extra_tags")),
        }
    }
    /// A segment that is shown with a hint but does not stand for any text.
    fn affix(start: usize, end: usize, tag: Sym, prompt: &Str) -> Segment {
        let mut s = Segment::new(start, end);
        s.status = Status::Guess;
        s.prompt = prompt.clone();
        s.tags.insert(tag);
        s.tags.insert(sym!("phony"));
        s
    }
}
impl Segmentor for AffixSegmentor {
    fn proceed(&self, _: &Engine, segmentation: &mut Composition) -> bool {
        let n = segmentation.len();
        let Some(last) = segmentation.last() else { return true };
        if !last.has_tag(self.tag) {
            let previous = n.checked_sub(2).and_then(|i| segmentation.get(i));
            // what remains after selecting for a part of the segment inherits the tag
            if let Some(p) = previous.filter(|p| p.has_tag(sym!("partial")) && p.has_tag(self.tag)) {
                let is_abc = p.has_tag(sym!("abc"));
                if let Some(last) = segmentation.last_mut() {
                    last.tags.insert(self.tag);
                    if !is_abc {
                        last.tags.remove(sym!("abc"));
                    }
                }
            }
            return true;
        }
        let (start, mut end) = (last.start, last.end);
        let active = segmentation.input().get(start..end).unwrap_or("");
        if self.prefix.is_empty() || !active.starts_with(&self.prefix) {
            return true;
        }
        let code = &active[self.prefix.len()..];
        if code.is_empty() {
            if let Some(last) = segmentation.last_mut() {
                last.tags.remove(self.tag);
                last.prompt = self.tips.clone();
                last.tags.insert(self.prefix_tag);
            }
            return true;
        }
        let has_suffix = !self.suffix.is_empty() && code.ends_with(&self.suffix);
        segmentation.pop();
        segmentation.forward();
        let code_start = start + self.prefix.len();
        segmentation.add_segment(Self::affix(start, code_start, self.prefix_tag, &self.tips));
        let mut segment = Segment::new(code_start, end);
        segment.tags.insert(self.tag);
        self.extra_tags.iter().for_each(|t| segment.tags.insert(*t));
        segmentation.forward();
        segmentation.add_segment(segment);
        if has_suffix {
            end -= self.suffix.len();
            if end == code_start {
                segmentation.pop(); // there is no code
            } else if let Some(last) = segmentation.last_mut() {
                last.end = end; // sic: `length` stays as it was
            }
            segmentation.forward();
            segmentation.add_segment(Self::affix(end, end + self.suffix.len(), self.suffix_tag, &self.closing_tips));
        }
        false // exclusive
    }
}

/// Everything is Latin text in ascii_mode.
struct AsciiSegmentor;
impl Segmentor for AsciiSegmentor {
    fn proceed(&self, engine: &Engine, segmentation: &mut Composition) -> bool {
        if !engine.get_option(sym!("ascii_mode")) {
            return true;
        }
        let (start, end) = (segmentation.current_start(), segmentation.input().len());
        if start < end {
            add(segmentation, start, end, &[sym!("raw")]);
        }
        false
    }
}

/// Finds what the recognizer has let in.
struct Matcher(Patterns);
impl Segmentor for Matcher {
    fn proceed(&self, _: &Engine, segmentation: &mut Composition) -> bool {
        if self.0.is_empty() {
            return true;
        }
        if let Some(m) = self.0.find(segmentation.input(), None, segmentation) {
            while segmentation.current_start() > m.start {
                segmentation.pop();
            }
            add(segmentation, m.start, m.end, &[m.tag]);
        }
        true
    }
}

/// Goes last: a character that nobody wanted is raw input.
struct FallbackSegmentor;
impl Segmentor for FallbackSegmentor {
    fn proceed(&self, _: &Engine, segmentation: &mut Composition) -> bool {
        let start = segmentation.current_start();
        if segmentation.current_end() > start || start == segmentation.input().len() {
            return false;
        }
        // whole characters: input is UTF-8 here
        let character = segmentation.input().get(start..).and_then(|s| s.chars().next());
        let end = start + character.map_or(1, char::len_utf8);
        segmentation.trim();
        if let Some(last) = segmentation.last_mut().filter(|s| s.has_tag(sym!("raw"))) {
            last.end = end;
            // translate again, in case it has been translated before
            last.clear();
            last.tags.insert(sym!("raw"));
            return false;
        }
        let mut segment = Segment::new(start, end);
        segment.tags.insert(sym!("raw"));
        segmentation.forward();
        segmentation.add_segment(segment);
        false
    }
}
