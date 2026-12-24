// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/uniquifier: puts candidates with the same text into one.
use crate::candidate::*;
use crate::engine::*;
use crate::sym;
use crate::translation::*;
use smallvec::SmallVec;
use std::cell::RefCell;
use std::rc::Rc;

pub struct Uniquifier;
impl Filter for Uniquifier {
    fn apply(&self, _: &Engine, t: BoxTranslation, candidates: &CandidateList) -> BoxTranslation {
        Box::new(UniquifiedTranslation::new(t, candidates.clone()))
    }
}

/// Up to eight bytes as a number.
#[inline]
fn number(b: &[u8]) -> u64 {
    let n = b.len();
    if let Some(b) = b.first_chunk() {
        u64::from_le_bytes(*b)
    } else if let (Some(a), Some(z)) = (b.first_chunk(), b.last_chunk()) {
        // the two halves overlap, with the same bits in the same places
        u32::from_le_bytes(*a) as u64 | (u32::from_le_bytes(*z) as u64) << (8 * (n - 4))
    } else {
        b.iter().rev().fold(0, |k, &b| k << 8 | b as u64)
    }
}
/// First bytes and length of a text: texts with different keys are different, and texts of less
/// than 8 bytes with the same key are the same.
#[inline]
pub fn text_key(text: &str) -> u64 {
    let b = text.as_bytes();
    number(&b[..b.len().min(7)]) | (b.len() as u64) << 56
}

/// The next candidate is looked for only when somebody asks: by then the one before it is
/// in the list.
struct UniquifiedTranslation(RefCell<Search>);
struct Search {
    inner: BoxTranslation,
    next: Option<CandRef>,
    looked: bool,
    shown: CandidateList,
    /// Keys of the candidates in `shown`, and of `next`, which will be there soon.
    keys: SmallVec<[u64; 8]>,
    next_key: u64,
    taken: bool,
}
impl Search {
    /// Adds candidates to earlier ones with the same text until there is a new one.
    fn look(&mut self) {
        if self.looked {
            return;
        }
        self.looked = true;
        while let Some(next) = self.inner.take() {
            let mut shown = self.shown.borrow_mut();
            match shown.len() - self.keys.len() {
                0 => {}
                // the menu has put the last one that it took into the list
                1 if self.taken => self.keys.push(self.next_key),
                _ => self.keys.extend(shown[self.keys.len()..].iter().map(|c| text_key(c.text_str()))),
            }
            let (text, key) = (next.text_str(), text_key(next.text_str()));
            let same = |(i, x): (usize, &u64)| *x == key && (text.len() < 8 || shown[i].text_str() == text);
            let Some(i) = self.keys.iter().enumerate().position(same) else {
                self.next = Some(next);
                self.next_key = key;
                return;
            };
            if !matches!(shown[i].body, Body::Uniquified { .. }) {
                let first = shown[i].clone();
                shown[i] = Rc::new(Candidate::uniquified(first, sym!("uniquified"), "", ""));
            }
            shown[i].append(next);
        }
    }
}
impl UniquifiedTranslation {
    fn new(inner: BoxTranslation, shown: CandidateList) -> UniquifiedTranslation {
        UniquifiedTranslation(RefCell::new(Search { inner, next: None, looked: false, shown, keys: SmallVec::new(), next_key: 0, taken: false }))
    }
}
impl Translation for UniquifiedTranslation {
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
        s.taken = !s.looked;
        s.next.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::Menu;
    #[test]
    fn joins_equal_texts() {
        let long = "a text that is longer than the key";
        let mut f = FifoTranslation::default();
        for (i, t) in ["a", "b", "a", "a", long, "c", "b", "a text that is longer than the kez", long, "d"].into_iter().enumerate() {
            let c = Candidate::simple_full(sym!("x"), 0, 1, t, format!("{i}"), "");
            c.quality.set(i as f64);
            f.append(Rc::new(c));
        }
        let shown = CandidateList::default();
        let menu = Menu::new(shown.clone(), Box::new(UniquifiedTranslation::new(Box::new(f), shown)));
        assert_eq!(menu.prepare(100), 6);
        let c: Vec<CandRef> = (0..6).map(|i| menu.get(i).unwrap()).collect();
        assert!(c.iter().map(|c| c.text()).eq(["a", "b", long, "c", "a text that is longer than the kez", "d"]));
        assert_eq!(c.iter().map(|c| c.ty.get().as_str()).collect::<Vec<_>>(), ["uniquified", "uniquified", "uniquified", "x", "x", "x"]);
        // it looks like the first of them and has the best quality of all
        assert_eq!((c[0].comment().as_str(), c[0].quality()), ("0", 3.0));
        assert_eq!(Candidate::genuine_all(&c[0]).len(), 3);
        assert_eq!(Candidate::genuine(&c[1]).comment(), "1");
    }
}
