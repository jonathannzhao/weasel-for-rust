// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/single_char_filter: among exact matches, single characters go before phrases.
use crate::candidate::*;
use crate::engine::*;
use crate::sym;
use crate::translation::*;
use smallvec::SmallVec;

pub struct SingleCharFilter;
impl Filter for SingleCharFilter {
    fn apply(&self, _: &Engine, mut t: BoxTranslation, _: &CandidateList) -> BoxTranslation {
        let (mut top, mut bottom) = (SmallVec::<[CandRef; 8]>::new(), SmallVec::<[CandRef; 8]>::new());
        while !t.exhausted() {
            let Some(c) = t.peek() else { break };
            let g = Candidate::genuine(&c);
            if g.as_phrase().is_none() || ![sym!("table"), sym!("user_table")].contains(&g.ty.get()) {
                break;
            }
            let single = c.with_text(|t| {
                let mut chars = t.chars();
                chars.next().is_some() && chars.next().is_none()
            });
            if single { &mut top } else { &mut bottom }.push(c);
            t.next();
        }
        top.append(&mut bottom);
        if top.is_empty() {
            return t; // starts with something else: nothing will be moved
        }
        Box::new(Rearranged { first: top.into_iter(), rest: t })
    }
}

struct Rearranged {
    first: smallvec::IntoIter<[CandRef; 8]>,
    rest: BoxTranslation,
}
impl Translation for Rearranged {
    fn next(&mut self) -> bool {
        self.first.next().is_some() || self.rest.next()
    }
    fn peek(&mut self) -> Option<CandRef> {
        self.first.as_slice().first().cloned().or_else(|| self.rest.peek())
    }
    fn exhausted(&self) -> bool {
        self.first.as_slice().is_empty() && self.rest.exhausted()
    }
    fn take(&mut self) -> Option<CandRef> {
        self.first.next().or_else(|| self.rest.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rime_dict::DictEntry;
    use std::rc::Rc;
    #[test]
    fn moves_exact_matches_only() {
        let word = |ty, text: &str| {
            let e = DictEntry { text: text.into(), ..Default::default() };
            Rc::new(Candidate::with_body(ty, 0, 1, 0.0, Body::Phrase(Phrase::new(None, e))))
        };
        let mut f = FifoTranslation::default();
        f.append(word(sym!("table"), "ab"));
        f.append(word(sym!("user_table"), "\u{4e00}"));
        f.append(Rc::new(Candidate::shadow(word(sym!("table"), "cd"), sym!("simplified"), "x", "", false)));
        f.append(word(sym!("completion"), "y"));
        f.append(word(sym!("table"), "z"));
        let shown = CandidateList::default();
        let engine = crate::gear::table::fixture::bare_engine();
        let mut t = SingleCharFilter.apply(&engine, Box::new(f), &shown);
        let mut texts = Vec::new();
        while !t.exhausted() {
            texts.push(t.peek().unwrap().text());
            t.next();
        }
        assert_eq!(texts, ["\u{4e00}", "x", "ab", "y", "z"]);
        assert!(!t.next());
    }
}
