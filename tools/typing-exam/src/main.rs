// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The typing exam: somebody types known texts letter by letter and chooses what he meant. How often is it the first
//! candidate, how many pages does he turn, how soon does the engine know what he likes?
//!
//!   typing-exam bank  --dicts <dir> --out <bank> [--take <n>] [--seed <n>] [--mixed yes] <source>=<text file>...
//!                     with --mixed only what has words of Latin letters among Chinese ones
//!   typing-exam show  <bank> <n> [seed]                    some questions with their readings
//!   typing-exam run   --out <dir> [--contestants <file>] [--only <name,...>] [--chars <n>] [--seed <n>] [--jobs <n>]
//!                     [--habits abcd] [--work <dir>] [--at-once yes] [--slips <kind>] <bank name>=<bank>...
//!   typing-exam table <results.tsv>...                     side by side
//!   typing-exam fresh --out <bank> --after <time> [--until <time>] <bank> <learned bank>...
//!                     questions after a time that nobody can know from texts up to another time
//!   typing-exam learn --who <contestant> --out <dir> [--habit a] [--until <time>] [--contestants <file>] <bank>...
//!                     types all texts in the order of time and keeps the dictionary and the habits; with several
//!                     letters after --habit each text is typed once in each way
//!   typing-exam check <dir>                                what `learn` has left: sizes, and whether it can be opened
//!   typing-exam open  [--contestants <file>] [--only <name,...>] [--times <n>]    how long until a session is there
//!   typing-exam compare <questions.tsv> <questions.tsv> [--out <file>]     two contestants, question by question
//!   typing-exam documents [--only <name,...>] [--ways none,text,a,b] [--part 60] [--docs <n>] [--units 100] [--jobs 16] [--at-once yes] [--other <bank>] <bank>
//!                     long texts, each with a name of its own in the place of the time: learns from the first part of each, and
//!                     types what comes after that
//!   typing-exam words <user dictionary> [<contestant> <contestant without words> [contestants file]]
//!
//! Habits: a one word after the other, b phrases up to the next punctuation mark, c single characters, d words by the
//! initials of their syllables. Before each of them the engine is told the text in front of the caret, after each key
//! and before each unit it has time to prepare; that time is counted by itself.
//! With --slips one letter goes wrong in each unit: omitted, extra, other, swapped, or mixed as often as people do that.
//! --slips vowels: only units with a syllable like huang or xian, and always haung and xain are typed for them. The same
//! units as they should be: --slips no-vowels.
//! --slips natural: 1.5 letters out of 100 go wrong, haung is typed in two of five cases, and there is time between the keys.
//! Units where nothing can go wrong are left out. The same seed makes the same errors for everybody.
//! With --at-once the letters of a unit come all together: several times as fast, but the times per key mean nothing.
//! `run` writes to --out: <contestant>.tsv with all numbers, table.txt, cases.*.tsv with what cost most (public texts
//! only) and questions/<contestant>.<bank>.<habit>.tsv with one line for each question.
//! Banks in a folder `private` are somebody's own words: they are never shown, nor are their questions.
mod bank;
mod clumsy;
mod contestant;
mod corpus;
mod documents;
mod score;
mod typist;
mod words;

use bank::Text;
use clumsy::{Kind, Letters};
use contestant::{Base, Contestant};
use rime_core::candidate::{CandRef, Candidate};
use score::{Record, Row};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;
use typist::{Habit, Typist, choices};

#[global_allocator]
static ALLOCATOR: fast_alloc::FastAlloc = fast_alloc::FastAlloc;

/// `--name value` pairs and the rest.
struct Arguments {
    named: HashMap<String, String>,
    rest: Vec<String>,
}
impl Arguments {
    fn new(args: impl Iterator<Item = String>) -> Result<Arguments, String> {
        let (mut named, mut rest) = (HashMap::new(), Vec::new());
        let mut args = args;
        while let Some(a) = args.next() {
            match a.strip_prefix("--") {
                Some(n) => _ = named.insert(n.to_string(), args.next().ok_or(format!("--{n} needs a value"))?),
                None => rest.push(a),
            }
        }
        Ok(Arguments { named, rest })
    }
    fn get(&self, name: &str) -> Option<&str> {
        self.named.get(name).map(String::as_str)
    }
    fn need(&self, name: &str) -> Result<&str, String> {
        self.get(name).ok_or(format!("--{name} is missing"))
    }
    fn number(&self, name: &str, default: usize) -> Result<usize, String> {
        self.get(name).map_or(Ok(default), |v| v.parse().map_err(|_| format!("--{name}: {v} is not a number")))
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let result = Arguments::new(args).and_then(|a| match command.as_str() {
        "bank" => make_bank(&a),
        "show" => show(&a),
        "run" => run(&a),
        "table" => table(&a),
        "compare" => compare(&a),
        "fresh" => fresh(&a),
        "learn" => learn(&a),
        "check" => check(&a),
        "open" => open(&a),
        "words" => count_words(&a),
        "documents" => documents::run(&a),
        _ => Err("what to do? bank, show, run, table, compare, fresh, learn, check, open, words or documents: see the top of src/main.rs".into()),
    });
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn is_private(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "private")
}
fn write_file(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}
/// "name=path" for each of the remaining arguments.
fn pairs(a: &Arguments) -> Result<Vec<(String, PathBuf)>, String> {
    let pair = |s: &String| s.split_once('=').map(|(n, p)| (n.to_string(), PathBuf::from(p))).ok_or(format!("{s}: name=file expected"));
    a.rest.iter().map(pair).collect()
}

fn make_bank(a: &Arguments) -> Result<(), String> {
    let out = PathBuf::from(a.need("out")?);
    let annotator = corpus::Annotator::new(Path::new(a.need("dicts")?))?;
    let (seed, take) = (a.number("seed", 1)? as u64, a.number("take", 0)?);
    let sources = pairs(a)?;
    let mut texts: Vec<Text> = Vec::new();
    for (source, file) in &sources {
        if is_private(file) && !is_private(&out) {
            return Err("private texts stay in a private folder".into());
        }
        let lines = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
        // the same number from each source
        let share = (take > 0).then(|| take.div_ceil(sources.len()));
        let make = if a.get("mixed").is_some() { corpus::make_mixed } else { corpus::make };
        texts.extend(make(&annotator, source, &lines, share, seed));
    }
    if take > 0 {
        bank::Random::new(seed).shuffle(&mut texts);
        texts.truncate(take);
    }
    write_file(&out, &texts.iter().map(|t| t.line() + "\n").collect::<String>())?;
    let (chars, runs) = (texts.iter().map(Text::chars).sum::<usize>(), texts.iter().map(|t| t.runs.len()).sum::<usize>());
    println!("{}: {} texts, {runs} runs, {chars} characters", out.display(), texts.len());
    Ok(())
}

fn show(a: &Arguments) -> Result<(), String> {
    let [file, n, seed @ ..] = &a.rest[..] else { return Err("show <bank> <n> [seed]".into()) };
    let file = Path::new(file);
    if is_private(file) {
        return Err("private texts are not shown".into());
    }
    let mut texts = bank::read(file)?;
    bank::Random::new(seed.first().and_then(|s| s.parse().ok()).unwrap_or(1)).shuffle(&mut texts);
    for (i, t) in texts.iter().take(n.parse().map_err(|_| "how many?")?).enumerate() {
        let run = |r: &Vec<bank::Word>| r.iter().map(|w| format!("{}/{}", w.text, w.syllables.join("'"))).collect::<Vec<_>>().join(" ");
        println!("{}\t{}", i + 1, t.runs.iter().map(run).collect::<Vec<_>>().join(" | "));
    }
    Ok(())
}

fn table(a: &Arguments) -> Result<(), String> {
    let mut rows: Vec<Row> = Vec::new();
    for f in &a.rest {
        rows.extend(score::read(Path::new(f))?);
    }
    print!("{}", score::table(&rows));
    Ok(())
}

fn count_words(a: &Arguments) -> Result<(), String> {
    let [dictionary, rest @ ..] = &a.rest[..] else { return Err("words <user dictionary> [...]".into()) };
    words::records(Path::new(dictionary))?;
    let [name, plain, ..] = rest else { return Ok(()) };
    let all = contestants(a)?;
    let work = PathBuf::from(a.get("work").unwrap_or("work/exam"));
    let base = |n: &String| {
        let c = all.iter().find(|c| c.name == *n).ok_or(format!("no contestant '{n}'"))?;
        Base::build(c, &std::path::absolute(work.join("words").join(n)).map_err(|e| e.to_string())?)
    };
    // the syllables that the public dictionary has characters for
    let dict = std::path::Path::new(a.need("dicts")?).join("rime-ice/cn_dicts/8105.dict.yaml");
    let text = std::fs::read_to_string(&dict).map_err(|e| format!("{}: {e}", dict.display()))?;
    let mut syllables: Vec<String> = text.lines().filter_map(|l| l.split('\t').nth(1)).map(str::to_string).collect();
    syllables.sort();
    syllables.dedup();
    let result = words::in_front(&base(name)?, &base(plain)?, &syllables, &std::path::absolute(work.join("words")).map_err(|e| e.to_string())?);
    let _ = std::fs::remove_dir_all(work.join("words"));
    result
}

fn contestants(a: &Arguments) -> Result<Vec<Contestant>, String> {
    contestant::read(Path::new(a.get("contestants").unwrap_or("tools/typing-exam/contestants.yaml")))
}

/// What has become different for each question, from one contestant to the other.
fn compare(a: &Arguments) -> Result<(), String> {
    let [first, second] = &a.rest[..] else { return Err("compare <questions.tsv> <questions.tsv>".into()) };
    let read = |f: &String| std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"));
    let (one, two) = (read(first)?, read(second)?);
    let (text, changes) = score::compare(&one, &two)?;
    print!("{text}");
    match a.get("out") {
        Some(out) => write_private(Path::new(out), &changes),
        None => Ok(()),
    }
}
/// Times are written so that they can be compared as texts: a day comes before all hours of that day.
fn up_to(texts: &mut Vec<Text>, until: Option<&str>) {
    if let Some(until) = until {
        texts.retain(|t| t.time.as_str() <= until);
    }
}

fn fresh(a: &Arguments) -> Result<(), String> {
    /// So many Chinese characters in a row are the same text.
    const SAME: usize = 12;
    let [examined, learned @ ..] = &a.rest[..] else { return Err("fresh <bank> <learned bank>...".into()) };
    let out = Path::new(a.need("out")?);
    if a.rest.iter().any(|f| is_private(Path::new(f))) && !is_private(out) {
        return Err("private texts stay in a private folder".into());
    }
    let after = a.need("after")?;
    let mut known = Vec::new();
    for f in learned {
        known.extend(bank::read(Path::new(f))?);
    }
    up_to(&mut known, a.get("until"));
    let mut texts = bank::read(Path::new(examined))?;
    texts.retain(|t| t.time.as_str() > after);
    let size = |t: &[Text]| t.iter().map(Text::chars).sum::<usize>();
    let (all, chars) = (texts.len(), size(&texts));
    let gone = bank::drop_known(&mut texts, &known, SAME);
    println!("learned: {} texts, {} characters", known.len(), size(&known));
    println!("after {after}: {all} texts, {chars} characters; {gone} texts with {} characters are known, {} texts with {} characters stay", chars - size(&texts), texts.len(), size(&texts));
    write_private(out, &texts.iter().map(|t| t.line() + "\n").collect::<String>())
}

fn learn(a: &Arguments) -> Result<(), String> {
    let begin = Instant::now();
    let out = std::path::absolute(a.need("out")?).map_err(|e| e.to_string())?;
    let work = std::path::absolute(a.get("work").unwrap_or("work/exam")).map_err(|e| e.to_string())?;
    let mut texts = Vec::new();
    for f in &a.rest {
        if is_private(Path::new(f)) && !is_private(&out) {
            return Err("what is learned from private texts stays in a private folder".into());
        }
        texts.extend(bank::read(Path::new(f))?);
    }
    up_to(&mut texts, a.get("until"));
    texts.sort_by(|a, b| a.time.cmp(&b.time));
    let ways = a.get("habit").unwrap_or("a");
    let habits: Vec<Habit> = Habit::ALL.into_iter().filter(|h| ways.contains(h.name())).collect();
    if habits.len() != ways.len() {
        return Err("--habit: some of a, b, c and d".into());
    }
    let who = a.need("who")?;
    let contestant = contestants(a)?.into_iter().find(|c| c.name == who).ok_or(format!("no contestant '{who}'"))?;
    // several may learn at the same time, and others may be examined
    let place = work.join("learn").join(format!("{who}.{ways}.{}", std::process::id()));
    let base = Base::build(&contestant, &place.join("base"))?;
    let dir = place.join("run");
    let mut typist = Typist::new(base.start(&dir)?.0);
    typist.at_once = true;

    // by month, so that it can be seen how the first candidate gets better on the way
    let (mut month, mut done, mut right, mut failed) = (String::new(), 0, 0, 0);
    let (mut units, mut chars) = (0, 0);
    let tell = |month: &str, done: usize, right: usize, chars: usize| {
        if done > 0 {
            println!("{who} {ways} {month}: {done} units, first candidate right {:.1}%; {chars} characters after {:.0} s", right as f64 * 100.0 / done as f64, begin.elapsed().as_secs_f64());
        }
    };
    for t in &texts {
        let m = t.time.get(..7).unwrap_or("");
        if m != month {
            tell(&month, done, right, chars);
            (month, done, right) = (m.to_string(), 0, 0);
        }
        for unit in habits.iter().flat_map(|h| t.runs.iter().flat_map(|r| h.units(r))) {
            let outcome = typist.write(&unit, &Letters::right(&unit), &t.text[..unit.at], |_| {});
            done += 1;
            units += 1;
            right += (outcome.rank == 1) as usize;
            failed += outcome.failed as usize;
        }
        chars += t.chars();
    }
    tell(&month, done, right, chars);
    let mistakes = typist.mistakes;
    drop(typist);
    base.export(&dir, &out)?;
    only_for_me(&out).map_err(|e| e.to_string())?;
    println!("{who} {ways}: {} texts, {chars} characters, {units} units in {:.0} s; {failed} could not be typed, {mistakes} came out differently", texts.len(), begin.elapsed().as_secs_f64());
    let good = look_at(&out, &place.join("check"));
    let _ = std::fs::remove_dir_all(place);
    good
}

fn check(a: &Arguments) -> Result<(), String> {
    let [dir] = &a.rest[..] else { return Err("check <dir>".into()) };
    let temp = std::path::absolute(a.get("work").unwrap_or("work/exam")).map_err(|e| e.to_string())?.join(format!("check.{}", std::process::id()));
    let good = look_at(Path::new(dir), &temp);
    let _ = std::fs::remove_dir_all(temp);
    good
}
/// Numbers only.
fn look_at(dir: &Path, temp: &Path) -> Result<(), String> {
    fn sizes(dir: &Path, before: &str) -> std::io::Result<()> {
        for f in std::fs::read_dir(dir)?.flatten() {
            let name = format!("{before}{}", f.file_name().to_string_lossy());
            if f.path().is_dir() {
                sizes(&f.path(), &format!("{name}/"))?;
            } else {
                println!("  {name}: {} bytes", f.metadata()?.len());
            }
        }
        Ok(())
    }
    sizes(dir, "").map_err(|e| e.to_string())?;
    contestant::check(dir, temp)?.iter().for_each(|l| println!("  {l}"));
    Ok(())
}
/// A folder with everything in it.
fn only_for_me(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(if path.is_dir() { 0o700 } else { 0o600 }))?;
    }
    if path.is_dir() {
        std::fs::read_dir(path)?.flatten().try_for_each(|f| only_for_me(&f.path()))?;
    }
    Ok(())
}

/// In turn, so that a busy moment does not hit one of them only.
fn open(a: &Arguments) -> Result<(), String> {
    let work = std::path::absolute(a.get("work").unwrap_or("work/exam")).map_err(|e| e.to_string())?.join(format!("open.{}", std::process::id()));
    let ready = bases(a, &work)?;
    let mut times = vec![Vec::new(); ready.len()];
    for _ in 0..a.number("times", 20)?.max(1) {
        for (b, times) in ready.iter().zip(&mut times) {
            times.push(b.start(&work.join("run"))?.1.as_secs_f64() * 1e3);
        }
    }
    for (b, mut t) in ready.iter().zip(times) {
        t.sort_by(f64::total_cmp);
        println!("{} ({}): opened {} times, median {:.1} ms, fastest {:.1}, slowest {:.1}", b.contestant.name, b.contestant.title, t.len(), t[t.len() / 2], t[0], t[t.len() - 1]);
    }
    let _ = std::fs::remove_dir_all(work);
    Ok(())
}

/// The contestants that are wanted, each prepared once, all at the same time.
fn bases(a: &Arguments, work: &Path) -> Result<Vec<Base>, String> {
    let mut who = contestants(a)?;
    if let Some(only) = a.get("only") {
        who.retain(|c| only.split(',').any(|n| n == c.name));
    }
    let build = |c: &Contestant| Base::build(c, &work.join("base").join(&c.name));
    let bases: Vec<Result<Base, String>> = std::thread::scope(|s| {
        let threads: Vec<_> = who.iter().map(|c| s.spawn(|| build(c))).collect();
        threads.into_iter().map(|t| t.join().unwrap_or(Err("the preparation has panicked".into()))).collect()
    });
    let mut ready = Vec::new();
    for b in bases {
        match b {
            Ok(b) => ready.push(b),
            Err(e) => eprintln!("{e}"),
        }
    }
    if ready.is_empty() { Err("nobody to examine".into()) } else { Ok(ready) }
}

/// Nobody else on the machine has to read it.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    write_file(path, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Something that was typed: how it looked when it came up for the first time, and what it cost altogether.
struct Case {
    typed: String,
    text: String,
    rank: u32,
    first_page: String,
    times: u32,
    wasted: u32,
}

/// Words that everybody may see: those that come with the program or the contestant.
fn public_words(c: &Contestant) -> HashSet<String> {
    let mut files = ["essay.txt", "luna_pinyin.dict.yaml"].map(|f| c.shared.join(f)).to_vec();
    files.extend(c.files.iter().filter(|f| f.to_string_lossy().ends_with(".dict.yaml")).cloned());
    let texts = files.iter().map(|f| std::fs::read_to_string(f).unwrap_or_default());
    texts.flat_map(|t| t.lines().filter_map(|l| l.split('\t').next()).map(str::to_string).collect::<Vec<_>>()).collect()
}
/// How a candidate is written down. With `hide`, which has the public words and what was typed in this exam, nothing
/// gets out that only somebody's own dictionary knows, not even that a common word is in it.
fn shown(c: &CandRef, hide: Option<(&HashSet<String>, &HashSet<String>)>) -> String {
    let Some((public, typed)) = hide else { return c.text().to_string() };
    let known = |w: &str| public.contains(w) || typed.contains(w);
    let parts = |c: &CandRef| c.as_phrase().and_then(|p| p.sentence.as_ref()).is_none_or(|s| s.components.iter().all(|w| known(&w.text)));
    let seen = typed.contains(c.text_str()) || (choices(c).is_none() && Candidate::genuine_all(c).iter().all(parts));
    if seen { c.text().to_string() } else { "[hidden]".into() }
}
/// `*`: chosen before, `°`: in the user dictionary for another reason.
fn mark(c: &CandRef) -> &'static str {
    match choices(c) {
        Some(n) if n > 0 => "*",
        Some(_) => "°",
        None => "",
    }
}

/// The end of what stands before the caret. The engine reads no more of it.
fn context(before: &str) -> String {
    const LONGEST: usize = 60;
    let from = before.char_indices().rev().nth(LONGEST - 1).map_or(0, |c| c.0);
    bank::escape(&before[from..])
}

#[derive(Clone, Copy, PartialEq)]
enum Slips {
    /// As often as people do that.
    Mixed,
    Only(Kind),
    /// Always the same: see `clumsy::vowels`. Or the same units, and nothing goes wrong.
    Vowels,
    NoVowels,
    /// Now and then, as people do: see `clumsy::natural`.
    Natural,
}
struct Task<'a> {
    base: &'a Base,
    bank: &'a str,
    private: bool,
    texts: &'a [Text],
    habit: Habit,
    at_once: bool,
    /// Whether a letter goes wrong, how, and what chance depends on.
    slips: Option<(Slips, u64)>,
}

/// What comes out of one exam.
struct Report {
    rows: Vec<Row>,
    cases: Vec<Case>,
    questions: String,
}

fn exam(task: &Task, dir: &Path, public: Option<&HashSet<String>>) -> Result<Report, String> {
    let (session, opened) = task.base.start(dir)?;
    let mut typist = Typist::new(session);
    typist.at_once = task.at_once;
    let mut records: Vec<Record> = Vec::new();
    let mut units: HashMap<(String, String), u32> = HashMap::new();
    let mut seen: Vec<u32> = Vec::new();
    let mut cases: Vec<Case> = Vec::new();
    let mut typed_so_far: HashSet<String> = HashSet::new();
    let mut questions = format!("{}\n", score::QUESTIONS);
    let mut chance = bank::Random::new(task.slips.map_or(1, |s| s.1));
    let units_of = |(i, t): (usize, &'_ Text)| t.runs.iter().flat_map(|r| task.habit.units(r)).map(|u| (i, u)).collect::<Vec<_>>();
    for (place, unit) in task.texts.iter().enumerate().flat_map(units_of) {
        let before = &task.texts[place].text[..unit.at];
        let next = seen.len() as u32;
        let letters = match task.slips {
            None => Letters::right(&unit),
            Some((kind, _)) => {
                let typed = match kind {
                    Slips::Mixed => clumsy::slip(&unit, None, &mut chance),
                    Slips::Only(k) => clumsy::slip(&unit, Some(k), &mut chance),
                    Slips::Vowels => clumsy::vowels(&unit),
                    Slips::Natural => Some(clumsy::natural(&unit, &mut chance)),
                    Slips::NoVowels => clumsy::vowels(&unit).map(|_| Letters::right(&unit)),
                };
                let Some(l) = typed else { continue };
                l
            }
        };
        let typed = if task.slips.is_some() { format!("{} ({})", letters.typed, unit.syllables.join("'")) } else { unit.syllables.join("'") };
        let id = *units.entry((unit.text.clone(), typed.clone())).or_insert(next);
        let new = id == next;
        let (mut first_page, mut first) = (String::new(), String::new());
        let outcome = typist.write(&unit, &letters, before, |page| {
            let hide = public.filter(|_| !task.private).map(|p| (p, &typed_so_far));
            if let Some(c) = page.first() {
                first = shown(c, hide);
            }
            if new && !task.private {
                first_page = page.iter().map(|c| shown(c, hide) + mark(c)).collect::<Vec<_>>().join(" ");
            }
        });
        if new {
            seen.push(0);
            typed_so_far.insert(unit.text.clone());
            if !task.private {
                cases.push(Case { typed: typed.clone(), text: unit.text.clone(), rank: outcome.rank, first_page, times: 0, wasted: 0 });
            }
        }
        if let Some(c) = cases.get_mut(id as usize) {
            c.times += 1;
            c.wasted += outcome.pages + outcome.pieces.saturating_sub(1);
        }
        let _ = writeln!(
            questions,
            "{place}:{}\t{}\t{typed}\t{}\t{}\t{}\t{}\t{}\t{first}",
            unit.at,
            context(before),
            unit.text,
            outcome.rank,
            seen[id as usize],
            outcome.pages,
            outcome.keys
        );
        records.push(Record { unit: id, before: seen[id as usize], chars: unit.syllables.len() as u32, outcome });
        seen[id as usize] += 1;
    }
    let c = &task.base.contestant;
    if typist.mistakes > 0 {
        eprintln!("{} {} {}: {} times something else came out than what was chosen", c.name, task.bank, task.habit.name(), typist.mistakes);
    }
    let row = |(group, metric, value, count): (String, String, f64, usize)| Row {
        contestant: c.name.clone(),
        title: c.title.clone(),
        bank: task.bank.into(),
        habit: task.habit.name().into(),
        group,
        metric,
        value,
        count,
    };
    let mut numbers = score::rows(&records, &typist.times, &typist.idle);
    numbers.push(("start".into(), "ms".into(), opened.as_secs_f64() * 1e3, 1));
    let rows = numbers.into_iter().map(row).collect();
    drop(typist);
    let _ = std::fs::remove_dir_all(dir); // it has learned what may be private
    cases.sort_by_key(|c| std::cmp::Reverse(c.wasted));
    Ok(Report { rows, cases, questions })
}

fn run(a: &Arguments) -> Result<(), String> {
    let begin = Instant::now();
    let out = PathBuf::from(a.need("out")?);
    let work = std::path::absolute(a.get("work").unwrap_or("work/exam")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(out.join("questions")).map_err(|e| e.to_string())?;
    let (chars, seed, jobs) = (a.number("chars", 6000)?, a.number("seed", 1)? as u64, a.number("jobs", 8)?.max(1));
    let habits: Vec<Habit> = Habit::ALL.into_iter().filter(|h| a.get("habits").is_none_or(|w| w.contains(h.name()))).collect();
    let mut banks: Vec<(String, bool, Vec<Text>)> = Vec::new();
    for (name, file) in pairs(a)? {
        let texts = bank::sample(bank::read(&file)?, chars, seed);
        println!("{name}: {} texts, {} characters", texts.len(), texts.iter().map(Text::chars).sum::<usize>());
        banks.push((name, is_private(&file), texts));
    }
    let slips = match a.get("slips") {
        None => None,
        Some("mixed") => Some((Slips::Mixed, seed)),
        Some("vowels") => Some((Slips::Vowels, seed)),
        Some("natural") => Some((Slips::Natural, seed)),
        Some("no-vowels") => Some((Slips::NoVowels, seed)),
        Some(name) => Some((Slips::Only(Kind::ALL.iter().find(|k| k.1 == name).ok_or("--slips: omitted, extra, other, swapped or mixed")?.0), seed)),
    };
    let ready = bases(a, &work)?;
    println!("{} contestants ready after {:.1} s", ready.len(), begin.elapsed().as_secs_f64());
    let vocabulary: HashSet<String> = ready.iter().filter(|b| b.contestant.private()).flat_map(|b| public_words(&b.contestant)).collect();

    let mut tasks = VecDeque::new();
    // the long ones first
    for habit in [Habit::Characters, Habit::Words, Habit::Phrases, Habit::Initials].into_iter().filter(|h| habits.contains(h)) {
        for (bank, private, texts) in &banks {
            tasks.extend(ready.iter().map(|base| Task { base, bank, private: *private, texts, habit, at_once: a.get("at-once").is_some(), slips }));
        }
    }
    let (tasks, results) = (Mutex::new(tasks), Mutex::new(Vec::new()));
    let next = || tasks.lock().ok().and_then(|mut t| t.pop_front());
    std::thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| {
                while let Some(t) = next() {
                    let name = format!("{}.{}.{}", t.base.contestant.name, t.bank, t.habit.name());
                    let begin = Instant::now();
                    let public = t.base.contestant.private().then_some(&vocabulary);
                    let result = exam(&t, &work.join("run").join(&name), public).and_then(|r| {
                        write_private(&out.join("questions").join(format!("{name}.tsv")), &r.questions)?;
                        Ok((r.rows, r.cases))
                    });
                    println!("  {name}: {:.1} s", begin.elapsed().as_secs_f64());
                    if let Ok(mut r) = results.lock() {
                        r.push((t.base.contestant.name.clone(), t.bank.to_string(), t.habit.name(), result));
                    }
                }
            });
        }
    });

    let mut all: HashMap<String, Vec<Row>> = HashMap::new();
    for (name, bank, habit, result) in results.into_inner().map_err(|e| e.to_string())? {
        let (rows, cases) = result?;
        all.entry(name.clone()).or_default().extend(rows);
        if !cases.is_empty() {
            let line = |c: &Case| format!("{}\t{}\t{}\t{}\t{}\t{}\n", c.typed, c.text, c.rank, c.first_page, c.times, c.wasted);
            let text: String = cases.iter().filter(|c| c.wasted > 0).map(line).collect();
            write_file(&out.join(format!("cases.{name}.{bank}.{habit}.tsv")), &format!("typed\twanted\trank\tfirst page\ttimes\twasted keys\n{text}"))?;
        }
    }
    let mut order: Vec<Row> = Vec::new();
    for b in &ready {
        let Some(mut rows) = all.remove(&b.contestant.name) else { continue };
        rows.sort_by(|a, b| (&a.bank, &a.habit).cmp(&(&b.bank, &b.habit)));
        score::write(&out.join(format!("{}.tsv", b.contestant.name)), &rows)?;
        order.extend(rows);
    }
    let _ = std::fs::remove_dir_all(work.join("base")); // copies of user dictionaries
    let text = score::table(&order);
    write_file(&out.join("table.txt"), &text)?;
    print!("{text}");
    println!("{:.1} s altogether", begin.elapsed().as_secs_f64());
    Ok(())
}
