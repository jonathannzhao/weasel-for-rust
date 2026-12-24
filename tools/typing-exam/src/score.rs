// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! From what happened to numbers, and from the numbers of several contestants to a table.
use crate::typist::{Outcome, PATIENCE};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;

/// One thing that was typed.
pub struct Record {
    /// The same for the same text with the same letters.
    pub unit: u32,
    /// How often it has been typed in this exam before.
    pub before: u32,
    pub chars: u32,
    pub outcome: Outcome,
}

/// One number: which exam, which part of it, what was measured, the result, and out of how many.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub contestant: String,
    pub title: String,
    pub bank: String,
    pub habit: String,
    pub group: String,
    pub metric: String,
    pub value: f64,
    pub count: usize,
}

const HEADER: &str = "contestant\ttitle\tbank\thabit\tgroup\tmetric\tvalue\tcount";
/// Units that come up this often show how fast they are learned.
const OFTEN: u32 = 6;
const TIMES: [u32; 5] = [0, 1, 2, 3, 5];

type Metric = (&'static str, fn(&[&Record]) -> f64);
fn share(r: &[&Record], f: impl Fn(&Record) -> bool) -> f64 {
    r.iter().filter(|r| f(r)).count() as f64 * 100.0 / r.len() as f64
}
fn sum(r: &[&Record], f: impl Fn(&Record) -> u32) -> f64 {
    r.iter().map(|r| f(r) as u64).sum::<u64>() as f64
}
/// Mean over those that were found.
fn front(r: &[&Record], f: impl Fn(&Record) -> u32) -> f64 {
    sum(r, f) / r.iter().filter(|r| r.outcome.rank > 0).count().max(1) as f64
}
const METRICS: &[Metric] = &[
    ("first%", |r| share(r, |r| r.outcome.rank == 1)),
    ("five%", |r| share(r, |r| (1..=5).contains(&r.outcome.rank))),
    ("rank", |r| sum(r, |r| if r.outcome.rank == 0 { PATIENCE as u32 + 1 } else { r.outcome.rank }) / r.len() as f64),
    ("beyond%", |r| share(r, |r| r.outcome.rank == 0)),
    ("paged%", |r| share(r, |r| r.outcome.pages > 0)),
    ("pages", |r| sum(r, |r| r.outcome.pages) / (r.iter().filter(|r| r.outcome.pages > 0).count().max(1)) as f64),
    ("keys/char", |r| {
        let typed: Vec<&Record> = r.iter().filter(|r| !r.outcome.failed).copied().collect();
        sum(&typed, |r| r.outcome.keys) / sum(&typed, |r| r.chars)
    }),
    ("right%", |r| sum(r, |r| r.outcome.right) * 100.0 / sum(r, |r| r.chars)),
    ("front never", |r| front(r, |r| r.outcome.front.never)),
    ("front chosen", |r| front(r, |r| r.outcome.front.chosen)),
    ("front system", |r| front(r, |r| r.outcome.front.system)),
    ("composed%", |r| share(r, |r| r.outcome.composed)),
    ("failed%", |r| share(r, |r| r.outcome.failed)),
];

/// (group, metric, value, count)
pub type Numbers = Vec<(String, String, f64, usize)>;

/// Everything that is reported about one exam. `idle`: time that the engine took when nobody was waiting.
pub fn rows(records: &[Record], times: &[u32], idle: &[u32]) -> Numbers {
    let mut out = Vec::new();
    let mut group = |name: &str, r: Vec<&Record>| {
        if !r.is_empty() {
            out.extend(METRICS.iter().map(|(m, f)| (name.to_string(), m.to_string(), f(&r), r.len())));
        }
    };
    group("all", records.iter().collect());
    for (name, lo, hi) in [("0", 0, 0), ("1", 1, 1), ("2", 2, 2), ("3-4", 3, 4), ("5+", 5, u32::MAX)] {
        group(&format!("chosen {name}"), records.iter().filter(|r| (lo..=hi).contains(&r.before)).collect());
    }
    for (lo, hi) in [(1, 1), (2, 2), (3, 4), (5, 8), (9, 12)] {
        group(&format!("length {lo}-{hi}"), records.iter().filter(|r| (lo..=hi).contains(&r.chars)).collect());
    }
    group("composed", records.iter().filter(|r| r.outcome.composed).collect());

    let mut history: HashMap<u32, Vec<&Record>> = HashMap::new();
    for r in records {
        history.entry(r.unit).or_default().push(r);
    }
    // the same units each time, so that easy ones do not make the later times look better
    for k in TIMES {
        let kth = history.values().filter(|h| h.len() >= OFTEN as usize).filter_map(|h| h.get(k as usize).copied());
        group(&format!("same {k}"), kth.collect());
    }
    // only what was not the first candidate at the first time
    for k in &TIMES[1..] {
        let kth = history.values().filter(|h| h[0].outcome.rank != 1).filter_map(|h| h.get(*k as usize).copied());
        group(&format!("taught {k}"), kth.collect());
    }
    // how often it had to be chosen until it stayed the first candidate once
    let taught: Vec<Option<usize>> = history
        .values()
        .filter(|h| h.len() >= OFTEN as usize && h[0].outcome.rank != 1)
        .map(|h| h.iter().position(|r| r.outcome.rank == 1))
        .collect();
    if !taught.is_empty() {
        let mean = taught.iter().map(|t| t.unwrap_or(OFTEN as usize).min(OFTEN as usize)).sum::<usize>() as f64 / taught.len() as f64;
        out.push(("taught".into(), "choices".into(), mean, taught.len()));
    }

    for (group, times) in [("time", times), ("idle", idle)] {
        let mut t = times.to_vec();
        t.sort_unstable();
        for (name, q) in [("p50", 0.5), ("p99", 0.99), ("max", 1.0)] {
            if let Some(ns) = t.get((t.len().saturating_sub(1) as f64 * q) as usize) {
                out.push((group.into(), format!("us {name}"), *ns as f64 / 1e3, t.len()));
            }
        }
    }
    out
}

pub fn write(path: &Path, rows: &[Row]) -> Result<(), String> {
    let mut s = format!("{HEADER}\n");
    for r in rows {
        let _ = writeln!(s, "{}\t{}\t{}\t{}\t{}\t{}\t{:.4}\t{}", r.contestant, r.title, r.bank, r.habit, r.group, r.metric, r.value, r.count);
    }
    std::fs::write(path, s).map_err(|e| format!("{}: {e}", path.display()))
}
pub fn read(path: &Path) -> Result<Vec<Row>, String> {
    let all = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let row = |l: &str| {
        let f: Vec<&str> = l.split('\t').collect();
        let [contestant, title, bank, habit, group, metric, value, count] = f[..] else { return None };
        Some(Row {
            contestant: contestant.into(),
            title: title.into(),
            bank: bank.into(),
            habit: habit.into(),
            group: group.into(),
            metric: metric.into(),
            value: value.parse().ok()?,
            count: count.parse().ok()?,
        })
    };
    all.lines().skip(1).map(|l| row(l).ok_or(format!("{}: not a result", path.display()))).collect()
}

/// (group, metric, what to call it, decimals)
type Line = (&'static str, &'static str, &'static str, usize);
const WORDS: &[Line] = &[
    ("all", "first%", "第一候选正确率 %", 1),
    ("all", "five%", "前 5 正确率 %", 1),
    ("all", "rank", "平均排名（前 100 没有算 101）", 1),
    ("all", "beyond%", "前 100 里没有 %", 1),
    ("all", "paged%", "要翻页的 %", 1),
    ("all", "pages", "翻页时平均翻几页", 1),
    ("all", "front never", "排在它前面的：词典里从没选过的词（平均个数）", 2),
    ("all", "front chosen", "排在它前面的：选过的词", 2),
    ("all", "front system", "排在它前面的：系统词典的词和造的句", 2),
    ("all", "keys/char", "每个汉字按键数", 2),
    ("all", "failed%", "打不出来 %", 2),
    ("chosen 0", "first%", "没选过，第一候选正确率 %", 1),
    ("chosen 1", "first%", "选过 1 次", 1),
    ("chosen 2", "first%", "选过 2 次", 1),
    ("chosen 3-4", "first%", "选过 3 到 4 次", 1),
    ("chosen 5+", "first%", "选过 5 次以上", 1),
    ("chosen 0", "paged%", "没选过，要翻页的 %", 1),
    ("chosen 1", "paged%", "选过 1 次", 1),
    ("chosen 2", "paged%", "选过 2 次", 1),
    ("chosen 3-4", "paged%", "选过 3 到 4 次", 1),
    ("chosen 5+", "paged%", "选过 5 次以上", 1),
    ("same 0", "first%", "同一批常用词，头一次第一候选正确率 %", 1),
    ("same 1", "first%", "同一批，选过 1 次", 1),
    ("same 2", "first%", "同一批，选过 2 次", 1),
    ("same 3", "first%", "同一批，选过 3 次", 1),
    ("same 5", "first%", "同一批，选过 5 次", 1),
    ("taught 1", "first%", "头一次没排第一的，选 1 次后排第一 %", 1),
    ("taught 2", "first%", "选 2 次后", 1),
    ("taught 3", "first%", "选 3 次后", 1),
    ("taught 5", "first%", "选 5 次后", 1),
    ("taught", "choices", "平均要选几次才排第一（最多算 6）", 2),
    ("time", "us p50", "每键耗时中位数（微秒）", 1),
    ("time", "us p99", "每键耗时 99 分位（微秒）", 1),
    ("time", "us max", "每键耗时最大（微秒）", 0),
    ("idle", "us p50", "空闲时准备，中位数（微秒）", 1),
    ("idle", "us p99", "空闲时准备，99 分位（微秒）", 1),
    ("idle", "us max", "空闲时准备，最大（微秒）", 0),
    ("start", "ms", "打开一个会话（毫秒）", 1),
];
const SENTENCES: &[Line] = &[
    ("all", "first%", "整句正确率 %（第一候选全对）", 1),
    ("all", "right%", "字正确率 %（第一候选）", 1),
    ("composed", "first%", "其中要造句的，整句正确率 %", 1),
    ("composed", "right%", "其中要造句的，字正确率 %", 1),
    ("all", "composed%", "要造句的占 %", 1),
    ("length 3-4", "first%", "3 到 4 字，整句正确率 %", 1),
    ("length 5-8", "first%", "5 到 8 字，整句正确率 %", 1),
    ("length 9-12", "first%", "9 到 12 字，整句正确率 %", 1),
];

/// A table for each exam, one column for each contestant, in the order in which they come.
pub fn table(rows: &[Row]) -> String {
    let mut contestants: Vec<(&str, &str)> = Vec::new();
    let mut exams: Vec<(&str, &str)> = Vec::new();
    let mut values: HashMap<[&str; 5], (f64, usize)> = HashMap::new();
    for r in rows {
        if !contestants.iter().any(|c| c.0 == r.contestant) {
            contestants.push((&r.contestant, &r.title));
        }
        if !exams.contains(&(&r.bank, &r.habit)) {
            exams.push((&r.bank, &r.habit));
        }
        values.insert([&r.contestant, &r.bank, &r.habit, &r.group, &r.metric], (r.value, r.count));
    }
    exams.sort();
    let mut out = String::new();
    for (bank, habit) in exams {
        let what = match habit {
            "a" => "一次一个词",
            "b" => "一次一个短语到短句",
            "c" => "只打单字",
            "d" => "简拼 2 到 4 字词",
            other => other,
        };
        let bank_name = match bank {
            "own" => "自己的题库",
            "public" => "公开题库",
            other => other,
        };
        let mut grid: Vec<Vec<String>> = vec![[format!("{bank_name}，{what}")].into_iter().chain(contestants.iter().map(|c| c.1.to_string())).chain(["题数".to_string()]).collect()];
        let sentences = if habit == "b" { SENTENCES } else { &[] };
        for (group, metric, name, decimals) in sentences.iter().chain(WORDS) {
            let cells: Vec<Option<(f64, usize)>> = contestants.iter().map(|c| values.get(&[c.0, bank, habit, group, metric]).copied()).collect();
            let counts: Vec<usize> = cells.iter().flatten().map(|c| c.1).collect();
            let (Some(least), Some(most)) = (counts.iter().min(), counts.iter().max()) else { continue };
            let mut line = vec![name.to_string()];
            line.extend(cells.iter().map(|c| c.map_or("-".into(), |c| format!("{:.decimals$}", c.0))));
            line.push(if least == most { most.to_string() } else { format!("{least}~{most}") });
            grid.push(line);
        }
        out.push_str(&aligned(&grid));
        let questions: Vec<usize> = contestants.iter().filter_map(|c| values.get(&[c.0, bank, habit, "all", "first%"])).map(|v| v.1).collect();
        if questions.iter().any(|n| *n != questions[0]) {
            out.push_str("注意：各选手的题不一样多，不是同一份抽样，不能这样比。\n");
        }
        out.push('\n');
    }
    out
}

/// One line for each question. The id is the number of the text in the sample and the byte where the question begins.
pub const QUESTIONS: &str = "id\tbefore\ttyped\twanted\trank\tchosen before\tpages\tkeys\tfirst candidate";

/// Two contestants with the same questions: a summary, and the lines that differ, the greatest changes first.
pub fn compare(one: &str, two: &str) -> Result<(String, String), String> {
    let lines = |t: &str| t.lines().skip(1).map(|l| l.split('\t').map(str::to_string).collect::<Vec<_>>()).collect::<Vec<_>>();
    let (one, two) = (lines(one), lines(two));
    let number = |l: &[String], i: usize| l.get(i).and_then(|v| v.parse::<u32>().ok());
    // not among the first ones is worse than all of them
    let place = |l: &[String]| number(l, 4).map(|r| if r == 0 { PATIENCE as u32 + 1 } else { r });
    let mut pairs = Vec::new();
    for (a, b) in one.iter().zip(&two) {
        let (Some(x), Some(y), Some(times)) = (place(a), place(b), number(a, 5)) else { return Err("not a list of questions".into()) };
        if a[0] != b[0] || a[2..4] != b[2..4] {
            return Err(format!("different questions at {} and {}", a[0], b[0]));
        }
        pairs.push((x, y, times, a, b));
    }
    if one.len() != two.len() {
        return Err(format!("{} questions and {}", one.len(), two.len()));
    }
    let mut grid = vec![["以前选过几次", "题数", "两个都第一", "只有前一个第一", "只有后一个第一", "名次提前", "名次退后", "平均名次，前", "平均名次，后"].map(str::to_string).to_vec()];
    let mut line = |name: &str, lo: u32, hi: u32| {
        let p: Vec<_> = pairs.iter().filter(|p| (lo..=hi).contains(&p.2)).collect();
        let count = |f: &dyn Fn(u32, u32) -> bool| p.iter().filter(|p| f(p.0, p.1)).count().to_string();
        let mean = |f: &dyn Fn(u32, u32) -> u32| format!("{:.2}", p.iter().map(|p| f(p.0, p.1) as u64).sum::<u64>() as f64 / p.len().max(1) as f64);
        let cells = [count(&|a, b| a == 1 && b == 1), count(&|a, b| a == 1 && b > 1), count(&|a, b| a > 1 && b == 1), count(&|a, b| b < a), count(&|a, b| b > a)];
        grid.push([name.to_string(), p.len().to_string()].into_iter().chain(cells).chain([mean(&|a, _| a), mean(&|_, b| b)]).collect());
    };
    line("全部", 0, u32::MAX);
    for (name, lo, hi) in [("0", 0, 0), ("1", 1, 1), ("2", 2, 2), ("3 到 4", 3, 4), ("5 以上", 5, u32::MAX)] {
        line(name, lo, hi);
    }
    let mut changed: Vec<_> = pairs.iter().filter(|p| p.0 != p.1).collect();
    changed.sort_by_key(|p| std::cmp::Reverse(p.0.abs_diff(p.1)));
    let mut out = String::from("id\tbefore\ttyped\twanted\tchosen before\trank 1\trank 2\tfirst candidate 1\tfirst candidate 2\n");
    for (_, _, _, a, b) in changed {
        let empty = String::new();
        let first = |l: &[String]| l.get(8).unwrap_or(&empty).clone();
        let _ = writeln!(out, "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", a[0], a[1], a[2], a[3], a[5], a[4], b[4], first(a), first(b));
    }
    Ok((aligned(&grid), out))
}

/// Chinese characters are twice as wide as Latin ones.
fn width(s: &str) -> usize {
    s.chars().map(|c| if (c as u32) < 0x2e80 { 1 } else { 2 }).sum()
}
pub fn aligned(grid: &[Vec<String>]) -> String {
    let columns = grid.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns).map(|i| grid.iter().filter_map(|l| l.get(i)).map(|s| width(s)).max().unwrap_or(0)).collect();
    let mut out = String::new();
    for line in grid {
        for (i, cell) in line.iter().enumerate() {
            let space = " ".repeat(widths[i] - width(cell));
            // names on the left, numbers on the right
            if i == 0 { out.push_str(&format!("{cell}{space}")) } else { out.push_str(&format!("  {space}{cell}")) }
        }
        out.truncate(out.trim_end().len());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(unit: u32, before: u32, rank: u32) -> Record {
        Record { unit, before, chars: 2, outcome: Outcome { rank, pages: rank.saturating_sub(1) / 5, keys: 6, right: 1, pieces: 1, ..Default::default() } }
    }
    fn value(rows: &[(String, String, f64, usize)], group: &str, metric: &str) -> (f64, usize) {
        rows.iter().find(|r| r.0 == group && r.1 == metric).map(|r| (r.2, r.3)).unwrap()
    }
    #[test]
    fn numbers() {
        // one unit is learned after two choices, the other is right from the start, the third is never found
        let mut all: Vec<Record> = [12, 6, 1, 1, 1, 1].into_iter().enumerate().map(|(i, r)| record(1, i as u32, r)).collect();
        all.push(record(2, 0, 1));
        all.push(record(3, 0, 0));
        let r = rows(&all, &[1000, 3000, 2000], &[]);
        assert_eq!(value(&r, "all", "first%"), (62.5, 8));
        assert_eq!(value(&r, "all", "rank").0, (12 + 6 + 5 + 101) as f64 / 8.0);
        assert_eq!(value(&r, "all", "paged%").0, 25.0);
        assert_eq!(value(&r, "all", "pages").0, 1.5);
        assert_eq!(value(&r, "all", "keys/char").0, 3.0);
        assert_eq!(value(&r, "chosen 0", "first%"), (100.0 / 3.0, 3));
        assert_eq!(value(&r, "same 1", "first%"), (0.0, 1));
        assert_eq!(value(&r, "same 2", "first%"), (100.0, 1));
        assert_eq!(value(&r, "taught 1", "first%"), (0.0, 1));
        assert_eq!(value(&r, "taught", "choices"), (2.0, 1));
        assert_eq!(value(&r, "time", "us p50").0, 2.0);
    }
    #[test]
    fn different_samples_are_noticed() {
        let row = |contestant: &str, count: usize| Row {
            contestant: contestant.into(),
            title: contestant.into(),
            bank: "public".into(),
            habit: "a".into(),
            group: "all".into(),
            metric: "first%".into(),
            value: 50.0,
            count,
        };
        assert!(!table(&[row("x", 7), row("y", 7)]).contains("注意"));
        assert!(table(&[row("x", 7), row("y", 8)]).contains("注意"));
    }
    #[test]
    fn two_contestants() {
        let list = |ranks: [u32; 3]| {
            let line = |(i, r): (usize, &u32)| format!("0:{i}\t前文\ta'b\t甲乙\t{r}\t{}\t0\t4\t丙\n", i / 2);
            format!("{QUESTIONS}\n{}", ranks.iter().enumerate().map(line).collect::<String>())
        };
        let (text, changes) = compare(&list([1, 7, 0]), &list([2, 1, 0])).unwrap();
        let all: Vec<&str> = text.lines().nth(1).unwrap().split_whitespace().collect();
        assert_eq!(all, ["全部", "3", "0", "1", "1", "1", "1", "36.33", "34.67"]);
        let places: Vec<Vec<&str>> = changes.lines().skip(1).map(|l| l.split('\t').skip(5).take(2).collect()).collect();
        assert_eq!(places, [["7", "1"], ["1", "2"]]);
        assert!(compare(&list([1, 1, 1]), QUESTIONS).is_err());
    }
    #[test]
    fn columns_line_up() {
        let grid = [["词".to_string(), "1".into()], ["ab".into(), "10".into()]].map(|r| r.to_vec());
        assert_eq!(aligned(&grid), "词   1\nab  10\n");
    }
}
