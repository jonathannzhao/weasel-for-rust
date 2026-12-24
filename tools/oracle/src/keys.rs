// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Key sequence notation, same as librime's: plain characters stand for themselves,
//! `{Name}` is a named key, `{Release+Shift_L}` / `{Control+Shift+a}` add modifiers.
pub const SHIFT: i32 = 1;
pub const LOCK: i32 = 1 << 1;
pub const CONTROL: i32 = 1 << 2;
pub const ALT: i32 = 1 << 3;
pub const RELEASE: i32 = 1 << 30;

pub fn named(name: &str) -> Option<i32> {
    Some(match name {
        "space" => 0x20,
        "BackSpace" => 0xff08,
        "Tab" => 0xff09,
        "Return" => 0xff0d,
        "Escape" => 0xff1b,
        "Delete" => 0xffff,
        "Home" => 0xff50,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "Page_Up" | "Prior" => 0xff55,
        "Page_Down" | "Next" => 0xff56,
        "End" => 0xff57,
        "Shift_L" => 0xffe1,
        "Shift_R" => 0xffe2,
        "Control_L" => 0xffe3,
        "Control_R" => 0xffe4,
        "Caps_Lock" => 0xffe5,
        "Alt_L" => 0xffe9,
        "Alt_R" => 0xffea,
        "F4" => 0xffc1,
        "KP_Enter" => 0xff8d,
        "KP_0" => 0xffb0,
        "KP_1" => 0xffb1,
        "KP_2" => 0xffb2,
        "KP_Decimal" => 0xffae,
        "ISO_Left_Tab" => 0xfe20,
        "braceleft" => 0x7b,
        "braceright" => 0x7d,
        "grave" => 0x60,
        "minus" => 0x2d,
        "equal" => 0x3d,
        "comma" => 0x2c,
        "period" => 0x2e,
        "slash" => 0x2f,
        _ => {
            let mut it = name.chars();
            let (c, rest) = (it.next()?, it.next());
            if rest.is_none() && (' '..='~').contains(&c) { c as i32 } else { return None }
        }
    })
}

pub fn parse(seq: &str) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    let mut rest = seq;
    while let Some(c) = rest.chars().next() {
        if c == '{' {
            let end = rest.find('}').unwrap_or_else(|| panic!("unterminated {{ in {seq}"));
            let mut mask = 0;
            let mut code = 0;
            let parts: Vec<&str> = rest[1..end].split('+').collect();
            for (i, p) in parts.iter().enumerate() {
                if i + 1 == parts.len() {
                    code = named(p).unwrap_or_else(|| panic!("unknown key {p} in {seq}"));
                } else {
                    mask |= match *p {
                        "Shift" => SHIFT,
                        "Lock" => LOCK,
                        "Control" => CONTROL,
                        "Alt" => ALT,
                        "Release" => RELEASE,
                        _ => panic!("unknown modifier {p}"),
                    };
                }
            }
            out.push((code, mask));
            rest = &rest[end + 1..];
        } else {
            out.push((c as i32, 0));
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}
