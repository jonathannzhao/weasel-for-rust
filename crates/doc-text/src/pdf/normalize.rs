// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Making the characters of a PDF the characters a reader knows.
//!
//! Fonts may map a glyph to a compatibility ideograph, a Kangxi radical or a
//! ligature. What is learned must be the ordinary text, so those forms are
//! folded; full-width punctuation, which is ordinary Chinese text, is kept.
use unicode_normalization::char::decompose_compatible;

/// Whether a character is written without spaces around it: Han, kana,
/// Hangul, CJK punctuation and full-width forms.
pub fn is_wide(c: char) -> bool {
    let u = c as u32;
    matches!(u,
        0x1100..=0x11FF        // Hangul Jamo
        | 0x2E80..=0x303F      // radicals, CJK punctuation
        | 0x3040..=0x33FF      // kana, compatibility
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1B000..=0x1B16F
        | 0x20000..=0x3FFFF)
}

/// Characters that may not begin a line right after a space: closing
/// punctuation and the like.
pub fn is_closing(c: char) -> bool {
    matches!(
        c,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '）'
            | '』'
            | '」'
            | '】'
            | '》'
            | '〉'
            | '…'
            | '—'
            | '·'
            | '〕'
            | '〗'
            | '〞'
            | '”'
            | '’'
            | ')'
            | ']'
            | '}'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
            | '%'
    )
}

/// Pushes the ordinary form of `c`. Most characters pass unchanged; the
/// compatibility ranges are folded through the Unicode compatibility
/// decompositions, which is exactly the mapping from radicals and
/// compatibility ideographs to the unified characters.
pub fn fold(c: char, out: &mut String) {
    let u = c as u32;
    match u {
        // Invisible characters that a PDF sometimes carries between glyphs.
        0x00AD | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF => return,
        // Spaces of every kind are one space.
        0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000 => {
            out.push(' ');
            return;
        }
        _ => {}
    }
    if matches!(u, 0x2E80..=0x2FDF | 0xF900..=0xFAFF | 0x2F800..=0x2FA1F | 0xFB00..=0xFB06) {
        let before = out.len();
        decompose_compatible(c, |d| out.push(d));
        if out.len() != before {
            return;
        }
    }
    if c.is_control() {
        if c.is_whitespace() {
            out.push(' ');
        }
        return;
    }
    out.push(c);
}

/// The characters of a line as they should be learned, with runs of spaces
/// made single and the ends trimmed.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c == ' ' || c == '\t' || c == '\n' || c == '\r' {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        fold(c, &mut out);
    }
    out
}

/// A key for comparing margin lines across pages: what is left when digits,
/// spaces and punctuation are taken away. Running heads differ from page to
/// page only in their number, so this makes them equal.
pub fn margin_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphabetic() {
            out.push(c.to_ascii_lowercase());
        } else if is_wide(c) && !is_wide_punctuation(c) && !c.is_ascii() {
            out.push(c);
        }
    }
    out
}

fn is_wide_punctuation(c: char) -> bool {
    let u = c as u32;
    matches!(u, 0x3000..=0x303F | 0xFE30..=0xFE4F | 0xFF01..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65)
}

/// Whether a line is nothing but a page number, in Arabic or Roman numerals
/// or the Chinese "第 3 页".
pub fn is_page_number(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return false;
    }
    let t = t.trim_matches(|c: char| {
        matches!(
            c,
            '-' | '–' | '—' | '·' | '•' | '|' | '(' | ')' | '[' | ']' | ' ' | '第' | '页' | '頁'
        )
    });
    if t.is_empty() {
        return true;
    }
    if t.chars().all(|c| c.is_ascii_digit()) && t.len() <= 4 {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    lower.len() <= 7
        && lower
            .chars()
            .all(|c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c' | 'd' | 'm'))
}

/// Whether a line is nothing but numbers, punctuation and spaces: a page
/// number, a table of contents page number that fell on its own line, or the
/// numbers of a table. None of that is a word to learn.
pub fn is_number_line(s: &str) -> bool {
    let mut digits = 0;
    for c in s.chars() {
        if c.is_ascii_digit() {
            digits += 1;
        } else if !(c.is_whitespace()
            || matches!(
                c,
                '.' | ','
                    | '-'
                    | '–'
                    | '—'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '%'
                    | '/'
                    | ':'
                    | '·'
                    | '•'
                    | '|'
                    | '+'
            ))
        {
            return false;
        }
    }
    digits > 0
}

/// Numbers at the start of a paragraph: `1.`, `1.2`, `（一）`, `一、`, `第一章`.
pub fn starts_block(s: &str) -> bool {
    let t = s.trim_start();
    let mut chars = t.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if matches!(
        first,
        '•' | '·' | '●' | '○' | '◆' | '■' | '□' | '▪' | '–' | '—' | '*' | '>' | '-'
    ) {
        return true;
    }
    if first == '第' {
        // 第一章, 第 1 节, 第三条
        let mut count = 0;
        for c in chars.by_ref() {
            if matches!(c, '章' | '节' | '節' | '条' | '條' | '篇' | '回') {
                return true;
            }
            count += 1;
            if count > 8 {
                break;
            }
        }
    }
    if first == '（' || first == '(' {
        let inner: String = chars.clone().take(3).collect();
        if inner
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || is_wide(c))
        {
            return true;
        }
    }
    if first.is_ascii_digit() {
        // 1., 1.2, 1、, 1)
        let rest: String = chars.take(6).collect();
        if rest.starts_with([')', '）', '、']) {
            return true;
        }
        let mut seen_dot = false;
        for c in rest.chars() {
            if c.is_ascii_digit() {
                continue;
            }
            if c == '.' || c == '．' {
                seen_dot = true;
                continue;
            }
            return seen_dot && matches!(c, ' ' | '、' | ')' | '）' | '\t');
        }
    }
    false
}
