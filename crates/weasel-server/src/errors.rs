// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the user has typed wrong, put together for him to read. The engine writes it down line by line; see `RECORD` in
//! rime-core's `smart.rs`.
use std::collections::HashMap;
use std::fmt::Write;
use std::io::Result;
use std::path::{Path, PathBuf};

const RECORD: &str = "typing_errors.tsv";
const REPORT: &str = "打错的字母.txt";
/// So many of the last ones are listed one by one.
const LAST: usize = 200;

struct Error<'a> {
    time: &'a str,
    typed: &'a str,
    meant: &'a str,
    how: &'a str,
    /// Milliseconds before each letter.
    gaps: Vec<Option<u32>>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Swapped,
    Omitted,
    Extra,
    Other,
}
const KINDS: [(Kind, &str); 4] = [(Kind::Swapped, "打颠倒"), (Kind::Omitted, "漏打"), (Kind::Extra, "多打"), (Kind::Other, "按错")];

impl Error<'_> {
    fn parse(line: &str) -> Option<Error<'_>> {
        let mut f = line.split('\t');
        let (time, typed, meant, how) = (f.next()?, f.next()?, f.next()?, f.next()?);
        let gaps = f.next().unwrap_or("").split(' ').map(|g| g.parse().ok()).collect();
        (!typed.is_empty() && !meant.is_empty()).then_some(Error { time, typed, meant, how, gaps })
    }
    fn kind(&self) -> Kind {
        let sorted = |s: &str| {
            let mut b = s.as_bytes().to_vec();
            b.sort_unstable();
            b
        };
        match self.typed.len().cmp(&self.meant.len()) {
            std::cmp::Ordering::Less => Kind::Omitted,
            std::cmp::Ordering::Greater => Kind::Extra,
            _ if sorted(self.typed) == sorted(self.meant) => Kind::Swapped,
            _ => Kind::Other,
        }
    }
    /// The time between the two letters that have changed places.
    fn between(&self) -> Option<u32> {
        let first = self.typed.bytes().zip(self.meant.bytes()).position(|(a, b)| a != b)?;
        self.gaps.get(first + 1).copied().flatten().filter(|_| self.kind() == Kind::Swapped)
    }
}
fn middle(mut all: Vec<u32>) -> Option<u32> {
    all.sort_unstable();
    all.get(all.len() / 2).copied()
}

/// `record`: the lines that the engine has written.
fn report(record: &str) -> String {
    let all: Vec<Error> = record.lines().filter_map(Error::parse).collect();
    let mut out = String::from("打错的字母\n\n");
    let Some(first) = all.first() else {
        out.push_str("还没有记下什么。选了猜出来的字，或者打错了退格重打，就会记在这里。\n");
        return out;
    };
    let day = first.time.split(' ').next().unwrap_or("");
    let _ = writeln!(out, "从 {day} 到现在记下 {} 次。同一个错犯得越多，下次打出来越先当成它。", all.len());
    let kinds: Vec<String> =
        KINDS.iter().map(|(k, name)| (name, all.iter().filter(|e| e.kind() == *k).count())).filter(|k| k.1 > 0).map(|(name, n)| format!("{name} {n} 次")).collect();
    let _ = writeln!(out, "其中{}。", kinds.join("，"));
    let between: Vec<u32> = all.iter().filter_map(Error::between).collect();
    let enough = between.len() >= 5;
    if let (true, Some(wrong), Some(usual)) = (enough, middle(between), middle(all.iter().flat_map(|e| e.gaps.iter().flatten().copied()).collect())) {
        let _ = writeln!(out, "颠倒的那两个键，中间一般只隔 {wrong} 毫秒，这些音里平常的两个键隔 {usual} 毫秒。");
    }
    let mut often: HashMap<(&str, &str), usize> = HashMap::new();
    all.iter().for_each(|e| *often.entry((e.meant, e.typed)).or_default() += 1);
    let mut often: Vec<_> = often.into_iter().collect();
    often.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out.push_str("\n常打错的\n");
    for ((meant, typed), n) in often.iter().take(50) {
        let _ = writeln!(out, "  {meant:<8} 打成 {typed:<8} {n} 次");
    }
    let _ = writeln!(out, "\n一次一次的，新的在前。末了的数字是每个字母离前一个多少毫秒");
    for e in all.iter().rev().take(LAST) {
        let gaps: Vec<String> = e.gaps.iter().map(|g| g.map_or("-".into(), |g| g.to_string())).collect();
        let _ = writeln!(out, "  {}  {:<8} 打成 {:<8} {}  {}", e.time, e.meant, e.typed, e.how, gaps.join(" "));
    }
    let _ = writeln!(out, "\n这张单子是点菜单的时候现写的。原始的记录在同一个文件夹的 {RECORD}，不要了可以删掉。只记拼音，不记打的是什么字。");
    out
}

/// Writes the report into the user's folder and tells where it is.
pub fn write_report(user: &Path) -> Result<PathBuf> {
    let record = match std::fs::read_to_string(user.join(RECORD)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        r => r?,
    };
    let path = user.join(REPORT);
    std::fs::write(&path, report(&record).replace('\n', "\r\n"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_wrong_most_comes_first() {
        let mut record = String::from("not a line\n");
        for i in 0..6 {
            record += &format!("2026-12-24 12:0{i}:00\thaung\thuang\t选了第1个\t- 120 {} 110 90\n", 20 + i);
        }
        record += "2026-12-25 08:00:00\tzhon\tzhong\t退格重打\t- 100 100 100\n2026-12-25 08:01:00\tnia\tni\t退格重打\n2026-12-25 08:02:00\thuamg\thuang\t选了第2个\t\n";
        let r = report(&record);
        assert!(r.contains("从 2026-12-24 到现在记下 9 次"), "{r}");
        assert!(r.contains("其中打颠倒 6 次，漏打 1 次，多打 1 次，按错 1 次。"), "{r}");
        assert!(r.contains("只隔 23 毫秒，这些音里平常的两个键隔 100 毫秒"), "{r}");
        let at = |s: &str| r.find(s).unwrap_or_else(|| panic!("{s}: {r}"));
        assert!(at("huang    打成 haung    6 次") < at("zhong    打成 zhon     1 次"));
        // the last one first
        assert!(at("08:02:00  huang    打成 huamg    选了第2个") < at("12:05:00"));
        assert!(report("").contains("还没有记下什么"));
    }
    #[test]
    fn written_where_the_user_finds_it() {
        let dir = std::env::temp_dir().join(format!("weasel-errors-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = write_report(&dir).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().starts_with("打错的字母\r\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
