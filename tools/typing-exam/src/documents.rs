// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Somebody writes a long text, and the engine has learned from the part that is there already. What is that worth for the rest?
use crate::bank::{self, Text, Word};
use crate::clumsy::Letters;
use crate::contestant::Base;
use crate::typist::{Habit, Typist};
use crate::{Arguments, bases};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How it learns.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    None,
    /// The user has given it the text.
    Text,
    /// The text is typed once, in one of these ways.
    Typed(Habit),
}
impl Way {
    fn of(name: &str) -> Result<Way, String> {
        match name {
            "none" => Ok(Way::None),
            "text" => Ok(Way::Text),
            _ => Habit::ALL.into_iter().find(|h| h.name() == name).map(Way::Typed).ok_or(format!("--ways: '{name}'?")),
        }
    }
}

/// Units, those whose first candidate was right, those on the first page, characters, those that were right.
#[derive(Clone, Copy, Default, Debug)]
struct Sum([usize; 5]);
impl Sum {
    fn add(&mut self, o: Sum) {
        self.0.iter_mut().zip(o.0).for_each(|(a, b)| *a += b);
    }
    fn part(&self, i: usize) -> f64 {
        self.0[i] as f64 * 100.0 / self.0[if i == 4 { 3 } else { 0 }].max(1) as f64
    }
}
/// What is typed: phrases, words, words by their initials, each from another part of the rest; and phrases of other texts.
const KINDS: [(&str, Habit); 4] = [("phrases", Habit::Phrases), ("words", Habit::Words), ("initials", Habit::Initials), ("other text", Habit::Phrases)];
/// Terms of the first part that the dictionary does not have, where they come up for the first time in the rest: with all of
/// their letters, by the initials, and only the first two syllables of them.
const TERMS: [&str; 3] = ["terms", "terms, initials", "terms, begun"];
const ALL: usize = KINDS.len() + TERMS.len();

/// So many texts at most.
fn terms(base: &Base, d: &Document, most: usize) -> Vec<(String, Word)> {
    let given: Vec<String> = d.learned.iter().map(|t| t.text.clone()).collect();
    let table = base.table();
    let mut out: Vec<(String, Word)> = Vec::new();
    let all: String = d.rest.iter().map(|t| format!("{}\n", t.text)).collect();
    for t in rime_levers::words_of(&table, &given).into_iter().filter(|t| t.new && t.code.len() > 2) {
        if let Some(at) = all.find(&t.text) {
            let from = all[..at].char_indices().rev().nth(199).map_or(0, |c| c.0);
            let syllables = t.code.iter().map(|&s| table.syllable(s).to_string()).collect();
            out.push((all[from..at].to_string(), Word { at, text: t.text, syllables }));
        }
        if out.len() >= most {
            break;
        }
    }
    out
}

struct Document {
    name: String,
    learned: Vec<Text>,
    rest: Vec<Text>,
}

fn documents(texts: Vec<Text>, percent: usize) -> Vec<Document> {
    let mut all: Vec<Document> = Vec::new();
    for t in texts {
        if all.last().is_none_or(|d| d.name != t.time) {
            all.push(Document { name: t.time.clone(), learned: Vec::new(), rest: Vec::new() });
        }
        if let Some(d) = all.last_mut() {
            d.learned.push(t);
        }
    }
    for d in &mut all {
        let total: usize = d.learned.iter().map(Text::chars).sum();
        let mut sum = 0;
        let at = d.learned.iter().position(|t| {
            sum += t.chars();
            sum * 100 > total * percent
        });
        d.rest = d.learned.split_off(at.unwrap_or(0));
    }
    all
}

/// Types units of these texts and counts.
fn write(typist: &mut Typist, texts: &[Text], habit: Habit, most: usize, page: u32, document: bool) -> Sum {
    /// The text service tells no more than that.
    const BEFORE: usize = 64;
    let mut sum = Sum::default();
    let units = texts.iter().enumerate().flat_map(|(i, t)| t.runs.iter().flat_map(move |r| habit.units(r)).map(move |u| (i, u)));
    for (i, unit) in units.take(most) {
        let mut before = texts[i].text[..unit.at].to_string();
        for t in texts[..i].iter().rev().filter(|_| document) {
            if before.chars().count() >= BEFORE {
                break;
            }
            before = [&t.text, "\n", &before].concat();
        }
        let from = before.char_indices().rev().nth(BEFORE - 1).map_or(0, |c| c.0);
        let out = typist.write(&unit, &Letters::right(&unit), &before[from..], |_| {});
        sum.add(Sum([1, (out.rank == 1) as usize, (1..=page).contains(&out.rank) as usize, unit.syllables.len(), out.right as usize]));
    }
    sum
}

fn examine(base: &Base, way: Way, (n, d): (usize, &Document), other: &[Text], units: usize, at_once: bool, dir: &Path) -> Result<([Sum; ALL], f64), String> {
    let given: String = d.learned.iter().map(|t| format!("{}\n", t.text)).collect();
    let (session, opened) = base.start_with(dir, (way == Way::Text).then_some(given.as_str()))?;
    let mut typist = Typist::new(session);
    typist.at_once = at_once;
    let page = 5;
    if let Way::Typed(h) = way {
        write(&mut typist, &d.learned, h, usize::MAX, page, true);
    }
    let part = d.rest.len() / 3;
    // others for each text, but the same for everybody
    let other = &other[(n * units).min(other.len().saturating_sub(units))..];
    let parts = [&d.rest[..part], &d.rest[part..2 * part], &d.rest[2 * part..], other];
    let terms = terms(base, d, units / 2);
    let sums = std::array::from_fn(|i| {
        if i < KINDS.len() {
            return write(&mut typist, parts[i], KINDS[i].1, units, page, i < 3);
        }
        let mut sum = Sum::default();
        for (before, w) in &terms {
            // what is typed first must not teach what comes later: terms are looked at, not chosen
            let letters: String = match i - KINDS.len() {
                0 => w.syllables.concat(),
                1 => Habit::Initials.units(std::slice::from_ref(w))[0].syllables.concat(),
                _ => w.syllables[..2].concat(),
            };
            let rank = typist.look_for(&w.text, &letters, before);
            sum.add(Sum([1, (rank == 1) as usize, (1..=page).contains(&rank) as usize, 1, (1..=page).contains(&rank) as usize]));
        }
        sum
    });
    if typist.mistakes > 0 {
        return Err(format!("{}: {} came out differently", d.name, typist.mistakes));
    }
    drop(typist);
    let _ = std::fs::remove_dir_all(dir);
    Ok((sums, opened.as_secs_f64()))
}

pub fn run(a: &Arguments) -> Result<(), String> {
    let [file] = &a.rest[..] else { return Err("documents <bank>".into()) };
    let work = std::path::absolute(a.get("work").unwrap_or("work/exam")).map_err(|e| e.to_string())?.join(format!("documents.{}", std::process::id()));
    let ways = a.get("ways").unwrap_or("none,text").split(',').map(Way::of).collect::<Result<Vec<_>, _>>()?;
    let mut all = documents(bank::read(Path::new(file))?, a.number("part", 60)?);
    let least = a.number("least", 0)?;
    all.retain(|d| d.learned.iter().map(Text::chars).sum::<usize>() >= least);
    all.truncate(a.number("docs", usize::MAX)?);
    let mut other = a.get("other").map_or(Ok(Vec::new()), |f| bank::read(Path::new(f)))?;
    bank::Random::new(5).shuffle(&mut other);
    let (units, jobs) = (a.number("units", 100)?, a.number("jobs", 16)?);
    let at_once = a.get("at-once").is_some();
    let ready = bases(a, &work)?;
    let per = all.len();
    let tasks: Vec<(usize, Way, usize)> = (0..ready.len() * ways.len() * per).map(|i| (i / (ways.len() * per), ways[i / per % ways.len()], i % per)).collect();
    let (next, results) = (AtomicUsize::new(0), Mutex::new(vec![None; tasks.len()]));
    let failed = Mutex::new(None);
    std::thread::scope(|s| {
        for job in 0..jobs {
            let (tasks, next, results, failed, ready, all, other, work) = (&tasks, &next, &results, &failed, &ready, &all, &other, &work);
            s.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&(b, way, d)) = tasks.get(i) else { break };
                    match examine(&ready[b], way, (d, &all[d]), other, units, at_once, &work.join(format!("run.{job}"))) {
                        Ok(r) => results.lock().unwrap()[i] = Some(r),
                        Err(e) => *failed.lock().unwrap() = Some(e),
                    }
                }
            });
        }
    });
    let _ = std::fs::remove_dir_all(&work);
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    let results = results.into_inner().unwrap();
    let chars = |t: &[Text]| t.iter().map(Text::chars).sum::<usize>();
    println!("{} texts, {} characters to learn from on average; first candidate right in %, word on the first page in %, and how many texts got better and worse", all.len(), all.iter().map(|d| chars(&d.learned)).sum::<usize>() / all.len().max(1));
    println!("{:<24}{}", "", KINDS.map(|k| k.0).into_iter().chain(TERMS).map(|k| format!("{k:<24}")).collect::<String>());
    let first = &results[..per];
    for (k, group) in results.chunks(per).enumerate() {
        let (b, way, _) = tasks[k * per];
        let mut line = String::new();
        for i in 0..ALL {
            let mut sum = Sum::default();
            let (mut better, mut worse) = (0, 0);
            for (r, f) in group.iter().zip(first) {
                let (Some(r), Some(f)) = (r, f) else { continue };
                sum.add(r.0[i]);
                better += (r.0[i].0[1] > f.0[i].0[1]) as usize;
                worse += (r.0[i].0[1] < f.0[i].0[1]) as usize;
            }
            line += &format!("{:<24}", format!("{:5.1} {:5.1} {better:>3}+{worse:>3}-", sum.part(1), sum.part(2)));
        }
        let opened = group.iter().flatten().map(|r| r.1).sum::<f64>() / per.max(1) as f64;
        println!("{:<24}{line} opened in {:.0} ms", format!("{} {way:?}", ready[b].contestant.name), opened * 1e3);
    }
    Ok(())
}
