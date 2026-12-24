// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! TableTranslator::MakeSentence and SentenceTranslation: when the input is no code by itself,
//! it may be several codes one after another.
use super::*;

/// Words by length of the code they were found under, shortest first.
type ByLength<T> = SmallVec<[(usize, Rc<T>); 6]>;
fn insert<T>(list: &mut ByLength<T>, len: usize, words: T) {
    let words = Rc::new(words);
    match list.binary_search_by_key(&len, |x| x.0) {
        Ok(i) => list[i].1 = words,
        Err(i) => list.insert(i, (len, words)),
    }
}

/// The sentence, then words for the beginning of the input, longest codes first.
struct SentenceTranslation {
    display: Rc<Display>,
    start: usize,
    sentence: Option<CandRef>,
    table: ByLength<WordIter>,
    user: ByLength<Vec<DictEntry>>,
    /// The current word in the last list of `user`.
    at: usize,
    current: Option<CandRef>,
}
impl SentenceTranslation {
    fn prefer_user_phrase(&self) -> bool {
        let user = self.user.last().map_or(0, |u| u.0);
        user > 0 && user >= self.table.last().map_or(0, |t| t.0)
    }
}
impl Translation for SentenceTranslation {
    fn next(&mut self) -> bool {
        if self.exhausted() {
            return false;
        }
        self.current = None;
        if self.sentence.take().is_some() {
            return true;
        }
        if self.prefer_user_phrase() {
            self.at += 1;
            if self.user.last().is_some_and(|u| self.at >= u.1.len()) {
                self.user.pop();
                self.at = 0;
            }
        } else if self.table.last_mut().is_some_and(|t| !Rc::make_mut(&mut t.1).next()) {
            self.table.pop();
        }
        true
    }
    fn peek(&mut self) -> Option<CandRef> {
        if self.sentence.is_some() {
            return self.sentence.clone();
        }
        if self.current.is_none() {
            let (ty, len, mut e) = if self.prefer_user_phrase() {
                let (len, words) = self.user.last()?;
                (sym!("user_table"), *len, words.get(self.at)?.clone())
            } else {
                let (len, words) = self.table.last()?;
                (sym!("table"), *len, words.peek()?)
            };
            let comment = OnceCell::from(std::mem::take(&mut e.comment));
            let phrase = Phrase {
                comment,
                syllabifier: Some(self.display.clone()),
                ..Phrase::new(self.display.translator.memory.language, e)
            };
            let c = Candidate::with_body(ty, self.start, self.start + len, 0.0, Body::Phrase(phrase));
            self.current = Some(Rc::new(c));
        }
        self.current.clone()
    }
    fn exhausted(&self) -> bool {
        self.sentence.is_none() && self.table.is_empty() && self.user.is_empty()
    }
}

/// The words that have been found in the input. Most keys add a letter to it or take the last one
/// away; then only the codes that end with a new letter have to be looked for.
#[derive(Default)]
pub(super) struct Progress {
    input: String,
    /// Version of the user dictionary.
    version: u64,
    filter: bool,
    graph: WordGraph,
    lines: Lines,
    /// One for every position, including the end.
    starts: Vec<Start>,
    /// Words for the beginning of the input.
    table: ByLength<WordIter>,
    user: ByLength<Vec<DictEntry>>,
}
/// The codes that begin at some position of the input.
#[derive(Clone, Default)]
struct Start {
    /// Is there a line of words that ends here?
    reachable: bool,
    /// Nodes in the trie of codes after one letter, two letters, ... as far as there are codes.
    nodes: SmallVec<[u32; 6]>,
    /// The number of letters after which there are no more codes in the user dictionary, once it is
    /// known; for its words, and for phrases made by the encoder.
    user_end: [Option<usize>; 2],
}
impl Progress {
    /// Goes back to when only so much had been typed.
    fn truncate(&mut self, len: usize) {
        self.graph.truncate(len);
        self.lines.truncate(len);
        self.starts.truncate(len + 1);
        for (at, s) in self.starts.iter_mut().enumerate() {
            s.nodes.truncate(len - at);
            s.user_end.iter_mut().for_each(|e| *e = e.filter(|&n| n <= len - at));
        }
        self.table.retain(|t| t.0 <= len);
        self.user.retain(|u| u.0 <= len);
    }
    fn clear(&mut self) {
        self.truncate(0);
        self.starts.clear();
        self.starts.push(Start { reachable: true, ..Default::default() });
    }
}

impl TableTranslator {
    /// Delimiters belong to the code before them.
    fn skip_delimiters(&self, input: &str, from: usize) -> usize {
        from + input.as_bytes()[from..].iter().take_while(|&&b| self.is_delimiter(b)).count()
    }
    pub(super) fn make_sentence(
        self: &Rc<Self>,
        engine: &Engine,
        input: &str,
        start: usize,
        with_prefixes: bool,
    ) -> Option<BoxTranslation> {
        let poet = self.poet.as_ref()?;
        let filter = self.filters_by_charset(engine);
        let preceding_text = self.preceding_text(engine, start);
        let mut progress = self.progress.borrow_mut();
        let p = &mut *progress;
        self.look_for_words(p, input, filter);
        let mut sentence = poet.continue_sentence(&p.graph, &mut p.lines, input.len(), &preceding_text)?;
        let display = Display::new(self, input);
        sentence.comment = OnceCell::from(Str::const_new(UNITY_SYMBOL));
        sentence.syllabifier = Some(display.clone());
        let sentence = Candidate::with_body(sym!("sentence"), start, start + input.len(), 0.0, Body::Phrase(sentence));
        let (table, user) = if with_prefixes { (p.table.clone(), p.user.clone()) } else { Default::default() };
        let t = SentenceTranslation { display, start, sentence: Some(Rc::new(sentence)), table, user, at: 0, current: None };
        Some(if filter { Box::new(CharsetFilterTranslation::new(Box::new(t))) } else { Box::new(t) })
    }
    fn look_for_words(&self, p: &mut Progress, input: &str, filter: bool) {
        let version = self.memory.user_dict.as_ref().map_or(0, |u| u.db.version());
        let common = input.bytes().zip(p.input.bytes()).take_while(|(a, b)| a == b).count();
        // a delimiter would also move the end of the words before it
        let has_delimiter = |s: &str| s.as_bytes()[common..].iter().any(|&b| self.is_delimiter(b));
        if common == 0 || p.version != version || p.filter != filter || has_delimiter(input) || has_delimiter(&p.input) {
            p.clear();
        } else {
            p.truncate(common);
        }
        let known = p.starts.len() - 1;
        p.input.clear();
        p.input.push_str(input);
        (p.version, p.filter) = (version, filter);
        p.starts.resize(input.len() + 1, Start::default());
        for end in known + 1..=input.len() {
            let to = self.skip_delimiters(input, end);
            for at in 0..end {
                let (true, Some(rest)) = (p.starts[at].reachable, input.get(at..)) else { continue };
                // first the user's words, then phrases of the encoder, then the table
                if let Some(code) = rest.get(..end - at) {
                    self.collect_user_words(p, at, code, to, 0);
                    self.collect_user_words(p, at, code, to, 1);
                }
                self.collect_table_words(p, rest, end - at, to, at);
            }
        }
    }
    /// Words with exactly this code. Phrases made by the encoder (`kind` 1) are used only where
    /// there is nothing else.
    fn collect_user_words(&self, p: &mut Progress, at: usize, code: &str, to: usize, kind: usize) {
        let limit = if kind == 0 { self.max_homographs } else { 1 };
        let Some(u) = self.memory.user_dict.as_ref().filter(|_| kind == 0 || self.encoder.is_some()) else { return };
        let known = p.graph.count(at, to);
        if p.starts[at].user_end[kind].is_some() || known >= limit {
            return;
        }
        let (mut words, mut resume) = (Vec::new(), Vec::new());
        match kind {
            0 => u.lookup_words(&mut words, code, false, 0, Some(&mut resume)),
            _ => u.lookup_words(&mut words, &encoded(code), false, 0, Some(&mut resume)),
        };
        if resume == [0xff] {
            p.starts[at].user_end[kind] = Some(code.len());
        }
        if p.filter {
            words.retain(is_common);
        }
        if words.is_empty() {
            return;
        }
        p.starts[to].reachable = true;
        p.graph.words_mut(at, to).extend(words.iter().take(self.max_homographs.saturating_sub(known)).cloned());
        if at == 0 {
            insert(&mut p.user, to, words);
        }
    }
    /// `rest` is the input from position `at`, its first `len` bytes are the code.
    fn collect_table_words(&self, p: &mut Progress, rest: &str, len: usize, to: usize, at: usize) {
        let Some(d) = self.dict() else { return };
        let nodes = &mut p.starts[at].nodes;
        if nodes.len() + 1 != len {
            return; // there are no codes that long
        }
        let node = d.prism.step(nodes.last().copied().unwrap_or(0), rest.as_bytes()[len - 1]);
        if node == rime_dict::prism::NONE {
            return;
        }
        nodes.push(node);
        let known = p.graph.count(at, to);
        // sic: words of the table are not even listed where there is a user phrase
        if d.prism.value(node) == rime_dict::prism::NONE || known >= self.max_homographs {
            return;
        }
        let Some(code) = rest.get(..len) else { return };
        let (mut words, _) = d.lookup_words(code, false, 0, Some(&self.options.blacklist));
        if p.filter {
            words.add_filter(is_common);
        }
        if words.exhausted() {
            return;
        }
        p.starts[to].reachable = true;
        let list = p.graph.words_mut(at, to);
        list.extend(words.peek());
        if self.max_homographs - known > 1 {
            let mut more = words.clone();
            while list.len() < self.max_homographs && more.next() {
                list.extend(more.peek());
            }
        }
        if at == 0 {
            insert(&mut p.table, to, words);
        }
    }
}
