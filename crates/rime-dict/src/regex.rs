// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Boost.Regex (Perl flavour) patterns and format strings on top of the Rust engines.
//! Patterns without look-around or back references run on the linear-time engine.
use regex_automata::meta;

pub struct Regex {
    engine: EngineKind,
    source: String,
}
enum EngineKind {
    Plain(meta::Regex),
    Fancy(fancy_regex::Regex),
}
impl std::fmt::Debug for Regex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "/{}/", self.source)
    }
}

/// Differences in syntax: in a Boost character class '[' and "&&" are literal, \w \d \s are
/// ASCII, '.' matches newlines, and a '{' that starts no repeat is literal.
fn translate(p: &str) -> String {
    let mut out = String::with_capacity(p.len() + 16);
    out.push_str("(?s)");
    let c: Vec<char> = p.chars().collect();
    let (mut i, mut in_class) = (0, false);
    while i < c.len() {
        match c[i] {
            '\\' if i + 1 < c.len() => {
                let class = |s: &str| if in_class { s.to_string() } else { format!("[{s}]") };
                match c[i + 1] {
                    'w' => out.push_str(&class("0-9A-Za-z_")),
                    'd' => out.push_str(&class("0-9")),
                    's' => out.push_str(&class(" \\t\\n\\r\\x0B\\x0C")),
                    '<' if !in_class => out.push_str("\\b(?=[0-9A-Za-z_])"),
                    '>' if !in_class => out.push_str("\\b(?<=[0-9A-Za-z_])"),
                    'Z' => out.push_str("\\z"),
                    e if e.is_alphanumeric() => {
                        out.push('\\');
                        out.push(e);
                    }
                    e => {
                        // an escaped punctuation character stands for itself
                        if e.is_ascii_punctuation() {
                            out.push('\\');
                        }
                        out.push(e);
                    }
                }
                i += 2;
                continue;
            }
            '[' if !in_class => {
                in_class = true;
                out.push('[');
                if c.get(i + 1) == Some(&'^') {
                    out.push('^');
                    i += 1;
                }
                if c.get(i + 1) == Some(&']') {
                    out.push_str("\\]"); // a leading ']' is literal
                    i += 1;
                }
            }
            '[' if c.get(i + 1) == Some(&':') => {
                // POSIX class name
                let end = (i + 2..c.len()).find(|&k| c[k] == ':' && c.get(k + 1) == Some(&']'));
                if let Some(e) = end {
                    out.extend(&c[i..e + 2]);
                    i = e + 2;
                    continue;
                }
                out.push_str("\\[");
            }
            '[' => out.push_str("\\["),
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            x @ ('&' | '~') if in_class => {
                out.push('\\');
                out.push(x);
            }
            '-' if in_class && c.get(i + 1) == Some(&'-') => out.push_str("\\-"),
            '{' if !in_class && !c.get(i + 1).is_some_and(|d| d.is_ascii_digit()) => out.push_str("\\{"),
            x => out.push(x),
        }
        i += 1;
    }
    out
}

impl Regex {
    pub fn new(pattern: &str) -> Result<Regex, String> {
        Self::build(translate(pattern), pattern)
    }
    /// For `boost::regex_match`: the whole text has to match.
    pub fn new_full(pattern: &str) -> Result<Regex, String> {
        Self::build(format!("\\A(?:{})\\z", translate(pattern)), pattern)
    }
    fn build(translated: String, source: &str) -> Result<Regex, String> {
        let engine = match meta::Regex::new(&translated) {
            Ok(r) => EngineKind::Plain(r),
            Err(_) => EngineKind::Fancy(fancy_regex::Regex::new(&translated).map_err(|e| e.to_string())?),
        };
        Ok(Regex { engine, source: source.to_string() })
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    #[inline]
    pub fn is_match(&self, s: &str) -> bool {
        match &self.engine {
            EngineKind::Plain(r) => r.is_match(s),
            EngineKind::Fancy(r) => r.is_match(s).unwrap_or(false),
        }
    }
    /// Byte range of the leftmost match.
    pub fn find(&self, s: &str) -> Option<(usize, usize)> {
        match &self.engine {
            EngineKind::Plain(r) => r.find(s).map(|m| (m.start(), m.end())),
            EngineKind::Fancy(r) => r.find(s).ok().flatten().map(|m| (m.start(), m.end())),
        }
    }
    /// All groups of the leftmost match; index 0 is the whole match.
    pub fn captures(&self, s: &str) -> Option<Vec<Option<(usize, usize)>>> {
        self.captures_at(s, 0)
    }
    fn captures_at(&self, s: &str, at: usize) -> Option<Vec<Option<(usize, usize)>>> {
        match &self.engine {
            EngineKind::Plain(r) => {
                let mut c = r.create_captures();
                r.search_captures(&regex_automata::Input::new(s).range(at..), &mut c);
                c.is_match().then(|| (0..c.group_len()).map(|i| c.get_group(i).map(|g| (g.start, g.end))).collect())
            }
            EngineKind::Fancy(r) => {
                let c = r.captures_from_pos(s, at).ok()??;
                Some((0..c.len()).map(|i| c.get(i).map(|m| (m.start(), m.end()))).collect())
            }
        }
    }
    /// `boost::regex_replace`; `None` when nothing matched.
    pub fn replace_all(&self, s: &str, format: &Format) -> Option<String> {
        if !self.is_match(s) {
            return None;
        }
        let mut out = String::with_capacity(s.len() + 16);
        let (mut copied, mut at) = (0, 0);
        while at <= s.len() {
            let Some(groups) = self.captures_at(s, at) else { break };
            let Some((start, end)) = groups[0] else { break };
            out.push_str(&s[copied..start]);
            format.expand(s, &groups, &mut out);
            copied = end;
            if end > start {
                at = end;
            } else {
                // step over one character after an empty match
                let Some(ch) = s[end..].chars().next() else { break };
                at = end + ch.len_utf8();
            }
        }
        out.push_str(&s[copied..]);
        Some(out)
    }
}

/// A parsed Perl-style format string: $1 ${1} $& $$ \1-less escapes and \U \L \E \u \l.
#[derive(Debug, Clone)]
pub struct Format(Vec<Piece>);
#[derive(Debug, Clone)]
enum Piece {
    Text(String),
    Group(usize),
    Before,
    After,
    Case(Case),
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Case {
    Upper,
    Lower,
    NextUpper,
    NextLower,
    End,
}
impl Format {
    pub fn new(f: &str) -> Format {
        let c: Vec<char> = f.chars().collect();
        let (mut out, mut text, mut i) = (Vec::new(), String::new(), 0);
        let flush = |text: &mut String, out: &mut Vec<Piece>| {
            if !text.is_empty() {
                out.push(Piece::Text(std::mem::take(text)));
            }
        };
        while i < c.len() {
            match (c[i], c.get(i + 1)) {
                ('$', Some(&n)) => {
                    let braced = n == '{';
                    let from = i + 1 + braced as usize;
                    let digits = c[from..].iter().take_while(|d| d.is_ascii_digit()).count();
                    let closed = !braced || c.get(from + digits) == Some(&'}');
                    if digits > 0 && closed {
                        flush(&mut text, &mut out);
                        let n: String = c[from..from + digits].iter().collect();
                        out.push(Piece::Group(n.parse().unwrap_or(usize::MAX)));
                        i = from + digits + braced as usize;
                        continue;
                    }
                    let piece = match n {
                        '&' => Piece::Group(0),
                        '`' => Piece::Before,
                        '\'' => Piece::After,
                        '$' => Piece::Text("$".into()),
                        _ => {
                            text.push('$');
                            i += 1;
                            continue;
                        }
                    };
                    flush(&mut text, &mut out);
                    out.push(piece);
                    i += 2;
                }
                ('\\', Some(&n)) => {
                    let case = match n {
                        'U' => Some(Case::Upper),
                        'L' => Some(Case::Lower),
                        'u' => Some(Case::NextUpper),
                        'l' => Some(Case::NextLower),
                        'E' => Some(Case::End),
                        _ => None,
                    };
                    if let Some(k) = case {
                        flush(&mut text, &mut out);
                        out.push(Piece::Case(k));
                    } else if n.is_ascii_digit() && n != '0' {
                        flush(&mut text, &mut out);
                        out.push(Piece::Group(n as usize - '0' as usize));
                    } else {
                        text.push(match n {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            'f' => '\x0c',
                            'v' => '\x0b',
                            'a' => '\x07',
                            'e' => '\x1b',
                            x => x,
                        });
                    }
                    i += 2;
                }
                (x, _) => {
                    text.push(x);
                    i += 1;
                }
            }
        }
        flush(&mut text, &mut out);
        Format(out)
    }
    fn expand(&self, s: &str, g: &[Option<(usize, usize)>], out: &mut String) {
        let (mut run, mut next) = (Case::End, Case::End);
        let mut put = |t: &str, run: Case, next: &mut Case| {
            if run == Case::End && *next == Case::End {
                out.push_str(t);
                return;
            }
            for ch in t.chars() {
                let k = if *next != Case::End { std::mem::replace(next, Case::End) } else { run };
                out.push(match k {
                    Case::Upper | Case::NextUpper => ch.to_ascii_uppercase(),
                    Case::Lower | Case::NextLower => ch.to_ascii_lowercase(),
                    Case::End => ch,
                });
            }
        };
        for p in &self.0 {
            match p {
                Piece::Text(t) => put(t, run, &mut next),
                Piece::Group(n) => {
                    if let Some(Some((a, b))) = g.get(*n) {
                        put(&s[*a..*b], run, &mut next);
                    }
                }
                Piece::Before => put(&s[..g[0].map_or(0, |m| m.0)], run, &mut next),
                Piece::After => put(&s[g[0].map_or(s.len(), |m| m.1)..], run, &mut next),
                Piece::Case(k @ (Case::Upper | Case::Lower | Case::End)) => run = *k,
                Piece::Case(k) => next = *k,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sub(p: &str, f: &str, s: &str) -> Option<String> {
        Regex::new(p).unwrap().replace_all(s, &Format::new(f))
    }
    #[test]
    fn perl_formats() {
        assert_eq!(sub("^([nl])v$", "$1ü", "nv").as_deref(), Some("nü"));
        assert_eq!(sub("^([jqx])u", "${1}v", "ju").as_deref(), Some("jv"));
        assert_eq!(sub("(\\w)", "\\U$1", "ab c").as_deref(), Some("AB C"));
        assert_eq!(sub("b*", "-", "abc").as_deref(), Some("-a--c-"));
        assert_eq!(sub("x", "$$", "axb").as_deref(), Some("a$b"));
        assert_eq!(sub("x", "y", "abc"), None);
    }
    #[test]
    fn boost_syntax() {
        assert!(Regex::new("^[[:alpha:]&&]+$").unwrap().is_match("ab&"));
        assert!(Regex::new("[a[]").unwrap().is_match("["));
        assert!(Regex::new("^a{x$").unwrap().is_match("a{x"));
        assert!(Regex::new("(?<=a)b").unwrap().is_match("ab"));
        assert!(Regex::new_full("a|ab").unwrap().is_match("ab"));
        assert!(!Regex::new("^\\w$").unwrap().is_match("ü"));
        assert!(Regex::new("^([a-z])\\1$").unwrap().is_match("aa"));
    }
}
