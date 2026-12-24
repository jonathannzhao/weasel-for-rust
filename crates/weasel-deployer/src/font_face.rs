// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Editing of font lists such as `"Segoe UI Emoji:30:39, Microsoft YaHei:bold"`: names with
//! optional code point ranges; weight and style are written once and apply to the whole list.
//! Port of the string handling in FontSettingDialog.cpp.
use weasel_style::remove_space_around;
use windows::Win32::Graphics::DirectWrite::*;

/// In the order the dialog lists them.
pub const STYLES: [(&str, DWRITE_FONT_STYLE); 3] =
    [("italic", DWRITE_FONT_STYLE_ITALIC), ("normal", DWRITE_FONT_STYLE_NORMAL), ("oblique", DWRITE_FONT_STYLE_OBLIQUE)];
pub const WEIGHTS: [(&str, DWRITE_FONT_WEIGHT); 16] = [
    ("black", DWRITE_FONT_WEIGHT_BLACK),
    ("bold", DWRITE_FONT_WEIGHT_BOLD),
    ("demi_bold", DWRITE_FONT_WEIGHT_DEMI_BOLD),
    ("extra_black", DWRITE_FONT_WEIGHT_EXTRA_BLACK),
    ("extra_bold", DWRITE_FONT_WEIGHT_EXTRA_BOLD),
    ("extra_light", DWRITE_FONT_WEIGHT_EXTRA_LIGHT),
    ("heavy", DWRITE_FONT_WEIGHT_HEAVY),
    ("light", DWRITE_FONT_WEIGHT_LIGHT),
    ("medium", DWRITE_FONT_WEIGHT_MEDIUM),
    ("regular", DWRITE_FONT_WEIGHT_NORMAL),
    ("semi_bold", DWRITE_FONT_WEIGHT_SEMI_BOLD),
    ("semi_light", DWRITE_FONT_WEIGHT_SEMI_LIGHT),
    ("thin", DWRITE_FONT_WEIGHT_THIN),
    ("ultra_black", DWRITE_FONT_WEIGHT_ULTRA_BLACK),
    ("ultra_bold", DWRITE_FONT_WEIGHT_ULTRA_BOLD),
    ("ultra_light", DWRITE_FONT_WEIGHT_ULTRA_LIGHT),
];
pub const DEFAULT_STYLE: &str = "normal";
pub const DEFAULT_WEIGHT: &str = "regular";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attribute {
    Style,
    Weight,
}
impl Attribute {
    pub fn default_word(self) -> &'static str {
        match self {
            Attribute::Style => DEFAULT_STYLE,
            Attribute::Weight => DEFAULT_WEIGHT,
        }
    }
    /// The words that can appear in a font list. "regular" is no word for a weight there: it
    /// is what the absence of one means, and `:regular` would be taken for a range.
    fn words(self) -> impl Iterator<Item = &'static str> {
        let (styles, weights): (&[_], &[_]) = match self {
            Attribute::Style => (&STYLES, &[]),
            Attribute::Weight => (&[], &WEIGHTS),
        };
        styles.iter().map(|s| s.0).chain(weights.iter().map(|w| w.0)).filter(|w| *w != DEFAULT_WEIGHT)
    }
}

/// Finds `\s*:\s*<word>` at or after `from`: start, end, the word.
fn find(face: &str, attr: Attribute, from: usize, ignore_case: bool) -> Option<(usize, usize, &'static str)> {
    for (colon, _) in face.match_indices(':').filter(|(i, _)| *i >= from) {
        let rest = face[colon + 1..].trim_start();
        let at = face.len() - rest.len();
        let word = attr.words().find(|w| {
            rest.get(..w.len()).is_some_and(|r| if ignore_case { r.eq_ignore_ascii_case(w) } else { r == *w })
        });
        if let Some(word) = word {
            let start = from + face[from..colon].trim_end().len();
            return Some((start, at + word.len(), word));
        }
    }
    None
}

/// The style or weight in effect. The last one in the list wins.
pub fn attribute(face: &str, attr: Attribute) -> &'static str {
    let mut from = 0;
    let mut word = attr.default_word();
    while let Some((_, end, w)) = find(face, attr, from, true) {
        word = w;
        from = end;
    }
    word
}

pub fn weight_of(face: &str) -> DWRITE_FONT_WEIGHT {
    let word = attribute(face, Attribute::Weight);
    WEIGHTS.iter().find(|w| w.0 == word).map_or(DWRITE_FONT_WEIGHT_NORMAL, |w| w.1)
}
pub fn style_of(face: &str) -> DWRITE_FONT_STYLE {
    let word = attribute(face, Attribute::Style);
    STYLES.iter().find(|s| s.0 == word).map_or(DWRITE_FONT_STYLE_NORMAL, |s| s.1)
}

/// Replaces the style or weight: the old one disappears wherever it stands, the new one goes
/// right behind the first font name, before its range.
pub fn with_attribute(face: &str, attr: Attribute, word: &str) -> String {
    let mut out = String::with_capacity(face.len() + word.len() + 1);
    let mut from = 0;
    // the original removes only lower-case words, although it understands any case
    while let Some((start, end, _)) = find(face, attr, from, false) {
        out.push_str(&face[from..start]);
        from = end;
    }
    out.push_str(&face[from..]);
    if word == attr.default_word() {
        return out;
    }
    // (^\s*(\w| )+)(\s*:\s*)?  ->  $1:word$3
    let is_name = |c: char| c == ' ' || c == '_' || c.is_alphanumeric();
    let lead = out.len() - out.trim_start().len();
    let name = out[lead..].find(|c| !is_name(c)).unwrap_or(out.len() - lead);
    if name == 0 && !out[..lead].ends_with(' ') {
        return out; // the list starts with a separator: nowhere to put it
    }
    out.insert_str(lead + name, &format!(":{word}"));
    out
}

/// Drops a trailing comma and the white space around separators.
pub fn tidy(face: &str) -> String {
    let face = face.strip_suffix(',').unwrap_or(face);
    weasel_ipc::from_w(&remove_space_around(&weasel_ipc::w(face)))
}

/// Appends a font, optionally limited to code points `start..=end` (hexadecimal).
pub fn append_font(face: &str, name: &str, range: Option<(&str, &str)>) -> String {
    let mut out = face.to_string();
    if !out.is_empty() {
        out.push_str(", ");
    }
    out.push_str(name);
    if let Some((start, end)) = range {
        let zeros = |s: &str| !s.is_empty() && s.bytes().all(|c| c == b'0');
        let start = if zeros(start) { "0" } else { start };
        let end = if zeros(end) { "0" } else { end };
        out.push(':');
        if start != "0" {
            out.push_str(start);
        }
        if !end.is_empty() {
            out.push(':');
            out.push_str(end);
        } else if start == "0" {
            out.pop(); // everything from 0 on is no range at all
        }
    }
    out
}

/// One entry of the list with the code points it is meant for.
#[derive(Debug, PartialEq, Eq)]
pub struct FontRange {
    pub name: String,
    pub first: u32,
    pub last: u32,
}

/// Splits the list for drawing. Weight and style words are dropped from the first entry only;
/// anywhere else they read as an unusable range, which then means "all code points".
pub fn ranges<'a>(face: &'a str) -> Vec<FontRange> {
    let hex = |s: Option<&&str>, fallback: u32| -> u32 {
        // like std::stoul: as many hexadecimal digits as there are
        let s = s.map_or("", |s| s.trim_start());
        let digits = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
        let n = digits.bytes().take_while(u8::is_ascii_hexdigit).count();
        u32::from_str_radix(&digits[..n], 16).unwrap_or(fallback)
    };
    let split = |s: &'a str, sep: char| -> Vec<&'a str> {
        let mut parts: Vec<&str> = s.split(sep).collect();
        if parts.len() > 1 && parts.last() == Some(&"") {
            parts.pop(); // std::regex_token_iterator does not report an empty end
        }
        parts
    };
    split(face, ',')
        .into_iter()
        .enumerate()
        .map(|(i, entry)| {
            let mut parts = split(entry, ':');
            if i == 0 {
                // the pattern is ":[^:]*[^a-f0-9:]+[^:]*": any part that is not a hexadecimal number
                let mut n = 0;
                parts.retain(|p| {
                    n += 1;
                    n == 1 || p.bytes().all(|c| c.is_ascii_hexdigit())
                });
            }
            if parts.len() > 3 {
                parts.clear(); // too many colons: a font without a name, which matches nothing
            }
            FontRange {
                name: parts.first().copied().unwrap_or("").to_string(),
                first: hex(parts.get(1), 0),
                last: hex(parts.get(2), 0x10ffff),
            }
        })
        .collect()
}
