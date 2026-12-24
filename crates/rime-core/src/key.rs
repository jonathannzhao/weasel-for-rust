// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of key_event.{h,cc} and key_table: key events in X11 terms and their notation,
//! e.g. "Control+Shift+grave" or the sequence "ni{space}".
#![allow(non_upper_case_globals)]
use crate::key_names::{BY_KEYVAL, BY_NAME};
use std::fmt::Write;

pub const SHIFT: u32 = 1 << 0;
pub const LOCK: u32 = 1 << 1;
pub const CONTROL: u32 = 1 << 2;
pub const ALT: u32 = 1 << 3;
pub const SUPER: u32 = 1 << 26;
pub const HYPER: u32 = 1 << 27;
pub const META: u32 = 1 << 28;
pub const RELEASE: u32 = 1 << 30;
const MODIFIER_MASK: u32 = 0x5f00_1fff;

pub const XK_space: u32 = 0x20;
pub const XK_0: u32 = 0x30;
pub const XK_9: u32 = 0x39;
pub const XK_BackSpace: u32 = 0xff08;
pub const XK_Tab: u32 = 0xff09;
pub const XK_Return: u32 = 0xff0d;
pub const XK_Escape: u32 = 0xff1b;
pub const XK_Eisu_toggle: u32 = 0xff30;
pub const XK_Home: u32 = 0xff50;
pub const XK_Left: u32 = 0xff51;
pub const XK_Up: u32 = 0xff52;
pub const XK_Right: u32 = 0xff53;
pub const XK_Down: u32 = 0xff54;
/// Same as Prior.
pub const XK_Page_Up: u32 = 0xff55;
/// Same as Next.
pub const XK_Page_Down: u32 = 0xff56;
pub const XK_End: u32 = 0xff57;
pub const XK_KP_Enter: u32 = 0xff8d;
pub const XK_KP_Home: u32 = 0xff95;
pub const XK_KP_Left: u32 = 0xff96;
pub const XK_KP_Up: u32 = 0xff97;
pub const XK_KP_Right: u32 = 0xff98;
pub const XK_KP_Down: u32 = 0xff99;
pub const XK_KP_Page_Up: u32 = 0xff9a;
pub const XK_KP_Page_Down: u32 = 0xff9b;
pub const XK_KP_End: u32 = 0xff9c;
pub const XK_KP_Decimal: u32 = 0xffae;
pub const XK_KP_0: u32 = 0xffb0;
pub const XK_KP_9: u32 = 0xffb9;
pub const XK_Shift_L: u32 = 0xffe1;
pub const XK_Shift_R: u32 = 0xffe2;
pub const XK_Control_L: u32 = 0xffe3;
pub const XK_Control_R: u32 = 0xffe4;
pub const XK_Caps_Lock: u32 = 0xffe5;
pub const XK_Alt_L: u32 = 0xffe9;
pub const XK_Alt_R: u32 = 0xffea;
pub const XK_Super_L: u32 = 0xffeb;
pub const XK_Super_R: u32 = 0xffec;
pub const XK_Delete: u32 = 0xffff;
pub const XK_VoidSymbol: u32 = 0xff_ffff;

const MODIFIERS: &[(u32, &str)] = &[
    (0, "Shift"), (1, "Lock"), (2, "Control"), (3, "Alt"), (4, "Mod2"), (5, "Mod3"), (6, "Mod4"), (7, "Mod5"),
    (8, "Button1"), (9, "Button2"), (10, "Button3"), (11, "Button4"), (12, "Button5"),
    (26, "Super"), (27, "Hyper"), (28, "Meta"), (30, "Release"),
];

pub fn modifier_by_name(name: &str) -> u32 {
    MODIFIERS.iter().find(|m| m.1 == name).map_or(0, |m| 1 << m.0)
}
/// The name of the lowest modifier bit.
pub fn modifier_name(modifier: u32) -> Option<&'static str> {
    if modifier == 0 {
        return None;
    }
    MODIFIERS.iter().find(|m| m.0 == modifier.trailing_zeros()).map(|m| m.1)
}
/// XK_VoidSymbol when there is no such key.
pub fn keycode_by_name(name: &str) -> u32 {
    BY_KEYVAL.iter().take_while(|k| k.0 != XK_VoidSymbol).find(|k| k.1 == name).map_or(XK_VoidSymbol, |k| k.0)
}
pub fn key_name(keycode: u32) -> Option<&'static str> {
    BY_NAME.iter().find(|k| k.0 == keycode).map(|k| k.1)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyEvent {
    pub keycode: u32,
    pub modifier: u32,
}
impl KeyEvent {
    pub const fn new(keycode: u32, modifier: u32) -> KeyEvent {
        KeyEvent { keycode, modifier }
    }
    pub fn shift(&self) -> bool {
        self.modifier & SHIFT != 0
    }
    pub fn ctrl(&self) -> bool {
        self.modifier & CONTROL != 0
    }
    pub fn alt(&self) -> bool {
        self.modifier & ALT != 0
    }
    pub fn caps(&self) -> bool {
        self.modifier & LOCK != 0
    }
    pub fn super_key(&self) -> bool {
        self.modifier & SUPER != 0
    }
    pub fn release(&self) -> bool {
        self.modifier & RELEASE != 0
    }
    pub fn parse(repr: &str) -> Option<KeyEvent> {
        let mut e = KeyEvent::default();
        if let [b] = repr.as_bytes() {
            e.keycode = *b as u32;
            return Some(e);
        }
        let mut parts = repr.split('+').peekable();
        while let Some(token) = parts.next() {
            if parts.peek().is_some() {
                let m = modifier_by_name(token);
                if m == 0 {
                    return None;
                }
                e.modifier |= m;
            } else {
                e.keycode = keycode_by_name(token);
            }
        }
        (e.keycode != XK_VoidSymbol && !repr.is_empty()).then_some(e)
    }
    pub fn repr(&self) -> String {
        let mut s = String::new();
        let mut m = self.modifier & MODIFIER_MASK;
        while m != 0 {
            if let Some(n) = modifier_name(m) {
                s.push_str(n);
                s.push('+');
            }
            m &= m - 1;
        }
        let _ = match (key_name(self.keycode), self.keycode) {
            (Some(n), _) => s.write_str(n),
            (None, k @ 0..=0xffff) => write!(s, "0x{k:04x}"),
            (None, k @ 0..=0xff_ffff) => write!(s, "0x{k:06x}"),
            _ => return "(unknown)".into(),
        };
        s
    }
}

/// `None` when any part is malformed.
pub fn parse_sequence(repr: &str) -> Option<Vec<KeyEvent>> {
    let (b, mut out, mut i) = (repr.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        if b[i] == b'{' && i + 1 < b.len() {
            let end = i + 1 + repr[i + 1..].find('}')?;
            out.push(KeyEvent::parse(&repr[i + 1..end])?);
            i = end + 1;
        } else {
            out.push(KeyEvent::new(b[i] as u32, 0));
            i += 1;
        }
    }
    Some(out)
}
pub fn sequence_repr(keys: &[KeyEvent]) -> String {
    let mut s = String::new();
    for k in keys {
        let r = k.repr();
        let c = k.keycode;
        if r.len() == 1 {
            s.push_str(&r);
        } else if k.modifier == 0 && (0x20..=0x7e).contains(&c) && c != '{' as u32 && c != '}' as u32 {
            s.push(c as u8 as char);
        } else {
            let _ = write!(s, "{{{r}}}");
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    // cases from librime/test/key_event_test.cc
    #[test]
    fn notation() {
        let k = |s: &str| KeyEvent::parse(s);
        assert_eq!(k("a"), Some(KeyEvent::new('a' as u32, 0)));
        assert_eq!(k("Alt+F4"), Some(KeyEvent::new(0xffc1, ALT)));
        assert_eq!(k("Control+Alt+Return"), Some(KeyEvent::new(XK_Return, CONTROL | ALT)));
        assert_eq!(k(""), None);
        assert_eq!(k("caps"), None);
        assert_eq!(k("Hot+K"), None);
        assert_eq!(KeyEvent::new(XK_Return, CONTROL | ALT | RELEASE).repr(), "Control+Alt+Release+Return");
        assert_eq!(KeyEvent::new(0xfffe, 0).repr(), "0xfffe");
        let s = parse_sequence("zyx 123{Shift+space}ABC{Control+Alt+Return}").unwrap();
        assert_eq!(s.len(), 12);
        assert_eq!(sequence_repr(&s), "zyx 123{Shift+space}ABC{Control+Alt+Return}");
        assert_eq!(parse_sequence("a{b"), None);
        assert_eq!(k("Page_Up").unwrap().keycode, k("Prior").unwrap().keycode);
    }
}
