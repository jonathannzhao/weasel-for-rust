// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/charset_filter: hides characters that few fonts have.
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::gear::commons::TagMatching;
use crate::sym;
use crate::translation::*;
use std::cell::RefCell;

fn is_extended_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3400..=0x4dbf       // Extension A
        | 0x20000..=0x2a6df   // Extension B
        | 0x2a700..=0x2ebef   // Extensions C, D, E, F
        | 0x2ebf0..=0x2ee5f   // Extension I
        | 0x30000..=0x3347f   // Extensions G, H, J
        | 0xf900..=0xfaff     // Compatibility Ideographs
        | 0x2f800..=0x2fa1f   // Compatibility Ideographs Supplement
    )
}
/// CharsetFilter::FilterText
pub fn is_common_text(text: &str) -> bool {
    // the C++ stops at the first NUL
    !text.chars().take_while(|c| *c != '\0').any(is_extended_cjk)
}

/// Looks for the next candidate only when somebody asks. A uniquifier before this one compares
/// with the candidates that the menu has got, and the last one gets there after `take`.
pub struct CharsetFilterTranslation(RefCell<Search>);
struct Search {
    inner: BoxTranslation,
    next: Option<CandRef>,
    looked: bool,
}
impl CharsetFilterTranslation {
    pub fn new(inner: BoxTranslation) -> Self {
        CharsetFilterTranslation(RefCell::new(Search { inner, next: None, looked: false }))
    }
}
impl Search {
    fn look(&mut self) {
        if self.looked {
            return;
        }
        self.looked = true;
        while !self.inner.exhausted() {
            if self.inner.peek().is_some_and(|c| c.with_text(is_common_text)) {
                // sic: looked at twice, which `append_comment` of reverse_lookup_filter shows
                self.next = self.inner.peek();
                self.inner.next();
                return;
            }
            self.inner.next();
        }
    }
}
impl Translation for CharsetFilterTranslation {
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
}

pub struct CharsetFilter {
    tags: TagMatching,
    active: bool,
}
impl CharsetFilter {
    pub fn new(t: &Ticket) -> CharsetFilter {
        // `charset_filter@gbk` and the like were implemented by a plugin
        let active = t.name_space.is_empty() || t.name_space == "filter";
        if !active {
            t.engine.env.log("charset parameter is unsupported by basic charset_filter");
        }
        CharsetFilter { tags: TagMatching::new(t), active }
    }
}
impl Filter for CharsetFilter {
    fn apply(&self, engine: &Engine, t: BoxTranslation, _: &CandidateList) -> BoxTranslation {
        if self.active && !engine.get_option(sym!("extended_charset")) { Box::new(CharsetFilterTranslation::new(t)) } else { t }
    }
    fn applies_to_segment(&self, segment: &Segment) -> bool {
        self.tags.matches(segment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    #[test]
    fn extended_characters() {
        for (text, common) in [
            ("\u{4e00}", true),
            ("abc\u{ff0c}", true),
            ("", true),
            ("\u{3400}", false),
            ("\u{4dbf}", false),
            ("\u{4dc0}", true),
            ("\u{4e00}\u{20000}", false),
            ("\u{2a6e0}", true),
            ("\u{2a700}", false),
            ("\u{2ee5f}", false),
            ("\u{2ee60}", true),
            ("\u{f900}", false),
            ("\u{fe30}", true),
            ("\u{2fa1f}", false),
            ("\u{3347f}", false),
            ("\u{33480}", true),
        ] {
            assert_eq!(is_common_text(text), common, "{:x?}", text.chars().next().map(|c| c as u32));
        }
    }
    #[test]
    fn skips_what_it_rejects() {
        let mut f = FifoTranslation::default();
        for t in ["\u{3400}", "a", "\u{3400}", "\u{20000}", "b", "\u{3400}"] {
            f.append(Rc::new(Candidate::simple(sym!("x"), 0, 1, t)));
        }
        let mut t = CharsetFilterTranslation::new(Box::new(f));
        let mut seen = Vec::new();
        while !t.exhausted() {
            seen.push(t.peek().unwrap().text());
            t.next();
        }
        assert_eq!(seen, ["a", "b"]);
        assert!(!t.next());
    }
}
