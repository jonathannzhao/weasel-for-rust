// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of translation.{h,cc}: lazy streams of candidates.
use std::cell::RefCell;
use crate::candidate::*;
use rime_dict::hash::FxHashSet;
use smallvec::SmallVec;

pub trait Translation {
    /// Moves on; false when there was nothing to move past.
    fn next(&mut self) -> bool;
    fn peek(&mut self) -> Option<CandRef>;
    fn exhausted(&self) -> bool;
    /// The next candidate, and moves on; nothing at the end.
    fn take(&mut self) -> Option<CandRef> {
        while !self.exhausted() {
            let c = self.peek();
            self.next();
            if c.is_some() {
                return c;
            }
        }
        None
    }
    /// Moves on now if `take` or `next` has left that for later: something that it depends on, such
    /// as the list of candidates in the menu, is about to change.
    fn catch_up(&mut self) {
        let _ = self.exhausted();
    }
    /// Should this translation provide the next candidate (<= 0) or yield to `other` (> 0)?
    fn compare(&mut self, other: Option<&mut dyn Translation>, _shown: &CandidateList) -> i32 {
        default_compare(self.exhausted(), || self.peek(), other)
    }
}
pub type BoxTranslation = Box<dyn Translation>;

/// Translation::Compare, for implementations that override it only partly.
pub fn default_compare(
    exhausted: bool,
    peek: impl FnOnce() -> Option<CandRef>,
    other: Option<&mut dyn Translation>,
) -> i32 {
    let Some(other) = other.filter(|o| !o.exhausted()) else { return -1 };
    if exhausted {
        return 1;
    }
    match (peek(), other.peek()) {
        (Some(a), Some(b)) => a.compare(&b),
        _ => 1,
    }
}

pub struct UniqueTranslation(Option<CandRef>);
impl UniqueTranslation {
    pub fn new(c: Option<CandRef>) -> Self {
        UniqueTranslation(c)
    }
}
impl Translation for UniqueTranslation {
    fn next(&mut self) -> bool {
        self.0.take().is_some()
    }
    fn peek(&mut self) -> Option<CandRef> {
        self.0.clone()
    }
    fn exhausted(&self) -> bool {
        self.0.is_none()
    }
}

#[derive(Default)]
pub struct FifoTranslation {
    pub candies: Vec<CandRef>,
    pub cursor: usize,
}
impl FifoTranslation {
    pub fn append(&mut self, c: CandRef) {
        self.candies.push(c);
    }
    pub fn size(&self) -> usize {
        self.candies.len() - self.cursor
    }
}
impl Translation for FifoTranslation {
    fn next(&mut self) -> bool {
        if self.exhausted() {
            return false;
        }
        self.cursor += 1;
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        self.candies.get(self.cursor).cloned()
    }
    fn exhausted(&self) -> bool {
        self.cursor >= self.candies.len()
    }
}

/// One after the other.
#[derive(Default)]
pub struct UnionTranslation {
    parts: std::collections::VecDeque<BoxTranslation>,
}
impl UnionTranslation {
    pub fn add(&mut self, t: BoxTranslation) {
        if !t.exhausted() {
            self.parts.push_back(t);
        }
    }
}
impl Translation for UnionTranslation {
    fn next(&mut self) -> bool {
        let Some(t) = self.parts.front_mut() else { return false };
        t.next();
        if t.exhausted() {
            self.parts.pop_front();
        }
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        self.parts.front_mut()?.peek()
    }
    fn exhausted(&self) -> bool {
        self.parts.is_empty()
    }
}

/// Interleaves several translations by comparing neighbours, first to last.
/// `next` only notes that there must be an election. It is held when somebody asks for the next
/// candidate: by then the menu has put the one before it into its list, which some of the
/// translations look at.
pub struct MergedTranslation(RefCell<Merge>);
struct Merge {
    parts: Vec<BoxTranslation>,
    elected: usize,
    shown: CandidateList,
    done: bool,
    moved: bool,
}
impl MergedTranslation {
    pub fn new(shown: CandidateList) -> Self {
        MergedTranslation(RefCell::new(Merge { parts: Vec::new(), elected: 0, shown, done: true, moved: false }))
    }
    pub fn add(&mut self, t: BoxTranslation) {
        if !t.exhausted() {
            self.0.get_mut().parts.push(t);
        }
    }
    /// The C++ elects after every addition; the result only depends on the final list.
    pub fn finish(mut self) -> BoxTranslation {
        let m = self.0.get_mut();
        if m.parts.len() == 1 {
            return m.parts.pop().unwrap();
        }
        m.elect();
        Box::new(self)
    }
    pub fn is_empty(&self) -> bool {
        self.0.borrow().parts.is_empty()
    }
}
impl Merge {
    fn settle(&mut self) {
        if std::mem::take(&mut self.moved) {
            if self.parts[self.elected].exhausted() {
                self.parts.remove(self.elected);
            }
            self.elect();
        }
    }
    fn elect(&mut self) {
        let mut k = 0;
        while k < self.parts.len() {
            let (a, b) = self.parts.split_at_mut(k + 1);
            let next = b.first_mut().map(|t| &mut **t as &mut dyn Translation);
            if a[k].compare(next, &self.shown) <= 0 {
                if a[k].exhausted() {
                    self.parts.remove(k);
                    k = 1; // sic: the C++ resets to 0 and then the loop header increments
                    continue;
                }
                break;
            }
            k += 1;
        }
        self.elected = k;
        self.done = k >= self.parts.len();
    }
}
impl Translation for MergedTranslation {
    fn next(&mut self) -> bool {
        let m = self.0.get_mut();
        m.settle();
        if m.done {
            return false;
        }
        m.parts[m.elected].next();
        m.moved = true;
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        let m = self.0.get_mut();
        m.settle();
        if m.done { None } else { m.parts[m.elected].peek() }
    }
    fn exhausted(&self) -> bool {
        let mut m = self.0.borrow_mut();
        m.settle();
        m.done
    }
    fn catch_up(&mut self) {
        self.0.get_mut().settle();
    }
}

pub struct CacheTranslation {
    pub inner: BoxTranslation,
    cache: Option<CandRef>,
}
impl CacheTranslation {
    pub fn new(inner: BoxTranslation) -> Self {
        CacheTranslation { inner, cache: None }
    }
}
impl Translation for CacheTranslation {
    fn next(&mut self) -> bool {
        if self.exhausted() {
            return false;
        }
        self.cache = None;
        self.inner.next();
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        if self.exhausted() {
            return None;
        }
        if self.cache.is_none() {
            self.cache = self.inner.peek();
        }
        self.cache.clone()
    }
    fn exhausted(&self) -> bool {
        self.inner.exhausted()
    }
}

/// Drops candidates whose text was already produced.
pub struct DistinctTranslation {
    inner: CacheTranslation,
    /// Usually one page is all that is ever asked for, so the first ones are compared one by one.
    first: SmallVec<[Str; 12]>,
    seen: FxHashSet<Str>,
}
impl DistinctTranslation {
    pub fn new(inner: BoxTranslation) -> Self {
        DistinctTranslation { inner: CacheTranslation::new(inner), first: SmallVec::new(), seen: Default::default() }
    }
}
impl Translation for DistinctTranslation {
    fn next(&mut self) -> bool {
        if self.exhausted() {
            return false;
        }
        if let Some(c) = self.peek() {
            let t = c.text();
            if self.first.len() < 12 {
                self.first.push(t);
            } else {
                self.seen.insert(t);
            }
        }
        loop {
            self.inner.next();
            if self.inner.exhausted() {
                break;
            }
            match self.inner.peek() {
                Some(c) if c.with_text(|t| self.first.iter().any(|f| f == t) || self.seen.contains(t)) => continue,
                _ => break,
            }
        }
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        self.inner.peek()
    }
    fn exhausted(&self) -> bool {
        self.inner.exhausted()
    }
}

/// PrefetchTranslation: `replenish` may turn the head of `inner` into several candidates.
pub struct PrefetchTranslation<R: FnMut(&mut BoxTranslation, &mut std::collections::VecDeque<CandRef>) -> bool> {
    pub inner: BoxTranslation,
    pub cache: std::collections::VecDeque<CandRef>,
    replenish: R,
}
impl<R: FnMut(&mut BoxTranslation, &mut std::collections::VecDeque<CandRef>) -> bool> PrefetchTranslation<R> {
    pub fn new(inner: BoxTranslation, replenish: R) -> Self {
        PrefetchTranslation { inner, cache: Default::default(), replenish }
    }
}
impl<R: FnMut(&mut BoxTranslation, &mut std::collections::VecDeque<CandRef>) -> bool> Translation for PrefetchTranslation<R> {
    fn next(&mut self) -> bool {
        if self.exhausted() {
            return false;
        }
        if self.cache.pop_front().is_none() {
            self.inner.next();
        }
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        if self.exhausted() {
            return None;
        }
        if !self.cache.is_empty() || (self.replenish)(&mut self.inner, &mut self.cache) {
            self.cache.front().cloned()
        } else {
            self.inner.peek()
        }
    }
    fn exhausted(&self) -> bool {
        self.cache.is_empty() && self.inner.exhausted()
    }
}
