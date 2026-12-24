// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of segmentation.{h,cc}, composition.{h,cc} and menu.{h,cc}.
use crate::candidate::*;
use crate::sym;
use crate::sym::Sym;
use crate::translation::*;
use smallvec::SmallVec;
use std::cell::RefCell;
use std::rc::Rc;

pub struct Page {
    pub page_size: usize,
    pub page_no: usize,
    pub is_last_page: bool,
    pub candidates: SmallVec<[CandRef; 10]>,
}

pub struct Menu {
    candidates: CandidateList,
    rest: RefCell<BoxTranslation>,
}
impl Menu {
    /// `rest` must have been built over the same `candidates` list.
    pub fn new(candidates: CandidateList, rest: BoxTranslation) -> Rc<Menu> {
        candidates.borrow_mut().reserve(8);
        Rc::new(Menu { candidates, rest: RefCell::new(rest) })
    }
    /// Makes sure that `requested` candidates are available, if there are that many.
    pub fn prepare(&self, requested: usize) -> usize {
        let mut n = self.candidates.borrow().len();
        if n < requested {
            let mut rest = self.rest.borrow_mut();
            while n < requested
                && let Some(c) = rest.take()
            {
                // `rest` may look at the list, too
                let mut list = self.candidates.borrow_mut();
                list.push(c);
                n = list.len();
            }
            let _ = rest.exhausted();
        }
        n
    }
    pub fn create_page(&self, page_size: usize, page_no: usize) -> Option<Page> {
        let start = page_size * page_no;
        let mut end = start + page_size;
        if end > self.candidates.borrow().len() {
            end = self.prepare(end);
            if start >= end {
                return None;
            }
            end = end.min(start + page_size);
        }
        let exhausted = self.rest.borrow().exhausted();
        let c = self.candidates.borrow();
        Some(Page {
            page_size,
            page_no,
            is_last_page: exhausted && end == c.len(),
            candidates: c[start..end].iter().cloned().collect(),
        })
    }
    pub fn get(&self, index: usize) -> Option<CandRef> {
        if index >= self.candidates.borrow().len() && index >= self.prepare(index + 1) {
            return None;
        }
        self.candidates.borrow().get(index).cloned()
    }
    /// How many candidates have been produced so far.
    pub fn candidate_count(&self) -> usize {
        self.candidates.borrow().len()
    }
    pub fn is_empty(&self) -> bool {
        self.candidates.borrow().is_empty() && self.rest.borrow().exhausted()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    #[default]
    Void,
    Guess,
    Selected,
    Confirmed,
}

/// A small set of tags. The order is irrelevant except for display.
#[derive(Clone, Default, Debug)]
pub struct Tags(SmallVec<[Sym; 4]>);
impl Tags {
    pub fn insert(&mut self, t: Sym) {
        if !self.0.contains(&t) {
            self.0.push(t);
        }
    }
    pub fn remove(&mut self, t: Sym) {
        self.0.retain(|x| *x != t);
    }
    pub fn contains(&self, t: Sym) -> bool {
        self.0.contains(&t)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn iter(&self) -> impl Iterator<Item = Sym> + '_ {
        self.0.iter().copied()
    }
    pub fn extend(&mut self, o: &Tags) {
        for t in &o.0 {
            self.insert(*t);
        }
    }
}

#[derive(Clone, Default)]
pub struct Segment {
    pub status: Status,
    pub start: usize,
    pub end: usize,
    pub length: usize,
    pub tags: Tags,
    pub menu: Option<Rc<Menu>>,
    pub selected_index: usize,
    pub prompt: Str,
}
impl Segment {
    pub fn new(start: usize, end: usize) -> Segment {
        Segment { start, end, length: end.wrapping_sub(start), ..Default::default() }
    }
    pub fn clear(&mut self) {
        self.status = Status::Void;
        self.tags.clear();
        self.menu = None;
        self.selected_index = 0;
        self.prompt = Str::default();
    }
    pub fn has_tag(&self, t: Sym) -> bool {
        self.tags.contains(t)
    }
    pub fn has_any_tag_in(&self, tags: &[Sym]) -> bool {
        tags.iter().any(|t| self.tags.contains(*t))
    }
    pub fn close(&mut self) {
        if let Some(c) = self.selected_candidate()
            && c.end.get() < self.end
        {
            // a partially matched candidate was selected: split into two segments
            self.end = c.end.get();
            self.tags.insert(sym!("partial"));
        }
    }
    pub fn reopen(&mut self, caret_pos: usize) -> bool {
        if self.status < Status::Selected {
            return false;
        }
        let original_end = self.start + self.length;
        if original_end == caret_pos {
            // reuse previous candidates and keep the selection
            if self.end < original_end {
                self.end = original_end;
                self.tags.remove(sym!("partial"));
            }
            self.status = Status::Guess;
        } else {
            self.status = Status::Void;
        }
        true
    }
    pub fn candidate_at(&self, index: usize) -> Option<CandRef> {
        self.menu.as_ref()?.get(index)
    }
    pub fn selected_candidate(&self) -> Option<CandRef> {
        self.candidate_at(self.selected_index)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preedit {
    pub text: String,
    pub caret_pos: usize,
    pub sel_start: usize,
    pub sel_end: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CandidatePreview {
    pub text_before_selection: String,
    pub selected_text: String,
    pub text_after_selection: String,
}

/// Segmentation + Composition of the C++: the input cut into segments, each with its menu.
#[derive(Clone, Default)]
pub struct Composition {
    pub segments: Vec<Segment>,
    input: String,
}
impl std::ops::Deref for Composition {
    type Target = Vec<Segment>;
    fn deref(&self) -> &Vec<Segment> {
        &self.segments
    }
}
impl std::ops::DerefMut for Composition {
    fn deref_mut(&mut self) -> &mut Vec<Segment> {
        &mut self.segments
    }
}

/// Bytes [a, b) of `s`, tolerating bad ranges like std::string::append(str, pos, n) callers expect.
fn cut(s: &str, a: usize, b: usize) -> &str {
    let b = b.min(s.len());
    s.get(a.min(b)..b).unwrap_or("")
}

impl Composition {
    pub fn input(&self) -> &str {
        &self.input
    }
    // ---- segmentation ----
    /// Keeps the segments that are still valid for `new_input`.
    pub fn reset(&mut self, new_input: &str) {
        let diff = self.input.bytes().zip(new_input.bytes()).take_while(|(a, b)| a == b).count();
        let mut disposed = false;
        while self.segments.last().is_some_and(|s| s.end > diff) {
            self.segments.pop();
            disposed = true;
        }
        if disposed {
            self.forward();
        }
        self.input.clear();
        self.input.push_str(new_input);
    }
    pub fn add_segment(&mut self, segment: Segment) -> bool {
        // rule one: one round only looks at segments left-aligned to the same position
        if segment.start != self.current_start() {
            return false;
        }
        match self.segments.last_mut() {
            None => self.segments.push(segment),
            // rule two: prefer the longer segment
            Some(last) if last.end > segment.end => {}
            Some(last) if last.end < segment.end => *last = segment,
            // rule three: with equal lengths, merge the tags
            Some(last) => last.tags.extend(&segment.tags),
        }
        true
    }
    /// Ends a round and starts the next one with an empty segment.
    pub fn forward(&mut self) -> bool {
        match self.segments.last() {
            Some(s) if s.start != s.end => {
                let e = s.end;
                self.segments.push(Segment::new(e, e));
                true
            }
            _ => false,
        }
    }
    /// Removes an empty trailing segment.
    pub fn trim(&mut self) -> bool {
        if self.segments.last().is_some_and(|s| s.start == s.end) {
            self.segments.pop();
            return true;
        }
        false
    }
    pub fn has_finished_segmentation(&self) -> bool {
        self.current_end() >= self.input.len()
    }
    pub fn current_start(&self) -> usize {
        self.segments.last().map_or(0, |s| s.start)
    }
    pub fn current_end(&self) -> usize {
        self.segments.last().map_or(0, |s| s.end)
    }
    pub fn current_segment_length(&self) -> usize {
        self.current_end() - self.current_start()
    }
    pub fn confirmed_position(&self) -> usize {
        self.segments.iter().filter(|s| s.status >= Status::Selected).last().map_or(0, |s| s.end)
    }

    // ---- composition ----
    pub fn has_finished_composition(&self) -> bool {
        let n = self.segments.len();
        if n == 0 {
            return false;
        }
        let mut k = n - 1;
        if k > 0 && self.segments[k].start == self.segments[k].end {
            k -= 1;
        }
        self.segments[k].status >= Status::Selected
    }
    pub fn preedit(&self, full_input: &str, caret_pos: usize, caret: &str) -> Preedit {
        const NPOS: usize = usize::MAX;
        let mut p = Preedit { caret_pos: NPOS, ..Default::default() };
        p.text.reserve(full_input.len() * 2 + 16);
        let mut end = 0;
        let n = self.segments.len();
        for (i, seg) in self.segments.iter().enumerate() {
            let start = end;
            if caret_pos == start {
                p.caret_pos = p.text.len();
            }
            let cand = seg.selected_candidate();
            if i + 1 < n {
                // converted
                if let Some(c) = cand {
                    end = c.end.get();
                    p.text.push_str(c.text_str());
                } else {
                    end = seg.end;
                    if !seg.has_tag(sym!("phony")) {
                        p.text.push_str(cut(&self.input, start, end));
                    }
                }
            } else {
                // highlighted
                p.sel_start = p.text.len();
                p.sel_end = NPOS;
                let cand_preedit = cand.as_ref().map_or("", |c| c.preedit_str());
                if let Some(c) = cand.as_ref().filter(|_| !cand_preedit.is_empty()) {
                    end = c.end.get();
                    if let Some(tab) = cand_preedit.find('\t') {
                        p.text.push_str(&cand_preedit[..tab]);
                        // what follows the caret is a prompt, shown only with the caret at the end
                        if caret_pos == end && end == full_input.len() {
                            p.sel_end = p.sel_start + tab;
                            p.caret_pos = p.sel_end;
                            p.text.push_str(&cand_preedit[tab + 1..]);
                        }
                    } else {
                        p.text.push_str(cand_preedit);
                    }
                } else {
                    end = seg.end;
                    p.text.push_str(cut(&self.input, start, end));
                }
                if p.sel_end == NPOS {
                    p.sel_end = p.text.len();
                }
            }
        }
        if end < self.input.len() {
            p.text.push_str(cut(&self.input, end, NPOS));
            end = self.input.len();
        }
        if p.caret_pos == NPOS {
            p.caret_pos = p.text.len();
        }
        if end < full_input.len() {
            p.text.push_str(cut(full_input, end, NPOS));
        }
        // insert soft cursor and prompt string
        let prompt = self.segments.last().map_or("", |s| s.prompt.as_str());
        let added = caret.len() + prompt.len();
        if added > 0 {
            p.text.insert_str(p.caret_pos, prompt);
            p.text.insert_str(p.caret_pos, caret);
            if p.caret_pos < p.sel_start {
                p.sel_start += added;
            }
            if p.caret_pos < p.sel_end {
                p.sel_end += added;
            }
        }
        p
    }
    pub fn commit_text(&self) -> String {
        let mut out = String::new();
        let mut end = 0;
        for seg in &self.segments {
            if let Some(c) = seg.selected_candidate() {
                end = c.end.get();
                out.push_str(c.text_str());
            } else {
                end = seg.end;
                if !seg.has_tag(sym!("phony")) {
                    out.push_str(cut(&self.input, seg.start, seg.end));
                }
            }
        }
        if self.input.len() > end {
            out.push_str(cut(&self.input, end, usize::MAX));
        }
        out
    }
    pub fn script_text(&self, keep_selection: bool) -> String {
        let mut out = String::new();
        let mut end = 0;
        for seg in &self.segments {
            let cand = seg.selected_candidate();
            let start = end;
            end = cand.as_ref().map_or(seg.end, |c| c.end.get());
            let selected = cand.as_ref().filter(|_| keep_selection && seg.status >= Status::Selected);
            if let Some(t) = selected.map(|c| c.text()).filter(|t| !t.is_empty()) {
                out.push_str(&t);
            } else {
                let pre = cand.map(|c| c.preedit()).unwrap_or_default();
                if !pre.is_empty() {
                    out.push_str(&pre.replacen('\t', "", 1));
                } else if !seg.has_tag(sym!("phony")) {
                    out.push_str(cut(&self.input, start, end));
                }
            }
        }
        if self.input.len() > end {
            out.push_str(cut(&self.input, end, usize::MAX));
        }
        out
    }
    /// Text of the last segment before `pos`.
    pub fn text_before(&self, pos: usize) -> Str {
        self.segments
            .iter()
            .rev()
            .filter(|s| s.end <= pos)
            .find_map(|s| s.selected_candidate())
            .map(|c| c.text())
            .unwrap_or_default()
    }
    pub fn candidate_preview(&self, full_input: &str) -> CandidatePreview {
        let source = if full_input.is_empty() { self.input.as_str() } else { full_input };
        let mut p = CandidatePreview::default();
        if self.segments.is_empty() {
            p.selected_text = source.to_string();
            return p;
        }
        // an empty segment is appended at the caret; use the last non-empty one
        let mut active = self.segments.len() - 1;
        while active > 0 && self.segments[active].start >= self.segments[active].end {
            active -= 1;
        }
        for seg in &self.segments[..active] {
            match seg.selected_candidate() {
                Some(c) => c.with_text(|t| p.text_before_selection.push_str(t)),
                None => p.text_before_selection.push_str(cut(&self.input, seg.start, seg.end)),
            }
        }
        let cur = &self.segments[active];
        let mut cand_end = cur.end;
        if let Some(c) = cur.selected_candidate() {
            c.with_text(|t| p.selected_text.push_str(t));
            if !p.selected_text.is_empty() {
                cand_end = c.end.get();
            }
        }
        if p.selected_text.is_empty() {
            p.selected_text.push_str(cut(&self.input, cur.start, cur.end));
        }
        if source.len() > cand_end {
            p.text_after_selection.push_str(cut(source, cand_end, usize::MAX));
        }
        p
    }
}
