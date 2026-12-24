// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of algo/calculus and algo/algebra: spelling algebra, preedit and comment formats.
#![allow(clippy::approx_constant)] // librime has them as numbers
use crate::regex::{Format, Regex};
use compact_str::CompactString;
use smallvec::SmallVec;

pub const ABBREVIATION_PENALTY: f64 = -0.6931471805599453; // log(0.5)
pub const FUZZY_PENALTY: f64 = -0.6931471805599453; // log(0.5)
pub const CORRECTION_PENALTY: f64 = -4.605170185988091; // log(0.01)

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum SpellingType {
    #[default]
    Normal,
    Fuzzy,
    Abbreviation,
    Completion,
    Ambiguous,
    Invalid,
}
impl SpellingType {
    pub fn from_u8(v: u8) -> SpellingType {
        use SpellingType::*;
        [Normal, Fuzzy, Abbreviation, Completion, Ambiguous].get(v as usize).copied().unwrap_or(Invalid)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Props {
    pub ty: SpellingType,
    pub is_correction: bool,
    pub credibility: f64,
}

#[derive(Debug)]
enum Op {
    Xlit(Vec<(char, char)>),
    Xform(Regex, Format),
    Erase(Regex),
    Reorder { order: Vec<char>, dedup: bool },
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Replaces the spelling.
    Replace,
    /// Keeps the original as well.
    Derive,
    Fuzz,
    Abbrev,
    Correction,
}
#[derive(Debug)]
struct Calculation {
    op: Op,
    kind: Kind,
}

impl Calculation {
    fn parse(definition: &str) -> Option<Calculation> {
        let sep = definition.chars().find(|c| !c.is_ascii_lowercase())?;
        // the C++ splits at the byte; separators are ASCII in practice
        let args: Vec<&str> = definition.split(sep).collect();
        let regex = |p: &str| if p.is_empty() { None } else { Regex::new(p).ok() };
        let xform = |kind| {
            let (left, right) = (args.get(1)?, args.get(2)?);
            Some(Calculation { op: Op::Xform(regex(left)?, Format::new(right)), kind })
        };
        match args[0] {
            "xlit" => {
                let (l, r): (Vec<char>, Vec<char>) = (args.get(1)?.chars().collect(), args.get(2)?.chars().collect());
                // later pairs override earlier ones, as in a map
                let mut map: Vec<(char, char)> = Vec::new();
                for (a, b) in l.iter().zip(&r) {
                    match map.iter_mut().find(|m| m.0 == *a) {
                        Some(m) => m.1 = *b,
                        None => map.push((*a, *b)),
                    }
                }
                (l.len() == r.len()).then_some(Calculation { op: Op::Xlit(map), kind: Kind::Replace })
            }
            "xform" => xform(Kind::Replace),
            "derive" => xform(match args.get(3) {
                Some(&"correction") => Kind::Correction,
                Some(&"abbrev") => Kind::Abbrev,
                Some(&"fuzz") => Kind::Fuzz,
                _ => Kind::Derive,
            }),
            "fuzz" => xform(Kind::Fuzz),
            "abbrev" => xform(Kind::Abbrev),
            "erase" => {
                let p = args.get(1).filter(|p| !p.is_empty())?;
                Some(Calculation { op: Op::Erase(Regex::new_full(p).ok()?), kind: Kind::Replace })
            }
            "reorder" => {
                let order: Vec<char> = args.get(1).filter(|o| !o.is_empty())?.chars().collect();
                let dedup = args.get(2) == Some(&"dedup");
                Some(Calculation { op: Op::Reorder { order, dedup }, kind: Kind::Replace })
            }
            _ => None,
        }
    }

    /// The new spelling, or `None` when the rule does not apply.
    fn apply(&self, s: &str) -> Option<String> {
        if s.is_empty() {
            return None;
        }
        match &self.op {
            Op::Xlit(map) => {
                let look = |c: char| map.iter().find(|m| m.0 == c).map(|m| m.1);
                if !s.chars().any(|c| look(c).is_some()) {
                    return None;
                }
                Some(s.chars().map(|c| look(c).unwrap_or(c)).collect())
            }
            Op::Xform(re, f) => re.replace_all(s, f).filter(|r| r != s),
            Op::Erase(re) => re.is_match(s).then(String::new),
            Op::Reorder { order, dedup } => reorder(s, order, *dedup),
        }
    }
    fn delta(&self) -> Props {
        let p = |ty, is_correction, credibility| Props { ty, is_correction, credibility };
        match self.kind {
            Kind::Replace | Kind::Derive => Props::default(),
            Kind::Fuzz => p(SpellingType::Fuzzy, false, FUZZY_PENALTY),
            Kind::Abbrev => p(SpellingType::Abbreviation, false, ABBREVIATION_PENALTY),
            Kind::Correction => p(SpellingType::Normal, true, CORRECTION_PENALTY),
        }
    }
}

/// Sorts every run of characters from `order` into that order.
fn reorder(s: &str, order: &[char], dedup: bool) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut group: Vec<usize> = Vec::new();
    let settle = |group: &mut Vec<usize>, out: &mut String| {
        group.sort_unstable();
        if dedup {
            group.dedup();
        }
        out.extend(group.drain(..).map(|k| order[k]));
    };
    for c in s.chars() {
        match order.iter().position(|o| *o == c) {
            Some(k) => group.push(k),
            None => {
                settle(&mut group, &mut out);
                out.push(c);
            }
        }
    }
    settle(&mut group, &mut out);
    (out != s).then_some(out)
}

/// Syllables that a spelling stands for.
pub type Sources = SmallVec<[(u32, Props); 2]>;

/// Spelling → syllables, sorted by spelling (bytewise).
#[derive(Clone, Debug, Default)]
pub struct Script(pub Vec<(CompactString, Sources)>);
impl Script {
    /// Syllable ids are the positions in `syllables`, which must be sorted.
    pub fn from_syllables<'a>(syllables: impl IntoIterator<Item = &'a str>) -> Script {
        Script(
            syllables
                .into_iter()
                .enumerate()
                .map(|(i, s)| (CompactString::from(s), smallvec::smallvec![(i as u32, Props::default())]))
                .collect(),
        )
    }
}

fn merge(into: &mut Sources, delta: Props, from: &[(u32, Props)]) {
    for &(id, p) in from {
        let y = Props {
            ty: p.ty.max(delta.ty),
            is_correction: p.is_correction || delta.is_correction,
            credibility: p.credibility + delta.credibility,
        };
        match into.iter_mut().find(|e| e.0 == id) {
            None => into.push((id, y)),
            Some((_, e)) => {
                if e.ty == y.ty {
                    e.is_correction = e.is_correction && y.is_correction;
                } else if y.ty < e.ty {
                    e.ty = y.ty;
                    e.is_correction = y.is_correction;
                }
                e.credibility = e.credibility.max(y.credibility);
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Projection {
    calculations: Vec<Calculation>,
}
impl Projection {
    /// Like the C++, one bad formula disables all of them.
    pub fn load<'a>(formulas: impl IntoIterator<Item = &'a str>) -> Result<Projection, String> {
        let calculations = formulas
            .into_iter()
            .map(|f| Calculation::parse(f).ok_or_else(|| format!("error loading spelling algebra definition '{f}'")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Projection { calculations })
    }
    pub fn is_empty(&self) -> bool {
        self.calculations.is_empty()
    }
    /// The transformed text, or `None` when no formula applied.
    pub fn apply(&self, text: &str) -> Option<String> {
        if text.is_empty() || self.calculations.is_empty() {
            return None;
        }
        let mut cur: Option<String> = None;
        for c in &self.calculations {
            if let Some(n) = c.apply(cur.as_deref().unwrap_or(text)) {
                cur = Some(n);
            }
        }
        cur
    }
    pub fn apply_in_place(&self, text: &mut String) -> bool {
        match self.apply(text) {
            Some(n) => {
                *text = n;
                true
            }
            None => false,
        }
    }
    /// Returns false when nothing was changed.
    pub fn apply_script(&self, script: &mut Script) -> bool {
        if script.0.is_empty() {
            return false;
        }
        let mut modified = false;
        for c in &self.calculations {
            // (new spelling, source row, whether the row's own spelling is kept)
            let changed: Vec<(usize, String)> =
                script.0.iter().enumerate().filter_map(|(i, (s, _))| c.apply(s).map(|n| (i, n))).collect();
            if changed.is_empty() {
                continue;
            }
            modified = true;
            let keep = c.kind != Kind::Replace;
            let addition = !matches!(c.op, Op::Erase(_));
            let delta = c.delta();
            let old = std::mem::take(&mut script.0);
            // Contributions to one spelling are merged in the order of their source rows, the
            // unchanged row at its own place among them.
            let mut parts: Vec<(&str, usize, Props)> = Vec::with_capacity(old.len() + changed.len());
            let mut next = changed.iter().peekable();
            for (i, (s, _)) in old.iter().enumerate() {
                match next.next_if(|c| c.0 == i) {
                    Some((_, n)) => {
                        if keep {
                            parts.push((s, i, Props::default()));
                        }
                        if addition && !n.is_empty() {
                            parts.push((n, i, delta));
                        }
                    }
                    None => parts.push((s, i, Props::default())),
                }
            }
            parts.sort_by(|a, b| a.0.cmp(b.0));
            let mut out: Vec<(CompactString, Sources)> = Vec::with_capacity(parts.len());
            for (s, i, d) in parts {
                if out.last().is_none_or(|l| l.0 != s) {
                    out.push((CompactString::from(s), Sources::new()));
                }
                merge(&mut out.last_mut().unwrap().1, d, &old[i].1);
            }
            script.0 = out;
        }
        modified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinyin_algebra() {
        let mut s = Script::from_syllables(["lve", "xian", "zhong", "zi"]);
        let p = Projection::load([
            "erase/^xx$/",
            "abbrev/^([a-z]).+$/$1/",
            "abbrev/^([zcs]h).+$/$1/",
            "derive/^([nl])ve$/$1ue/",
            "derive/ng$/n/fuzz",
        ])
        .unwrap();
        assert!(p.apply_script(&mut s));
        let get = |k: &str| s.0.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        assert_eq!(get("z").unwrap().len(), 2);
        assert!(get("z").unwrap().iter().all(|x| x.1.ty == SpellingType::Abbreviation));
        assert_eq!(get("lue").unwrap()[0], (0, Props::default()));
        assert_eq!(get("zhon").unwrap()[0].1.ty, SpellingType::Fuzzy);
        assert_eq!(get("zh").unwrap()[0].0, 2);
        assert!(s.0.is_sorted_by(|a, b| a.0 < b.0));
    }
    #[test]
    fn one_bad_formula_disables_all() {
        assert!(Projection::load(["xform/a/b/", "xform/(/b/"]).is_err());
        assert!(Projection::load(["nonsense/a/b/"]).is_err());
        assert_eq!(Projection::load(["xlit|abc|xyz|"]).unwrap().apply("cab").as_deref(), Some("zxy"));
        assert_eq!(Projection::load(["reorder/abc/"]).unwrap().apply("cba-ca").as_deref(), Some("abc-ac"));
        assert_eq!(Projection::load(["reorder/abc/dedup"]).unwrap().apply("aab").as_deref(), Some("ab"));
    }
}
