// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! How much the user has typed on each day. Numbers only: nothing that was typed is kept, and what goes into a password box
//! or a private window is not even counted.
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::System::SystemInformation::GetLocalTime;

const FILE: &str = "typing_days.tsv";
/// Days that are kept.
const MOST: usize = 800;
/// At most so much is lost if Windows ends all of a sudden.
const EVERY: Duration = Duration::from_secs(30);

/// Days since the first of January in the year 0, so that yesterday is one less.
type Day = i64;

/// Of a date in the calendar of today (Howard Hinnant's `days_from_civil`).
fn day_of(year: i64, month: i64, day: i64) -> Day {
    let y = year - (month <= 2) as i64;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + of_year
}
fn date_of(day: Day) -> (i64, i64, i64) {
    let era = day.div_euclid(146_097);
    let e = day.rem_euclid(146_097);
    let years = (e - e / 1460 + e / 36_524 - e / 146_096) / 365;
    let of_year = e - (365 * years + years / 4 - years / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (years + era * 400 + (month <= 2) as i64, month, of_year - (153 * m + 2) / 5 + 1)
}
pub fn today() -> Day {
    let t = unsafe { GetLocalTime() };
    day_of(t.wYear as i64, t.wMonth as i64, t.wDay as i64)
}

/// As word processors count: each Chinese character is one, and so is each word or number in Latin letters.
pub fn characters(text: &str) -> u64 {
    let (mut n, mut inside) = (0, false);
    for c in text.chars() {
        let wide = matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x2_0000..=0x3_ffff) || c == '〇';
        let word = !wide && c.is_alphanumeric();
        n += (wide || word && !inside) as u64;
        inside = word || inside && matches!(c, '\'' | '’' | '-' | '.');
    }
    n
}

#[derive(Default)]
pub struct Days {
    file: PathBuf,
    days: BTreeMap<Day, u64>,
    saved: Option<Instant>,
    changed: bool,
}
impl Days {
    pub fn open(user: &std::path::Path) -> Days {
        let file = user.join(FILE);
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        // there from the beginning, for the reason in `save`
        if !file.exists() && user.is_dir() {
            let _ = std::fs::write(&file, "");
        }
        let one = |l: &str| {
            let (date, n) = l.split_once('\t')?;
            let mut d = date.splitn(3, '-').map(|x| x.parse::<i64>().ok());
            let (y, m, d) = (d.next()??, d.next()??, d.next()??);
            let sane = (1970..10_000).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d);
            sane.then_some((day_of(y, m, d), n.trim().parse().ok()?))
        };
        Days { file, days: text.lines().filter_map(one).collect(), saved: None, changed: false }
    }
    pub fn add(&mut self, day: Day, text: &str) {
        let n = characters(text);
        if n > 0 {
            *self.days.entry(day).or_default() += n;
            self.changed = true;
        }
    }
    pub fn on(&self, day: Day) -> u64 {
        self.days.get(&day).copied().unwrap_or(0)
    }
    pub fn all(&self) -> u64 {
        self.days.values().sum()
    }
    /// Now and then, while nobody waits.
    pub fn save_sometimes(&mut self) -> std::io::Result<()> {
        if self.saved.is_some_and(|s| s.elapsed() < EVERY) { Ok(()) } else { self.save() }
    }
    pub fn save(&mut self) -> std::io::Result<()> {
        if !std::mem::take(&mut self.changed) {
            return Ok(());
        }
        self.saved = Some(Instant::now());
        while self.days.len() > MOST {
            self.days.pop_first();
        }
        let mut out = String::new();
        for (day, n) in &self.days {
            let (y, m, d) = date_of(*day);
            let _ = writeln!(out, "{y:04}-{m:02}-{d:02}\t{n}");
        }
        // Not by way of another file: a new name in this folder counts as a change of the user, and the next start would
        // build everything again.
        std::fs::write(&self.file, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counted_like_a_word_processor() {
        for (text, n) in [("你好", 2), ("我用Windows", 3), ("喝一杯 iced coffee，好吗？", 7), ("don't", 1), ("3.14", 1), ("，。！", 0), ("", 0), ("𠀀〇", 2)] {
            assert_eq!(characters(text), n, "{text}");
        }
    }
    #[test]
    fn the_calendar() {
        for (a, b) in [((2024, 2, 28), (2024, 2, 29)), ((2024, 2, 29), (2024, 3, 1)), ((2025, 2, 28), (2025, 3, 1)), ((2026, 12, 31), (2027, 1, 1)), ((2100, 2, 28), (2100, 3, 1))] {
            assert_eq!(day_of(a.0, a.1, a.2) + 1, day_of(b.0, b.1, b.2));
            assert_eq!((date_of(day_of(a.0, a.1, a.2)), date_of(day_of(b.0, b.1, b.2))), (a, b));
        }
    }
    #[test]
    fn what_was_counted_is_still_there() {
        let user = std::env::temp_dir().join(format!("weasel-days-{}", std::process::id()));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::write(user.join(FILE), "2026-12-24\t5\nnonsense\n2026-99-99\t7\n").unwrap();
        let mut d = Days::open(&user);
        let day = day_of(2026, 12, 25);
        d.add(day, "你好");
        d.add(day, "，");
        d.save().unwrap();
        let d = Days::open(&user);
        assert_eq!((d.on(day), d.on(day - 1), d.on(day - 2), d.all()), (2, 5, 0, 7));
        std::fs::remove_dir_all(&user).unwrap();
    }
}
