// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Font strings such as `Segoe UI Emoji:30:39, Microsoft YaHei:bold`.
//!
//! Entries are separated by commas; each is a family with an optional range of code points
//! in hexadecimal. Weight, style and stretch may be attached to any entry but apply to the
//! whole string. Port of `ParseFontFace` and `SetFontFallback` in d2d.cpp.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    pub name: String,
    pub first: u32,
    pub last: u32,
}

/// Weight, style and stretch carry the DirectWrite numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub families: Vec<Family>,
    pub weight: i32,
    pub style: i32,
    pub stretch: i32,
}

const LAST_CODE_POINT: u32 = 0x10_ffff;

const WEIGHTS: [(&str, i32); 15] = [
    ("thin", 100),
    ("extra_light", 200),
    ("ultra_light", 200),
    ("light", 300),
    ("semi_light", 350),
    ("medium", 500),
    ("demi_bold", 600),
    ("semi_bold", 600),
    ("bold", 700),
    ("extra_bold", 800),
    ("ultra_bold", 800),
    ("black", 900),
    ("heavy", 900),
    ("extra_black", 950),
    ("ultra_black", 950),
];
const STYLES: [(&str, i32); 3] = [("italic", 2), ("oblique", 1), ("normal", 0)];
const STRETCHES: [(&str, i32); 11] = [
    ("undefined", 5),
    ("ultra_condensed", 1),
    ("extra_condensed", 2),
    ("condensed", 3),
    ("semi_condensed", 4),
    ("normal_stretch", 5),
    ("medium_stretch", 5),
    ("semi_expanded", 6),
    ("expanded", 7),
    ("extra_expanded", 8),
    ("ultra_expanded", 9),
];

/// The value of the last `:word` in the string. Only the beginning of what follows the colon
/// has to match, as with the regular expressions of the original.
fn last_match(face: &str, words: &[(&str, i32)], default: i32) -> i32 {
    face.split(':')
        .skip(1)
        .filter_map(|part| {
            words
                .iter()
                .find(|(w, _)| {
                    part.as_bytes()
                        .get(..w.len())
                        .is_some_and(|head| head.eq_ignore_ascii_case(w.as_bytes()))
                })
                .map(|&(_, v)| v)
        })
        .last()
        .unwrap_or(default)
}

/// `std::stoul(text, 0, 16)`: leading digits count, anything else gives the fallback.
fn hex(text: &str, fallback: u32) -> u32 {
    let t = text.trim_start();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let end = t.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(t.len());
    if end == 0 {
        return fallback;
    }
    u32::from_str_radix(&t[..end], 16).unwrap_or(LAST_CODE_POINT)
}

pub fn parse(face: &str) -> Face {
    let mut families = Vec::new();
    for (i, entry) in face.split(',').enumerate() {
        let mut parts: Vec<&str> = entry.split(':').collect();
        if i == 0 {
            // Only the first entry gets its style words removed. In the others ":bold" is
            // read as the hexadecimal number 0xB, which happens to exclude nothing visible.
            let name = parts.remove(0);
            parts.retain(|p| p.bytes().all(|b| b.is_ascii_hexdigit()));
            parts.insert(0, name);
        }
        // An empty tail does not count as a field.
        while parts.len() > 1 && parts.last().is_some_and(|p| p.is_empty()) {
            parts.pop();
        }
        let (name, first, last) = match parts[..] {
            [name] => (name, 0, LAST_CODE_POINT),
            [name, first] => (name, hex(first, 0), LAST_CODE_POINT),
            [name, first, last] => (name, hex(first, 0), hex(last, LAST_CODE_POINT)),
            // Too many fields: the original ends up with a nameless font.
            _ => continue,
        };
        let name = name.trim();
        if !name.is_empty() && first <= last {
            families.push(Family {
                name: name.to_owned(),
                first,
                last: last.min(LAST_CODE_POINT),
            });
        }
    }
    Face {
        families,
        weight: last_match(face, &WEIGHTS, 400),
        style: last_match(face, &STYLES, 0),
        stretch: last_match(face, &STRETCHES, 5),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fam(name: &str, first: u32, last: u32) -> Family {
        Family { name: name.into(), first, last }
    }

    #[test]
    fn ranges_and_weights() {
        let f = parse("Segoe UI Emoji:30:39, Microsoft YaHei:bold");
        assert_eq!(
            f.families,
            [fam("Segoe UI Emoji", 0x30, 0x39), fam("Microsoft YaHei", 0xb, 0x10ffff)]
        );
        assert_eq!((f.weight, f.style, f.stretch), (700, 0, 5));

        let f = parse("Microsoft YaHei:Light:italic:semi_condensed");
        assert_eq!(f.families, [fam("Microsoft YaHei", 0, 0x10ffff)]);
        assert_eq!((f.weight, f.style, f.stretch), (300, 2, 4));

        // Style words may stand between the range numbers of the first font.
        let f = parse("Arial:bold:30:39,SimSun:4e00:");
        assert_eq!(f.families, [fam("Arial", 0x30, 0x39), fam("SimSun", 0x4e00, 0x10ffff)]);
    }

    #[test]
    fn odd_input() {
        assert_eq!(parse("").families, []);
        assert_eq!(parse(",,A").families, [fam("A", 0, 0x10ffff)]);
        assert_eq!(parse("A::7f").families, [fam("A", 0, 0x7f)]);
        assert_eq!(parse("A:20,B:1:2:3").families, [fam("A", 0x20, 0x10ffff)]);
        assert_eq!(parse("A,B:zz:ffffffffffff").families[1], fam("B", 0, 0x10ffff));
        // Upside-down range: DirectWrite would refuse it.
        assert_eq!(parse("A:50:20").families, []);
        // The last word wins; "normal" is a style here, not a weight.
        assert_eq!(parse("A:bold,B:normal").weight, 700);
        assert_eq!(parse("A:bold,B:thin").weight, 100);
    }
}
