// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Port of `include/WeaselStyleColor.h` and of `blend_colors` from RimeWithWeasel.cpp.
use weasel_ipc::UIStyle;

/// How a scheme writes its numbers. The result is always 0xAABBGGRR, Windows' order plus alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorFormat {
    #[default]
    Abgr,
    Argb,
    Rgba,
}
impl ColorFormat {
    /// Case-sensitive, as in the original; anything unknown means `abgr`.
    pub fn from_name(name: &str) -> Self {
        match name {
            "argb" => ColorFormat::Argb,
            "rgba" => ColorFormat::Rgba,
            _ => ColorFormat::Abgr,
        }
    }
}

pub fn argb_to_abgr(v: u32) -> u32 {
    (v & 0xff00_ff00) | ((v & 0x0000_00ff) << 16) | ((v & 0x00ff_0000) >> 16)
}

pub fn rgba_to_abgr(v: u32) -> u32 {
    v.swap_bytes()
}

/// Accepts `#`/`0x`/`0X` followed by 3, 4, 6 or 8 hex digits, or a plain decimal integer of at
/// most ten digits. Colors without alpha digits are opaque.
pub fn parse_color_value(text: &str, fmt: ColorFormat) -> Option<u32> {
    let hex = text.strip_prefix('#').or_else(|| text.strip_prefix("0x")).or_else(|| text.strip_prefix("0X"));
    let opaque = |v: u32| if fmt == ColorFormat::Rgba { v << 8 | 0xff } else { v | 0xff00_0000 };
    let value = match hex {
        Some(d) => {
            if !d.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            // "0fa" stands for "00ffaa": every digit is written twice
            let doubled = |d: &str| d.bytes().fold(0u32, |v, c| (v << 8) | (nibble(c) * 0x11));
            match d.len() {
                3 => opaque(doubled(d)),
                4 => doubled(d),
                6 => opaque(u32::from_str_radix(d, 16).ok()?),
                8 => u32::from_str_radix(d, 16).ok()?,
                _ => return None,
            }
        }
        None => {
            if text.is_empty() || text.len() > 10 || !text.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let v = text.parse::<u32>().ok()?;
            // a decimal number that fits 24 bits is taken as a color without alpha, so a fully
            // transparent color cannot be written in decimal
            if v <= 0x00ff_ffff { opaque(v) } else { v }
        }
    };
    Some(match fmt {
        ColorFormat::Abgr => value,
        ColorFormat::Argb => argb_to_abgr(value),
        ColorFormat::Rgba => rgba_to_abgr(value),
    })
}

fn nibble(c: u8) -> u32 {
    (c as char).to_digit(16).unwrap_or(0)
}

/// `fg` painted over `bg`, both 0xAABBGGRR. Single precision and truncation are part of the
/// result: label colors derived this way must match the original bit by bit.
pub fn blend_colors(fg: u32, bg: u32) -> u32 {
    let ch = |c: u32, shift: u32| ((c >> shift) & 0xff) as f32;
    let fa = ch(fg, 24) / 255.0f32;
    let ba = ch(bg, 24) / 255.0f32;
    let alpha = fa + (1.0 - fa) * ba;
    if alpha <= 1e-6 {
        return bg;
    }
    let mix = |shift: u32| ((ch(fg, shift) * fa + ch(bg, shift) * ba * (1.0 - fa)) / alpha) as u8 as u32;
    ((alpha * 255.0) as u8 as u32) << 24 | mix(16) << 16 | mix(8) << 8 | mix(0)
}

macro_rules! color_fields {
    ($($key:literal => $field:ident),+ $(,)?) => {
        /// Every color a scheme can define, in the order the original lists them.
        pub const COLOR_KEYS: [&str; 22] = [$($key),+];
        /// The `UIStyle` field a color key fills.
        pub fn color_field<'a>(style: &'a UIStyle, key: &str) -> Option<&'a i32> {
            Some(match key { $($key => &style.$field,)+ _ => return None })
        }
        pub fn color_field_mut<'a>(style: &'a mut UIStyle, key: &str) -> Option<&'a mut i32> {
            Some(match key { $($key => &mut style.$field,)+ _ => return None })
        }
    };
}
color_fields! {
    "back_color" => back_color,
    "shadow_color" => shadow_color,
    "prevpage_color" => prevpage_color,
    "nextpage_color" => nextpage_color,
    "text_color" => text_color,
    "candidate_text_color" => candidate_text_color,
    "candidate_back_color" => candidate_back_color,
    "border_color" => border_color,
    "hilited_text_color" => hilited_text_color,
    "hilited_back_color" => hilited_back_color,
    "hilited_candidate_text_color" => hilited_candidate_text_color,
    "hilited_candidate_back_color" => hilited_candidate_back_color,
    "hilited_candidate_shadow_color" => hilited_candidate_shadow_color,
    "hilited_shadow_color" => hilited_shadow_color,
    "candidate_shadow_color" => candidate_shadow_color,
    "candidate_border_color" => candidate_border_color,
    "hilited_candidate_border_color" => hilited_candidate_border_color,
    "label_color" => label_text_color,
    "hilited_label_color" => hilited_label_text_color,
    "comment_text_color" => comment_text_color,
    "hilited_comment_text_color" => hilited_comment_text_color,
    "hilited_mark_color" => hilited_mark_color,
}

#[cfg(test)]
mod tests {
    use super::ColorFormat::*;
    use super::*;

    #[test]
    fn hexadecimal_forms() {
        // expected values worked out by hand from ParseColorValue
        for (text, abgr, argb, rgba) in [
            ("#123", 0xff112233, 0xff332211, 0xff332211),
            ("0x123", 0xff112233, 0xff332211, 0xff332211),
            ("0X1234", 0x11223344, 0x11443322, 0x44332211),
            ("#1234", 0x11223344, 0x11443322, 0x44332211),
            ("0xabcdef", 0xffabcdef, 0xffefcdab, 0xffefcdab),
            ("#ABCDEF", 0xffabcdef, 0xffefcdab, 0xffefcdab),
            ("0x80abcdef", 0x80abcdef, 0x80efcdab, 0xefcdab80),
            ("0x00000000", 0, 0, 0),
        ] {
            assert_eq!(parse_color_value(text, Abgr), Some(abgr), "{text} abgr");
            assert_eq!(parse_color_value(text, Argb), Some(argb), "{text} argb");
            assert_eq!(parse_color_value(text, Rgba), Some(rgba), "{text} rgba");
        }
    }

    #[test]
    fn decimal_forms() {
        for (text, abgr, argb, rgba) in [
            ("0", 0xff000000, 0xff000000, 0xff000000),
            ("16777215", 0xffffffff, 0xffffffff, 0xffffffff),
            ("255", 0xff0000ff, 0xffff0000, 0xffff0000),
            // above 24 bits the number carries its own alpha
            ("16777216", 0x01000000, 0x01000000, 0x00000001),
            ("4294967295", 0xffffffff, 0xffffffff, 0xffffffff),
            ("0000000255", 0xff0000ff, 0xffff0000, 0xffff0000),
        ] {
            assert_eq!(parse_color_value(text, Abgr), Some(abgr), "{text} abgr");
            assert_eq!(parse_color_value(text, Argb), Some(argb), "{text} argb");
            assert_eq!(parse_color_value(text, Rgba), Some(rgba), "{text} rgba");
        }
    }

    #[test]
    fn rejected_forms() {
        for text in [
            "", "#", "0x", "0X", "#1", "#12", "#12345", "#1234567", "#123456789", "0xgg0000", "#12 456", "red", "-1",
            "+1", " 1", "1 ", "1.0", "4294967296", "00000000255", "12a", "0x12345", "＃123456", "#１２３",
        ] {
            assert_eq!(parse_color_value(text, Abgr), None, "{text:?}");
        }
    }

    #[test]
    fn blending() {
        assert_eq!(blend_colors(0xff112233, 0xff445566), 0xff112233, "an opaque foreground hides everything");
        assert_eq!(blend_colors(0x00112233, 0xff445566), 0xff445566, "an invisible one changes nothing");
        assert_eq!(blend_colors(0x00112233, 0x00445566), 0x00445566);
        assert_eq!(blend_colors(0x80ffffff, 0x00000000), 0x80fefefe, "single precision loses one step");
        assert_eq!(blend_colors(0x80ffffff, 0xff000000), 0xff808080);
        // hash over all alpha pairs, printed by the original function
        let mut h = 2166136261u32;
        for fa in 0..256u32 {
            for ba in 0..256u32 {
                for c in (0..256u32).step_by(5) {
                    let v = blend_colors(
                        fa << 24 | c << 16 | (255 - c) << 8 | (c ^ 0x5a),
                        ba << 24 | ((c * 7) & 255) << 16 | c << 8 | (255 - c),
                    );
                    h = (h ^ v).wrapping_mul(16777619);
                }
            }
        }
        assert_eq!(h, 0x47e2f7de);
    }

    #[test]
    fn keys_and_fields_agree() {
        let mut s = UIStyle::default();
        for (i, k) in COLOR_KEYS.iter().enumerate() {
            *color_field_mut(&mut s, k).unwrap() = i as i32 + 1;
        }
        for (i, k) in COLOR_KEYS.iter().enumerate() {
            assert_eq!(color_field(&s, k), Some(&(i as i32 + 1)), "{k} shares its field with another key");
        }
        assert!(color_field(&s, "color_format").is_none());
    }
}
