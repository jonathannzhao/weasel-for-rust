// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Candidates in the order of how likely they are meant, instead of librime's order ("words of the
//! user first, then by frequency"). The first places are for texts that stand for the whole input:
//! words of the dictionaries, and sentences that the language model writes itself. Then come
//! words for the beginning of the input, longer ones first.
use super::*;
use rime_config::Config;
use rime_dict::Code;
use rime_dict::hash::FxHashMap;
use std::cell::Cell;
use std::collections::VecDeque;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Weak;
use std::time::Duration;
use word_choice::*;

/// So many characters before the caret are given to the model, which takes what it can read of them.
/// More than that, because it can go on where it was only if the beginning stays the same.
const CONTEXT: usize = 400;
/// The front end knows only the last characters. This many in common with what was read before mean
/// that it is the same place in the document.
const OVERLAP: usize = 8;

/// The new text before the caret together with what was before it the last time.
fn follow(old: &str, new: &str) -> Option<String> {
    let head = &new[..new.char_indices().nth(OVERLAP)?.0];
    let at = old.match_indices(head).map(|m| m.0).find(|&i| new.starts_with(&old[i..]) || old[i..].starts_with(new))?;
    let all = [&old[..at], new].concat();
    (all.chars().count() <= CONTEXT).then_some(all)
}
#[cfg(test)]
#[test]
fn follows_the_caret() {
    let old = "今天我们一起去公园里看了很多花";
    let f = |new| follow(old, new);
    // two characters were typed; the front end gives twelve
    assert_eq!(f("一起去公园里看了很多花，真").as_deref(), Some("今天我们一起去公园里看了很多花，真"));
    // some were deleted
    assert_eq!(f("我们一起去公园里看").as_deref(), Some("今天我们一起去公园里看"));
    assert_eq!(f("今天我们一起去公园里看了很多花"), Some(old.to_string()));
    // another place
    assert_eq!(f("明天我们一起去公园里看了很多花"), None);
    assert_eq!(f("看了很多花"), None);
    assert_eq!(f(&"花".repeat(CONTEXT)), None);
}
/// More steps are not made to get ready for the next syllable: usually two or three are enough.
const STEPS: usize = 12;
/// About as long takes a step that reads a text in advance: a key that comes meanwhile has to wait.
const STEP: Duration = Duration::from_micros(2500);
/// A key that comes so soon after such a step has probably waited for it.
const AT_ONCE: Duration = Duration::from_micros(500);
/// After such a pause the system may have put aside what the model needs.
const REST: Duration = Duration::from_secs(20);
/// Tokens that the model reads at a time to rate words.
const BATCH: usize = 16;
/// Words that cannot be among the first ones, even if the rest of them were certain, are not read.
const FIRST: usize = 8;
/// What each token costs that the model has not looked at.
const UNREAD: f32 = -8.0;
/// The penalty for how a word is spelled is at least this if something was abbreviated (ln 0.5 each).
const ABBREVIATED: f32 = -0.6;
/// More choices than that do not make it more certain that a word is meant again.
const ENOUGH: i32 = 5;
/// Of a reading that the dictionary does not have for a character.
const UNUSUAL: f32 = -7.0;

/// How the parts of a score are weighed.
#[derive(Clone, Copy, Debug)]
pub struct Weighing {
    /// Of the frequency in the dictionary, beside the language model.
    pub frequency: f32,
    /// Of how often the user has chosen a word, compared with its frequency.
    pub usage: f32,
    /// Choices of others that a user is assumed to have made at the beginning.
    pub prior: f32,
    /// How much it counts that the user has chosen a word for the same letters before, beside what
    /// the model expects: for words of one, two, three, and more syllables. Of a long phrase it
    /// is nearly certain that it is meant again.
    pub again: [f32; 4],
    /// The part of that which remains if syllables were abbreviated: the same letters stand for
    /// many other words.
    pub abbreviated: f32,
}
impl Default for Weighing {
    fn default() -> Weighing {
        Weighing { frequency: 0.3, usage: 0.25, prior: 2.0, again: [0.0, 0.0, 0.3, 10.0], abbreviated: 0.1 }
    }
}

/// What is made of letters that went wrong.
#[derive(Clone, Copy, Debug)]
pub struct Tolerance {
    /// How letters are read; no error at all is allowed if everything is to be taken as it was typed.
    pub bounds: Bounds,
    /// By how much more likely something else has to be than what the letters stand for as they were typed, to come first.
    pub margin: f32,
    /// The same if they are a single syllable: so few letters say little about which word was meant, but nobody wants to
    /// be corrected then.
    pub alone: f32,
    /// The same if they can only be read in a way that nobody types on purpose.
    pub odd: f32,
    /// How much less likely than that it may be to be looked for at all.
    pub reach: f32,
    /// A text of several syllables that is less likely than that, for each of them, makes no sense: these letters were
    /// not meant to be Chinese.
    pub least: f32,
    /// How many words are offered in case that something else was meant, if it does not come first.
    pub offered: usize,
    /// By how much a word of another language may be less likely than something Chinese that only fits the letters because
    /// syllables are abbreviated, or because it is an odd thing to say.
    pub words: f32,
    /// By how much it has to be more likely than something Chinese with an error in the letters.
    pub instead: f32,
}
impl Default for Tolerance {
    fn default() -> Tolerance {
        Tolerance { bounds: Bounds::default(), margin: 2.0, alone: 3.0, odd: 0.0, reach: 5.0, least: -7.0, offered: 2, words: 2.5, instead: 0.0 }
    }
}
/// So many letters are needed before anything can be said about errors, and in more than that they are not looked for.
const REPAIRABLE: std::ops::RangeInclusive<usize> = 2..=64;

struct Speller<'a>(&'a ScriptLookup);
impl Spelling for Speller<'_> {
    fn next(&self, node: u32, letter: u8) -> Option<u32> {
        self.0.next_letter(node, letter)
    }
    fn readings(&self, node: u32, f: &mut dyn FnMut(u32, f32, bool)) {
        self.0.spelled(node, |syllable, penalty, whole| f(syllable, penalty as f32, whole));
    }
}

/// A syllable that is being committed: its letters in the input, its number, and which candidate it belongs to.
#[derive(Debug)]
pub(super) struct Spoken {
    pub letters: Range<usize>,
    pub syllable: u32,
    pub index: usize,
}

/// Errors of the user, one line for each: when, what he typed, what he meant, how that was noticed, and the milliseconds
/// before each letter. It is there for him to read; only syllables are in it, and it stays where it is.
const RECORD: &str = "typing_errors.tsv";
/// So many syllables, or a single error, are worth looking at what is usual for this user again.
const ENOUGH_NEWS: usize = 100;
struct Record {
    file: PathBuf,
    /// Lines that are not in the file yet.
    lines: String,
    /// Those of the last commit: it may be taken back.
    last: Vec<String>,
}
impl Record {
    fn keep(&mut self) {
        self.lines.extend(self.last.drain(..));
    }
    fn save(&mut self) -> std::io::Result<()> {
        use std::io::Write;
        if self.lines.is_empty() {
            return Ok(());
        }
        let mut f = std::fs::File::options().append(true).create(true).open(&self.file)?;
        f.write_all(std::mem::take(&mut self.lines).as_bytes())
    }
}
impl Drop for Record {
    fn drop(&mut self) {
        self.keep();
        let _ = self.save();
    }
}

/// What the network has done for the user, so that he can see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Words and sentences that he has chosen.
    pub chosen: u64,
    /// Those of them that came first only because the network had read the text before them.
    pub lifted: u64,
}
/// Where that is kept: two numbers and nothing else.
const TALLY: &str = "smart_pinyin.tally";
impl Tally {
    fn load(file: &Path) -> Tally {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let mut n = text.split_whitespace().map(|n| n.parse().unwrap_or(0));
        Tally { chosen: n.next().unwrap_or(0), lifted: n.next().unwrap_or(0) }
    }
}
/// A word of the last answer, and why it is where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Reason {
    pub text: String,
    /// What counts in the end: a logarithm.
    pub score: f32,
    /// What would count without the network: how often the word is used at all.
    pub plain: f32,
}

/// Letters that usually come after a letter in Pinyin, or at the beginning, the most frequent ones first: counted in 60,000
/// characters of public texts. Nine of ten letters are among them.
const FOLLOWING: [&str; 27] = [
    "noidshlyzm", "uaieo", "hauioe", "eaiuo", "nisydgzmhl", "aeuo", "eudzysagmh", "ieauo", "andyzsjhel", "iu", "aeuo", "eiauvo", "eaiuo",
    "giadysmzje", "undyzsjlmh", "iaeou", "iu", "eauio", "hiuaeo", "aioue", "oaiseydnzl", "", "oaeu", "iu", "ioaue", "huaieo", "wnztshydbx",
];
/// The letters that may come next are tried in advance, one at a time, as long as the model has room for so many states: a
/// search must not have to make room while somebody waits.
const SPARE: usize = 160;
/// No letter is worth more time than that: a key that comes meanwhile has to wait.
const TRIAL: Duration = Duration::from_micros(1500);
/// What is needed to look up the words for one more letter.
pub(super) struct Trial {
    shared: std::rc::Weak<Shared>,
    lookup: Weak<RefCell<Kept>>,
    start: usize,
    use_user: bool,
    place: Place,
    /// So many of the letters have been tried.
    tried: usize,
}

/// Shared by all sessions that use the same model and dictionary.
pub struct Chooser {
    model: Box<dyn LanguageModel>,
    /// Texts that are one token.
    tokens: FxHashMap<u64, u32>,
    pieces: Pieces,
    pub habits: Habits,
    beam: Beam,
    edges: Edges,
    slips: Slips,
    guesser: Guesser,
    /// Words of other languages.
    words: Option<Foreign>,
    /// For which input the search for errors has been going on, and where in all of the input it begins.
    guessed: Option<(Weak<RefCell<Kept>>, Place, usize)>,
    keys: Keys,
    /// What is being committed.
    pub(super) spoken: Vec<Spoken>,
    record: Record,
    /// How much has been learned about errors since `slips` was told so.
    news: usize,
    /// What the model has read, and whether it was all of that or, for want of time, only the end.
    context: Option<String>,
    whole: bool,
    /// When it was used last.
    used: Instant,
    pub weighing: Weighing,
    pub limits: Limits,
    pub tolerance: Tolerance,
    pub trust: Trust,
    /// What the user's texts have, and how likely it is that such a text is being written.
    texts: Option<(Rc<Counts>, Rc<Cell<f32>>)>,
    /// So many words are offered that go on after the input, if the texts go on like that at least in this part of all cases.
    pub ahead: usize,
    pub ahead_least: f32,
    /// Time for one key.
    pub budget: Duration,
    /// When the last step between two keys was done, and how long it took, if there was more to do; and how long the key that
    /// is being answered may have waited for that.
    step: Option<(Instant, Duration)>,
    late: Duration,
    /// How many tokens of a word are read after its first one.
    pub rounds: usize,
    /// Words for the same letters that are rated; those after them stay in the order of frequency.
    pub rated: usize,
    /// Sentences that are offered beside words, and how much worse than the best one they may be.
    pub lines: usize,
    pub lines_gap: f32,
    /// The last search, as long as nothing has been got ready for the syllable after it, and how
    /// many steps may still be made for that.
    last: Option<(Weak<RefCell<Kept>>, Place, usize)>,
    trial: Option<Trial>,
    /// The searches for the letters that have been tried: for which input, and what was found.
    foreseen: Vec<(u64, Held)>,
    /// The first word of the last answer, if it would not be the first one without the network.
    pub lifted: Option<u64>,
    pub tally: Tally,
    counted: Tally,
    /// The words of the last answer, if somebody wants to know.
    pub reasons: Option<Vec<Reason>>,
    /// How often the model was run, and for how many tokens; in advance as well.
    pub runs: usize,
    pub read: usize,
    pub runs_ahead: usize,
    pub read_ahead: usize,
    /// Seconds for searching, collecting words, rating them, making candidates, reading the text before the caret, and
    /// looking for letters that went wrong.
    pub spent: [f64; 6],
}

/// A word and what is known about it.
struct Item {
    found: Option<Found>,
    line: Option<Line>,
    text: Str,
    hash: u64,
    /// Penalty for how it was typed.
    spelling: f32,
    /// Logarithm of the frequency, if it is in the system dictionary.
    frequency: Option<f32>,
    commits: i32,
    code: Code,
    /// With words of another language in it.
    mixed: Option<Mixed>,
    score: f32,
    /// The number of the reading that it belongs to: see `Smart`.
    reading: u8,
}
impl Item {
    /// Does it go on after the end of the input?
    fn is_longer(&self) -> bool {
        self.found.is_some_and(|f| f.is_prediction())
    }
}

/// The candidates for some stretch of the input, as they were rated: for learning from the choice.
pub(super) struct Group {
    end: usize,
    place: Place,
    words: Vec<(u64, f32)>,
    /// Words that go on after the input. That one of them is chosen does not speak against the others.
    longer: Vec<u64>,
    /// If there were words for other ways to read the input as well.
    others: Option<Others>,
}
/// What was typed, for which letters the words of a group are, and other ones that may have been meant, with the scores of
/// their best words.
struct Others {
    typed: u64,
    meant: u64,
    rest: Vec<(u64, f32)>,
}

impl Chooser {
    pub fn new(model: Box<dyn LanguageModel>, dict: &Dictionary, habits: &Path) -> Chooser {
        let n = model.num_tokens() as u32;
        let tokens: FxHashMap<u64, u32> =
            (0..n).filter(|&t| !model.piece(t).is_empty()).map(|t| (hash_text(model.piece(t)), t)).collect();
        let longest = (0..n).map(|t| model.piece(t).len()).max().unwrap_or(0);
        let mut b = PieceBuilder::new((0..n).map(|t| (t, model.piece(t))));
        let mut code = Vec::new();
        for table in &dict.tables {
            let trie = &table.trie;
            let mut stack: Vec<(u32, usize)> = vec![(0, 0)];
            while let Some((node, depth)) = stack.pop() {
                if depth > 0 {
                    code.truncate(depth - 1);
                    code.push(trie.label(node));
                }
                for e in trie.entries(node) {
                    let text = table.text(e);
                    if text.len() <= longest {
                        b.add(text, &code, (table.weight(e) as f64).exp());
                    }
                }
                if depth < 8 {
                    stack.extend(trie.children(node).map(|c| (c, depth + 1)));
                }
            }
        }
        Chooser {
            tokens,
            pieces: b.build(),
            habits: Habits::open(habits),
            beam: Beam::default(),
            edges: Edges::default(),
            guesser: Guesser::default(),
            guessed: None,
            slips: Slips::new(dict.prism.whole_spellings().iter().map(|(s, id)| (s.as_str(), *id))),
            words: None,
            keys: Keys::default(),
            spoken: Vec::new(),
            record: Record { file: habits.with_file_name(RECORD), lines: String::new(), last: Vec::new() },
            news: ENOUGH_NEWS,
            context: None,
            whole: true,
            used: Instant::now(),
            weighing: Weighing::default(),
            limits: Limits::default(),
            tolerance: Tolerance::default(),
            trust: Trust::default(),
            texts: None,
            ahead: 2,
            ahead_least: 0.1,
            budget: Duration::from_millis(5),
            step: None,
            late: Duration::ZERO,
            rounds: 2,
            rated: 120,
            lines: 3,
            lines_gap: 4.0,
            last: None,
            trial: None,
            foreseen: Vec::new(),
            lifted: None,
            tally: Tally::load(&habits.with_file_name(TALLY)),
            counted: Tally::load(&habits.with_file_name(TALLY)),
            reasons: None,
            runs: 0,
            read: 0,
            runs_ahead: 0,
            read_ahead: 0,
            spent: [0.0; 6],
            model,
        }
    }
    /// Settings under `path` in the schema; all of them can be left out.
    pub fn configure(&mut self, c: &Config, path: &str) {
        let number = |key: &str, x: &mut f32| {
            if let Some(v) = c.get_double(&format!("{path}/{key}")) {
                *x = v as f32;
            }
        };
        let w = &mut self.weighing;
        number("weighing/frequency", &mut w.frequency);
        number("weighing/usage", &mut w.usage);
        number("weighing/prior", &mut w.prior);
        for (i, name) in ["one", "two", "three", "more"].into_iter().enumerate() {
            number(&format!("weighing/again/{name}"), &mut w.again[i]);
        }
        number("weighing/abbreviated", &mut w.abbreviated);
        let r = &mut self.habits.rates;
        for (i, name) in ["word", "after_one", "after_two"].into_iter().enumerate() {
            number(&format!("learning/step/{name}"), &mut r.steps[i]);
            number(&format!("learning/share/{name}"), &mut r.shares[i]);
        }
        for (i, name) in ["one", "two", "more"].into_iter().enumerate() {
            number(&format!("learning/length/{name}"), &mut r.by_length[i]);
        }
        number("learning/margin", &mut r.margin);
        number("learning/rival", &mut r.rival);
        number("learning/half_life", &mut r.half_life);
        number("learning/limit", &mut r.limit);
        number("gap", &mut self.limits.gap);
        if let Some(n) = c.get_int(&format!("{path}/width")) {
            self.limits.width = n.clamp(1, 64) as usize;
        }
        number("lines_gap", &mut self.lines_gap);
        let mut vowels = 1.0;
        number("slips/vowels", &mut vowels);
        self.slips.favour_vowels(vowels);
        self.news = ENOUGH_NEWS;
        let t = &mut self.tolerance;
        number("slips/scale", &mut self.slips.scale);
        number("slips/doubt", &mut self.slips.doubt);
        number("slips/haste", &mut self.keys.weight);
        number("slips/gap", &mut t.bounds.gap);
        number("slips/behind", &mut t.bounds.behind);
        number("slips/margin", &mut t.margin);
        number("slips/alone", &mut t.alone);
        number("slips/odd", &mut t.odd);
        number("slips/reach", &mut t.reach);
        number("slips/least", &mut t.least);
        number("words_bonus", &mut t.words);
        number("words_instead", &mut t.instead);
        if let Some(w) = &mut self.words {
            number("words_unknown", &mut w.unknown);
        }
        for (i, name) in ["none", "one", "two", "three", "four", "five", "six"].into_iter().enumerate() {
            number(&format!("texts/part/{name}"), &mut self.trust.parts[i]);
        }
        number("texts/half", &mut self.trust.half);
        number("texts/same/before", &mut self.trust.before);
        number("texts/same/evidence", &mut self.trust.evidence);
        number("texts/same/sure", &mut self.trust.sure);
        number("texts/same/smooth", &mut self.trust.smooth);
        number("texts/ahead/least", &mut self.ahead_least);
        if let Some(n) = c.get_int(&format!("{path}/texts/ahead/most")) {
            self.ahead = n.clamp(0, 5) as usize;
        }
        if let Some(n) = c.get_int(&format!("{path}/texts/order")) {
            self.trust.order = n.max(0) as usize;
        }
        if let Some(n) = c.get_int(&format!("{path}/slips/most")) {
            t.bounds.most = n.clamp(0, 9) as u8;
        }
        if let Some(n) = c.get_int(&format!("{path}/slips/offered")) {
            t.offered = n.clamp(0, 100) as usize;
        }
        for (i, name) in ["typed", "repaired"].into_iter().enumerate() {
            if let Some(n) = c.get_int(&format!("{path}/slips/width/{name}")) {
                t.bounds.width[i] = n.clamp(0, 64) as usize;
            }
        }
        if let Some(n) = c.get_int(&format!("{path}/rated")) {
            self.rated = n.clamp(1, 100_000) as usize;
        }
        if let Some(n) = c.get_int(&format!("{path}/lines")) {
            self.lines = n.clamp(1, 20) as usize;
        }
        if let Some(n) = c.get_int(&format!("{path}/rounds")) {
            self.rounds = n.clamp(0, 8) as usize;
        }
        if let Some(ms) = c.get_double(&format!("{path}/budget")) {
            self.budget = Duration::from_secs_f64(ms.clamp(0.0, 1000.0) / 1e3);
        }
    }
    /// What stands in this text of the user is expected from now on. An empty one is forgotten.
    pub fn study(&mut self, text: &str) {
        if let Some(w) = &mut self.words {
            w.read(&*self.model, text);
        }
        let lessons = (!text.is_empty()).then(|| Lessons::new(&*self.model, [text].into_iter(), self.pieces.usual(), self.trust));
        self.take(lessons);
    }
    /// The same, from what was counted when the texts were learned: `print` is the fingerprint of the text and `file`
    /// the counts, both counted again here if they were made for another model or another text, see `Lessons::stored`.
    /// True if the file was used.
    pub fn study_stored(&mut self, text: &str, print: u64, file: std::sync::Arc<memmap2::Mmap>) -> bool {
        if let Some(w) = &mut self.words {
            w.read(&*self.model, text);
        }
        let stored = Lessons::stored(&*self.model, self.pieces.usual(), self.trust, print, file);
        let counted = stored.is_none() && !text.is_empty();
        let used = stored.is_some();
        let lessons = stored.or_else(|| counted.then(|| Lessons::new(&*self.model, [text].into_iter(), self.pieces.usual(), self.trust)));
        self.take(lessons);
        used
    }
    fn take(&mut self, lessons: Option<Lessons>) {
        self.texts = lessons.as_ref().map(|l| (l.counts().clone(), l.same().clone()));
        self.model.study(lessons);
        (self.context, self.whole, self.last, self.guessed) = (None, true, None, None);
        self.guesser.clear();
    }
    /// See `LanguageModel::stay_in_memory`.
    pub fn stay_in_memory(&self) -> bool {
        self.model.stay_in_memory()
    }
    /// The text before the caret. While somebody waits for a key, a new one is read only as far back as there is time;
    /// what is in use stays until the word is finished. The next time all of it is there, see `prepare`.
    fn set_context(&mut self, text: String, waiting: bool) {
        let text = self.context.as_ref().and_then(|old| follow(old, &text)).unwrap_or(text);
        if self.context.as_ref() == Some(&text) && (self.whole || waiting) {
            return;
        }
        self.whole = if waiting {
            self.model.set_context_within(&text, self.budget / 2)
        } else {
            self.model.set_context(&text);
            true
        };
        self.beam.set_context(&*self.model, &self.pieces);
        self.guesser.clear();
        self.foreseen.clear();
        self.context = Some(text);
    }
    /// Words of other languages that may stand among the Chinese ones, and the file with those of the user: see `Foreign::new`.
    pub fn know(&mut self, lines: &str, own: &Path) {
        self.words = Some(Foreign::new(&*self.model, lines, Some(own)));
    }
    /// The user has written such a word.
    pub(super) fn say(&mut self, text: &str, letters: &str) {
        if let Some(w) = &mut self.words {
            w.say(&*self.model, text, letters);
        }
    }
    /// Another key: the time tells something about errors.
    pub(super) fn follow(&mut self, engine: &Engine) {
        let step = self.step.take().filter(|s| s.0.elapsed() < AT_ONCE);
        self.late = step.map_or(Duration::ZERO, |s| s.1);
        // `private_mode` is set for password fields, private browser windows and the like
        if engine.get_option(sym!("private_mode")) {
            self.keys.finish();
        } else {
            self.keys.follow(&engine.input(), Instant::now());
        }
    }
    /// For tests: see `Keys::suppose`.
    pub fn suppose_haste(&mut self, input: &str, shares: &[f32]) {
        self.keys.suppose(input, shares);
    }
    /// Something is about to be committed. Until then, what was learned from the last time can be taken back.
    pub(super) fn begin(&mut self) {
        self.habits.begin();
        self.spoken.clear();
        self.record.keep();
    }
    pub(super) fn undo(&mut self) {
        self.habits.undo();
        self.record.last.clear();
        self.news += ENOUGH_NEWS;
    }
    /// All of `input` has been committed: compares what was typed for each syllable with what it should have been, and what
    /// was there before letters were taken back as well.
    pub(super) fn end(&mut self, input: &str, now: Instant) {
        let b = input.as_bytes();
        let is_letter = |l: &u8| l.is_ascii_lowercase();
        let mut spoken: Vec<Spoken> = Vec::new();
        for s in self.spoken.drain(..) {
            let Some(l) = b.get(s.letters.clone()) else { continue };
            let (first, last) = (l.iter().position(is_letter), l.iter().rposition(is_letter));
            if let (Some(first), Some(last)) = (first, last) {
                spoken.push(Spoken { letters: s.letters.start + first..s.letters.start + last + 1, ..s });
            }
        }
        let (slips, habits) = (&self.slips, &mut self.habits);
        // what was typed and meant, which candidate was chosen if it is known by that, and the time before each letter
        let mut errors: Vec<(Vec<u8>, Vec<u8>, Option<usize>, Vec<Option<u32>>)> = Vec::new();
        let mut k = 0;
        while let Some(Spoken { letters: r, syllable, index }) = spoken.get(k) {
            let typed = &b[r.clone()];
            let next = spoken.get(k + 1).filter(|n| n.letters.start == r.end);
            if let Some(meant) = slips.meant(typed, *syllable) {
                slips.count(habits, meant);
                if meant != typed {
                    slips.count_error(habits, typed, meant);
                    errors.push((typed.to_vec(), meant.to_vec(), Some(*index), self.keys.gaps(r.clone())));
                }
                if let (Some(&last), Some(n)) = (meant.last(), next) {
                    slips.count_across(habits, last, b[n.letters.start], false);
                }
            } else if let Some(Spoken { letters: n, syllable: second, .. }) = next
                && let Some([first, second]) = slips.meant_across([typed, &b[n.clone()]], [*syllable, *second])
            {
                slips.count(habits, &first);
                slips.count(habits, &second);
                slips.count_across(habits, first[first.len() - 1], second[0], true);
                errors.push((b[r.start..n.end].to_vec(), [first, second].concat(), Some(*index), self.keys.gaps(r.start..n.end)));
                k += 1;
            } else {
                slips.count_short(habits, typed);
            }
            k += 1;
        }
        for before in self.keys.before(now) {
            let same = before.letters.iter().zip(b).take_while(|(a, b)| a == b).count();
            let Some(k) = spoken.iter().position(|s| s.letters.contains(&same)) else { continue };
            // that a syllable lacks its last letter can be seen only when the next one has begun
            let first = if spoken[k].letters.start == same { k.saturating_sub(1) } else { k };
            for Spoken { letters: r, syllable, .. } in &spoken[first..=k] {
                let Some(typed) = slips.taken_back(&before.letters[r.start..], &b[r.start..], r.len(), *syllable) else { continue };
                let gaps = before.gaps(r.start..r.start + typed.len());
                let error = (typed, b[r.clone()].to_vec(), None, gaps);
                if !errors.iter().any(|e| e.0 == error.0 && e.1 == error.1) {
                    slips.count_error(habits, &error.0, &error.1);
                    errors.push(error);
                }
                break;
            }
        }
        self.keys.finish();
        self.news += spoken.len() + errors.len() * ENOUGH_NEWS;
        for (typed, meant, index, gaps) in errors {
            let text = |l: &[u8]| String::from_utf8_lossy(l).to_string();
            let gaps: Vec<String> = gaps.iter().map(|g| g.map_or("-".into(), |ms| ms.to_string())).collect();
            let how = index.map_or("退格重打".into(), |i| format!("选了第{}个", i + 1));
            self.record.last.push(format!("{}\t{}\t{}\t{how}\t{}\n", rime_config::time_stamp(), text(&typed), text(&meant), gaps.join(" ")));
        }
    }
    pub fn is_lifted(&self, text: &str) -> bool {
        self.lifted == Some(hash_text(text))
    }
    /// Which word would come first by how often it is used, and by the habits of the user.
    fn plainly(&self, items: &[Item], place: Place) -> Option<u64> {
        let of = |i: &Item| i.frequency.unwrap_or(f32::NEG_INFINITY) + i.spelling + 4.0 * (i.commits.max(0) as f32).ln_1p() + self.habits.bias(place, i.hash);
        items.iter().filter(|i| i.frequency.is_some()).max_by(|a, b| of(a).total_cmp(&of(b))).map(|i| i.hash)
    }
    fn save_tally(&mut self) -> std::io::Result<()> {
        if self.tally != self.counted {
            std::fs::write(self.record.file.with_file_name(TALLY), format!("{} {}\n", self.tally.chosen, self.tally.lifted))?;
            self.counted = self.tally;
        }
        Ok(())
    }
    /// Everything that has been noted about errors goes to the file.
    pub fn write_down(&mut self) {
        self.record.keep();
        let _ = self.record.save();
    }
    /// What has been learned about errors is used from now on.
    fn adapt(&mut self) {
        if self.news >= ENOUGH_NEWS {
            self.slips.adapt(&self.habits);
            self.news = 0;
        }
    }
    /// Finds sentences for all of the input. False if there was no time.
    fn search(&mut self, lookup: &Lookup, place: Place, deadline: Instant) -> bool {
        self.last = Some((Rc::downgrade(lookup), place, STEPS));
        let lookup = lookup.borrow();
        if let Some(i) = self.foreseen.iter().position(|f| f.0 == hash_text(lookup.input()))
        {
            self.beam.take_up(self.foreseen.swap_remove(i).1);
        }
        let total = lookup.interpreted();
        self.edges.clear();
        for p in 0..total {
            let edges = &mut self.edges;
            let mut list: SmallVec<[Edge; 32]> = SmallVec::new();
            lookup.readings_from(p, |end, syllable, penalty| {
                list.push(Edge { end: end as u32, syllable, penalty: penalty as f32 });
            });
            edges.add_position(list.into_iter());
        }
        let limits = Limits { deadline: Some(deadline), ..self.limits };
        self.beam.others = self.guesser.states().collect();
        let found = self.beam.search(&mut *self.model, &self.pieces, Some(&self.habits), place, &self.edges, total, limits);
        self.runs += self.beam.runs;
        self.read += self.beam.tokens;
        found
    }
    /// Is it worth while to look for errors in these letters?
    fn may_repair(&self, letters: &str) -> bool {
        (self.tolerance.bounds.most > 0 || self.words.is_some()) && REPAIRABLE.contains(&letters.len())
    }
    /// Supposes that some letters went wrong. The ways to correct that whose texts have a better score than `floor`, best
    /// first; and what the letters stand for if some of them are a word of another language. None if there is no time.
    fn guess(&mut self, lookup: &Lookup, start: usize, place: Place, floor: f32, deadline: Instant) -> (Vec<Guess>, Vec<Mixed>) {
        self.adapt();
        self.guessed = Some((Rc::downgrade(lookup), place, start));
        let found = self.look_for_errors(place, Some(deadline), usize::MAX, |g, m| (g.guesses(m, floor, REPAIRS), g.mixed(m, REPAIRS)));
        let (mut guesses, mut mixed) = found.unwrap_or_default();
        // a single word can always be meant, though it may be far down in the list
        mixed.retain(|m| m.score > floor || m.parts.len() == 1);
        let least = |syllables: usize| if syllables > 1 { self.tolerance.least * syllables as f32 } else { f32::NEG_INFINITY };
        guesses.retain(|g| g.line.score - g.repair.penalty > least(g.line.code.len()));
        (guesses, mixed)
    }
    /// Goes on with the search for errors in the letters that are typed now. None if that is not finished.
    fn look_for_errors<T>(&mut self, place: Place, deadline: Option<Instant>, runs: usize, then: impl FnOnce(&mut Guesser, &mut Means<Speller>) -> T) -> Option<T> {
        let (lookup, _, start) = self.guessed.as_ref()?;
        let haste = self.keys.haste().get(*start..).unwrap_or_default();
        let lookup = lookup.upgrade()?;
        let lookup = lookup.borrow();
        if !self.may_repair(lookup.input()) {
            return None;
        }
        let mut means = Means { model: &mut *self.model, beam: &self.beam, pieces: &self.pieces, habits: &self.habits, slips: &self.slips, haste, words: self.words.as_ref(), spelling: Speller(&lookup), advised: self.texts.is_some() };
        let done = self.guesser.follow(lookup.input().as_bytes(), place, &mut means, self.tolerance.bounds, deadline, runs);
        let result = done.then(|| then(&mut self.guesser, &mut means));
        if deadline.is_some() {
            self.runs += self.guesser.runs;
            self.read += self.guesser.tokens;
        } else {
            self.runs_ahead += self.guesser.runs;
            self.read_ahead += self.guesser.tokens;
        }
        result
    }
    /// The same while nobody waits, one step at a time, up to what the next letter will need. True if there is more to do.
    fn look_for_errors_ahead(&mut self) -> bool {
        let Some(&(_, place, _)) = self.guessed.as_ref() else { return false };
        (self.guesser.runs, self.guesser.dealt) = (0, 0);
        let done = self.look_for_errors(place, None, 1, |g, m| g.prepare(m, 1)) == Some(true);
        if done || self.guesser.runs + self.guesser.dealt == 0 {
            self.guessed = None;
        }
        self.guessed.is_some()
    }
    /// How often the model had to forget something for want of room.
    pub fn cleared(&self) -> usize {
        self.model.cleared()
    }
    /// Lets the model read what it will need if another syllable follows, a part of it at a time.
    /// True if there is more to do.
    fn look_ahead(&mut self) -> bool {
        let Some((lookup, place, steps)) = self.last.take() else { return false };
        let Some(looked_up) = lookup.upgrade() else { return false };
        self.edges.clear();
        let mut list: Vec<Vec<Edge>> = Vec::new();
        let total = looked_up.borrow().readings_ahead(|start, end, syllable, penalty| {
            list.resize_with(list.len().max(start + 1), Vec::new);
            list[start].push(Edge { end: end as u32, syllable, penalty: penalty as f32 });
        });
        for p in 0..total {
            self.edges.add_position(list.get(p).into_iter().flatten().copied());
        }
        let limits = Limits { runs: 1, ..self.limits };
        self.beam.others = self.guesser.states().collect();
        let mut done = total == 0
            || self.beam.search(&mut *self.model, &self.pieces, Some(&self.habits), place, &self.edges, total, limits);
        if done && total > 0 && self.beam.runs == 0 {
            self.beam.prepare(&mut *self.model);
        } else {
            done &= self.beam.runs == 0;
        }
        self.runs_ahead += self.beam.runs;
        self.read_ahead += self.beam.tokens;
        // a search that got nowhere will not get anywhere the next time
        if !done && self.beam.runs > 0 && steps > 1 {
            self.last = Some((lookup, place, steps - 1));
        }
        self.last.is_some()
    }
    /// Lets the model read what it will need if one of the usual letters comes next, for one letter at a time. True if there
    /// is more to do.
    fn try_next_letter(&mut self) -> bool {
        let Some(mut t) = self.trial.take().filter(|_| self.model.room() >= SPARE) else { return false };
        let (Some(shared), Some(like)) = (t.shared.upgrade(), t.lookup.upgrade()) else { return false };
        let mut letters = like.borrow().input().to_string();
        let after = letters.bytes().last().filter(u8::is_ascii_lowercase).map_or(26, |l| l - b'a');
        let Some(&next) = FOLLOWING[after as usize].as_bytes().get(t.tried) else { return false };
        letters.push(next as char);
        t.tried += 1;
        let lookup = from_pool(&shared.others, 2 * REPAIRS, &letters, || kept(like.borrow().sibling()));
        lookup.borrow_mut().set_input(&letters, t.use_user);
        let syllabifier = Syllabifier {
            shared: shared.clone(),
            lookup: lookup.clone(),
            start: t.start,
            full: letters.len(),
            chooser: None,
            groups: Default::default(),
            repair: None,
        };
        // what is counted for keys is not for this, and what is to be done for the present letters stays
        let (last, runs, read, spent) = (self.last.take(), self.runs, self.read, self.spent);
        let mut r = Reading::new(lookup, syllabifier, false);
        if r.total == letters.len() {
            let _ = r.next(self, t.place, Instant::now() + TRIAL, None);
            self.foreseen.push((hash_text(&letters), self.beam.hold()));
        }
        (self.runs_ahead, self.read_ahead) = (self.runs_ahead + self.runs - runs, self.read_ahead + self.read - read);
        (self.last, self.runs, self.read, self.spent) = (last, runs, read, spent);
        self.trial = Some(t);
        true
    }
    /// What the model thinks of words after the context. `extra`: what will be added to that.
    fn expect(&mut self, items: &[Item], extra: &[f32], deadline: Instant) -> Vec<f32> {
        struct Word {
            tokens: SmallVec<[u32; 4]>,
            /// The state before `tokens[at]` if `at` is 0, else before the one before it.
            state: State,
            at: usize,
            score: f32,
        }
        let root = self.model.context_state();
        let mut spelled = Vec::new();
        let mut words: Vec<Word> = items
            .iter()
            .map(|i| {
                // the search has found out already
                if let Some(l) = &i.line {
                    return Word { tokens: SmallVec::new(), state: root, at: 0, score: l.score - i.spelling };
                }
                let whole = TextHash::of(&i.text);
                let mut tokens: SmallVec<[u32; 4]> = SmallVec::new();
                match self.tokens.get(&whole.finish()) {
                    Some(&t) => tokens.push(t),
                    None => {
                        spelled.clear();
                        self.model.encode(&i.text, &mut spelled);
                        tokens.extend_from_slice(&spelled);
                    }
                }
                let mut score = self.share(&tokens, &i.code);
                if let Some(&t) = tokens.first() {
                    score += self.model.log_probs(root)[t as usize];
                }
                // it may be one token together with the end of the context
                if let Some(joined) = self.beam.joined(&*self.model, whole, |h| self.tokens.get(&h).copied())
                    && (joined > score || tokens.len() > 1)
                {
                    return Word { tokens: SmallVec::new(), state: root, at: 0, score: joined };
                }
                // rare characters that the model has to spell in bytes are not worth the time
                let rare = tokens.iter().filter(|&&t| self.model.piece(t).is_empty()).count();
                if rare > 0 {
                    return Word { tokens: SmallVec::new(), state: root, at: 0, score: score + UNREAD * (tokens.len() - 1) as f32 };
                }
                Word { tokens, state: root, at: 1, score }
            })
            .collect();
        // read on where it is worth it
        let (mut fresh, mut states) = (Vec::new(), Vec::new());
        for _ in 0..self.rounds {
            let mut open: Vec<usize> = (0..words.len()).filter(|&i| words[i].at < words[i].tokens.len()).collect();
            if open.is_empty() {
                break;
            }
            let sum = |i: usize| words[i].score + extra[i];
            let mut done: Vec<f32> = (0..words.len()).filter(|&i| words[i].at >= words[i].tokens.len()).map(sum).collect();
            let limit = if done.len() < FIRST { f32::NEG_INFINITY } else { *done.select_nth_unstable_by(FIRST - 1, |a, b| b.total_cmp(a)).1 };
            let best = (0..words.len()).map(sum).fold(f32::NEG_INFINITY, f32::max);
            open.retain(|&i| sum(i) > limit && sum(i) > best - self.limits.gap);
            open.sort_by(|&a, &b| sum(b).total_cmp(&sum(a)));
            fresh.clear();
            for &i in &open {
                let w = &words[i];
                let pair = (w.state, w.tokens[w.at - 1]);
                if fresh.len() < BATCH && self.model.child(pair.0, pair.1).is_none() && !fresh.contains(&pair) {
                    fresh.push(pair);
                }
            }
            if !fresh.is_empty() {
                fresh.truncate(self.model.fits(deadline));
            }
            if !fresh.is_empty() {
                states.clear();
                let mut done = self.model.extend(&fresh, &mut states);
                if !done {
                    let mut used: Vec<State> = words.iter().map(|w| w.state).chain(self.beam.states()).collect();
                    let n = used.len();
                    used.extend(self.guesser.states());
                    self.model.make_room(&used);
                    done = self.model.extend(&fresh, &mut states);
                    if !done {
                        self.model.make_room(&used[..n]);
                        done = self.model.extend(&fresh, &mut states);
                    }
                }
                self.runs += done as usize;
                self.read += if done { fresh.len() } else { 0 };
            }
            let mut moved = false;
            for &i in &open {
                let w = &mut words[i];
                if let Some(s) = self.model.child(w.state, w.tokens[w.at - 1]) {
                    w.score += self.model.log_probs(s)[w.tokens[w.at] as usize];
                    w.state = s;
                    w.at += 1;
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        words.iter().map(|w| w.score + UNREAD * (w.tokens.len() - w.at.min(w.tokens.len())) as f32).collect()
    }
    /// How usual it is to read these tokens that way.
    fn share(&self, tokens: &[u32], code: &[i32]) -> f32 {
        let mut at = 0;
        let mut sum = 0.0;
        for &t in tokens {
            let n = self.model.piece(t).chars().count();
            let Some(part) = code.get(at..at + n).filter(|_| n > 0) else { return sum };
            let part: SmallVec<[u32; 8]> = part.iter().map(|&s| s as u32).collect();
            sum += self.pieces.share(t, &part).unwrap_or(UNUSUAL);
            at += n;
        }
        sum
    }
    /// Gives each word its score. Returns by how much the user's choices have raised them altogether: that tells which of
    /// the words for the same letters is meant, not that these letters are more likely than others.
    fn rate(&mut self, items: &mut [Item], place: Place, deadline: Instant) -> f32 {
        let most = items.iter().filter_map(|i| i.frequency).fold(f32::NEG_INFINITY, f32::max);
        // words that are not in the dictionary count as rare ones
        let log = |i: &Item| i.frequency.unwrap_or(f32::NEG_INFINITY).max(most.max(-12.0) - 10.0);
        let total = items.iter().map(|i| log(i).exp()).sum::<f32>().max(f32::MIN_POSITIVE);
        let commits = items.iter().map(|i| i.commits.max(0) as f32).sum::<f32>();
        let w = self.weighing;
        // what does not depend on the model; the habits are in the score of a sentence already
        let own: Vec<(f32, f32)> = items
            .iter()
            .map(|i| {
                let q = (log(i).exp() / total).max(1e-9);
                let usage = ((i.commits.max(0) as f32 + w.prior * q) / ((commits + w.prior) * q)).ln();
                let known = w.frequency * log(i) + if commits > 0.0 { w.usage * usage } else { 0.0 };
                (known + i.spelling, self.habits.bias(place, i.hash))
            })
            .collect();
        let extra: Vec<f32> = own.iter().map(|o| o.0 + o.1).collect();
        let expected = self.expect(items, &extra, deadline);
        // the habits that concern parts of a sentence are in its score already
        for ((i, lm), (known, _)) in items.iter_mut().zip(expected).zip(&own) {
            i.score = known + lm;
        }
        let best = items.iter().map(|i| i.score).fold(f32::NEG_INFINITY, f32::max);
        let sum: f32 = items.iter().map(|i| (i.score - best).exp()).sum();
        for (i, (_, bias)) in items.iter_mut().zip(own) {
            let expected = (i.score - best).exp() / sum;
            let full = if i.spelling > ABBREVIATED { 1.0 } else { w.abbreviated };
            let again = w.again[i.code.len().clamp(1, 4) - 1] * i.commits.clamp(0, ENOUGH) as f32 * full;
            // the same scale as before: only differences count
            i.score = if again > 0.0 { (expected + again).ln() + best + sum.ln() } else { i.score } + bias;
        }
        if sum > 0.0 { items.iter().map(|i| (i.score - best).exp()).sum::<f32>().max(f32::MIN_POSITIVE).ln() - sum.ln() } else { 0.0 }
    }
    /// Puts words among the others that go on after the input, if the user's texts often do so there; never before the first
    /// one. Returns those that are left.
    fn go_ahead(&self, items: &mut Vec<Item>, longer: Vec<Item>) -> Vec<Item> {
        let (Some((texts, same)), Some(first)) = (&self.texts, items.first().map(|i| i.score)) else { return longer };
        let mut rest = Vec::new();
        let mut found: Vec<(f32, Item)> = Vec::new();
        for mut i in longer {
            let typed = i.found.map_or(0, |f| f.typed());
            let chars: Vec<char> = i.text.chars().collect();
            let often = texts.seen(&chars);
            let share = same.get() * often / texts.seen(&chars[..typed.min(chars.len())]).max(often).max(1.0);
            if share < self.ahead_least || (typed == 2 && i.spelling < ABBREVIATED) {
                rest.push(i);
                continue;
            }
            let begun: String = chars[..typed.min(chars.len())].iter().collect();
            let base = items.iter().find(|x| x.text.as_str() == begun).map_or(first - 1.0, |x| x.score);
            i.score = (base + share.ln()).min(first - 0.01);
            // how many letters it saves on average
            found.push((share * (chars.len() - typed.min(chars.len())) as f32, i));
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        let others = found.split_off(found.len().min(self.ahead));
        items.extend(found.into_iter().map(|f| f.1));
        items.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut others: Vec<Item> = others.into_iter().map(|f| f.1).collect();
        others.append(&mut rest);
        others
    }
    /// The model has to be ready at this moment if a key is to be answered now.
    fn deadline(&self) -> Instant {
        Instant::now() + self.budget.saturating_sub(self.late).max(self.budget / 3)
    }
    /// Gets ready for the next key, in steps. True if there is more to do.
    pub(super) fn prepare(&mut self, engine: &Engine) -> bool {
        let began = Instant::now();
        let more = self.prepare_step(engine);
        self.step = more.then(|| (Instant::now(), began.elapsed()));
        more
    }
    fn prepare_step(&mut self, engine: &Engine) -> bool {
        if engine.is_composing() {
            if self.last.is_some() {
                return self.look_ahead() || !self.whole || self.guessed.is_some() || self.trial.is_some();
            }
            if self.guessed.is_some() {
                return self.look_for_errors_ahead() || !self.whole || self.trial.is_some();
            }
            if self.whole && self.trial.is_some() {
                return self.try_next_letter();
            }
            return !self.whole && self.context.as_ref().is_some_and(|text| self.model.read_ahead(text, STEP));
        }
        self.last = None;
        self.guessed = None;
        self.trial = None;
        self.foreseen.clear();
        self.adapt();
        if std::mem::replace(&mut self.used, Instant::now()).elapsed() > REST {
            self.model.wake();
        }
        let text = engine.text_before(0, CONTEXT);
        let text = self.context.as_ref().and_then(|old| follow(old, &text)).unwrap_or(text);
        if self.model.read_ahead(&text, STEP) {
            return true;
        }
        self.set_context(text, false);
        if let Err(e) = self.habits.save() {
            engine.env.log(&format!("cannot save what has been learned: {e}"));
        }
        if let Err(e) = self.record.save() {
            engine.env.log(&format!("cannot write down what went wrong: {e}"));
        }
        if let Err(e) = self.save_tally() {
            engine.env.log(&format!("cannot count: {e}"));
        }
        if let Some(Err(e)) = self.words.as_mut().map(|w| w.save()) {
            engine.env.log(&format!("cannot save the words of the user: {e}"));
        }
        false
    }
}

/// One way to read the input: as it was typed, or as it was probably meant. Goes on from one group of words to the
/// next one only when it is asked for.
struct Reading {
    lookup: Lookup,
    syllabifier: Rc<Syllabifier>,
    /// Length of the input that could be interpreted.
    total: usize,
    /// Words of this length or shorter are still to come.
    below: usize,
}
/// The words for some stretch of the input.
struct Words {
    end: usize,
    /// In order.
    items: Vec<Item>,
    /// Those that were not compared with others.
    rest: Vec<Item>,
    /// The score of the best text that the language model has written itself.
    best: Option<f32>,
    /// By how much the habits have raised the scores altogether.
    raised: f32,
}
/// A candidate that is in its place in the list but has not been made: only the ones that are shown are.
enum Waiting {
    /// A word for `end` of the input, and whether the way it was read is to be told.
    Word { item: Item, end: usize, tell: bool },
    /// A sentence, which is made already.
    Made(CandRef),
}
/// A text's score as the language model and the letters have it, and when everything is considered.
#[derive(Clone, Copy)]
struct Anchor(f32, f32);
impl Words {
    fn anchor(&self) -> Option<Anchor> {
        let best = self.best?;
        let of_line = self.items.iter().find(|i| i.line.as_ref().is_some_and(|l| l.score == best));
        of_line.or(self.items.first()).map(|i| Anchor(best, i.score))
    }
}
impl Reading {
    fn new(lookup: Lookup, syllabifier: Syllabifier, predict: bool) -> Reading {
        let mut l = lookup.borrow_mut();
        l.begin(predict);
        let total = l.interpreted();
        drop(l);
        Reading { lookup, syllabifier: Rc::new(syllabifier), total, below: total + 1 }
    }
    /// Where the next words end that the dictionaries have.
    fn end(&self) -> Option<usize> {
        let l = self.lookup.borrow();
        [l.user(), l.system()].iter().flatten().map(|f| f.0).max()
    }
    /// The words of the dictionaries for the longest stretch that has any, and where it ends.
    fn collect(&mut self) -> Option<(usize, Vec<Item>, Vec<Item>)> {
        let end = self.end()?;
        let mut l = self.lookup.borrow_mut();
        let (mut exact, mut longer): (Vec<Item>, Vec<Item>) = (Vec::new(), Vec::new());
        let mut at: FxHashMap<u64, usize> = FxHashMap::default();
        for of_user in [true, false] {
            loop {
                let next = if of_user { l.user() } else { l.system() };
                let Some((_, f)) = next.filter(|n| n.0 == end) else { break };
                let text = l.text(&f);
                let hash = hash_text(&text);
                let (commits, frequency) = (l.commits(&f), l.frequency(&f).map(|w| w as f32));
                match at.get(&hash) {
                    // the user's words come first; what the dictionary knows about them is added
                    Some(&i) if i < exact.len() => {
                        let known = &mut exact[i];
                        known.frequency = known.frequency.into_iter().chain(frequency).reduce(f32::max);
                        known.commits = known.commits.max(commits);
                    }
                    Some(_) => {}
                    None => {
                        let item = Item {
                            hash,
                            spelling: l.spelling(&f) as f32,
                            frequency,
                            commits,
                            code: l.typed_code(&f),
                            found: Some(f),
                            line: None,
                            mixed: None,
                            text,
                            score: 0.0,
                            reading: 0,
                        };
                        if f.is_prediction() {
                            at.insert(hash, usize::MAX);
                            longer.push(item);
                        } else {
                            at.insert(hash, exact.len());
                            exact.push(item);
                        }
                    }
                }
                if of_user { l.next_user() } else { l.next_system() }
            }
        }
        Some((end, exact, longer))
    }
    /// The next words. The first ones are for all that can be read; there may be none for that. `known`: the best text for
    /// that, in case that there is no time to look for others.
    fn next(&mut self, c: &mut Chooser, place: Place, deadline: Instant, known: Option<Line>) -> Option<Words> {
        let mut clock = Instant::now();
        let mut lap = || std::mem::replace(&mut clock, Instant::now()).elapsed().as_secs_f64();
        let first = self.below > self.total;
        let mut lines = Vec::from_iter(known);
        if first && c.search(&self.lookup, place, deadline) {
            lines = c.beam.lines(&*c.model, &c.pieces, self.total, 10);
        }
        c.spent[0] += lap();
        let (end, mut items, longer) =
            if first && self.end() != Some(self.total) { (self.total, Vec::new(), Vec::new()) } else { self.collect()? };
        self.below = end;
        c.spent[1] += lap();
        let unrated = items.split_off(items.len().min(c.rated));
        // sentences: only few if they are not words
        let best = lines.first().map(|l| l.score);
        let mut others = 0;
        for l in lines {
            let hash = hash_text(&l.text);
            match items.iter_mut().find(|i| i.hash == hash) {
                Some(i) => i.line = Some(l),
                None if l.code.len() == 1 || (others < c.lines && best.is_some_and(|b| l.score > b - c.lines_gap)) => {
                    others += 1;
                    items.push(Item {
                        text: l.text.as_str().into(),
                        hash,
                        spelling: 0.0,
                        frequency: None,
                        commits: 0,
                        code: l.code.iter().map(|&s| s as i32).collect(),
                        found: None,
                        score: 0.0,
                        line: Some(l),
                        mixed: None,
                        reading: 0,
                    });
                }
                None => {}
            }
        }
        let raised = c.rate(&mut items, place, deadline);
        items.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut rest = c.go_ahead(&mut items, longer);
        rest.extend(unrated);
        c.spent[2] += lap();
        Some(Words { end, items, rest, best, raised })
    }
}

/// So many ways to correct an input are considered, and so many words for the best of them.
const REPAIRS: usize = 3;
const REPAIRED: usize = 60;
/// What the frequency of a word and the like may add to its score, so that it gets before others.
const LEEWAY: f32 = 1.5;

/// The candidates for an input.
pub(super) struct Smart {
    shared: Rc<Shared>,
    chooser: Rc<RefCell<Chooser>>,
    use_user: bool,
    /// Length of the input.
    len: usize,
    /// As it was typed; then, if letters went wrong, what was probably meant.
    readings: Vec<Reading>,
    /// Words for what could be read as it was typed, while longer ones come first.
    waiting: Option<Words>,
    place: Place,
    /// The candidates that have been chosen but not made yet. There may be thousands of single characters for one
    /// letter, while only the first page is shown: they are made one at a time, when they are asked for.
    ready: VecDeque<Waiting>,
    /// The words that were not rated, as the dictionary gave them: they are looked at only when somebody pages down to
    /// them, so their hashes are compared with the ones already given then.
    rest: Option<Tail>,
    given: FxHashSet<u64>,
    count: usize,
    deadline: Option<Instant>,
    context: String,
}
/// Words that are in their place in the list, but have not been looked at yet: `told` says which ways of reading the
/// input have been told already (see `give`).
struct Tail {
    items: std::vec::IntoIter<Item>,
    end: usize,
    told: u32,
}
impl Smart {
    pub fn new(shared: &Rc<Shared>, chooser: &Rc<RefCell<Chooser>>, lookup: Lookup, start: usize, use_user: bool, engine: &Engine) -> Option<Smart> {
        let end_of_input = engine.input_len();
        let predict = shared.enable_word_completion && start + lookup.borrow().interpreted() == end_of_input;
        let syllabifier = Syllabifier {
            shared: shared.clone(),
            lookup: lookup.clone(),
            start,
            full: end_of_input - start,
            chooser: Some(chooser.clone()),
            groups: Default::default(),
            repair: None,
        };
        let typed = Reading::new(lookup, syllabifier, predict);
        let len = typed.lookup.borrow().input_len();
        if typed.end().is_none() && !chooser.borrow().may_repair(typed.lookup.borrow().input()) {
            return None;
        }
        let context = engine.text_before(start, CONTEXT);
        Some(Smart {
            shared: shared.clone(),
            chooser: chooser.clone(),
            use_user,
            len,
            readings: vec![typed],
            waiting: None,
            place: Place::after(&context),
            ready: VecDeque::new(),
            rest: None,
            given: FxHashSet::default(),
            count: 0,
            deadline: None,
            context,
        })
    }
    /// Gets the next words ready. False if there are none.
    fn fill(&mut self) -> bool {
        let chooser = self.chooser.clone();
        let c = &mut *chooser.borrow_mut();
        let deadline = *self.deadline.get_or_insert_with(|| c.deadline());
        let clock = Instant::now();
        c.set_context(std::mem::take(&mut self.context), true);
        self.context = c.context.clone().unwrap_or_default();
        c.spent[4] += clock.elapsed().as_secs_f64();
        let typed = &mut self.readings[0];
        if typed.below <= typed.total {
            return self.go_on(c, deadline);
        }
        let (lookup, start) = (Rc::downgrade(&typed.lookup), typed.syllabifier.start);
        c.trial = Some(Trial { shared: Rc::downgrade(&self.shared), lookup, start, use_user: self.use_user, place: self.place, tried: 0 });
        let readable = self.len == typed.total;
        c.lifted = None;
        // what was tried for this letter is wanted now, and what was tried for others never again
        let found = typed.next(c, self.place, deadline, None);
        c.foreseen.clear();
        let Some(mut own) = found else { return false };
        let plain = c.plainly(&own.items, self.place).filter(|_| readable);
        let ahead = c.last.take();
        // how much speaks for what was typed
        let trust = match own.items.first() {
            _ if !readable => 0.0,
            Some(i) if i.code.len() == 1 => c.tolerance.alone,
            _ if self.readings[0].lookup.borrow().is_regular() => c.tolerance.margin,
            _ => c.tolerance.odd,
        };
        // abbreviated syllables among others cost nothing in the usual search, because everything else would have to be read
        // in such a way as well; a word of another language would not
        let odd = own.best.filter(|_| c.words.is_some()).map_or(0.0, |best| {
            let lookup = self.readings[0].lookup.borrow();
            let lines = own.items.iter().filter_map(|i| i.line.as_ref());
            let odd = |l: &Line| {
                let code: Code = l.code.iter().map(|&s| s as i32).collect();
                lookup.syllabify(&code, self.len).map(|ends| l.score + c.slips.oddness(lookup.input().as_bytes(), &code, &ends))
            };
            lines.filter_map(odd).reduce(f32::max).map_or(0.0, |s| (best - s).max(0.0))
        });
        let anchor = own.items.iter().find(|i| own.best.is_some() && i.line.as_ref().map(|l| l.score) == own.best).or(own.items.first());
        let chosen = anchor.filter(|_| readable).map_or(0.0, |i| c.habits.bias(self.place, i.hash));
        let (mut meant, mut mixed) = self.suppose(c, own.anchor().filter(|_| readable), trust, odd, chosen, deadline);
        if !meant.is_empty() {
            let letters: Vec<u64> = self.readings.iter().map(|r| hash_text(r.lookup.borrow().input())).collect();
            let known: Vec<f32> = letters.iter().map(|&l| c.habits.preference(letters[0], l)).collect();
            own.items.iter_mut().chain(&mut meant).chain(&mut mixed).for_each(|i| i.score += known[i.reading as usize]);
            meant.sort_by(|a, b| b.score.total_cmp(&a.score));
        }
        let best = own.items.first().filter(|_| readable).into_iter().chain(&mixed).map(|i| i.score).reduce(f32::max);
        let leader = meant.first().filter(|m| best.is_none_or(|b| m.score > b)).map(|m| m.reading as usize);
        match leader {
            Some(r) => c.last = Some((Rc::downgrade(&self.readings[r].lookup), self.place, STEPS)),
            None => {
                // it makes sense as it was typed; the rest is just in case
                meant.truncate(c.tolerance.offered);
                c.last = ahead;
            }
        }
        meant.append(&mut mixed);
        if own.items.is_empty() && meant.is_empty() {
            // no time for the model: librime's sentence
            let typed = &self.readings[0];
            let sentence = typed.lookup.borrow_mut().sentence();
            if let Some(s) = sentence {
                let s = Search::sentence(&self.shared, &typed.syllabifier, s);
                self.given.insert(hash_text(s.text_str()));
                self.ready.push_back(Waiting::Made(s));
            }
        }
        if !meant.is_empty() && !readable {
            let own = std::mem::replace(&mut own, Words { end: self.len, items: Vec::new(), rest: Vec::new(), best: None, raised: 0.0 });
            self.waiting = Some(own);
        }
        own.items.append(&mut meant);
        own.items.sort_by(|a, b| b.score.total_cmp(&a.score));
        c.lifted = plain.and_then(|p| own.items.first().map(|i| i.hash).filter(|h| *h != p));
        if let Some(r) = &mut c.reasons {
            let of = |i: &Item| Reason { text: i.text.to_string(), score: i.score, plain: i.frequency.unwrap_or(-30.0) + i.spelling };
            *r = own.items.iter().take(200).map(of).collect();
        }
        self.give(c, own);
        // the shorter words of a correction are only wanted if it is probably right
        let mut n = 0;
        self.readings.retain(|_| {
            n += 1;
            n == 1 || leader == Some(n - 1)
        });
        true
    }
    /// What was probably meant if letters went wrong, in order; the readings are added. `own`: the best text for the
    /// letters as they are. `trust`: what speaks for them besides that.
    ///
    /// The other list is for words of another language among Chinese ones. Those letters are as they were typed.
    /// `odd`: by how much the way in which the letters would have to be read speaks against `own`.
    /// `chosen`: what the habits have added to `own`, beside what is in it as a line.
    fn suppose(&mut self, c: &mut Chooser, own: Option<Anchor>, trust: f32, odd: f32, chosen: f32, deadline: Instant) -> (Vec<Item>, Vec<Item>) {
        let mut all: Vec<Item> = Vec::new();
        let mut clock = Instant::now();
        let typed = &self.readings[0];
        let (guesses, mixed) = c.guess(&typed.lookup, typed.syllabifier.start, self.place, own.map_or(f32::NEG_INFINITY, |o| o.0 - c.tolerance.reach), deadline);
        let (start, full, letters) = (typed.syllabifier.start, typed.syllabifier.full, typed.lookup.borrow().input().to_string());
        let mut anchor = own;
        let repaired = guesses.first().map(|g| g.line.score);
        for (n, Guess { repair, line }) in guesses.into_iter().enumerate() {
            // looking up the words for other letters takes a while; the less likely ones have to wait for another key then
            if n > 0 && Instant::now() >= deadline {
                break;
            }
            let like = &self.readings[0].lookup;
            let lookup = from_pool(&self.shared.others, 2 * REPAIRS, &repair.letters, || kept(like.borrow().sibling()));
            lookup.borrow_mut().set_input(&repair.letters, self.use_user);
            let (len, penalty) = (repair.letters.len(), repair.penalty);
            // a part of it has been taken into account for each syllable
            let trust = (trust - c.slips.doubt * repair.regular as f32).max(0.0);
            let syllabifier = Syllabifier {
                shared: self.shared.clone(),
                lookup: lookup.clone(),
                start,
                full,
                chooser: Some(self.chooser.clone()),
                groups: Default::default(),
                repair: Some(Repaired { typed: letters.clone(), repair }),
            };
            let mut r = Reading::new(lookup, syllabifier, false);
            if r.total < len {
                continue;
            }
            let reading = self.readings.len() as u8;
            // all words for the letters that were probably meant, but only the best text for others
            let wanted = n == 0 && own.is_none_or(|o| line.score - trust > o.0 - LEEWAY);
            c.spent[5] += std::mem::replace(&mut clock, Instant::now()).elapsed().as_secs_f64();
            let known = || Line { score: line.score - penalty, ..line.clone() };
            let words = if wanted { r.next(c, self.place, deadline, Some(known())) } else { None };
            clock = Instant::now();
            if let Some(words) = words {
                // the habits have raised the score of the best text above what it was among other letters
                let likely = line.score - penalty;
                let raised = (words.best.unwrap_or(likely) - likely).max(0.0) + words.raised.max(0.0);
                let more = penalty - raised - trust;
                if own.is_none() {
                    anchor = words.anchor().map(|a| Anchor(line.score - trust, a.1 + more));
                }
                all.extend(words.items.into_iter().take(REPAIRED).map(|i| Item { score: i.score + more, reading, ..i }));
            } else if let Some(Anchor(as_line, considered)) = anchor {
                all.push(Item {
                    text: line.text.as_str().into(),
                    hash: hash_text(&line.text),
                    spelling: 0.0,
                    frequency: None,
                    commits: 0,
                    code: line.code.iter().map(|&s| s as i32).collect(),
                    found: None,
                    score: considered + line.score - trust - as_line,
                    line: Some(line),
                    mixed: None,
                    reading,
                });
            } else {
                continue;
            }
            self.readings.push(r);
        }
        all.sort_by(|a, b| b.score.total_cmp(&a.score));
        let Anchor(as_line, considered) = anchor.unwrap_or(Anchor(0.0, 0.0));
        // that a word has been chosen before does not speak for others
        let considered = considered - chosen;
        // the best way to correct the letters: as a line, and when everything is considered
        let rival = repaired.zip(all.first().map(|i| i.score));
        let item = |m: Mixed| {
            let text = m.text();
            let hash = hash_text(&text);
            let habits = c.habits.bias(self.place, hash);
            let score = considered + m.score - trust - as_line + habits + odd + c.tolerance.words;
            let behind = rival.map(|(line, considered)| considered + m.score + habits - c.tolerance.instead - line);
            Item {
                text: text.as_str().into(),
                hash,
                spelling: 0.0,
                frequency: None,
                commits: 0,
                code: Code::default(),
                found: None,
                score: behind.zip(rival).filter(|(b, r)| *b < r.1).map_or(score, |(b, _)| score.min(b)),
                line: None,
                mixed: Some(m),
                reading: 0,
            }
        };
        let mut mixed: Vec<Item> = mixed.into_iter().map(item).collect();
        mixed.sort_by(|a, b| b.score.total_cmp(&a.score));
        c.spent[5] += clock.elapsed().as_secs_f64();
        (all, mixed)
    }
    /// The next shorter words.
    fn go_on(&mut self, c: &mut Chooser, deadline: Instant) -> bool {
        let end = |r: &Reading| r.end().map(|e| r.syllabifier.typed(e));
        let own = self.waiting.as_ref().map(|w| w.end).or_else(|| end(&self.readings[0]));
        let meant = self.readings.get(1).and_then(end);
        let k = (meant.is_some() && meant >= own) as usize;
        let words = match self.waiting.take_if(|_| k == 0) {
            Some(w) => w,
            None => match self.readings[k].next(c, self.place, deadline, None) {
                Some(w) => w,
                None => return false,
            },
        };
        let of = |mut items: Vec<Item>| {
            items.iter_mut().for_each(|i| i.reading = k as u8);
            items
        };
        let end = self.readings[k].syllabifier.typed(words.end);
        self.give(c, Words { end, items: of(words.items), rest: of(words.rest), ..words });
        true
    }
    /// Makes candidates of words, in this order. `words.end` is meant for what was typed.
    fn give(&mut self, c: &mut Chooser, words: Words) {
        let clock = Instant::now();
        let end = words.end;
        // the best score of each way to read what was typed
        let mut best: Vec<(u64, f32)> = self.readings.iter().map(|r| (hash_text(r.lookup.borrow().input()), f32::NEG_INFINITY)).collect();
        for i in &words.items {
            let b = &mut best[i.reading as usize].1;
            *b = b.max(i.score);
        }
        for (k, r) in self.readings.iter().enumerate() {
            // something can be learned from a choice among words for the same letters
            if self.readings.len() == 1 || words.items.iter().chain(&words.rest).any(|i| i.reading as usize == k) {
                let same = words.items.iter().filter(|i| i.reading as usize == k && !i.is_longer()).map(|i| (i.hash, i.score)).collect();
                let rest: Vec<(u64, f32)> = best.iter().enumerate().filter(|(o, b)| *o != k && b.1.is_finite()).map(|(_, b)| *b).collect();
                let others = (!rest.is_empty()).then(|| Others { typed: best[0].0, meant: best[k].0, rest });
                let longer = words.items.iter().chain(&words.rest).filter(|i| i.is_longer()).map(|i| i.hash).collect();
                r.syllabifier.groups.borrow_mut().push(Group { end, place: self.place, words: same, longer, others });
            }
        }
        // the first word of each correction tells what was corrected
        let mut told = 1u32;
        for i in words.items {
            if self.given.insert(i.hash) {
                let bit = 1 << i.reading;
                let tell = told & bit == 0 && end == self.len;
                told |= bit;
                // of a correction only the best way of reading is kept after this (see `fill`): the others are made now
                if i.reading == 0 {
                    self.ready.push_back(Waiting::Word { item: i, end, tell });
                } else {
                    let c = self.candidate(i, end, tell);
                    self.ready.push_back(Waiting::Made(c));
                }
            }
        }
        // The words that were not rated are shown only when somebody pages down to them. Whether they were given already
        // is found out then; they come after all of the others, so that is the same.
        if !words.rest.is_empty() {
            self.rest = Some(Tail { items: words.rest.into_iter(), end, told });
        }
        c.spent[3] += clock.elapsed().as_secs_f64();
    }
    fn candidate(&mut self, i: Item, end: usize, tell: bool) -> CandRef {
        if let Some(m) = &i.mixed {
            return self.mixed_candidate(&i.text, m, end);
        }
        let ty = match (&i.found, i.commits > 0) {
            (None, _) => sym!("sentence"),
            (Some(f), _) if f.is_prediction() => sym!("completion"),
            (_, true) => sym!("user_phrase"),
            _ => sym!("phrase"),
        };
        let syllabifier = &self.readings[i.reading as usize].syllabifier;
        let mut p = match i.found {
            Some(f) => Phrase::new(self.shared.memory.language, LazyEntry::new(i.text, syllabifier.clone(), f)),
            None => {
                let e = DictEntry { text: i.text, code: i.code, weight: i.score as f64, ..Default::default() };
                let mut p = Phrase::new(self.shared.memory.language, e);
                p.syllabifier = Some(syllabifier.clone());
                p
            }
        };
        let start = syllabifier.start;
        if tell {
            let meant = syllabifier.divide(&syllabifier.lookup.borrow(), start + end, &p, true);
            p.comment = OnceCell::from(meant);
        } else if self.shared.spelling_hints == 0 {
            p.comment = OnceCell::from(Str::default());
        }
        let quality = self.quality(end);
        Rc::new(Candidate::with_body(ty, start, start + end, quality, Body::Phrase(p)))
    }
    fn quality(&mut self, end: usize) -> f64 {
        // among the candidates of other translators, this one stands where librime's would
        self.count += 1;
        self.shared.options.initial_quality + end as f64 / self.readings[0].syllabifier.full as f64 - (self.count - 1) as f64 * 1e-6
    }
    fn mixed_candidate(&mut self, text: &str, m: &Mixed, end: usize) -> CandRef {
        let syllabifier = self.readings[0].syllabifier.clone();
        let mut p = Phrase::new(None, DictEntry { text: text.into(), ..Default::default() });
        let mut parts = Sentence::default();
        let (mut at, mut divided) = (0, String::new());
        for part in &m.parts {
            let code = part.code.iter().map(|&s| s as i32).collect();
            parts.components.push(DictEntry { text: part.text.as_str().into(), code, ..Default::default() });
            parts.word_lengths.push(part.ends.last().map_or(0, |e| e - at));
            for &e in &part.ends {
                if !divided.is_empty() {
                    divided.extend(self.shared.options.delimiters.chars().next());
                }
                divided.push_str(syllabifier.lookup.borrow().input().get(at..e).unwrap_or(""));
                at = e;
            }
        }
        p.sentence = Some(Box::new(parts));
        p.preedit = OnceCell::from(self.shared.options.preedit_format.apply(&divided).map_or_else(|| divided.as_str().into(), Str::from));
        p.comment = OnceCell::from(Str::default());
        let start = syllabifier.start;
        p.syllabifier = Some(syllabifier);
        let quality = self.quality(end);
        Rc::new(Candidate::with_body(sym!("mixed"), start, start + end, quality, Body::Phrase(p)))
    }
    pub fn next(&mut self) -> Option<CandRef> {
        loop {
            if let Some(w) = self.ready.pop_front() {
                return Some(match w {
                    Waiting::Made(c) => c,
                    Waiting::Word { item, end, tell } => self.candidate(item, end, tell),
                });
            }
            let mut taken = None;
            if let Some(tail) = self.rest.as_mut() {
                match tail.items.next() {
                    // as `give` does with those that come before: of the same text only the first one is shown, and a way of
                    // reading is told only once
                    Some(item) if self.given.insert(item.hash) => {
                        let bit = 1 << item.reading;
                        let tell = tail.told & bit == 0 && tail.end == self.len;
                        tail.told |= bit;
                        taken = Some((item, tail.end, tell));
                    }
                    Some(_) => {}
                    None => self.rest = None,
                }
            }
            if let Some((item, end, tell)) = taken {
                return Some(self.candidate(item, end, tell));
            }
            if self.rest.is_none() && !self.fill() {
                return None;
            }
        }
    }
}

pub(super) struct SmartTranslation {
    smart: RefCell<Smart>,
    next: RefCell<Option<Option<CandRef>>>,
}
impl SmartTranslation {
    pub fn new(s: Smart) -> SmartTranslation {
        SmartTranslation { smart: RefCell::new(s), next: Default::default() }
    }
    fn look(&self) -> Option<CandRef> {
        self.next.borrow_mut().get_or_insert_with(|| self.smart.borrow_mut().next()).clone()
    }
}
impl Translation for SmartTranslation {
    fn next(&mut self) -> bool {
        self.take().is_some()
    }
    fn peek(&mut self) -> Option<CandRef> {
        self.look()
    }
    fn exhausted(&self) -> bool {
        self.look().is_none()
    }
    fn take(&mut self) -> Option<CandRef> {
        let c = self.look();
        if c.is_some() {
            *self.next.get_mut() = None;
        }
        c
    }
    fn catch_up(&mut self) {}
}

impl Syllabifier {
    /// Learns from what has been chosen for the input up to `end`.
    pub(super) fn learn(&self, end: usize, text: &str) {
        let Some(chooser) = &self.chooser else { return };
        let Some(end) = end.checked_sub(self.start) else { return };
        let mut groups = self.groups.borrow_mut();
        let Some(g) = groups.iter_mut().find(|g| g.end == end) else { return };
        let hash = hash_text(text);
        {
            let c = &mut *chooser.borrow_mut();
            c.tally.chosen += 1;
            c.tally.lifted += (c.lifted == Some(hash)) as u64;
        }
        if g.longer.contains(&hash) {
            return;
        }
        let i = g.words.iter().position(|w| w.0 == hash).unwrap_or_else(|| {
            // it was too far down to be rated, or not there at all
            let last = g.words.last().map_or(0.0, |w| w.1);
            g.words.push((hash, last - 1.0));
            g.words.len() - 1
        });
        let habits = &mut chooser.borrow_mut().habits;
        let known = habits.bias(g.place, hash);
        habits.learn(g.place, &g.words, i, text.chars().count());
        if let Some(o) = &g.others {
            // it is the best word for these letters now. A correction is not more likely for that, whichever word for it is
            // the best one, so it still has the score of the one that was the best before
            let score = match o.typed == o.meant {
                true => g.words[i].1 + habits.bias(g.place, hash) - known,
                false => g.words.iter().map(|w| w.1).fold(f32::NEG_INFINITY, f32::max),
            };
            habits.prefer(o.typed, (o.meant, score), &o.rest);
        }
    }
}
